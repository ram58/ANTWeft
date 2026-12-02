"""Fuzz the generated converters.

Usage (from a built project's folder, so its modules and typings/ are there):
    antweft run /path/to/fuzz.py [cases] [seed]

For every function and record in typings/*.pyi, it builds arguments from the stub's types: mostly
valid values, and about a third of the time hostile ones (the wrong type, out-of-range integers,
NaN, lone surrogates, wrong-length lists, union misuse, callables that raise or return the wrong
type, ...). Every call must return, or raise one of the exceptions Antweft documents. Anything
else is reported with its seed and case number, and the run fails. Run it under
`antweft run --sanitize address` to also catch memory errors in the generated C.
"""
import ast
import enum
import importlib
import math
import os
import random
import sys
import traceback

import antweft

# Functions that take a long time or sleep for their argument get small valid inputs.
SMALL = 50


# Parameter names that are loop counts, sizes or durations: huge valid values would only make
# the native code run for a very long time.
COUNT = __import__("re").compile(r"^(n|k|w|h|count|times|steps|ms|millis|len|size|workers|threads|rounds|iterations|capacity|cap|rows|cols|width|height|depth)$|^num|_n$|count|steps|_ms$|size$|capacity$|_len$")


class Expected(Exception):
    """Raised on purpose by the fuzzer's callables."""


ALLOWED = (TypeError, ValueError, OverflowError, UnicodeError, KeyError,
           antweft.NativeError, antweft.RustPanic, antweft.GoPanic, Expected)


def load_stubs(folder):
    """{module: (module object, {name: FunctionDef}, {class name: ClassDef})}."""
    out = {}
    for name in sorted(os.listdir(folder)):
        if not name.endswith(".pyi"):
            continue
        mod_name = name[:-4]
        try:
            mod = importlib.import_module(mod_name)
        except ImportError:
            continue
        tree = ast.parse(open(os.path.join(folder, name), encoding="utf-8").read())
        funcs = {n.name: n for n in tree.body if isinstance(n, ast.FunctionDef)}
        classes = {n.name: n for n in tree.body if isinstance(n, ast.ClassDef)}
        out[mod_name] = (mod, funcs, classes)
    return out


class Gen:
    def __init__(self, rng, mod, classes, objects):
        self.rng, self.mod, self.classes, self.objects = rng, mod, classes, objects

    def hostile(self):
        return self.rng.choice([
            None, "x", b"x", 1.5, 2 ** 200, -(2 ** 70), [1, "a"], {"k": object()}, object(),
            float("nan"), "\ud800", True, (), lambda: 1,
        ])

    def value(self, ann, depth=0, count=False):
        """A value for the annotation node `ann`: valid, or (sometimes) hostile. `count`: the
        parameter is a loop count or a duration, so valid integers stay small."""
        if depth < 3 and self.rng.random() < 0.08:
            return self.hostile()
        if count and isinstance(ann, ast.Name) and ann.id == "int":
            return self.rng.randint(0, SMALL)
        return self.valid(ann, depth)

    def valid(self, ann, depth=0):
        r = self.rng
        if isinstance(ann, ast.Constant) and ann.value is None:
            return None
        if isinstance(ann, ast.BinOp) and isinstance(ann.op, ast.BitOr):  # T | None
            return self.value(ann.left, depth + 1) if r.random() < 0.7 else self.value(ann.right, depth + 1)
        if isinstance(ann, ast.Name):
            return self.named(ann.id, depth)
        if isinstance(ann, ast.Attribute):
            return self.named(ann.attr, depth)
        if isinstance(ann, ast.Subscript):
            head = ann.value.id if isinstance(ann.value, ast.Name) else getattr(ann.value, "attr", "")
            args = ann.slice.elts if isinstance(ann.slice, ast.Tuple) else [ann.slice]
            n = r.choice([0, 1, 2, 3, 5, 8]) if depth < 3 else 0
            if head in ("list", "Sequence"):
                if r.random() < 0.05:
                    return [self.valid(args[0], depth + 1)] * 2000  # big, same item
                return [self.value(args[0], depth + 1) for _ in range(n)]
            if head in ("set", "frozenset"):
                return {self.hashable(args[0], depth + 1) for _ in range(n)}
            if head == "dict":
                return {self.hashable(args[0], depth + 1): self.value(args[1], depth + 1) for _ in range(n)}
            if head == "tuple":
                return tuple(self.value(a, depth + 1) for a in args)
            if head == "Callable":
                return self.callable(args[1] if len(args) > 1 else None)
        return self.hostile()

    def hashable(self, ann, depth):
        for _ in range(5):
            v = self.valid(ann, depth)
            try:
                hash(v)
                return v
            except TypeError:
                pass
        return 0

    def named(self, name, depth):
        r = self.rng
        if name == "int":
            return r.choice([0, 1, -1, 2, 7, r.randint(-SMALL, SMALL), r.randint(0, SMALL),
                             2 ** 31 - 1, -(2 ** 31), 2 ** 63 - 1, 2 ** 64, -(2 ** 63) - 1, 255, 256, -129])
        if name == "float":
            return r.choice([0.0, -0.0, 1.5, -2.25, float("inf"), float("-inf"), float("nan"), 1e308, 5e-324,
                             r.uniform(-1e6, 1e6)])
        if name == "bool":
            return r.random() < 0.5
        if name == "str":
            alphabet = "abcXYZ019 \t\né中\U0001f600"
            s = "".join(r.choice(alphabet) for _ in range(r.choice([0, 1, 5, 40])))
            return s + ("\ud800" if r.random() < 0.05 else "")
        if name in ("bytes", "bytearray", "memoryview"):
            b = bytes(r.randrange(256) for _ in range(r.choice([0, 1, 8, 100])))
            return r.choice([b, bytearray(b), memoryview(b)])
        if name == "None":
            return None
        cls = getattr(self.mod, name, None)
        if isinstance(cls, type) and issubclass(cls, enum.Enum):
            members = list(cls)
            return r.choice(members) if members and r.random() < 0.9 else 12345
        if name in self.classes and cls is not None:
            node = self.classes[name]
            fields = [s for s in node.body if isinstance(s, ast.AnnAssign)]
            if fields and depth < 4:  # a record (dataclass)
                is_union = any(isinstance(s, ast.Expr) and "union" in str(getattr(s.value, "value", "")) for s in node.body)
                kwargs = {}
                if is_union and r.random() < 0.85:
                    f = r.choice(fields)
                    kwargs[f.target.id] = self.value(f.annotation.left if isinstance(f.annotation, ast.BinOp) else f.annotation, depth + 1)
                else:
                    for f in fields:
                        kwargs[f.target.id] = self.value(f.annotation, depth + 1)
                try:
                    return cls(**kwargs)
                except ALLOWED:
                    return self.hostile()
            objs = self.objects.get(name)  # a class: an object made earlier
            if objs:
                return r.choice(objs)
        return self.hostile()

    def callable(self, result):
        r = self.rng
        mode = r.random()
        gen = self

        def cb(*args):
            if mode < 0.1:
                raise Expected("from the callback")
            if mode < 0.15:
                return object()  # the wrong type
            return None if result is None else gen.valid(result, 2)
        return cb


def fuzz(cases, seed):
    rng = random.Random(seed)
    stubs = load_stubs("typings")
    if not stubs:
        sys.exit("fuzz: no typings/*.pyi here; run `antweft build` first")
    targets = []
    for mod_name, (mod, funcs, classes) in stubs.items():
        for name, node in funcs.items():
            if callable(getattr(mod, name, None)):
                targets.append((mod_name, mod, name, node, classes))
        for cname, cnode in classes.items():
            for meth in (n for n in cnode.body if isinstance(n, ast.FunctionDef)):
                targets.append((mod_name, mod, f"{cname}.{meth.name}", meth, classes))
    objects = {}
    failures = 0
    counts = {"ok": 0, "raised": 0}
    log = open(os.environ.get("ANTWEFT_FUZZ_LOG", os.devnull), "w")
    for case in range(cases):
        mod_name, mod, name, node, classes = rng.choice(targets)
        gen = Gen(rng, mod, classes, objects)
        params = [a for a in node.args.args if a.arg != "self"]
        if "." in name:
            cname, meth = name.split(".")
            cls = getattr(mod, cname)
            if meth == "__init__":
                fn = cls
            else:
                objs = objects.get(cname)
                if not objs:
                    continue
                fn = getattr(rng.choice(objs), meth, None)
                if fn is None:
                    continue
        else:
            fn = getattr(mod, name)
        args = [gen.value(a.annotation, count=COUNT.search(a.arg) is not None) if a.annotation is not None
                else gen.hostile() for a in params]
        # Recorded before the call, so a crash names the case.
        print(f"{case} {mod_name}.{name}", file=log, flush=True)
        try:
            result = fn(*args)
            counts["ok"] += 1
            if "." in name and name.endswith("__init__") or (isinstance(fn, type)):
                objects.setdefault(fn.__name__, []).append(result)
                if len(objects[fn.__name__]) > 20:
                    objects[fn.__name__].pop(0)
            elif result is not None and type(result).__module__ == mod_name and not isinstance(result, enum.Enum):
                objects.setdefault(type(result).__name__, []).append(result)
        except ALLOWED:
            counts["raised"] += 1
        except Exception:
            failures += 1
            print(f"FAIL case {case} (seed {seed}): {mod_name}.{name}{tuple(args)!r:.300}", file=sys.stderr)
            traceback.print_exc()
    print(f"fuzz: {cases} cases over {len(targets)} functions, seed {seed}: "
          f"{counts['ok']} returned, {counts['raised']} raised an allowed exception, {failures} failed")
    return failures


if __name__ == "__main__":
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 10_000
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    sys.exit(1 if fuzz(n, seed) else 0)
