"""Antweft's Python runtime: the exceptions that native code raises in Python, and
``export`` for Python functions native code calls.

Generated extension modules import this package and raise these classes, so user code can
catch them by name, e.g. ``except antweft.RustPanic``.
"""

__version__ = "0.1.1"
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


def _make_async(owner, names, module=None):
    """Make a module's (or a class's) Rust ``async fn``s awaitable. Called by generated modules.

    Each becomes an ``async def`` that runs the native call (which drives the future to
    completion, with the GIL released) on a worker thread, so the event loop keeps running.
    """
    import asyncio
    import functools
    import types

    for name in names.split():
        blocking = getattr(owner, name)
        static = not isinstance(owner, types.ModuleType) and isinstance(
            owner.__dict__.get(name), staticmethod
        )

        @functools.wraps(blocking)
        async def call(*args, _blocking=blocking, **kwargs):
            return await asyncio.to_thread(_blocking, *args, **kwargs)

        setattr(owner, name, staticmethod(call) if static else call)


def _make_cancellable(owner, names, module=None):
    """Make a module's Go functions (or a class's methods) taking a ``context.Context``
    awaitable. Called by generated modules.

    Each runs on a worker thread with a fresh token in place of the context (after ``self`` for
    a method); cancelling the awaiting task cancels that call's context, so the Go code sees
    ``ctx.Done()``. ``module`` is the extension module, which cancels.
    """
    import asyncio
    import functools
    import itertools
    import types

    module = owner if module is None else module
    method = not isinstance(owner, types.ModuleType)
    tokens = _go_tokens.setdefault(id(module), itertools.count(1))
    for name in names.split():
        blocking = getattr(owner, name)

        async def run(args, kwargs, _blocking):
            token = next(tokens)
            args = (args[0], token, *args[1:]) if method else (token, *args)
            work = asyncio.ensure_future(asyncio.to_thread(_blocking, *args, **kwargs))
            try:
                return await asyncio.shield(work)
            except asyncio.CancelledError:
                module._cancel_go(token)
                # The call returns soon (with the context's error, which nobody waits for).
                work.add_done_callback(lambda w: w.cancelled() or w.exception())
                raise

        @functools.wraps(blocking)
        async def call(*args, _blocking=blocking, **kwargs):
            return await run(args, kwargs, _blocking)

        setattr(owner, name, call)


# One token counter per Go module: tokens name its calls in flight.
_go_tokens = {}


def _codec_encode(kind, value, where):
    """A ``list[str]`` or ``dict`` as the byte payload the generated C++ reads: counts and lengths
    as little-endian u64, integers as i64, floats as f64, bools as one byte. ``kind``: ``ls``, or
    ``m`` + key + value letters (``s`` str, ``i`` int, ``f`` float, ``b`` bool)."""
    import struct

    def enc(k, v):
        if k == "s":
            if not isinstance(v, str):
                raise TypeError(f"{where}() expects str keys and values here, not {type(v).__name__}")
            b = v.encode()
            return struct.pack("<Q", len(b)) + b
        if k == "i":
            return struct.pack("<q", int(v))
        if k == "f":
            return struct.pack("<d", float(v))
        return b"\x01" if v else b"\x00"

    if kind == "ls":
        if isinstance(value, (str, bytes)):
            raise TypeError(f"{where}() expects a list of str, not {type(value).__name__}")
        items = list(value)
        return struct.pack("<Q", len(items)) + b"".join(enc("s", x) for x in items)
    if not isinstance(value, dict):
        raise TypeError(f"{where}() expects a dict, not {type(value).__name__}")
    return struct.pack("<Q", len(value)) + b"".join(enc(kind[1], k) + enc(kind[2], v) for k, v in value.items())


def _codec_decode(kind, data):
    """The value of a payload :func:`_codec_encode` describes."""
    import struct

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


def _codec_args(where, spec, args):
    """``args`` with the lists and dicts ``spec`` names (``0:ls 1:msi``) encoded: a C++
    constructor's arguments. Called by generated modules."""
    args = list(args)
    for part in spec.split():
        i, kind = part.split(":")
        if i != "ret" and int(i) < len(args):
            args[int(i)] = _codec_encode(kind, args[int(i)], where)
    return tuple(args)


def _codec(cls, name, spec):
    """Give a C++ class's method (or a C++ module function) ``list[str]``/``dict`` arguments and
    results, as a byte payload (see :func:`_codec_encode`). Called by generated modules.
    ``spec``: the Python argument positions and the result with their kinds."""
    import types

    parts = dict(p.split(":") for p in spec.split())
    # A class's method or static function, or a module's function.
    module = isinstance(cls, types.ModuleType)
    raw = getattr(cls, name) if module else cls.__dict__[name]
    is_static = module or isinstance(raw, staticmethod)
    target = raw.__func__ if isinstance(raw, staticmethod) else raw
    by_position = {int(k): v for k, v in parts.items() if k != "ret"}
    result = parts.get("ret")
    where = f"{cls.__name__}.{name}"

    def call(*args):
        args = list(args)
        shift = 0 if is_static else 1  # `self` comes first in a method
        for i, kind in by_position.items():
            if i + shift < len(args):
                args[i + shift] = _codec_encode(kind, args[i + shift], where)
        value = target(*args)
        return _codec_decode(result, value) if result is not None else value

    call.__name__ = name
    call.__doc__ = getattr(target, "__doc__", None)
    if module:
        setattr(cls, name, call)
    else:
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
