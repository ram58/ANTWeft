# antweft-runtime

The small Python package (`import antweft`) that programs built by
[Antweft](https://github.com/ram58/ANTWeft) use at run time: the exceptions native code raises
(`antweft.RustPanic`, `antweft.GoPanic`, `antweft.NativeError`), `antweft.export` for Python functions
that native code calls, and the lookup of shared libraries.

You don't install it yourself: `pip install antweft` and every wheel made by `antweft package` depend on it.

Licence: PolyForm Noncommercial 1.0.0, © 2026 RCT, with free commercial use for a 30-day evaluation and for
organisations with fewer than 5 developers; see
[COMMERCIAL-LICENSE.md](https://github.com/ram58/ANTWeft/blob/main/COMMERCIAL-LICENSE.md).
