"""Calls a Wasm component Antweft built: the runtime half of a module from `antweft run --wasm`.

The generated module describes each function's types; this converts Python values to wasmtime's
and back, raises a Rust `Err` as ``antweft.NativeError`` and a trap (a Rust panic) as
``antweft.RustPanic``, and starts a fresh instance after a trap, which leaves the old one unusable
Calls are serialised: a wasmtime store isn't safe to use from two threads.
"""

import os
import sys
import threading

from . import NativeError, RustPanic


def _wasmtime():
    """wasmtime, from the program's Python or from the copy Antweft installed into its cache."""
    try:
        import wasmtime
        import wasmtime.component
    except ImportError:
        extra = os.environ.get("ANTWEFT_WASMTIME_PATH")
        if not extra:
            raise ImportError(
                "this module was built for Wasm and needs the `wasmtime` package; "
                "run it with `antweft run --wasm`, or `pip install wasmtime`"
            ) from None
        sys.path.insert(0, extra)
        import wasmtime
        import wasmtime.component
    return wasmtime


class Component:
    def __init__(self, module_file, wasm_name, classes=None, callbacks=()):
        self._wt = _wasmtime()
        wc = self._wt.component
        self._wc = wc
        self._engine = self._wt.Engine()
        path = os.path.join(os.path.dirname(os.path.abspath(module_file)), wasm_name)
        self._component = wc.Component.from_file(self._engine, path)
        self._linker = wc.Linker(self._engine)
        self._linker.add_wasip2()
        # Callbacks: the component imports `callback-<i>` and calls it with the slot of the
        # Python callable passed in for this call.
        self._slots = {}
        self._next_slot = 0
        self._callback_error = None
        for i, (params, result, zero) in enumerate(callbacks):
            self._linker.root().add_func(f"callback-n{i}", self._host(params, result, zero))
        self._classes = classes
        # Re-entrant, so a callback running inside a call can't deadlock on it (it still can't
        # call into this same component: a component isn't entered from its own import).
        self._lock = threading.RLock()
        self._generation = 0
        self._fresh()

    def _fresh(self):
        self._store = self._wt.Store(self._engine)
        self._store.set_wasi(self._wt.WasiConfig())
        self._instance = self._linker.instantiate(self._store, self._component)
        self._funcs = {}
        # Objects made before a restart belong to the old instance.
        self._generation += 1

    def _func(self, name, in_classes=False):
        key = (in_classes, name)
        fn = self._funcs.get(key)
        if fn is None:
            scope = None
            if in_classes:
                scope = self._instance.get_export_index(self._store, self._classes)
            index = self._instance.get_export_index(self._store, name, scope)
            fn = self._funcs[key] = self._instance.get_func(self._store, index)
        return fn

    def _invoke(self, fn, wasm_args):
        try:
            raw = fn(self._store, *wasm_args)
        except self._wt.WasmtimeError as e:
            # A trap: a panic in the user's code. The instance can't be entered again.
            self._fresh()
            first = str(e).strip().splitlines()[0] if str(e).strip() else "a panic"
            raise RustPanic(f"panicked inside the Wasm component: {first}") from None
        fn.post_return(self._store)
        return raw

    def _host(self, params, result, zero):
        def call_back(store, slot, *args):
            try:
                value = self._slots[slot](*[self._from(a, d) for a, d in zip(args, params)])
                return None if result is None else self._to(value, result)
            except BaseException as e:  # noqa: BLE001 - raised again when the call returns
                # The component can't unwind: it gets zero, and the exception is raised when
                # the call into it returns, as in native builds.
                if self._callback_error is None:
                    self._callback_error = e
                return zero

        return call_back

    def call(self, name, params, result, args):
        with self._lock:
            used = []
            wasm_args = [self._to(a, d, used) for a, d in zip(args, params)]
            try:
                raw = self._invoke(self._func(name), wasm_args)
            finally:
                for slot in used:
                    self._slots.pop(slot, None)
            error, self._callback_error = self._callback_error, None
        if error is not None:
            raise error
        return self._from(raw, result)

    # Classes: resources of the component, held as (resource, generation).
    def construct(self, res, params, args):
        wasm_args = [self._to(a, d) for a, d in zip(args, params)]
        with self._lock:
            raw = self._invoke(self._func(f"[constructor]{res}", True), wasm_args)
            return (raw, self._generation)

    def _live(self, held):
        if held is None:
            raise ValueError("this object was closed")
        if held[1] != self._generation:
            raise RustPanic("this object was lost when the Wasm component restarted after a panic")
        return held[0]

    def method(self, held, res, name, params, result, args):
        wasm_args = [self._to(a, d) for a, d in zip(args, params)]
        with self._lock:
            raw = self._invoke(self._func(f"[method]{res}.{name}", True), [self._live(held)] + wasm_args)
        return self._from(raw, result)

    def static(self, res, name, params, result, args):
        wasm_args = [self._to(a, d) for a, d in zip(args, params)]
        with self._lock:
            raw = self._invoke(self._func(f"[static]{res}.{name}", True), wasm_args)
        return self._from(raw, result)

    def drop(self, held):
        if held is None or held[1] != self._generation:
            return
        with self._lock:
            held[0].drop(self._store)

    # Python -> wasmtime
    def _to(self, v, d, used=None):
        kind = d[0]
        if kind == "cb":
            if not callable(v):
                raise TypeError(f"expected a callable, not {type(v).__name__}")
            slot = self._next_slot
            self._next_slot = (self._next_slot + 1) % (1 << 32)
            self._slots[slot] = v
            if used is not None:
                used.append(slot)
            return slot
        if kind == "bytes":
            return v if isinstance(v, bytes) else bytes(v)
        if kind == "list":
            return [self._to(x, d[1]) for x in v]
        if kind == "opt":
            return None if v is None else self._to(v, d[1])
        if kind == "rec":
            r = self._wc.Record()
            for py_name, wit_name, fd in d[1]._aw_fields:
                setattr(r, wit_name, self._to(getattr(v, py_name), fd))
            return r
        if kind == "enum":
            cls = d[1]
            return cls._aw_cases[cls(v).name]
        return v

    # wasmtime -> Python
    def _from(self, v, d):
        if d is None:
            return None
        kind = d[0]
        if kind == "list":
            return [self._from(x, d[1]) for x in v]
        if kind == "opt":
            return None if v is None else self._from(v, d[1])
        if kind == "rec":
            cls = d[1]
            return cls(**{py: self._from(getattr(v, wit), fd) for py, wit, fd in cls._aw_fields})
        if kind == "enum":
            cls = d[1]
            by_case = {case: name for name, case in cls._aw_cases.items()}
            return cls[by_case[v]]
        if kind == "bytes":
            return bytes(v)
        if kind == "result":
            ok = d[1]
            # wasmtime tags a result only when ok and err could be confused by their Python
            # types; otherwise a str is the error (its Err is always text).
            if isinstance(v, self._wc.Variant):
                if v.tag == "err":
                    raise NativeError(v.payload)
                return self._from(v.payload, ok)
            if isinstance(v, str) and (ok is None or ok[0] != "str"):
                raise NativeError(v)
            return self._from(v, ok)
        return v


class GoModule:
    """A Go file built as a WASI module (GOOS=wasip1, ``//go:wasmexport``).

    Numbers and bools cross as themselves; a string goes in through memory the module allocates
    (``antweft_alloc``/``antweft_free``) and comes back as a pointer and length packed in a u64.
    A Go panic traps the module: it raises ``antweft.GoPanic`` and the module starts again fresh.
    Calls are serialised, as for components.
    """

    def __init__(self, module_file, wasm_name):
        self._wt = _wasmtime()
        self._engine = self._wt.Engine()
        path = os.path.join(os.path.dirname(os.path.abspath(module_file)), wasm_name)
        self._module = self._wt.Module.from_file(self._engine, path)
        self._lock = threading.Lock()
        self._fresh()

    def _fresh(self):
        self._store = self._wt.Store(self._engine)
        wasi = self._wt.WasiConfig()
        wasi.inherit_stdout()
        wasi.inherit_stderr()
        self._store.set_wasi(wasi)
        linker = self._wt.Linker(self._engine)
        linker.define_wasi()
        self._exports = linker.instantiate(self._store, self._module).exports(self._store)
        self._exports["_initialize"](self._store)
        self._memory = self._exports["memory"]

    def call(self, name, kinds, result, args):
        import operator

        from . import GoPanic

        with self._lock:
            held = []
            wasm_args = []
            for value, kind in zip(args, kinds):
                if kind == "str":
                    if not isinstance(value, str):
                        raise TypeError(f"{name}() expects str, not {type(value).__name__}")
                    data = value.encode()
                    p = self._exports["antweft_alloc"](self._store, len(data))
                    self._memory.write(self._store, data, p)
                    held.append(p)
                    wasm_args += [p, len(data)]
                elif kind == "bool":
                    wasm_args.append(1 if value else 0)
                elif kind == "float":
                    wasm_args.append(float(value))
                else:
                    wasm_args.append(operator.index(value))
            try:
                raw = self._exports[name](self._store, *wasm_args)
            except (self._wt.Trap, self._wt.WasmtimeError) as e:
                self._fresh()
                first = str(e).strip().splitlines()[0] if str(e).strip() else "a panic"
                raise GoPanic(f"panicked inside the Wasm module: {first}") from None
            for p in held:
                self._exports["antweft_free"](self._store, p)
            if result == "str":
                ptr, size = raw >> 32, raw & 0xFFFFFFFF
                return self._memory.read(self._store, ptr, ptr + size).decode() if size else ""
            if result == "bool":
                return raw != 0
            return raw
