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
    def __init__(self, module_file, wasm_name):
        self._wt = _wasmtime()
        wc = self._wt.component
        self._wc = wc
        self._engine = self._wt.Engine()
        path = os.path.join(os.path.dirname(os.path.abspath(module_file)), wasm_name)
        self._component = wc.Component.from_file(self._engine, path)
        self._linker = wc.Linker(self._engine)
        self._linker.add_wasip2()
        self._lock = threading.Lock()
        self._fresh()

    def _fresh(self):
        self._store = self._wt.Store(self._engine)
        self._store.set_wasi(self._wt.WasiConfig())
        self._instance = self._linker.instantiate(self._store, self._component)
        self._funcs = {}

    def call(self, name, params, result, args):
        wasm_args = [self._to(a, d) for a, d in zip(args, params)]
        with self._lock:
            fn = self._funcs.get(name)
            if fn is None:
                fn = self._funcs[name] = self._instance.get_func(self._store, name)
            try:
                raw = fn(self._store, *wasm_args)
            except self._wt.WasmtimeError as e:
                # A trap: a panic in the user's code. The instance can't be entered again.
                self._fresh()
                first = str(e).strip().splitlines()[0] if str(e).strip() else "a panic"
                raise RustPanic(f"panicked inside the Wasm component: {first}") from None
            fn.post_return(self._store)
        return self._from(raw, result)

    # Python -> wasmtime
    def _to(self, v, d):
        kind = d[0]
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
