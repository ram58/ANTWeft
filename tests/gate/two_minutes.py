"""A new user's first call in under 2 minutes.

Usage: python tests/gate/two_minutes.py <antweft wheel> [rust|c ...]

For each language, from a cold start:
  1. a fresh virtual environment, and fresh caches for Antweft and zig (so nothing is reused:
     a zig download, if one is needed, counts);
  2. `pip install <wheel>`;
  3. write main.py plus fast.rs (or img.c), as in the doc's "What a user sees";
  4. `antweft run --yes main.py` (--yes: a first-time user would answer the zig question "y").
The clock covers steps 2 to 4. Rust itself counts as already installed (the user wrote a .rs
file), as does the system C compiler where there is one.

Pass: the right output, and at most 120 s in total, for every language.
Prints one JSON line per language too, for the record.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import venv
from pathlib import Path

LIMIT_S = 120

FILES = {
    "rust": {
        "fast.rs": "pub fn add(a: i64, b: i64) -> i64 {\n    a + b\n}\n",
        "main.py": "import fast\nprint(fast.add(40, 2))\n",
    },
    "c": {
        "img.c": "#include <stdint.h>\n\nint64_t brighten(int64_t level, int64_t by) {\n    return level + by;\n}\n",
        "main.py": "import img\nprint(img.brighten(40, 2))\n",
    },
}


def bin_dir(env: Path) -> Path:
    return env / ("Scripts" if os.name == "nt" else "bin")


def run(cmd, cwd, env):
    t = time.perf_counter()
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
    return time.perf_counter() - t, p


def gate(wheel: Path, lang: str) -> dict:
    work = Path(tempfile.mkdtemp(prefix=f"antweft-gate-{lang}-"))
    env_dir, project = work / "venv", work / "project"
    project.mkdir()
    venv.create(env_dir, with_pip=True)  # setting up the venv itself isn't on the clock
    python = bin_dir(env_dir) / ("python.exe" if os.name == "nt" else "python")
    antweft = bin_dir(env_dir) / ("antweft.exe" if os.name == "nt" else "antweft")

    env = dict(os.environ)
    env.update({
        "VIRTUAL_ENV": str(env_dir),
        "PATH": str(bin_dir(env_dir)) + os.pathsep + env.get("PATH", ""),
        # Cold: nothing from earlier runs.
        "ANTWEFT_CACHE_DIR": str(work / "antweft-cache"),
        "ZIG_GLOBAL_CACHE_DIR": str(work / "zig-cache"),
        "ZIG_LOCAL_CACHE_DIR": str(work / "zig-cache"),
        "PIP_DISABLE_PIP_VERSION_CHECK": "1",
        # A fresh machine has no pip cache either (found when the second language's zig
        # "download" took 3 s: it came from pip's cache).
        "PIP_NO_CACHE_DIR": "1",
        "PYTHONIOENCODING": "utf-8",
    })
    for var in ("ANTWEFT_PYTHON", "ANTWEFT_ZIG", "ANTWEFT_CC"):
        env.pop(var, None)
    if os.environ.get("GATE_CC"):
        # GATE_CC=zig measures the worst case on macOS and Linux: a machine where zig has to be
        # downloaded (on Windows it always is).
        env["ANTWEFT_CC"] = os.environ["GATE_CC"]
    if os.environ.get("GATE_USE_SYSTEM_ZIG") != "1":
        # A fresh machine has no zig: hide one that's on PATH, so a needed download counts.
        zig = shutil.which("zig")
        if zig:
            hidden = str(Path(zig).parent)
            env["PATH"] = os.pathsep.join(p for p in env["PATH"].split(os.pathsep) if p != hidden)

    result = {"lang": lang, "os": sys.platform, "cc": env.get("ANTWEFT_CC", "auto")}
    # The wheel needs antweft-runtime at the same version; before a release it is only beside the wheel.
    cmd = [str(python), "-m", "pip", "install", "--quiet", "--find-links", str(wheel.parent), str(wheel)]
    t_pip, p = run(cmd, work, env)
    result["pip_install_s"] = round(t_pip, 1)
    if p.returncode:
        return {**result, "ok": False, "stage": "pip install", "error": p.stderr[-2000:]}

    t = time.perf_counter()
    for name, text in FILES[lang].items():
        (project / name).write_text(text, encoding="utf-8")
    t_write = time.perf_counter() - t

    t_run, p = run([str(antweft), "run", "--yes", "main.py"], project, env)
    result["antweft_run_s"] = round(t_run, 1)
    result["total_s"] = round(t_pip + t_write + t_run, 1)
    result["stdout"] = p.stdout.strip()
    result["stderr_tail"] = "\n".join(p.stderr.strip().splitlines()[-6:])
    result["ok"] = p.returncode == 0 and p.stdout.strip() == "42" and result["total_s"] <= LIMIT_S

    # The second run: nothing changed, so it should start at once.
    t_warm, p2 = run([str(antweft), "run", "main.py"], project, env)
    result["warm_run_s"] = round(t_warm, 2)
    shutil.rmtree(work, ignore_errors=True)
    return result


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    wheel = Path(sys.argv[1]).resolve()
    langs = sys.argv[2:] or ["rust", "c"]
    print(f"First call · {sys.platform} · Python {sys.version.split()[0]} · {wheel.name}")
    all_ok = True
    for lang in langs:
        r = gate(wheel, lang)
        all_ok &= r["ok"]
        verdict = "PASS" if r["ok"] else "FAIL"
        print(f"\n{lang}: {verdict} · total {r.get('total_s', '?')} s (limit {LIMIT_S} s) = "
              f"pip install {r.get('pip_install_s', '?')} s + antweft run {r.get('antweft_run_s', '?')} s · "
              f"warm rerun {r.get('warm_run_s', '?')} s")
        if not r["ok"]:
            print(f"  stdout: {r.get('stdout', '')!r}")
            print(f"  stderr: {r.get('stderr_tail', r.get('error', ''))}")
        print("  " + json.dumps(r))
    print(f"\nGate test 1: {'PASS' if all_ok else 'FAIL'}")
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
