"""Antweft's Python runtime: the exceptions that native code raises in Python, and
``export`` for Python functions native code calls.

Generated extension modules import this package and raise these classes, so user code can
catch them by name, e.g. ``except antweft.RustPanic``.
"""

__version__ = "0.1.0"
__all__ = ["AntweftError", "GoPanic", "NativeError", "RustPanic", "export", "library"]

def _operators(cls, names):
    """Make a native class's operator methods (``__eq__``, ``__add__``, ...) Python's operators.

    Called by generated modules. Each takes another object of the same class; with anything
    else it returns ``NotImplemented``, so ``obj == 5`` is False rather than an error.
    """
    for name in names.split():
        method = cls.__dict__[name]

        def op(self, other, _method=method):
            if not isinstance(other, type(self)):
                return NotImplemented
            return _method(self, other)

        op.__name__ = name
        op.__doc__ = method.__doc__
        setattr(cls, name, op)
    if "__eq__" in names.split():
        cls.__hash__ = None  # equal objects must hash alike; value equality isn't identity


def _make_async(module, names):
    """Make a module's Rust ``async fn``s awaitable. Called by generated modules.

    Each becomes an ``async def`` that runs the native call (which drives the future to
    completion, with the GIL released) on a worker thread, so the event loop keeps running.
    """
    import asyncio
    import functools

    for name in names.split():
        blocking = getattr(module, name)

        @functools.wraps(blocking)
        async def call(*args, _blocking=blocking, **kwargs):
            return await asyncio.to_thread(_blocking, *args, **kwargs)

        setattr(module, name, call)


def _codec(cls, name, spec):
    """Give a C++ class's method ``list[str]``/``dict`` arguments and results. Called by
    generated modules.

    They cross as a byte payload the generated C++ reads and writes: counts and lengths as
    little-endian u64, integers as i64, floats as f64, bools as one byte. ``spec``: the Python
    argument positions and the result with their kinds (``ls``, or ``m`` + key + value letters).
    """
    import struct

    def enc(kind, v):
        if kind == "s":
            b = v.encode() if isinstance(v, str) else None
            if b is None:
                raise TypeError(f"{cls.__name__}.{name}() expects str keys and values here, not {type(v).__name__}")
            return struct.pack("<Q", len(b)) + b
        if kind == "i":
            return struct.pack("<q", int(v))
        if kind == "f":
            return struct.pack("<d", float(v))
        return b"\x01" if v else b"\x00"

    def encode(kind, value):
        if kind == "ls":
            items = list(value)
            return struct.pack("<Q", len(items)) + b"".join(enc("s", x) for x in items)
        if not isinstance(value, dict):
            raise TypeError(f"{cls.__name__}.{name}() expects a dict, not {type(value).__name__}")
        return struct.pack("<Q", len(value)) + b"".join(enc(kind[1], k) + enc(kind[2], v) for k, v in value.items())

    def decode(kind, data):
        view = memoryview(data)
        at = 8
        (n,) = struct.unpack_from("<Q", view, 0)

        def dec(k):
            nonlocal at
            if k == "s":
                (size,) = struct.unpack_from("<Q", view, at)
                text = bytes(view[at + 8 : at + 8 + size]).decode()
                at += 8 + size
                return text
            if k == "i":
                (x,) = struct.unpack_from("<q", view, at)
            elif k == "f":
                (x,) = struct.unpack_from("<d", view, at)
            else:
                x = view[at] != 0
                at += 1
                return x
            at += 8
            return x

        if kind == "ls":
            return [dec("s") for _ in range(n)]
        out = {}
        for _ in range(n):
            key = dec(kind[1])
            out[key] = dec(kind[2])
        return out

    parts = dict(p.split(":") for p in spec.split())
    raw = cls.__dict__[name]
    is_static = isinstance(raw, staticmethod)
    target = raw.__func__ if is_static else raw
    by_position = {int(k): v for k, v in parts.items() if k != "ret"}
    result = parts.get("ret")

    def call(*args):
        args = list(args)
        shift = 0 if is_static else 1  # `self` comes first in a method
        for i, kind in by_position.items():
            if i + shift < len(args):
                args[i + shift] = encode(kind, args[i + shift])
        value = target(*args)
        return decode(result, value) if result is not None else value

    call.__name__ = name
    call.__doc__ = getattr(target, "__doc__", None)
    setattr(cls, name, staticmethod(call) if is_static else call)


# Functions marked @export, by name, for the native side to find.
_exports = {}


def export(fn):
    """Make ``fn`` callable from Rust, C and Go by its name.

    The native side declares it as a C function (``extern "C" { fn scale(x: f64) -> f64; }``, a C
    prototype, a cgo prototype) and calls it, from any thread. Parameters and results are
    ``int``, ``float``, ``bool``, ``str``, ``bytes``, ``list[int]`` and ``list[float]``; Antweft
    reads the annotations when it builds. An ``async def`` runs to completion. The
    module defining it must be imported before native code calls it. An exception it raises is
    reported as unraisable, and the native caller gets zero (or NULL).
    """
    import inspect

    if inspect.iscoroutinefunction(fn):
        # Native code waits for the result: the coroutine runs to completion, in a fresh event
        # loop (on another thread when this one is already running a loop).
        def run(*args):
            import asyncio
            import threading

            try:
                asyncio.get_running_loop()
            except RuntimeError:
                return asyncio.run(fn(*args))
            box = {}

            def worker():
                try:
                    box["value"] = asyncio.run(fn(*args))
                except BaseException as e:  # noqa: BLE001 - re-raised below, in the caller's thread
                    box["error"] = e

            t = threading.Thread(target=worker)
            t.start()
            t.join()
            if "error" in box:
                raise box["error"]
            return box["value"]

        _exports[fn.__name__] = run
    else:
        _exports[fn.__name__] = fn
    return fn


def library(name):
    """The path of a C-ABI library Antweft built, for ``ctypes.CDLL``.

    ``name`` is a library name (``"core_ring"`` for ``core_ring.c`` or ``libcore_ring.c``) or a
    module name (``"libanalyzer"`` for ``libanalyzer.rs``). A Go module's name gives the one
    shared Go library, which holds every ``//export`` of the project's Go files.
    """
    import json
    import os

    pkg = os.path.dirname(os.path.abspath(__file__))
    here = os.path.dirname(pkg)
    # `antweft run` writes one map; each installed project wheel adds its own under _libraries/.
    maps = [os.path.join(pkg, "_libraries.json")]
    folder = os.path.join(pkg, "_libraries")
    if os.path.isdir(folder):
        maps += [os.path.join(folder, f) for f in sorted(os.listdir(folder)) if f.endswith(".json")]
    known = {}
    for path in maps:
        try:
            with open(path) as f:
                known.update(json.load(f))
        except (OSError, ValueError):
            pass
    if name in known:
        # Always a file next to the modules: a map can't point anywhere else.
        return os.path.join(here, os.path.basename(known[name]))
    raise LookupError(
        f"Antweft built no library called {name!r}"
        + (f"; it built: {', '.join(sorted(known))}" if known else "")
    )


class AntweftError(Exception):
    """Base class for every error that comes from Antweft or from native code."""


class NativeError(AntweftError):
    """Native code reported an error: a Rust ``Err(e)``, a Go ``error``, or a nonzero C status code."""


class RustPanic(AntweftError):
    """Rust code panicked. The panic was caught at the boundary and never crossed it.

    ``file`` and ``line`` say where in the user's Rust file the panic happened, when known.
    """

    def __init__(self, message, file=None, line=None):
        super().__init__(message)
        self.message = message
        self.file = file
        self.line = line

    def __str__(self):
        where = f" ({self.file}:{self.line})" if self.file and self.line else ""
        return f"{self.message}{where}"


class GoPanic(AntweftError):
    """Go code panicked. The panic was recovered at the boundary and never crossed it.

    ``file`` and ``line`` say where in the user's Go file it happened, when known. A sibling of
    ``RustPanic``, not a kind of it: ``except antweft.RustPanic`` doesn't catch Go panics.
    """

    def __init__(self, message, file=None, line=None):
        super().__init__(message)
        self.message = message
        self.file = file
        self.line = line

    def __str__(self):
        where = f" ({self.file}:{self.line})" if self.file and self.line else ""
        return f"{self.message}{where}"
