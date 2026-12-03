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
