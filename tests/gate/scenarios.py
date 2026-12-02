"""Fresh-machine scenarios: what a new user meets, checked against an installed `antweft`.

Usage: python tests/gate/scenarios.py            (antweft must be on PATH, e.g. pip-installed)
Each scenario runs in its own temporary folder. Prints PASS/FAIL per scenario and exits 1 if
any fails. Complements two_minutes.py (the timed gate) and the Rust test suite (which needs a
toolchain that can build Antweft itself).
"""

import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parent / "fixtures"
ANTWEFT = shutil.which("antweft") or sys.exit("antweft isn't on PATH: pip install the wheel first")
ENV = dict(os.environ, PYTHONIOENCODING="utf-8")
results = []


def run(args, cwd, env=None, timeout=600):
    p = subprocess.run([ANTWEFT, *args], cwd=cwd, env=env or ENV, capture_output=True, text=True,
                       encoding="utf-8", errors="replace", timeout=timeout)
    return p.returncode, p.stdout.replace("\r\n", "\n"), p.stderr.replace("\r\n", "\n")


def project(name, files):
    d = Path(tempfile.mkdtemp(prefix=f"antweft-scn-{name}-"))
    for rel, text in files.items():
        (d / rel).parent.mkdir(parents=True, exist_ok=True)
        (d / rel).write_text(text, encoding="utf-8")
    return d


def check(name, ok, detail=""):
    results.append((name, ok))
    print(f"{'PASS' if ok else 'FAIL'}  {name}" + ("" if ok else f"\n      {detail[-1500:]}"))


def fixtures():
    for fx in sorted(p for p in FIXTURES.iterdir() if p.is_dir()):
        d = Path(tempfile.mkdtemp(prefix=f"antweft-fx-{fx.name}-"))
        for f in fx.iterdir():
            if f.is_file():
                shutil.copy(f, d / f.name)
        expected = (fx / "expected_stdout.txt").read_text(encoding="utf-8").replace("\r\n", "\n")
        t = time.perf_counter()
        code, out, err = run(["run", "main.py"], d)
        cold = time.perf_counter() - t
        check(f"fixture {fx.name} ({cold:.1f} s)", code == 0 and out == expected, err or out)
        t = time.perf_counter()
        code, out2, err2 = run(["run", "main.py"], d)
        warm = time.perf_counter() - t
        check(f"fixture {fx.name}: warm rerun builds nothing ({warm * 1000:.0f} ms)",
              code == 0 and out2 == expected and "Built " not in err2, err2)


def doctor():
    d = project("doctor", {"main.py": "", "fast.rs": "pub fn f() {}\n", "img.c": "int g(void) { return 1; }\n"})
    code, out, err = run(["doctor"], d)
    check("doctor: everything ready", code == 0 and "Everything this folder needs is ready." in out, out + err)


def errors():
    d = project("rust-err", {"main.py": "import fast\n", "fast.rs": "pub fn f() -> i64 {\n    \"x\"\n}\n"})
    code, out, err = run(["run", "main.py"], d)
    check("Rust compile error names fast.rs:2", code == 1 and "fast.rs:2:" in err and "doesn't compile" in err, err)

    d = project("c-err", {"main.py": "import m\n", "m.c": "int f(void) {\n    return 1\n}\n"})
    code, out, err = run(["run", "main.py"], d)
    check("C compile error names m.c:2", code == 1 and "m.c:2:" in err, err)

    d = project("display", {"main.py": "import fast\n",
                            "fast.rs": "pub struct E;\npub fn f() -> Result<i64, E> { Err(E) }\n"})
    code, out, err = run(["run", "main.py"], d)
    check("error type without Display points at fast.rs:2", code == 1 and "where: fast.rs:2" in err, err)

    d = project("names", {"main.py": "import json\nprint(json.dumps([1]))\n", "json.rs": "pub fn x() {}\n"})
    code, out, err = run(["run", "main.py"], d)
    check("json.rs is refused, the real json still works",
          code == 0 and out.strip() == "[1]" and "standard library module" in err, out + err)



def panics_and_crashes():
    d = project("panic", {"main.py": "import fast, antweft\ntry:\n    fast.boom()\nexcept antweft.RustPanic as e:\n    print(e)\n",
                          "fast.rs": "pub fn boom() -> i64 {\n    panic!(\"no\")\n}\n"})
    code, out, err = run(["run", "main.py"], d)
    check("Rust panic -> RustPanic with file and line", code == 0 and out.strip() == "no (fast.rs:2)", out + err)

    if os.environ.get("SCENARIOS_SKIP_CRASH") == "1":
        print("skip  C crash (SCENARIOS_SKIP_CRASH=1; on a Mac it opens the crash dialog)")
        return
    d = project("crash", {"main.py": "import mathx\nmathx.crash(1)\n",
                          "mathx.c": "#include <stddef.h>\nint crash(int x) {\n    int *volatile p = NULL;\n    return *p + x;\n}\n"})
    code, out, err = run(["run", "main.py"], d)
    check("C crash names mathx.crash (mathx.c:2)",
          code != 0 and "inside mathx.crash (mathx.c:2)" in err, f"exit {code}\n{err}")


def bytearray_safety():
    rs = ("pub fn changed(data: &[u8]) -> bool {\n"
          "    let first = unsafe { std::ptr::read_volatile(&data[0]) };\n"
          "    let start = std::time::Instant::now();\n"
          "    while start.elapsed().as_millis() < 5 {\n"
          "        if unsafe { std::ptr::read_volatile(&data[0]) } != first { return true; }\n"
          "    }\n    false\n}\n")
    py = ("import sys, threading, fast\nsys.setswitchinterval(0.0001)\nbuf = bytearray(1 << 20)\nstop = False\n"
          "def writer():\n    while not stop:\n        buf[0] = (buf[0] + 1) % 256\n"
          "t = threading.Thread(target=writer)\nt.start()\n"
          "changed = sum(fast.changed(buf) for _ in range(40))\nstop = True\nt.join()\nprint(changed)\n")
    d = project("bytearray", {"main.py": py, "fast.rs": rs})
    code, out, err = run(["run", "main.py"], d)
    check("bytearray can't change during a Rust call", code == 0 and out.strip() == "0", out + err)


def locked_module():
    """Windows locks a loaded module; a rebuild must still succeed (fix 8)."""
    d = project("locked", {"main.py": "import fast\nprint(fast.v())\n", "fast.rs": "pub fn v() -> i64 { 1 }\n"})
    code, out, err = run(["run", "main.py"], d)
    holder = subprocess.Popen([sys.executable, "-c", "import sys, time; sys.path.insert(0, sys.argv[1]); import fast; time.sleep(60)",
                               str(d / ".antweft" / "py")], env=ENV)
    time.sleep(3)
    (d / "fast.rs").write_text("pub fn v() -> i64 { 2 }\n", encoding="utf-8")
    code, out, err = run(["run", "main.py"], d)
    holder.kill()
    check("rebuild while another program has the module loaded", code == 0 and out.strip() == "2", out + err)


def main():
    print(f"Fresh-machine scenarios · {sys.platform} · Python {sys.version.split()[0]} · {ANTWEFT}\n")
    for scenario in (doctor, fixtures, errors, panics_and_crashes, bytearray_safety, locked_module):
        try:
            scenario()
        except Exception as e:  # a scenario that blows up is a failure, not a crash of the script
            check(scenario.__name__, False, repr(e))
    failed = [n for n, ok in results if not ok]
    print(f"\n{len(results) - len(failed)}/{len(results)} passed" + (f"; failed: {', '.join(failed)}" if failed else ""))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
