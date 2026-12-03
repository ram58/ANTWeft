"""Runs every example and checks it prints its expected.txt.

Usage: python examples/run_all.py [path to antweft]   (default: `antweft` on PATH)
The Wasm example also runs with --wasm when Rust's wasm32-wasip2 target is installed.
"""
import os
import pathlib
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
# A path given here is made absolute: each example runs from its own folder.
ANTWEFT = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else "antweft"


def run(folder, *extra):
    out = subprocess.run(
        [ANTWEFT, "run", "--yes", *extra, "main.py"],
        cwd=folder,
        capture_output=True,
        text=True,
        env=dict(os.environ, PYTHONIOENCODING="utf-8"),
    )
    return out.returncode, out.stdout, out.stderr


def wasm_target():
    out = subprocess.run(["rustup", "target", "list", "--installed"], capture_output=True, text=True)
    return "wasm32-wasip2" in out.stdout


failed = 0
for folder in sorted(p for p in HERE.iterdir() if (p / "expected.txt").is_file()):
    want = (folder / "expected.txt").read_text()
    modes = [()]
    if folder.name.endswith("wasm") and wasm_target():
        modes.append(("--wasm",))
    for extra in modes:
        code, out, err = run(folder, *extra)
        label = f"{folder.name} {' '.join(extra)}".strip()
        if code == 0 and out == want:
            print(f"ok    {label}")
        else:
            failed += 1
            print(f"FAIL  {label}\n--- expected\n{want}--- got (exit {code})\n{out}{err}")
print(f"{failed} failed" if failed else "every example printed what it should")
sys.exit(1 if failed else 0)
