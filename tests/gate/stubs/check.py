"""Gate check 4: pyright and mypy, both strict, read Antweft's stubs.

Usage (from this folder, with pyright and mypy installed in the Python that runs this):
    python check.py [path to antweft]
Pass: good.py has no errors in either checker, and every line of bad.py marked `# error` is
reported by both (and nothing else).
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

SOURCE = Path(__file__).resolve().parent
# A fresh folder, as a user's project is: pyright takes the nearest pyproject.toml going up as
# the project root (and looks for typings/ there), and inside this repo that would be Antweft's.
HERE = Path(tempfile.mkdtemp(prefix="antweft-stubs-"))
def antweft_path(arg: str) -> str:
    """A full path for the antweft binary, adding `.exe` on Windows when it was left out."""
    p = Path(arg)
    if os.name == "nt" and not p.suffix and p.with_suffix(".exe").exists():
        p = p.with_suffix(".exe")
    return str(p.resolve()) if p.exists() else arg


ANTWEFT = antweft_path(sys.argv[1]) if len(sys.argv) > 1 else "antweft"


def errors(tool: str, file: str) -> tuple[set[int], str]:
    """The lines `tool` reports an error on in `file`, and its full output."""
    if tool == "pyright":
        cmd = [sys.executable, "-m", "pyright", file]
        pattern = re.compile(rf"{re.escape(file)}:(\d+):\d+ - error")
        env = os.environ
    else:
        cmd = [sys.executable, "-m", "mypy", "--strict", "--no-incremental", file]
        pattern = re.compile(rf"^{re.escape(file)}:(\d+): error", re.M)
        env = {**os.environ, "MYPYPATH": "typings"}
    out = subprocess.run(cmd, cwd=HERE, capture_output=True, text=True, env=env)
    text = out.stdout + out.stderr
    return {int(n) for n in pattern.findall(text)}, text


def main() -> int:
    for name in ("typed.rs", "geo.c", "good.py", "bad.py"):
        shutil.copy(SOURCE / name, HERE / name)
    subprocess.run([ANTWEFT, "build", str(HERE)], check=True)
    marked = {i for i, line in enumerate((HERE / "bad.py").read_text().splitlines(), 1) if line.endswith("# error")}
    ok = True
    for tool in ("pyright", "mypy"):
        good, good_text = errors(tool, "good.py")
        bad, bad_text = errors(tool, "bad.py")
        missed, extra = sorted(marked - bad), sorted(bad - marked)
        passed = not good and not missed and not extra
        ok &= passed
        print(f"{tool}: good.py {len(good)} errors; bad.py {len(bad & marked)}/{len(marked)} mistakes found"
              f"{f', missed lines {missed}' if missed else ''}{f', unexpected lines {extra}' if extra else ''}"
              f": {'PASS' if passed else 'FAIL'}")
        if not passed:
            print(good_text if good else bad_text)
        warnings = sorted(set(re.findall(r"- warning: (.*)", good_text)))
        for w in warnings:
            print(f"  {tool} warning: {w}")
    shutil.rmtree(HERE, ignore_errors=True)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
