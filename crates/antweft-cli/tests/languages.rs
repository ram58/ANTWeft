//! Rust, C and Go together: the shared native core, the cross-language scenarios, records,
//! unions, out-parameters, packages and Wasm.
mod common;
use common::*;
use std::path::{Path, PathBuf};
use std::process::Command;

// --- four languages in one process --------------------------------------------

/// The stress program for 20 seconds: Python, Rust, C and Go together, 8 threads,
/// every answer checked, no lost update, memory flat. (The gate runs it for an hour.)
#[test]
fn four_languages_run_together() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/stress");
    let dir = temp_project("stress", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["rs.rs", "cc.c", "gg.go", "main.py"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let (code, text) = run_in(&dir, &["run", "main.py", "20"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("PASS"), "{text}");
}

/// after a change to one `.c` file only C is rebuilt. Neither `cargo build` nor
/// `go build` runs: Rust's stamp and Go's library are left untouched.
#[test]
fn a_c_change_rebuilds_only_c() {
    let dir = temp_project(
        "only-c",
        &[
            (
                "main.py",
                "import fast, mathx, gox\nprint(fast.add(1, 2), mathx.twice(3), gox.Neg(4))\n",
            ),
            ("fast.rs", "pub fn add(a: i64, b: i64) -> i64 { a + b }\n"),
            ("mathx.c", "int twice(int x) { return x * 2; }\n"),
            ("gox.go", "package gox\n\nfunc Neg(x int64) int64 { return -x }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && text.lines().any(|l| l == "3 6 -4"), "{text}");
    let stamp = dir.join(".antweft/rust/antweft-stamp.json");
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).unwrap();
    // The project's Go library: `libantweft_go_<tag>` (not the `.h` Go writes beside it).
    let go_lib = std::fs::read_dir(dir.join(".antweft/py"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n.contains("antweft_go_") && [".so", ".dylib", ".dll"].iter().any(|x| n.ends_with(x))
        })
        .expect("the Go library");
    let (rust_before, go_before) = (modified(&stamp), modified(&go_lib));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(dir.join("mathx.c"), "int twice(int x) { return x * 20; }\n").unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && text.lines().any(|l| l == "3 60 -4"), "{text}");
    assert!(!text.contains("Building the Go code"), "{text}");
    assert_eq!(modified(&stamp), rust_before, "cargo ran: {text}");
    assert_eq!(modified(&go_lib), go_before, "go build ran: {text}");
}

/// `antweft package` makes a wheel that installs into a fresh virtual environment
/// with no compilers on PATH, and runs the program exactly as `antweft run` does. Its RECORD
/// hashes check out, and on macOS the tag matches what the binaries need.
#[test]
fn package_makes_a_wheel_that_runs_without_compilers() {
    let dir = temp_project(
        "package",
        &[
            (
                "main.py",
                "import fast, mathx, gox\nprint(fast.add(1, 2), mathx.twice(3), gox.Neg(4))\n",
            ),
            (
                "fast.rs",
                "/// Adds.\npub fn add(a: i64, b: i64) -> i64 { a + b }\n",
            ),
            ("mathx.c", "int twice(int x) { return x * 2; }\n"),
            ("gox.go", "package gox\n\nfunc Neg(x int64) int64 { return -x }\n"),
            ("helpers/__init__.py", ""),
            (
                "pyproject.toml",
                "[project]\nname = \"demo-app\"\nversion = \"1.2.0\"\n",
            ),
        ],
    );
    let (code, ran) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && ran.lines().any(|l| l == "3 6 -4"), "{ran}");
    let (code, text) = run_in(&dir, &["package"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let wheel = project_wheel(&dir.join("dist")).unwrap_or_else(|| panic!("no wheel: {text}"));
    let name = wheel.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("demo_app-1.2.0-cp3"), "{name}");
    assert!(!name.contains("universal2"), "{name}");

    let py = std::env::var_os("ANTWEFT_PYTHON").map_or_else(python_path, PathBuf::from);
    let venv = dir.join("venv-check");
    let ok = Command::new(&py)
        .args(["-m", "venv"])
        .arg(&venv)
        .status()
        .unwrap();
    assert!(ok.success());
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let vpy = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
    // Nothing but the venv on PATH: no Rust, Go, zig or C compiler.
    let path = bin.clone().into_os_string();
    let out = Command::new(&vpy)
        .args(["-m", "pip", "install", "-q", "--no-index", "--find-links"])
        .arg(dir.join("dist"))
        .arg(&wheel)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let empty = dir.join("empty-dir");
    std::fs::create_dir_all(&empty).unwrap();
    let check = r#"
import base64, hashlib, importlib.metadata as md, shutil, sys
for tool in ("cargo", "rustc", "go", "zig", "cc", "gcc", "clang"):
    assert shutil.which(tool) is None, tool
dist = md.distribution("demo-app")
for f in dist.files:
    if f.hash:
        data = f.locate().read_bytes()
        got = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
        assert got == f.hash.value, f
import fast
assert fast.add.__doc__ == "add(a: int, b: int) -> int\n\nAdds.", fast.add.__doc__
print("record ok")
"#;
    let out = Command::new(&vpy)
        .args(["-c", check])
        .current_dir(&empty)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    let out = Command::new(&vpy)
        .args(["-m", "main"])
        .current_dir(&empty)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "3 6 -4\n", "{}", stderr(&out));
    // The next run builds for this machine again (the package build isn't recorded as fresh).
    let (code, ran) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && ran.lines().any(|l| l == "3 6 -4"), "{ran}");
}

/// a Go file using cgo builds, with a header from its own folder, and a
/// broken C part is reported against the user's files, never as Antweft's bug.
#[test]
fn cgo_files_build_and_their_errors_are_the_users() {
    let go = "package gox\n\n/*\n#cgo CFLAGS: -I.\n#include \"helper.h\"\n*/\nimport \"C\"\n\n\
              func Double(x int64) int64 { return int64(C.twice(C.int(x))) }\n\n\
              func Raw(x C.int) C.int { return x }\n";
    let dir = temp_project(
        "cgo",
        &[
            ("main.py", "import gox\nprint(gox.Double(21))\n"),
            ("gox.go", go),
            ("helper.h", "static inline int twice(int x) { return 2 * x; }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && text.lines().any(|l| l == "42"), "{text}");
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(check.contains("`C.int` is a cgo type"), "{check}");

    std::fs::write(
        dir.join("helper.h"),
        "static inline int twice(int x) { return 2 * x }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("helper.h:1:"), "the header's own line: {text}");
    assert!(
        text.contains("error: `gox.go` doesn't build: its C part (cgo) failed"),
        "{text}"
    );
    assert!(!text.contains("bug in Antweft"), "{text}");
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

/// code written for Rust 2021 gets a hint naming the edition marker, and
/// builds with it; a bad edition value is reported at its line.
#[test]
fn a_rust_file_can_choose_its_edition() {
    let old = "extern \"C\" {\n    fn abs(x: i32) -> i32;\n}\n\n\
               pub fn absolute(x: i32) -> i32 {\n    unsafe { abs(x) }\n}\n";
    let dir = temp_project(
        "edition",
        &[
            ("main.py", "import old\nprint(old.absolute(-5))\n"),
            ("old.rs", old),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("`// antweft: edition = \"2021\"`"), "{text}");

    std::fs::write(
        dir.join("old.rs"),
        format!("// antweft: edition = \"2021\"\n{old}"),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && text.lines().any(|l| l == "5"), "{text}");

    std::fs::write(
        dir.join("old.rs"),
        format!("// antweft: edition = \"2022\"\n{old}"),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("old.rs:1:1") && text.contains("must be one of 2015, 2018, 2021, 2024"),
        "{text}"
    );
}

/// Cross-language scenario 1 (C core, Rust and Go calling it, Go calling
/// Rust, Python loading all three with ctypes), kept in tests/gate/cross-language-1. One C counter
/// everywhere (no split brain), 3,201 callbacks, the exact byte count.
#[test]
fn cross_language_1_runs_with_one_shared_c_core() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/cross-language-1");
    let dir = temp_project("cross-language-1", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in [
        "core_ring.c",
        "core_ring.h",
        "ingest_worker.go",
        "libanalyzer.rs",
        "main.py",
    ] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    std::fs::write(
        dir.join("probe.py"),
        "import ctypes, antweft, core_ring, libanalyzer\n\
         c = ctypes.CDLL(antweft.library('core_ring'))\n\
         c.core_get_global_counter.restype = ctypes.c_uint64\n\
         core_ring.core_process_chunk(b'x' * 1000, 1)\n\
         print('one counter:', c.core_get_global_counter() == core_ring.core_get_global_counter() \
         == libanalyzer.rust_read_c_global_counter() == 1000)\n",
    )
    .unwrap();
    // main.py's split-brain check reads the counter through Go before and after reading it
    // through Rust, so it holds while other threads add to it; `probe.py` below checks too.
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("Alerts=3201 | Shared C Atomic Bytes=419,561,472"),
        "{text}"
    );
    let (code, text) = run_in(&dir, &["run", "probe.py"], &[]);
    assert!(code == Some(0) && text.contains("one counter: True"), "{text}");
    // Editing main.py rebuilds nothing native.
    std::fs::write(
        dir.join("main.py"),
        std::fs::read_to_string(dir.join("main.py")).unwrap() + "#\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && !text.contains("Built"), "{text}");
}

/// a Rust pointer and the `usize` after it are one Python parameter: bytes
/// for `u8`, a list for numbers; C's type names (`c_uint`) are understood; a lone raw pointer is
/// still skipped with a reason.
#[test]
fn rust_pointer_and_length_pairs_are_bytes_and_lists() {
    let rs = "// antweft: edition = \"2021\"\nuse std::os::raw::c_uint;\n\n\
              #[no_mangle]\npub extern \"C\" fn raw_sum(data: *const u8, len: usize, scale: c_uint) -> u64 {\n\
              \x20   if data.is_null() { return 0; }\n\
              \x20   let s = unsafe { std::slice::from_raw_parts(data, len) };\n\
              \x20   s.iter().map(|&b| b as u64).sum::<u64>() * scale as u64\n}\n\n\
              pub fn safe_sum(data: &[u8], scale: u32) -> u64 { data.iter().map(|&b| b as u64).sum::<u64>() * scale as u64 }\n\n\
              pub fn raw_mean(xs: *const f64, n: usize) -> f64 {\n\
              \x20   if n == 0 { return 0.0; }\n\
              \x20   let s = unsafe { std::slice::from_raw_parts(xs, n) };\n\
              \x20   s.iter().sum::<f64>() / n as f64\n}\n\n\
              pub fn lone(p: *const u8) -> u8 { unsafe { *p } }\n";
    let py = "import inspect, raw\ndata = bytes(range(200))\n\
              print(raw.raw_sum(data, 3) == raw.safe_sum(data, 3), raw.raw_sum(b'', 3), raw.raw_sum(bytearray(b'\\x01\\x02'), 2))\n\
              print(raw.raw_mean([1.0, 2.0, 6.0]), raw.raw_mean([]), inspect.signature(raw.raw_sum))\n";
    let dir = temp_project("raw-pairs", &[("main.py", py), ("raw.rs", rs)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("True 0 6\n3.0 0.0 (data, scale)"), "{text}");
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("lone   skipped") && check.contains("raw pointers aren't carried"),
        "{check}"
    );
}

/// Cross-language scenario 2 (tests/gate/cross-language-2):
/// pointer+length pairs, context-free and kept callbacks, Go `//export`s with cgo types, and
/// 6,400 concurrent calls with callbacks from Go's threads, all on one shared C core.
#[test]
fn cross_language_2_passes_all_four_stages() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/cross-language-2");
    let dir = temp_project("cross-language-2", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in [
        "core_ring.c",
        "core_ring.h",
        "ingest_worker.go",
        "libanalyzer.rs",
        "main.py",
    ] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("=== ALL 4 STAGES PASSED"), "{text}");
    assert!(
        text.contains("PASS: 6,553,600 bytes verified identically"),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains(
            "rust_analyze_buffer(data: bytes, threshold: float, cb: Callable[[int, float, str], None] | None)"
        ),
        "{check}"
    );
    assert!(
        check.contains("GoConcurrentIngest(payload: bytes, workers: int, iterations: int"),
        "{check}"
    );
}

/// a C callback without a context, called for one call or kept by C
/// (it's stored in a global), fired later from a C thread, replaced, cleared with None; an
/// exception in a kept one goes to sys.unraisablehook; 64 callbacks at once is the limit.
#[test]
fn plain_c_callbacks_work_for_a_call_or_until_replaced() {
    let c = "#include <stdint.h>\n#include <stddef.h>\n#ifdef _WIN32\n#include <windows.h>\n#else\n#include <pthread.h>\n#endif\n\n\
             typedef void (*hook_fn)(uint32_t id, double v, const char *tag);\n\
             typedef int32_t (*map_fn)(int32_t x);\n\
             static hook_fn g_hook = NULL;\n\n\
             int32_t set_hook(hook_fn h) { g_hook = h; return h != NULL; }\n\
             int32_t fire(uint32_t id, double v) { if (!g_hook) return 0; g_hook(id, v, \"fired\"); return 1; }\n\
             #ifdef _WIN32\n\
             static DWORD WINAPI fire_thread(LPVOID arg) { (void)arg; fire(7, 0.5); return 0; }\n\
             int32_t fire_from_thread(void) { HANDLE t = CreateThread(NULL, 0, fire_thread, NULL, 0, NULL); if (!t) return -1; WaitForSingleObject(t, INFINITE); CloseHandle(t); return 1; }\n\
             #else\n\
             static void *fire_thread(void *arg) { (void)arg; fire(7, 0.5); return NULL; }\n\
             int32_t fire_from_thread(void) { pthread_t t; if (pthread_create(&t, NULL, fire_thread, NULL)) return -1; pthread_join(t, NULL); return 1; }\n\
             #endif\n\
             int64_t sum_mapped(const int32_t *xs, size_t n, map_fn f) { int64_t s = 0; for (size_t i = 0; i < n; i++) s += f ? f(xs[i]) : xs[i]; return s; }\n";
    let py = "import sys, hooks\n\
              seen = []\n\
              print('kept:', hooks.set_hook(lambda i, v, tag: seen.append((i, v, tag))))\n\
              print(hooks.fire(1, 2.5), hooks.fire_from_thread(), seen)\n\
              seen2 = []\n\
              hooks.set_hook(lambda i, v, tag: seen2.append(i))\n\
              hooks.fire(3, 0.0)\n\
              print('replaced:', seen2, len(seen))\n\
              print('cleared:', hooks.set_hook(None), hooks.fire(9, 0.0), seen2)\n\
              print('bare:', hooks.sum_mapped([1, 2, 3], lambda x: x * 10), hooks.sum_mapped([1, 2, 3], None))\n\
              try:\n    hooks.sum_mapped([1, 2], lambda x: 1 // 0)\nexcept ZeroDivisionError:\n    print('bare raises')\n\
              caught = []\n\
              sys.unraisablehook = lambda u: caught.append(type(u.exc_value).__name__)\n\
              hooks.set_hook(lambda i, v, tag: 1 // 0)\n\
              print('kept raises later:', hooks.fire(1, 1.0), caught)\n\
              hooks.set_hook(None)\n\
              def deep(x, depth=[0]):\n    depth[0] += 1\n    return hooks.sum_mapped([x], deep) if depth[0] < 70 else x\n\
              try:\n    hooks.sum_mapped([1], deep)\nexcept RuntimeError as e:\n    print('pool:', '64 calls are already using a callback' in str(e))\n";
    let dir = temp_project("bare-callbacks", &[("main.py", py), ("hooks.c", c)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let want = "kept: 1\n1 1 [(1, 2.5, 'fired'), (7, 0.5, 'fired')]\nreplaced: [3] 2\ncleared: 0 0 [3]\n\
                bare: 60 6\nbare raises\nkept raises later: 1 ['ZeroDivisionError']\npool: True\n";
    assert!(text.contains(want), "{text}");
}

/// packaging follow-up: two projects with Go code, packaged and installed into one venv, both
/// run; each finds its own Go library; uninstalling one leaves the other working.
#[test]
fn two_packaged_projects_live_side_by_side() {
    let make = |name: &str, go: &str, call: &str| {
        let dir = temp_project(
            name,
            &[
                (
                    "pyproject.toml",
                    &format!("[project]\nname = \"{name}\"\nversion = \"1.0.0\"\n"),
                ),
                (&format!("{name}_go.go"), go),
                (
                    &format!("{name}_main.py"),
                    &format!(
                        "import antweft, os, {name}_go\nprint({name}_go.{call}, os.path.basename(antweft.library('{name}_go')).removeprefix('lib').startswith('antweft_go_'))\n"
                    ),
                ),
            ],
        );
        let (code, text) = run_in(&dir, &["package"], &[]);
        assert_eq!(code, Some(0), "{text}");
        dir
    };
    let a = make(
        "alpha",
        "package alpha\n\nfunc Twice(x int64) int64 { return 2 * x }\n",
        "Twice(21)",
    );
    let b = make(
        "beta",
        "package beta\n\nfunc Neg(x int64) int64 { return -x }\n",
        "Neg(5)",
    );
    let venv = a.join("venv-both");
    let py = std::env::var_os("ANTWEFT_PYTHON").map_or_else(python_path, PathBuf::from);
    assert!(
        Command::new(&py)
            .args(["-m", "venv"])
            .arg(&venv)
            .status()
            .unwrap()
            .success()
    );
    let vpy = venv.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    });
    for d in [&a, &b] {
        let out = Command::new(&vpy)
            .args(["-m", "pip", "install", "-q", "--no-index", "--find-links"])
            .arg(d.join("dist"))
            .arg(project_wheel(&d.join("dist")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }
    let empty = a.join("empty-dir");
    std::fs::create_dir_all(&empty).unwrap();
    let run = |m: &str| {
        let out = Command::new(&vpy)
            .args(["-m", m])
            .current_dir(&empty)
            .output()
            .unwrap();
        (out.status.success(), stdout(&out), stderr(&out))
    };
    assert_eq!(run("alpha_main").1, "42 True\n", "{:?}", run("alpha_main"));
    assert_eq!(run("beta_main").1, "-5 True\n", "{:?}", run("beta_main"));
    let out = Command::new(&vpy)
        .args(["-m", "pip", "uninstall", "-y", "-q", "alpha"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        run("beta_main").1,
        "-5 True\n",
        "beta still works: {:?}",
        run("beta_main")
    );
}

/// Doc comments become docstrings, after the signature, in all three languages, and the stubs
/// hold them too; a function without one is unchanged.
#[test]
fn doc_comments_become_docstrings() {
    let rs = "/// Adds two numbers.\n///\n/// Second paragraph.\npub fn add(a: i64, b: i64) -> i64 { a + b }\n\npub fn bare(a: i64) -> i64 { a }\n";
    let c = "#include <stdint.h>\n/**\n * Doubles x.\n * Uses \"quotes\" and a backslash \\\\ safely.\n */\nint32_t twice(int32_t x) { return x * 2; }\n\n\
             // Triples x.\n// antweft: keep-gil\nint32_t thrice(int32_t x) { return x * 3; }\n";
    let go = "package gox\n\n// Neg negates x.\nfunc Neg(x int64) int64 { return -x }\n";
    let py = "import fast, mathx, gox\nfor f in (fast.add, fast.bare, mathx.twice, mathx.thrice, gox.Neg):\n    print(repr(f.__doc__))\n";
    let dir = temp_project(
        "docs",
        &[("main.py", py), ("fast.rs", rs), ("mathx.c", c), ("gox.go", go)],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "'add(a: int, b: int) -> int\\n\\nAdds two numbers.\\n\\nSecond paragraph.'",
        "'bare(a: int) -> int'",
        "'twice(x: int) -> int\\n\\nDoubles x.\\nUses \"quotes\" and a backslash \\\\\\\\ safely.'",
        "'thrice(x: int) -> int\\n\\nTriples x.'",
        "'Neg(x: int) -> int\\n\\nNeg negates x.'",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
    let stub = std::fs::read_to_string(dir.join("typings/fast.pyi")).unwrap();
    assert!(
        stub.contains("\"\"\"Adds two numbers.\n\n    Second paragraph.\n\n    Defined in fast.rs:4.\"\"\""),
        "{stub}"
    );
}

/// The Wasm example (tests/gate/wasm) prints the same output natively and as a Wasm component;
/// wasmtime comes from Antweft's cache (--yes). A C file prints the same both ways too; a Go
/// file is refused with the reason.
#[test]
fn the_wasm_example_matches_the_native_one() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/wasm");
    let dir = temp_project("wasm", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["fast.rs", "main.py"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let output = |args: &[&str]| {
        let _machine = shared_machine();
        let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        (out.status.code(), stdout(&out), stderr(&out))
    };
    let (code, native, err) = output(&["run", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, wasm, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(wasm, native, "Wasm and native differ: {err}");
    assert!(native.contains("pick panicked\nafter the panic 2"), "{native}");

    // C: numbers, bool and strings, natively and in Wasm (`long` and `size_t` are 32-bit there).
    std::fs::write(
        dir.join("calc.c"),
        "#include <stdbool.h>\n#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n\
         int64_t add(int64_t a, int64_t b) { return a + b; }\nlong widen(long x) { return x * 3; }\n\
         size_t count(size_t n) { return n + 1; }\ndouble mean(double a, double b) { return (a + b) / 2; }\n\
         bool is_even(int32_t x) { return x % 2 == 0; }\nuint64_t text_len(const char *s) { return strlen(s); }\n\
         const char *greeting(void) { return \"hello from C\"; }\n\
         /* antweft: owned */\nchar *shout(const char *s) {\n    size_t n = strlen(s);\n    char *o = malloc(n + 2);\n\
         \x20   for (size_t i = 0; i < n; i++) o[i] = (s[i] >= 'a' && s[i] <= 'z') ? s[i] - 32 : s[i];\n\
         \x20   o[n] = '!'; o[n + 1] = 0;\n    return o;\n}\n\
         int64_t total(const int64_t *xs, size_t n) { int64_t t = 0; for (size_t i = 0; i < n; i++) t += xs[i]; return t; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        "import calc\nprint(calc.add(40, 2), calc.widen(5), calc.count(9), calc.mean(1.0, 2.0))\n\
         print(calc.is_even(4), calc.text_len('h\u{e9}llo'), calc.greeting(), calc.shout('wasm'), calc.total([1, 2, 3]))\n",
    )
    .unwrap();
    std::fs::remove_file(dir.join("fast.rs")).unwrap();
    let (code, native, err) = output(&["run", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, wasm, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(wasm, native, "Wasm and native differ: {err}");
    assert!(
        native.contains("42 15 10 1.5\nTrue 6 hello from C WASM! 6"),
        "{native}"
    );
    assert!(!err.contains("isn't in the Wasm build"), "{err}");

    std::fs::write(
        dir.join("gox.go"),
        "package gox\n\n// One is 1.\nfunc One() int64 { return 1 }\n",
    )
    .unwrap();
    // A Go file builds for Wasm beside the C one.
    std::fs::write(
        dir.join("main.py"),
        "import calc, gox\nprint(calc.add(1, 2), gox.One())\n",
    )
    .unwrap();
    let (code, out, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out.trim(), "3 1", "{err}");
}

/// Cross-language scenario 3 (tests/gate/cross-language-3): stages 1 to 4 pass;
/// stage 5 stops only on its own arithmetic (it expects 3 chunks per Go iteration, the code makes
/// 4), with Python and Rust agreeing on 5,242,880 bytes; with that number corrected, all 5 pass.
#[test]
fn cross_language_3_passes_with_its_total_corrected() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/cross-language-3");
    let dir = temp_project("cross-language-3", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in [
        "core_ring.c",
        "core_ring.h",
        "ingest_worker.go",
        "libanalyzer.rs",
        "main.py",
    ] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    for stage in ["[1/5] PASS", "[2/5] PASS", "[3/5] PASS", "[4/5] PASS"] {
        assert!(text.contains(stage), "{stage}: {text}");
    }
    assert!(
        text.contains("Mismatch: expected=3932160, c=5242880, r=5242880"),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(check.contains("12 functions ready, 1 skipped"), "{check}");

    let py = std::fs::read_to_string(dir.join("main.py")).unwrap();
    let fixed = py.replacen(
        "expected_bytes = 4 * 16 * 40 * 3 * 512",
        "expected_bytes = 4 * 16 * 40 * 4 * 512",
        1,
    );
    assert_ne!(py, fixed, "the expected total moved in main.py");
    std::fs::write(dir.join("main.py"), fixed).unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("=== ALL 5 STAGES OF SCENARIO-3 PASSED ==="),
        "{text}"
    );
}

/// , passes all 6 stages; `check`
/// gives honest reasons for the union and the function-pointer struct.
#[test]
fn cross_language_4_passes_all_six_stages() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/cross-language-4");
    let dir = temp_project("cross-language-4", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in [
        "lob_engine.c",
        "lob_engine.h",
        "risk_matcher.rs",
        "fix_gateway.go",
        "main.py",
    ] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for stage in 1..=6 {
        assert!(
            text.contains(&format!("[{stage}/6] PASS")),
            "stage {stage}: {text}"
        );
    }
    assert!(
        text.contains("[1/6] PASS: Nested OrderBookSnapshot(mid=10001.0, bid0=10000, ask7=10009)"),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(check.contains("14 functions ready, 1 skipped"), "{check}");
    assert!(
        check.contains("lob_submit_order(req: OrderRequest) -> int"),
        "{check}"
    );
    assert!(
        check.contains(
            "union OrderPayload(limit: OrderPayload_limit | None, market: OrderPayload_market | None)"
        ),
        "{check}"
    );
    assert!(
        check.contains("lob_get_snapshot() -> tuple[int, OrderBookSnapshot]"),
        "{check}"
    );
    assert!(
        check.contains("lob_format_audit_line(order_id: int) -> tuple[int, str]"),
        "{check}"
    );
    assert!(
        check.contains("holds function pointers (`submit`, `executed_volume`)"),
        "{check}"
    );
}

/// C unions: from C every member is read from the same bytes, and the
/// bytes go back unchanged; from Python exactly one member is set. Inline member structs get
/// names of their own.
#[test]
fn c_unions_cross_both_ways() {
    let c = "#include <stdint.h>\n\
             typedef union { int32_t i; float f; uint8_t b[4]; } Word;\n\
             typedef struct { int32_t kind; union { int64_t n; struct { int32_t lo; int32_t hi; } pair; } v; } Tagged;\n\
             Word from_int(int32_t x) { Word w; w.i = x; return w; }\n\
             float as_float(Word w) { return w.f; }\n\
             int32_t as_int(Word w) { return w.i; }\n\
             int64_t total(Tagged t) { return t.kind == 0 ? t.v.n : (int64_t)t.v.pair.lo + t.v.pair.hi; }\n";
    let py = "import dataclasses, words\nfrom words import Word, Tagged, Tagged_v, Tagged_v_pair\n\
              w = words.from_int(0x3f800000)\nprint(w.i, w.f, w.b)\n\
              print(words.as_float(w), words.as_int(Word(f=1.0)), words.as_int(Word(b=[1, 0, 0, 0])))\n\
              print(words.total(Tagged(kind=0, v=Tagged_v(n=7))), words.total(Tagged(kind=1, v=Tagged_v(pair=Tagged_v_pair(lo=2, hi=3)))))\n\
              for bad in (Word(), dataclasses.replace(w, i=5)):\n    try:\n        words.as_int(bad)\n    except TypeError as e:\n        print('TypeError', e)\n";
    let dir = temp_project("unions", &[("main.py", py), ("words.c", c)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let le = cfg!(target_endian = "little");
    let bytes = if le { "[0, 0, 128, 63]" } else { "[63, 128, 0, 0]" };
    let want = format!(
        "1065353216 1.0 {bytes}\n1.0 1065353216 {}\n7 5\n\
         TypeError as_int() argument 'w' is the union Word: set exactly one of i, f, b, not 0\n\
         TypeError as_int() argument 'w' is the union Word: set exactly one of i, f, b, not 3\n",
        if le { 1 } else { 16777216 }
    );
    assert!(text.contains(&want), "{text}");
    let stub = std::fs::read_to_string(dir.join("typings/words.pyi")).unwrap();
    assert!(stub.contains("    f: float | None = None"), "{stub}");
}

/// fixed-size array fields in C structs are lists of exactly
/// N items both ways; a trailing `char *out, size_t cap` is filled by Antweft and returned.
#[test]
fn c_array_fields_and_text_out_buffers() {
    let c = "#include <stdint.h>\n#include <stdio.h>\n#include <string.h>\n\
             #define N 3\n\
             typedef struct { int32_t x; int32_t y; } Pt;\n\
             typedef struct { uint8_t tag[4]; Pt pts[N]; double w; } Shape;\n\
             Shape make(int32_t k) { Shape s; memset(&s, 0, sizeof s); memcpy(s.tag, \"abc\", 4);\n\
               for (int i = 0; i < N; i++) { s.pts[i].x = k + i; s.pts[i].y = -i; } s.w = 1.5; return s; }\n\
             int64_t total(Shape s) { int64_t t = 0; for (int i = 0; i < N; i++) t += s.pts[i].x * 10 + s.pts[i].y; return t + s.tag[0]; }\n\
             int32_t describe(int32_t k, char *out_text, size_t out_cap) { return snprintf(out_text, out_cap, \"k=%d\", k); }\n\
             void fill(char *out, size_t cap) { memset(out, 'z', cap); }\n";
    let py = "import shapes\n\
              s = shapes.make(5)\nprint(s.tag, [(p.x, p.y) for p in s.pts], s.w)\n\
              print(shapes.total(s))\n\
              print(shapes.total(shapes.Shape(tag=[1, 0, 0, 0], pts=[shapes.Pt(x=1, y=0)] * 3, w=0.0)))\n\
              try:\n    shapes.total(shapes.Shape(tag=[1, 2], pts=s.pts, w=0.0))\nexcept TypeError as e:\n    print('TypeError', e)\n\
              print(shapes.describe(42))\n\
              print(len(shapes.fill()))\n";
    let dir = temp_project("array-fields", &[("main.py", py), ("shapes.c", c)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let want = "[97, 98, 99, 0] [(5, 0), (6, -1), (7, -2)] 1.5\n\
                 274\n31\n\
                 TypeError total() argument 's.tag' must have 4 items, not 2\n\
                 (4, 'k=42')\n4095\n";
    assert!(text.contains(want), "{text}");
}

/// trailing C struct out-parameters come back after the result;
/// a returned byte buffer is copied into bytes and freed by the library's own destructor (which
/// Python doesn't see), with none left over after 20,000 calls.
#[test]
fn c_out_parameters_and_owned_buffers() {
    let c = "#include <stdint.h>\n#include <stddef.h>\n#include <stdlib.h>\n#include <string.h>\n\
             typedef struct { uint64_t id; uint32_t crc; uint32_t len; double risk; } Meta;\n\
             typedef struct { int32_t a, b; } Pair;\n\
             static int64_t g_live = 0;\n\
             int process(const uint8_t *buf, size_t len, Meta *out) {\n\
             \x20   if (!buf || !out || !len) return -1;\n\
             \x20   out->id = 7; out->crc = 0xABCDu; out->len = (uint32_t)len; out->risk = 0.25;\n\
             \x20   return 0;\n}\n\
             void split(int32_t x, Pair *out_lo, Pair *out_hi) { out_lo->a = x; out_lo->b = x + 1; out_hi->a = x * 10; out_hi->b = x * 20; }\n\
             void grow(Pair *p) { p->a += 1; }\n\
             void fire(Meta m, const char *tag) { (void)m; (void)tag; }\n\
             uint8_t *make(const uint8_t *buf, size_t len, size_t *out_len) {\n\
             \x20   if (!buf || !len) return NULL;\n\
             \x20   uint8_t *p = malloc(len + 4);\n\
             \x20   memcpy(p, \"AWV3\", 4); memcpy(p + 4, buf, len);\n\
             \x20   *out_len = len + 4; g_live++;\n\
             \x20   return p;\n}\n\
             void buf_free(uint8_t *ptr) { if (ptr) g_live--; free(ptr); }\n\
             int64_t live(void) { return g_live; }\n";
    let py = "import inspect, outs\n\
              rc, m = outs.process(b'hello')\nprint(rc, m)\nprint(outs.split(3))\nouts.fire(m, 'x')\n\
              print(inspect.signature(outs.process))\n\
              print(outs.make(b'hi'), outs.make(b''), hasattr(outs, 'buf_free'))\n\
              for _ in range(20000): outs.make(b'x' * 1000)\nprint('live', outs.live())\n";
    let dir = temp_project("out-params", &[("main.py", py), ("outs.c", c)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let want = "0 Meta(id=7, crc=43981, len=5, risk=0.25)\n(Pair(a=3, b=4), Pair(a=30, b=60))\n(buf)\n\
                b'AWV3hi' None False\nlive 0\n";
    assert!(text.contains(want), "{text}");
    let stub = std::fs::read_to_string(dir.join("typings/outs.pyi")).unwrap();
    assert!(
        stub.contains("def process(buf: Buffer) -> tuple[int, Meta]:"),
        "{stub}"
    );
    // A struct pointer not named as an output may be read too: skipped, never handed zeroes.
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("parameter `p` is `Pair *`, a struct the function may read and change"),
        "{check}"
    );
}

/// a Rust `*mut T` with a destructor is an object Python holds; the
/// destructor closes it once (twice and None do nothing); forgotten ones are freed when collected.
#[test]
fn rust_raw_pointer_objects_are_freed_once() {
    let rs = "// antweft: edition = \"2021\"\nuse std::sync::atomic::{AtomicI64, Ordering};\n\
              static LIVE: AtomicI64 = AtomicI64::new(0);\n\n#[repr(C)]\npub struct Report {\n    pub id: u64,\n}\n\n\
              #[no_mangle]\npub extern \"C\" fn make_report(data: *const u8, len: usize) -> *mut Report {\n\
              \x20   if data.is_null() || len == 0 { return std::ptr::null_mut(); }\n\
              \x20   LIVE.fetch_add(1, Ordering::SeqCst);\n\
              \x20   Box::into_raw(Box::new(Report { id: len as u64 }))\n}\n\n\
              #[no_mangle]\npub extern \"C\" fn free_report(ptr: *mut Report) {\n\
              \x20   if !ptr.is_null() {\n        LIVE.fetch_sub(1, Ordering::SeqCst);\n        unsafe { drop(Box::from_raw(ptr)) };\n    }\n}\n\n\
              pub fn live() -> i64 { LIVE.load(Ordering::SeqCst) }\n";
    let py = "import gc, rep\nr = rep.make_report(b'hello')\nprint(type(r).__name__, rep.live())\n\
              rep.free_report(r); rep.free_report(r); rep.free_report(None)\nprint('after', rep.live(), rep.make_report(b''))\n\
              for _ in range(20000): rep.make_report(b'xyz')\ngc.collect(); print('forgotten', rep.live())\n\
              try:\n    rep.free_report(5)\nexcept TypeError as e:\n    print('TypeError')\n";
    let dir = temp_project("raw-objects", &[("main.py", py), ("rep.rs", rs)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("Report 1\nafter 0 None\nforgotten 0\nTypeError\n"),
        "{text}"
    );
}

/// Cross-language scenario 5 (C++20 core, Rust, Go) passes
/// all 7 stages; `check` shows the output arrays as lists and the C++ class as a Python class.
#[test]
fn cross_language_5_passes_all_seven_stages() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/cross-language-5");
    let dir = temp_project("cross-language-5", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in [
        "vector_core.cpp",
        "vector_core.hpp",
        "hnsw_index.rs",
        "shard_router.go",
        "main.py",
    ] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for stage in [1, 3, 4, 5, 6, 7] {
        assert!(
            text.contains(&format!("[{stage}/7] PASS")),
            "stage {stage}: {text}"
        );
    }
    assert!(
        text.contains("=== ALL 7 STAGES OF SCENARIO-5 PASSED ==="),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains(
            "on_progress: Callable[[int, int, str], None] | None) -> tuple[int, list[int], list[float]]"
        ),
        "{check}"
    );
    // The C++ class is a Python class now: stage 2 passes rather than skipping.
    assert!(
        text.contains("[2/7] PASS: C++ class VectorIndex instantiated and mutated cleanly"),
        "{text}"
    );
    assert!(
        check.contains("class VectorIndex(dim: int)   (vector_core.hpp:12)"),
        "{check}"
    );
    assert!(
        check.contains("GoDistributedSearch(query: list[float]"),
        "{check}"
    );
}

/// Output arrays in a C file: anywhere in the signature, trimmed to the count the
/// function returns; a negative count gives empty lists.
#[test]
fn c_output_arrays_come_back_as_lists() {
    let c = "#include <stdint.h>\n#include <stddef.h>\n\
             int32_t squares(int32_t n, int64_t *out_sq, double *out_half, size_t out_cap, int32_t bias) {\n\
               if (n < 0) return -1;\n\
               if ((size_t)n > out_cap) n = (int32_t)out_cap;\n\
               for (int32_t i = 0; i < n; i++) { out_sq[i] = (int64_t)i * i + bias; out_half[i] = i / 2.0; }\n\
               return n;\n}\n";
    let dir = temp_project(
        "out-arrays",
        &[
            ("arr.c", c),
            (
                "main.py",
                "import arr\nprint(arr.squares(4, 10))\nprint(arr.squares(-3, 0))\nrc, a, b = arr.squares(5000, 0)\nprint(rc, len(a), a[-1])\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("(4, [10, 11, 14, 19], [0.0, 0.5, 1.0, 1.5])\n(-1, [], [])\n4096 4096 16769025\n"),
        "{text}"
    );
}

/// `@antweft.export`: Rust, C and Go call Python functions by name, with numbers and strings,
/// from their own threads; an exception is reported and the caller gets zero; an export not
/// registered yet, and a declared function nothing defines, are clear errors.
#[test]
fn native_code_calls_exported_python_functions() {
    let dir = temp_project(
        "exports",
        &[
            (
                "main.py",
                "import antweft, threading\n\n\
                 @antweft.export\ndef scale(x: float, label: str) -> float:\n    return x * 10 + len(label)\n\n\
                 @antweft.export\ndef name_of(n: int) -> str:\n    return f'item-{n}'\n\n\
                 @antweft.export\ndef boom(n: int) -> int:\n    raise ValueError(f'bad {n}')\n\n\
                 import rs, cc, gg\n\
                 print('rust', rs.run(2.5))\n\
                 print('c', cc.run(3), cc.second_char(7), cc.try_boom(5))\n\
                 print('go', gg.Run(4.0), gg.Name(9))\n\
                 ts = [threading.Thread(target=rs.run, args=(1.0,)) for _ in range(8)]\n\
                 [t.start() for t in ts]\n[t.join() for t in ts]\nprint('threads ok')\n",
            ),
            (
                "rs.rs",
                "use std::ffi::CString;\nuse std::os::raw::c_char;\n\n\
                 unsafe extern \"C\" {\n    fn scale(x: f64, label: *const c_char) -> f64;\n}\n\n\
                 /// Calls `scale` from a thread of its own.\n\
                 pub fn run(x: f64) -> f64 {\n\
                 \x20   let label = CString::new(\"rs\").unwrap();\n\
                 \x20   std::thread::spawn(move || unsafe { scale(x, label.as_ptr()) }).join().unwrap()\n}\n",
            ),
            (
                "cc.c",
                "#include <stdint.h>\ndouble scale(double x, const char *label);\n\
                 const char *name_of(int64_t n);\nint64_t boom(int64_t n);\n\
                 double run(int64_t n) { return scale((double)n, \"cc\"); }\n\
                 int64_t second_char(int64_t n) { const char *s = name_of(n); return s ? s[5] - '0' : -1; }\n\
                 int64_t try_boom(int64_t n) { return boom(n); }\n",
            ),
            (
                "gg.go",
                "package gg\n\n/*\n#include <stdint.h>\n#include <stdlib.h>\n\
                 double scale(double x, const char *label);\nconst char *name_of(int64_t n);\n*/\n\
                 import \"C\"\n\nimport \"unsafe\"\n\n\
                 // Run calls scale.\nfunc Run(x float64) float64 {\n\
                 \tl := C.CString(\"gog\")\n\tdefer C.free(unsafe.Pointer(l))\n\
                 \treturn float64(C.scale(C.double(x), l))\n}\n\n\
                 // Name calls name_of from a goroutine.\nfunc Name(n int64) string {\n\
                 \tch := make(chan string)\n\tgo func() { ch <- C.GoString(C.name_of(C.int64_t(n))) }()\n\
                 \treturn <-ch\n}\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "rust 27.0",
        "c 32.0 7 0",
        "go 43.0 item-9",
        "threads ok",
        "Exception ignored in: 'the exported Python function boom, called from native code'",
        "ValueError: bad 5",
    ] {
        assert!(text.contains(want), "missing {want:?}: {text}");
    }
    let (code, text) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("main.py:4 → native code can call scale(x: float, label: str) -> float"),
        "{text}"
    );

    // Not registered yet: the module with the export isn't imported first.
    let dir = temp_project(
        "exports-late",
        &[
            (
                "helpers.py",
                "import antweft\n\n@antweft.export\ndef later(x: int) -> int:\n    return x + 1\n",
            ),
            ("main.py", "import cc\nprint('c', cc.go(1))\n"),
            (
                "cc.c",
                "#include <stdint.h>\nint64_t later(int64_t x);\nint64_t go(int64_t x) { return later(x); }\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("c 0"), "{text}");
    assert!(
        text.contains("it isn't registered yet: import the module with `@antweft.export def later`"),
        "{text}"
    );
    // Nothing defines it: named at build time, with the export as a way out.
    std::fs::write(
        dir.join("cc.c"),
        "#include <stdint.h>\nint64_t nothere(int64_t x);\nint64_t go(int64_t x) { return nothere(x); }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("`cc.c` uses `nothere`, but nothing defines it"),
        "{text}"
    );
    assert!(text.contains("mark it `@antweft.export`"), "{text}");
}

/// A C++ class with a public constructor and C-typed methods is a Python class: each object is
/// destroyed exactly once, a C++ exception stops at the boundary with a message, and members
/// that can't cross are listed with why.
#[test]
fn cpp_classes_are_python_classes() {
    let dir = temp_project(
        "cpp-class",
        &[
            (
                "counter.hpp",
                "#pragma once\n#include <cstdint>\n#include <set>\n#include <string>\n\n\
                 /// Counts up.\nclass Counter {\npublic:\n    explicit Counter(int64_t start);\n    ~Counter();\n\
                 \x20   /// Adds and returns the total.\n    int64_t add(int64_t by);\n    int64_t total() const { return n_; }\n\
                 \x20   double half() const;\n    int64_t fail(int64_t x);\n    void rename(const std::string &s);\n\
                 private:\n    int64_t n_;\n};\n\n\
                 class NoCtor {\npublic:\n    NoCtor(const std::set<int> &s);\n    int32_t x() const;\n};\n\n\
                 #ifdef __cplusplus\nextern \"C\" {\n#endif\nint64_t live_counters(void);\n#ifdef __cplusplus\n}\n#endif\n",
            ),
            (
                "counter.cpp",
                "#include \"counter.hpp\"\n#include <stdexcept>\n\nstatic int64_t live = 0;\n\
                 Counter::Counter(int64_t start) : n_(start) { live++; }\nCounter::~Counter() { live--; }\n\
                 int64_t Counter::add(int64_t by) { n_ += by; return n_; }\ndouble Counter::half() const { return n_ / 2.0; }\n\
                 int64_t Counter::fail(int64_t x) { if (x < 0) throw std::runtime_error(\"negative\"); return x; }\n\
                 void Counter::rename(const std::string &) {}\n\
                 NoCtor::NoCtor(const std::set<int> &) {}\nint32_t NoCtor::x() const { return 1; }\n\
                 extern \"C\" int64_t live_counters(void) { return live; }\n",
            ),
            (
                "main.py",
                "import gc, counter\nfrom counter import Counter\n\
                 c = Counter(10)\nprint(c.add(5), c.total(), c.half(), c.fail(3), c.fail(-1))\n\
                 cs = [Counter(i) for i in range(100)]\nprint('live', counter.live_counters())\n\
                 del cs, c\ngc.collect()\nprint('live after', counter.live_counters())\n\
                 with Counter(1) as d:\n    d.add(1)\nprint('live after with', counter.live_counters())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "15 15 7.5 3 0",
        "live 101",
        "live after 0",
        "live after with 0",
        "antweft: a C++ exception reached Counter.fail(): negative",
    ] {
        assert!(text.contains(want), "missing {want:?}: {text}");
    }
    let (code, check) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{check}");
    for want in [
        "class Counter(start: int)   (counter.hpp:7)",
        "add(by: int) -> int (changes it)",
        "total() -> int (reads it)",
        "rename(s: str) -> None (changes it)",
        "NoCtor",
        "has no public constructor",
    ] {
        assert!(check.contains(want), "missing {want:?}: {check}");
    }
}

/// A Rust file that's both a Python module and a C-ABI library has one copy of its statics:
/// a counter bumped from Python and from Go reads the same.
#[test]
fn rust_statics_exist_once() {
    let dir = temp_project(
        "rust-statics",
        &[
            (
                "counter.rs",
                "use std::sync::atomic::{AtomicI64, Ordering};\n\nstatic COUNT: AtomicI64 = AtomicI64::new(0);\n\n\
                 /// Bumped from Go.\n#[unsafe(no_mangle)]\npub extern \"C\" fn counter_bump(by: i64) -> i64 {\n\
                 \x20   COUNT.fetch_add(by, Ordering::SeqCst) + by\n}\n\n\
                 /// Bumped from Python.\npub fn bump(by: i64) -> i64 {\n    COUNT.fetch_add(by, Ordering::SeqCst) + by\n}\n\n\
                 /// Read from Python.\npub fn read() -> i64 {\n    COUNT.load(Ordering::SeqCst)\n}\n",
            ),
            (
                "gg.go",
                "package gg\n\n/*\n#include <stdint.h>\nint64_t counter_bump(int64_t by);\n*/\nimport \"C\"\n\n\
                 // GoBump bumps from Go.\nfunc GoBump(by int64) int64 { return int64(C.counter_bump(C.int64_t(by))) }\n",
            ),
            (
                "main.py",
                "import counter, gg\ncounter.bump(1)\ngg.GoBump(100)\ncounter.bump(1000)\nprint('one counter:', counter.read())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("one counter: 1101"), "{text}");
}

/// Cross-language scenarios 4 and 5 (C, C++ with a class, Rust and Go sharing one native core)
/// eject, install with pip, and print what `antweft run` printed.
#[test]
fn cross_language_scenarios_eject_and_run_the_same() {
    let _machine = shared_machine();
    // Lines with timings differ from run to run. Scenario 5's top-k results all tie, and
    // `std::partial_sort` leaves ties in an order each C++ library picks (natively zig's libc++,
    // ejected the system's): its ids are compared as a set.
    let steady = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.contains("PASS") || l.contains("==="))
            .filter(|l| !l.contains(" in ") && !l.contains("ms") && !l.contains("ns/"))
            .map(|l| match (l.find("ids=["), l.find("], ")) {
                (Some(a), Some(b)) if b > a => {
                    let mut ids: Vec<&str> = l[a + 5..b].split(", ").collect();
                    ids.sort_unstable();
                    format!("{}{}{}", &l[..a + 5], ids.join(", "), &l[b..])
                }
                _ => l.to_string(),
            })
            .collect()
    };
    for n in [4, 5] {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/gate/cross-language-{n}"));
        let dir = temp_project(&format!("eject-scenario-{n}"), &[]);
        std::fs::create_dir_all(&dir).unwrap();
        for e in std::fs::read_dir(&src).unwrap().flatten() {
            if e.file_name() != "README.md" {
                std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
            }
        }
        let (code, native) = run_in(&dir, &["run", "main.py"], &[]);
        assert_eq!(code, Some(0), "{native}");
        let out = dir.join("out");
        let (code, text) = run_in(&dir, &["eject", ".", "--out", out.to_str().unwrap()], &[]);
        assert_eq!(code, Some(0), "{text}");
        let venv = dir.join("venv");
        assert!(
            Command::new(python_path())
                .args(["-m", "venv"])
                .arg(&venv)
                .status()
                .unwrap()
                .success()
        );
        let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
        let pip = Command::new(bin.join("python"))
            .args(["-m", "pip", "install", "-q"])
            .arg(&out)
            .output()
            .unwrap();
        assert!(pip.status.success(), "{}{}", stdout(&pip), stderr(&pip));
        let run_dir = dir.join("elsewhere");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::copy(dir.join("main.py"), run_dir.join("main.py")).unwrap();
        let got = Command::new(bin.join("python"))
            .arg("main.py")
            .current_dir(&run_dir)
            .env("PYTHONIOENCODING", "utf-8")
            .output()
            .unwrap();
        assert!(got.status.success(), "scenario {n}: {}", stderr(&got));
        assert_eq!(steady(&stdout(&got)), steady(&native), "scenario {n}");
        assert!(!steady(&native).is_empty());
    }
}

/// C++ beyond C types: std::string and std::string_view, std::vector of numbers in and out,
/// const references, static member functions, and operators between objects of the class.
#[test]
fn cpp_strings_vectors_statics_and_operators() {
    let dir = temp_project(
        "cpp-deep",
        &[
            (
                "doc.hpp",
                "#pragma once\n#include <cstdint>\n#include <string>\n#include <vector>\n\n/// A document with a title and some numbers.\nclass Doc {\npublic:\n    Doc(const std::string &title, std::vector<double> xs);\n    std::string title() const;\n    const std::string &label() const;\n    std::vector<int64_t> lengths(std::string_view text) const;\n    double scale(const double &by);\n    std::vector<double> values() const;\n    static int64_t made();\n    bool operator==(const Doc &o) const;\n    bool operator<(const Doc &o) const;\n    Doc operator+(const Doc &o) const;\nprivate:\n    std::string title_;\n    std::string label_;\n    std::vector<double> xs_;\n};\n",
            ),
            (
                "doc.cpp",
                "#include \"doc.hpp\"\n#include <sstream>\nstatic int64_t count = 0;\nDoc::Doc(const std::string &title, std::vector<double> xs) : title_(title), label_(\"[\" + title + \"]\"), xs_(std::move(xs)) { count++; }\nstd::string Doc::title() const { return title_; }\nconst std::string &Doc::label() const { return label_; }\nstd::vector<int64_t> Doc::lengths(std::string_view text) const {\n    std::vector<int64_t> out; std::istringstream in{std::string(text)}; std::string w;\n    while (in >> w) out.push_back((int64_t)w.size());\n    return out;\n}\ndouble Doc::scale(const double &by) { for (auto &x : xs_) x *= by; return xs_.empty() ? 0 : xs_[0]; }\nstd::vector<double> Doc::values() const { return xs_; }\nint64_t Doc::made() { return count; }\nbool Doc::operator==(const Doc &o) const { return title_ == o.title_; }\nbool Doc::operator<(const Doc &o) const { return title_ < o.title_; }\nDoc Doc::operator+(const Doc &o) const { std::vector<double> v = xs_; v.insert(v.end(), o.xs_.begin(), o.xs_.end()); return Doc(title_ + o.title_, v); }\n",
            ),
            (
                "main.py",
                "from doc import Doc\nd = Doc('h\u{e9}llo', [1.5, 2.0])\n\
                 print(d.title(), d.label(), d.lengths('one three five'), d.scale(2.0), d.values(), Doc.made())\n\
                 a, b = Doc('a', [1.0]), Doc('b', [2.0])\nc = a + b\n\
                 print(a == Doc('a', []), a == b, a < b, b < a, a == 5, c.title(), c.values())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("h\u{e9}llo [h\u{e9}llo] [3, 5, 4] 3.0 [3.0, 4.0] 1"),
        "{text}"
    );
    assert!(
        text.contains("True False True False False ab [1.0, 2.0]"),
        "{text}"
    );
}

/// C files call a Rust file's C-ABI functions, directly or through another C file: they're
/// built after Rust, and one Rust static counts every call. Rust calling back into such a file
/// is a cycle, refused with what to do. The project ejects and runs the same.
#[test]
fn c_calls_rust() {
    let _machine = shared_machine();
    let rs = "use std::sync::atomic::{AtomicI64, Ordering};\nstatic COUNT: AtomicI64 = AtomicI64::new(0);\n\n\
              /// Bumped from C.\n#[unsafe(no_mangle)]\npub extern \"C\" fn counter_bump(by: i64) -> i64 {\n\
              \x20   COUNT.fetch_add(by, Ordering::SeqCst) + by\n}\n\n\
              /// Bumped from Python.\npub fn bump(by: i64) -> i64 {\n    COUNT.fetch_add(by, Ordering::SeqCst) + by\n}\n\n\
              /// Read from Python.\npub fn read() -> i64 {\n    COUNT.load(Ordering::SeqCst)\n}\n";
    let dir = temp_project(
        "c-calls-rust",
        &[
            ("counter.rs", rs),
            (
                "cc.c",
                "#include <stdint.h>\nint64_t counter_bump(int64_t by);\nint64_t c_bump(int64_t by) { return counter_bump(by); }\n",
            ),
            (
                "via.c",
                "#include <stdint.h>\nint64_t c_bump(int64_t by);\nint64_t twice_bump(int64_t by) { c_bump(by); return c_bump(by); }\n",
            ),
            (
                "main.py",
                "import counter, cc, via\ncounter.bump(1)\ncc.c_bump(10)\nvia.twice_bump(100)\nprint('one counter:', counter.read())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("one counter: 211"), "{text}");

    // Ejected: CMake builds the C libraries after cargo builds Rust's.
    let out = dir.join("out");
    let (code, text) = run_in(&dir, &["eject", ".", "--out", out.to_str().unwrap()], &[]);
    assert_eq!(code, Some(0), "{text}");
    let venv = dir.join("venv");
    assert!(
        Command::new(python_path())
            .args(["-m", "venv"])
            .arg(&venv)
            .status()
            .unwrap()
            .success()
    );
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let pip = Command::new(bin.join("python"))
        .args(["-m", "pip", "install", "-q"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(pip.status.success(), "{}{}", stdout(&pip), stderr(&pip));
    let run_dir = dir.join("elsewhere");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::copy(dir.join("main.py"), run_dir.join("main.py")).unwrap();
    let got = Command::new(bin.join("python"))
        .arg("main.py")
        .current_dir(&run_dir)
        .output()
        .unwrap();
    assert!(got.status.success(), "{}", stderr(&got));
    assert_eq!(stdout(&got).trim_end(), "one counter: 211");

    std::fs::write(
        dir.join("counter.rs"),
        format!(
            "{rs}\nunsafe extern \"C\" {{\n    fn c_bump(by: i64) -> i64;\n}}\n\n\
             /// Calls C, which calls Rust.\npub fn loop_back(x: i64) -> i64 {{\n    unsafe {{ c_bump(x) }}\n}}\n"
        ),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("`counter.rs` calls `c_bump` in `cc.c`, which calls back into Rust"),
        "{text}"
    );
}

/// `@antweft.export` with bytes and lists in and out (a pointer and a length; a result's length
/// through `size_t *out_len`), and an `async def` run to completion, also from inside a
/// running event loop.
#[test]
fn exports_take_bytes_lists_and_async_functions() {
    let dir = temp_project(
        "exports-sized",
        &[
            (
                "main.py",
                "import antweft, asyncio\n\n@antweft.export\ndef checksum(data: bytes) -> int:\n    return sum(data)\n\n@antweft.export\ndef scaled(xs: list[float], by: float) -> list[float]:\n    return [x * by for x in xs]\n\n@antweft.export\ndef evens(n: int) -> list[int]:\n    return list(range(0, 2 * n, 2))\n\n@antweft.export\ndef shout(data: bytes) -> bytes:\n    return data.upper()\n\n@antweft.export\nasync def slow_double(x: int) -> int:\n    await asyncio.sleep(0.01)\n    return 2 * x\n\nimport cc, rs\nprint(cc.run())\nprint(rs.go(21))\n\nasync def main():\n    return rs.go(5)\nprint(asyncio.run(main()))\n",
            ),
            (
                "cc.c",
                "#include <stdint.h>\n#include <stdio.h>\n#include <string.h>\nint64_t checksum(const uint8_t *d, size_t n);\nconst double *scaled(const double *xs, size_t n, double by, size_t *out_len);\nconst int64_t *evens(int64_t n, size_t *out_len);\nconst uint8_t *shout(const uint8_t *d, size_t n, size_t *out_len);\nint64_t run(void) {\n    const uint8_t b[] = {1, 2, 3};\n    double xs[] = {1.5, 2.5};\n    size_t n1 = 0, n2 = 0, n3 = 0;\n    const double *s = scaled(xs, 2, 2.0, &n1);\n    const int64_t *e = evens(4, &n2);\n    const uint8_t *u = shout((const uint8_t *)\"abc\", 3, &n3);\n    printf(\"C sees: checksum %lld, scaled %zu [%g %g], evens %zu [%lld..%lld], shout %.*s\\n\",\n           (long long)checksum(b, 3), n1, s[0], s[1], n2, (long long)e[0], (long long)e[3], (int)n3, (const char *)u);\n    fflush(stdout);\n    return (int64_t)(n1 + n2 + n3);\n}\n",
            ),
            (
                "rs.rs",
                "unsafe extern \"C\" { fn slow_double(x: i64) -> i64; }\n/// Calls an async Python function.\npub fn go(x: i64) -> i64 { unsafe { slow_double(x) } }\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("C sees: checksum 6, scaled 2 [3 5], evens 4 [0..6], shout ABC\n9\n42\n10\n"),
        "{text}"
    );
}

/// Rust beyond concrete functions: a generic function instantiated by `antweft: instantiate`,
/// an `impl Iterator` result collected into a list, and a `pub trait`'s methods on a class.
#[test]
fn rust_generics_iterators_and_traits() {
    let dir = temp_project(
        "rust-deep",
        &[
            (
                "deep.rs",
                "/// The larger of two values.\n// antweft: instantiate <i64>, <f64>, <String>\npub fn largest<T: PartialOrd>(a: T, b: T) -> T {\n    if a > b { a } else { b }\n}\n\n/// The squares up to `n`.\npub fn squares(n: u32) -> impl Iterator<Item = u64> {\n    (0..n as u64).map(|x| x * x)\n}\n\n/// Something with an area.\npub trait Shape {\n    fn area(&self) -> f64;\n    fn scale(&mut self, by: f64);\n}\n\n/// A circle.\npub struct Circle {\n    r: f64,\n}\n\nimpl Circle {\n    pub fn new(r: f64) -> Circle {\n        Circle { r }\n    }\n}\n\nimpl Shape for Circle {\n    fn area(&self) -> f64 {\n        3.0 * self.r * self.r\n    }\n    fn scale(&mut self, by: f64) {\n        self.r *= by;\n    }\n}\n",
            ),
            (
                "main.py",
                "import deep\nprint(deep.largest_i64(3, 9), deep.largest_f64(2.5, 1.5), deep.largest_string('pear', 'apple'), deep.squares(5))\n\
                 c = deep.Circle(1.0)\nc.scale(2.0)\nprint(c.area())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("9 2.5 pear [0, 1, 4, 9, 16]\n12.0"), "{text}");
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(check.contains("largest_i64(a: int, b: int) -> int"), "{check}");
    // The wrong number of types is named, with how to write it.
    let src = std::fs::read_to_string(dir.join("deep.rs")).unwrap();
    std::fs::write(
        dir.join("deep.rs"),
        src.replace("<i64>, <f64>, <String>", "<i64, f64>"),
    )
    .unwrap();
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("gives 2 type(s), but the function has 1 type parameter(s)"),
        "{check}"
    );
}

/// Wasm builds carry Rust classes (as resources), callbacks (a host import per signature), and
/// C++ files (with zig's libc++ for WASI), and print what the native build prints. A panic loses
/// the component's objects, which then say so.
#[test]
fn wasm_carries_classes_callbacks_and_cpp() {
    let dir = temp_project(
        "wasm-reach",
        &[
            (
                "shapes.rs",
                "/// Something with an area.\npub trait Shape {\n    fn area(&self) -> f64;\n}\n\n/// A counter.\npub struct Counter {\n    n: i64,\n}\n\nimpl Counter {\n    pub fn new(start: i64) -> Self {\n        Counter { n: start }\n    }\n    pub fn add(&mut self, by: i64) -> i64 {\n        self.n += by;\n        self.n\n    }\n    pub fn get(&self) -> i64 {\n        self.n\n    }\n    pub fn label(&self, prefix: &str) -> String {\n        format!(\"{prefix}{}\", self.n)\n    }\n    pub fn boom(&self) -> i64 {\n        panic!(\"boom\")\n    }\n    pub fn zero() -> i64 {\n        0\n    }\n}\n\n/// A circle.\npub struct Circle {\n    r: f64,\n}\n\nimpl Circle {\n    pub fn new(r: f64) -> Circle {\n        Circle { r }\n    }\n}\n\nimpl Shape for Circle {\n    fn area(&self) -> f64 {\n        3.0 * self.r * self.r\n    }\n}\n\n/// The larger.\n// antweft: instantiate <i64>\npub fn largest<T: PartialOrd>(a: T, b: T) -> T {\n    if a > b { a } else { b }\n}\n\n/// Squares.\npub fn squares(n: u32) -> impl Iterator<Item = u64> {\n    (0..n as u64).map(|x| x * x)\n}\n\n/// Applies `f` to each number.\npub fn apply(xs: Vec<i64>, f: impl Fn(i64) -> i64) -> Vec<i64> {\n    xs.into_iter().map(f).collect()\n}\n\n/// Calls `name_of` and joins the names.\npub fn names(n: i64, name_of: &dyn Fn(i64) -> String) -> String {\n    (0..n).map(|i| name_of(i)).collect::<Vec<_>>().join(\",\")\n}\n",
            ),
            (
                "main.py",
                "import antweft, shapes\nc = shapes.Counter(5)\nprint(c.add(2), c.add(3), c.get(), c.label(\"n=\"), shapes.Counter.zero())\nwith shapes.Counter(1) as d:\n    print(d.get())\nprint(shapes.Circle(2.0).area(), shapes.largest_i64(4, 9), shapes.squares(4))\ntry:\n    c.boom()\nexcept antweft.RustPanic as e:\n    print(\"panic:\", \"boom\" in str(e))\ntry:\n    c.get()\nexcept antweft.RustPanic as e:\n    print(\"lost:\", e)\nprint(shapes.Counter(7).get())\nprint(shapes.apply([1, 2, 3], lambda x: x * 10))\nprint(shapes.names(3, lambda i: f\"n{i}\"))\ndef bad(x):\n    raise ValueError(\"no\")\ntry:\n    shapes.apply([1], bad)\nexcept ValueError as e:\n    print(\"raised:\", e)\n",
            ),
            (
                "calc.hpp",
                "#pragma once\n#include <cstdint>\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nint64_t total(int64_t n);\nint64_t longest_word(const char *text);\ndouble median3(double a, double b, double c);\n#ifdef __cplusplus\n}\n#endif\n",
            ),
            (
                "calc.cpp",
                "#include \"calc.hpp\"\n#include <algorithm>\n#include <numeric>\n#include <sstream>\n#include <string>\n#include <vector>\nextern \"C\" int64_t total(int64_t n) {\n    std::vector<int64_t> v(n);\n    std::iota(v.begin(), v.end(), 1);\n    return std::accumulate(v.begin(), v.end(), (int64_t)0);\n}\nextern \"C\" int64_t longest_word(const char *text) {\n    std::istringstream in{std::string(text)};\n    std::string w;\n    size_t best = 0;\n    while (in >> w) best = std::max(best, w.size());\n    return (int64_t)best;\n}\nextern \"C\" double median3(double a, double b, double c) {\n    std::vector<double> v{a, b, c};\n    std::sort(v.begin(), v.end());\n    return v[1];\n}\n",
            ),
            (
                "calc_main.py",
                "import calc\nprint(calc.total(10), calc.longest_word(\"a quick brownish fox\"), calc.median3(3.0, 1.0, 2.0))\n",
            ),
        ],
    );
    let output = |args: &[&str]| {
        let _machine = shared_machine();
        let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        (out.status.code(), stdout(&out), stderr(&out))
    };
    for main in ["main.py", "calc_main.py"] {
        let (code, native, err) = output(&["run", main]);
        assert_eq!(code, Some(0), "{err}");
        let (code, wasm, err) = output(&["run", "--wasm", "--yes", main]);
        assert_eq!(code, Some(0), "{err}");
        // After a panic, native objects live on; the Wasm component restarts without them.
        let native = native.replace(
            "panic: True\n",
            "panic: False\nlost: this object was lost when the Wasm component restarted after a panic\n",
        );
        assert_eq!(wasm, native, "Wasm and native differ for {main}: {err}");
    }
    let (_, wasm, _) = output(&["run", "--wasm", "--yes", "main.py"]);
    for want in [
        "7 10 10 n=10 0",
        "12.0 9 [0, 1, 4, 9]",
        "[10, 20, 30]",
        "n0,n1,n2",
        "raised: no",
    ] {
        assert!(wasm.contains(want), "missing {want:?}: {wasm}");
    }
    let (_, calc, _) = output(&["run", "--wasm", "--yes", "calc_main.py"]);
    assert!(calc.contains("55 8 2.0"), "{calc}");
}

/// A Rust `async fn` is awaitable from Python: calls run concurrently on worker threads (the GIL
/// released), one may await another, and with Tokio among the file's dependencies its timers
/// work. The stub says `async def`.
#[test]
fn rust_async_functions_are_awaitable() {
    let dir = temp_project(
        "rust-async",
        &[
            (
                "net.rs",
                "/// Waits, then doubles.\npub async fn slow_double(x: i64, ms: u64) -> i64 {\n\
                 \x20   std::thread::sleep(std::time::Duration::from_millis(ms));\n    2 * x\n}\n\n\
                 /// Awaits another.\npub async fn chain(text: String) -> String {\n\
                 \x20   let n = slow_double(text.len() as i64, 1).await;\n    format!(\"{text}:{n}\")\n}\n",
            ),
            (
                "main.py",
                "import asyncio, inspect, time, net\n\nasync def main():\n    t = time.perf_counter()\n\
                 \x20   r = await asyncio.gather(*(net.slow_double(i, 200) for i in range(4)))\n\
                 \x20   print(r, time.perf_counter() - t < 0.6, await net.chain('abc'))\n\n\
                 print(inspect.iscoroutinefunction(net.slow_double))\nasyncio.run(main())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("True\n[0, 2, 4, 6] True abc:6"), "{text}");
    let stub = std::fs::read_to_string(dir.join("typings/net.pyi")).unwrap();
    assert!(
        stub.contains("async def slow_double(x: int, ms: int) -> int:"),
        "{stub}"
    );
    if !network("rust_async_functions_are_awaitable (tokio)") {
        return;
    }
    std::fs::write(
        dir.join("tk.rs"),
        "//! ```cargo\n//! [dependencies]\n//! tokio = { version = \"1\", features = [\"time\"] }\n//! ```\n\n\
         /// Sleeps on Tokio's timer.\npub async fn nap(ms: u64) -> u64 {\n\
         \x20   tokio::time::sleep(std::time::Duration::from_millis(ms)).await;\n    ms\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        "import asyncio, tk\nprint(asyncio.run(tk.nap(20)))\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.lines().any(|l| l == "20"), "{text}");
}

/// Rust `async` methods and static functions are awaitable like async functions (an `async fn
/// new` is an awaitable static, not the constructor); the stub says `async def`.
#[test]
fn rust_async_methods_are_awaitable() {
    let dir = temp_project(
        "rust-async-methods",
        &[
            (
                "acct.rs",
                "pub struct Account { total: i64 }\n\nimpl Account {\n    pub fn new(start: i64) -> Account { Account { total: start } }\n\
                 \x20   /// Waits, then adds.\n    pub async fn deposit(&mut self, x: i64, ms: u64) -> i64 {\n\
                 \x20       std::thread::sleep(std::time::Duration::from_millis(ms));\n        self.total += x;\n        self.total\n    }\n\
                 \x20   pub async fn total(&self) -> i64 { self.total }\n\
                 \x20   pub async fn open(start: i64) -> Account { Account { total: start * 10 } }\n}\n",
            ),
            (
                "main.py",
                "import asyncio, inspect, time, acct\n\nasync def main():\n    a = acct.Account(5)\n\
                 \x20   print(await a.deposit(3, 10), await a.total())\n\
                 \x20   b = await acct.Account.open(2)\n    print(await b.total())\n\
                 \x20   t = time.perf_counter()\n    xs = [acct.Account(i) for i in range(4)]\n\
                 \x20   r = await asyncio.gather(*(x.deposit(1, 200) for x in xs))\n    print(r, time.perf_counter() - t < 0.6)\n\n\
                 print(inspect.iscoroutinefunction(acct.Account.deposit))\nasyncio.run(main())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("True\n8 8\n20\n[1, 2, 3, 4] True"), "{text}");
    let stub = std::fs::read_to_string(dir.join("typings/acct.pyi")).unwrap();
    assert!(
        stub.contains("async def deposit(self, x: int, ms: int) -> int:"),
        "{stub}"
    );
}

/// A Go function taking a `context.Context` first is awaitable; Python doesn't pass the context,
/// and cancelling the asyncio task cancels it, so the Go code stops at `ctx.Done()`.
#[test]
fn go_contexts_cancel_with_their_task() {
    let dir = temp_project(
        "go-context",
        &[
            (
                "waiter.go",
                "package waiter\n\nimport (\n\t\"context\"\n\t\"sync/atomic\"\n\t\"time\"\n)\n\nvar stopped atomic.Int64\n\n\
                 // Wait waits ms milliseconds, or until the context is cancelled.\n\
                 func Wait(ctx context.Context, ms int64) (int64, error) {\n\
                 \tselect {\n\tcase <-time.After(time.Duration(ms) * time.Millisecond):\n\t\treturn ms, nil\n\
                 \tcase <-ctx.Done():\n\t\tstopped.Add(1)\n\t\treturn 0, ctx.Err()\n\t}\n}\n\n\
                 // Stopped is how many waits were cancelled.\nfunc Stopped() int64 { return stopped.Load() }\n\n\
                 // Timer counts its waits.\ntype Timer struct{ waits int64 }\n\nfunc NewTimer() *Timer { return &Timer{} }\n\n\
                 // Sleep waits ms milliseconds, or until the context is cancelled.\n\
                 func (t *Timer) Sleep(ctx context.Context, ms int64) (int64, error) {\n\tt.waits++\n\treturn Wait(ctx, ms)\n}\n\n\
                 // Waits is how many times it slept.\nfunc (t *Timer) Waits() int64 { return t.waits }\n",
            ),
            (
                "main.py",
                "import asyncio, inspect, time, waiter\n\nasync def main():\n    print(await waiter.Wait(10))\n\
                 \x20   t = time.perf_counter()\n    task = asyncio.create_task(waiter.Wait(10000))\n    await asyncio.sleep(0.1)\n    task.cancel()\n\
                 \x20   try:\n        await task\n    except asyncio.CancelledError:\n        print('cancelled')\n\
                 \x20   for _ in range(200):\n        if waiter.Stopped() == 1:\n            break\n        await asyncio.sleep(0.01)\n\
                 \x20   print(waiter.Stopped(), time.perf_counter() - t < 5)\n\
                 \x20   tm = waiter.Timer()\n    print(await tm.Sleep(10))\n\
                 \x20   task = asyncio.create_task(tm.Sleep(10000))\n    await asyncio.sleep(0.1)\n    task.cancel()\n\
                 \x20   try:\n        await task\n    except asyncio.CancelledError:\n        print('method cancelled')\n\
                 \x20   for _ in range(200):\n        if waiter.Stopped() == 2:\n            break\n        await asyncio.sleep(0.01)\n\
                 \x20   print(waiter.Stopped(), tm.Waits(), inspect.iscoroutinefunction(waiter.Timer.Sleep))\n\n\
                 print(inspect.iscoroutinefunction(waiter.Wait))\nasyncio.run(main())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("True\n10\ncancelled\n1 True\n10\nmethod cancelled\n2 2 True"),
        "{text}"
    );
    let stub = std::fs::read_to_string(dir.join("typings/waiter.pyi")).unwrap();
    assert!(stub.contains("async def Wait(ms: int) -> int:"), "{stub}");
    assert!(stub.contains("async def Sleep(self, ms: int) -> int:"), "{stub}");
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(check.contains("Wait(ms: int) -> int"), "{check}");
}

/// C++ inheritance (a derived class gets its public base's methods; virtual calls dispatch to
/// the derived class) and class templates instantiated by `antweft: instantiate`; an abstract
/// base and an un-instantiated template are explained.
#[test]
fn cpp_inheritance_and_templates() {
    let dir = temp_project(
        "cpp-templates",
        &[
            (
                "geo.hpp",
                "#pragma once\n#include <cstdint>\n#include <string>\n#include <vector>\n\n/// Any shape.\nclass Shape {\npublic:\n    virtual ~Shape() = default;\n    virtual double area() const = 0;\n    std::string describe() const { return \"a shape of area \" + std::to_string((int64_t)area()); }\n    int64_t sides() const { return sides_; }\nprotected:\n    int64_t sides_ = 0;\n};\n\n/// A square.\nclass Square : public Shape {\npublic:\n    explicit Square(double side) : side_(side) { sides_ = 4; }\n    double area() const override { return side_ * side_; }\nprivate:\n    double side_;\n};\n\n/// A stack of values.\n// antweft: instantiate Stack<int64_t> as IntStack, Stack<double> as FloatStack\ntemplate <typename T>\nclass Stack {\npublic:\n    Stack() {}\n    void push(T v) { items_.push_back(v); }\n    T pop() { T v = items_.back(); items_.pop_back(); return v; }\n    int64_t size() const { return (int64_t)items_.size(); }\n    std::vector<T> items() const { return items_; }\nprivate:\n    std::vector<T> items_;\n};\n\ntemplate <typename K>\nclass Plain {\npublic:\n    Plain() {}\n};\n",
            ),
            ("geo.cpp", "#include \"geo.hpp\"\n"),
            (
                "main.py",
                "from geo import Square, IntStack, FloatStack\ns = Square(3.0)\nprint(s.area(), s.sides(), s.describe())\ni = IntStack()\ni.push(1); i.push(2); i.push(3)\nprint(i.pop(), i.size(), i.items())\nf = FloatStack()\nf.push(1.5)\nprint(f.items())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("9.0 4 a shape of area 9\n3 2 [1, 2]\n[1.5]"),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    for want in [
        "class Square(side: float)",
        "describe() -> str",
        "class IntStack()",
        "items() -> list[float]",
        "`Shape` is abstract",
        "a class template; add `// antweft: instantiate Plain<int64_t> as PlainI64`",
    ] {
        assert!(check.contains(want), "missing {want:?}: {check}");
    }
}

/// C++ `std::vector<std::string>`, `std::map` and `std::unordered_map` cross as `list[str]` and
/// `dict`, in and out of methods and static functions; `check` and the stubs show those types.
#[test]
fn cpp_maps_and_string_lists() {
    let dir = temp_project(
        "cpp-maps",
        &[
            (
                "index.hpp",
                "#pragma once\n#include <cstdint>\n#include <map>\n#include <string>\n#include <unordered_map>\n#include <vector>\n\n/// Word counts.\nclass WordIndex {\npublic:\n    WordIndex() {}\n    void add_all(const std::vector<std::string> &words);\n    std::map<std::string, int64_t> counts() const;\n    std::vector<std::string> words() const;\n    void set_weights(const std::unordered_map<std::string, double> &w);\n    double weight_of(const std::string &word) const;\n    static std::map<int64_t, bool> parity(const std::vector<std::string> &nums);\nprivate:\n    std::map<std::string, int64_t> counts_;\n    std::unordered_map<std::string, double> weights_;\n};\n",
            ),
            (
                "index.cpp",
                "#include \"index.hpp\"\nvoid WordIndex::add_all(const std::vector<std::string> &words) { for (const auto &w : words) counts_[w]++; }\nstd::map<std::string, int64_t> WordIndex::counts() const { return counts_; }\nstd::vector<std::string> WordIndex::words() const { std::vector<std::string> v; for (auto &kv : counts_) v.push_back(kv.first); return v; }\nvoid WordIndex::set_weights(const std::unordered_map<std::string, double> &w) { weights_ = w; }\ndouble WordIndex::weight_of(const std::string &word) const { auto it = weights_.find(word); return it == weights_.end() ? 0.0 : it->second; }\nstd::map<int64_t, bool> WordIndex::parity(const std::vector<std::string> &nums) { std::map<int64_t, bool> m; for (auto &s : nums) { int64_t n = std::stoll(s); m[n] = n % 2 == 0; } return m; }\n",
            ),
            (
                "main.py",
                "from index import WordIndex\nw = WordIndex()\nw.add_all([\"tea\", \"jam\", \"tea\", \"h\u{e9}llo\"])\nprint(w.counts(), w.words())\nw.set_weights({\"tea\": 1.5, \"jam\": 0.5})\nprint(w.weight_of(\"tea\"), w.weight_of(\"x\"), WordIndex.parity([\"1\", \"2\", \"10\"]))\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("{'h\u{e9}llo': 1, 'jam': 1, 'tea': 2} ['h\u{e9}llo', 'jam', 'tea']\n1.5 0.0 {1: False, 2: True, 10: True}"),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("static parity(nums: list[str]) -> dict[int, bool]"),
        "{check}"
    );
    assert!(
        check.contains("set_weights(w: dict[str, float]) -> None"),
        "{check}"
    );
    let stub = std::fs::read_to_string(dir.join("typings/index.pyi")).unwrap();
    assert!(stub.contains("def counts(self) -> dict[str, int]:"), "{stub}");
}

/// The C++ limits closed in 0.1.2: free functions outside `extern "C"` (and their overloads),
/// non-const reference outputs, other classes as parameters and results, constructors taking
/// lists and maps, and function templates through `antweft: instantiate`. Every object is freed
/// once; C gains scalar out-parameters (`double *out_mean`) the same way.
#[test]
fn cpp_outputs_classes_free_functions_and_templates() {
    let dir = temp_project(
        "cpp-limits",
        &[
            (
                "geo.hpp",
                "#pragma once\n#include <cstdint>\n#include <map>\n#include <string>\n#include <vector>\n\n\
                 int64_t alive();\n\n/// A point.\nclass Point {\npublic:\n    Point(double x, double y);\n    Point(const Point &o);\n    ~Point();\n\
                 \x20   double x() const { return x_; }\n    double y() const { return y_; }\nprivate:\n    double x_, y_;\n};\n\n\
                 class Segment {\npublic:\n    Segment(const Point &a, const Point &b) : a_(a), b_(b) {}\n\
                 \x20   Point mid() const { return Point((a_.x() + b_.x()) / 2, (a_.y() + b_.y()) / 2); }\n\
                 \x20   void copy_start(Point *p) const { *p = a_; }\n\
                 \x20   void delta(double &dx, double &dy, bool &flat) const { dx = b_.x() - a_.x(); dy = b_.y() - a_.y(); flat = dy == 0; }\n\
                 \x20   int64_t split(int64_t n, double &step) const { step = (b_.x() - a_.x()) / n; return n; }\n\
                 \x20   void label(std::string &out) const { out = \"seg\"; }\n\
                 \x20   // antweft: instantiate scaled<double> as scaled_f, scaled<int64_t> as scaled_i\n\
                 \x20   template <class T> T scaled(T k) const { return (T)((b_.x() - a_.x()) * k); }\n\
                 \x20   Point &start() { return a_; }\nprivate:\n    Point a_, b_;\n};\n\n\
                 class Tags {\npublic:\n    Tags(const std::vector<std::string> &names, const std::map<std::string, int64_t> &w) : n_((int64_t)names.size() + (int64_t)w.size()) {}\n\
                 \x20   int64_t count() const { return n_; }\nprivate:\n    int64_t n_;\n};\n\n\
                 namespace geo {\ndouble mean(const std::vector<double> &xs);\nint64_t twice(int64_t x);\nint64_t twice(double x);\n\
                 void divmod(int64_t a, int64_t b, int64_t &q, int64_t &r);\nstd::map<std::string, int64_t> census(const std::vector<std::string> &names);\n\
                 // antweft: instantiate clamp<int64_t> as clamp_i, clamp<double> as clamp_f\n\
                 template <class T> T clamp(T x, T lo, T hi) { return x < lo ? lo : (x > hi ? hi : x); }\n\
                 inline double dist2(const Point &a, const Point &b) { double dx = a.x() - b.x(), dy = a.y() - b.y(); return dx * dx + dy * dy; }\n}\n",
            ),
            (
                "geo.cpp",
                "#include \"geo.hpp\"\nstatic int64_t live = 0;\nint64_t alive() { return live; }\n\
                 Point::Point(double x, double y) : x_(x), y_(y) { live++; }\nPoint::Point(const Point &o) : x_(o.x_), y_(o.y_) { live++; }\nPoint::~Point() { live--; }\n\
                 namespace geo {\ndouble mean(const std::vector<double> &xs) { double s = 0; for (double x : xs) s += x; return xs.empty() ? 0 : s / xs.size(); }\n\
                 int64_t twice(int64_t x) { return 2 * x; }\nint64_t twice(double x) { return (int64_t)(2 * x); }\n\
                 void divmod(int64_t a, int64_t b, int64_t &q, int64_t &r) { q = a / b; r = a % b; }\n\
                 std::map<std::string, int64_t> census(const std::vector<std::string> &names) { std::map<std::string, int64_t> m; for (auto &n : names) m[n]++; return m; }\n}\n",
            ),
            (
                "stats.c",
                "#include <stddef.h>\n#include <stdbool.h>\n\
                 int count_mean(const double *xs, size_t n, double *out_mean, bool *out_empty) {\n\
                 \x20   double s = 0;\n    for (size_t i = 0; i < n; i++) s += xs[i];\n    *out_mean = n ? s / n : 0;\n    *out_empty = n == 0;\n    return (int)n;\n}\n",
            ),
            (
                "main.py",
                "import gc, geo, stats\nfrom geo import Point, Segment, Tags\n\
                 a, b = Point(0, 0), Point(3, 4)\ns = Segment(a, b)\nm = s.mid()\nprint(m.x(), m.y())\n\
                 print(s.delta(), s.split(3), s.label(), s.scaled_f(2.0), s.scaled_i(3))\n\
                 p = Point(9, 9)\ns.copy_start(p)\nprint(p.x())\n\
                 print(geo.mean([1.0, 2.0, 6.0]), geo.twice(21), geo.divmod(17, 5), geo.census([\"a\", \"b\", \"a\"]))\n\
                 print(geo.clamp_i(15, 0, 10), geo.clamp_f(-1.5, 0.0, 1.0), geo.dist2(a, b))\n\
                 print(Tags([\"x\", \"y\"], {\"k\": 1}).count())\n\
                 print(stats.count_mean([1.0, 2.0]), stats.count_mean([]))\n\
                 del a, b, s, m, p\ngc.collect()\nprint(\"alive\", geo.alive())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(
            "1.5 2.0\n(3.0, 4.0, False) (3, 1.0) seg 6.0 9\n0.0\n3.0 42 (3, 2) {'a': 2, 'b': 1}\n10 0.0 25.0\n3\n(2, 1.5, False) (0, 0.0, True)\nalive 0"
        ),
        "{text}"
    );
    let (_, check) = run_in(&dir, &["check"], &[]);
    for want in [
        "mean(xs: list[float]) -> float",
        "divmod(a: int, b: int) -> tuple[int, int]",
        "clamp_f(x: float, lo: float, hi: float) -> float",
        "dist2(a: Point, b: Point) -> float",
        "class Segment(a: Point, b: Point)",
        "delta() -> tuple[float, float, bool]",
        "label() -> str",
        "class Tags(names: list[str], w: dict[str, int])",
        "returns a pointer or reference to `Point`",
        "an overload of a function already crossing",
        "count_mean(xs: list[float]) -> tuple[int, float, bool]",
    ] {
        assert!(check.contains(want), "missing {want:?}: {check}");
    }
}

/// A Rust crate folder (its own Cargo.toml, `mod` files) builds for Wasm from that manifest and
/// prints what the native build prints.
#[test]
fn crate_folders_build_for_wasm() {
    let dir = temp_project(
        "crate-wasm",
        &[
            (
                "textkit/Cargo.toml",
                "[package]\nname = \"text-kit\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "textkit/src/lib.rs",
                "mod util;\n/// Words in the text.\npub fn words(text: &str) -> usize { util::split(text).len() }\npub fn shout(text: &str) -> String { text.to_uppercase() }\n",
            ),
            (
                "textkit/src/util.rs",
                "pub fn split(t: &str) -> Vec<&str> { t.split_whitespace().collect() }\n",
            ),
            (
                "main.py",
                "import textkit\nprint(textkit.words('a b  c'), textkit.shout('hi'))\n",
            ),
        ],
    );
    let output = |args: &[&str]| {
        let _machine = shared_machine();
        let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        (out.status.code(), stdout(&out), stderr(&out))
    };
    let (code, native, err) = output(&["run", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, wasm, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(wasm, native, "{err}");
    assert_eq!(wasm.trim_end(), "3 HI");
}

/// A C++ class crosses into Wasm as a component resource (strings, numbers and number lists,
/// statics, `with`), printing what the native build prints.
#[test]
fn cpp_classes_in_wasm() {
    let dir = temp_project(
        "cpp-class-wasm",
        &[
            (
                "shop.hpp",
                "#pragma once\n#include <cstdint>\n#include <string>\n#include <vector>\n\n/// A basket of priced items.\nclass Basket {\npublic:\n    explicit Basket(const std::string &owner);\n    void add(const std::string &item, double price);\n    double total() const;\n    int64_t count() const;\n    std::string owner() const;\n    std::vector<double> prices() const;\n    static int64_t made();\nprivate:\n    std::string owner_;\n    std::vector<std::string> items_;\n    std::vector<double> prices_;\n};\n",
            ),
            (
                "shop.cpp",
                "#include \"shop.hpp\"\nstatic int64_t made_ = 0;\nBasket::Basket(const std::string &owner) : owner_(owner) { made_++; }\nvoid Basket::add(const std::string &item, double price) { items_.push_back(item); prices_.push_back(price); }\ndouble Basket::total() const { double t = 0; for (double p : prices_) t += p; return t; }\nint64_t Basket::count() const { return (int64_t)items_.size(); }\nstd::string Basket::owner() const { return owner_; }\nstd::vector<double> Basket::prices() const { return prices_; }\nint64_t Basket::made() { return made_; }\n",
            ),
            (
                "main.py",
                "from shop import Basket\nb = Basket(\"ann\")\nb.add(\"tea\", 2.5)\nb.add(\"jam\", 4.0)\nprint(b.owner(), b.count(), b.total(), b.prices(), Basket.made())\nwith Basket(\"bo\") as c:\n    c.add(\"x\", 1.0)\n    print(c.total())\n",
            ),
        ],
    );
    let output = |args: &[&str]| {
        let _machine = shared_machine();
        let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        (out.status.code(), stdout(&out), stderr(&out))
    };
    let (code, native, err) = output(&["run", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, wasm, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(wasm, native, "{err}");
    assert!(wasm.contains("ann 2 6.5 [2.5, 4.0] 1\n1.0"), "{wasm}");
}

/// A Go file runs in Wasm as a WASI module built by Go itself (`//go:wasmexport`): numbers,
/// bools and strings cross, a panic raises `GoPanic` and the next call still works.
#[test]
fn go_in_wasm() {
    let dir = temp_project(
        "go-wasm",
        &[
            (
                "textkit.go",
                "package textkit\n\nimport \"strings\"\n\n// Shout upper-cases s and adds \"!\".\nfunc Shout(s string) string { return strings.ToUpper(s) + \"!\" }\n\n// Add adds two numbers.\nfunc Add(a, b int64) int64 { return a + b }\n\n// Half halves x.\nfunc Half(x float64) float64 { return x / 2 }\n\n// IsLong says whether s has more than n bytes.\nfunc IsLong(s string, n int) bool { return len(s) > n }\n\n// Boom panics.\nfunc Boom() { panic(\"boom\") }\n",
            ),
            (
                "main.py",
                "import antweft\nfrom textkit import Shout, Add, Half, IsLong, Boom\nprint(Shout(\"h\\u00e9llo\"), Add(40, 2), Half(3.0), IsLong(\"abc\", 2), IsLong(\"\", 0), Shout(\"\"))\ntry:\n    Boom()\nexcept Exception as e:\n    print(type(e).__name__)\nprint(Add(1, 1))\n",
            ),
        ],
    );
    let output = |args: &[&str]| {
        let _machine = shared_machine();
        let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        (out.status.code(), stdout(&out), stderr(&out))
    };
    let (code, native, err) = output(&["run", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, wasm, err) = output(&["run", "--wasm", "--yes", "main.py"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(wasm, native, "{err}");
    // Windows writes a pipe in its code page, so the check leaves the non-ASCII letter out.
    assert!(
        wasm.replace("\r\n", "\n")
            .contains("LLO! 42 1.5 True False !\nGoPanic\n2"),
        "{wasm}"
    );
}

/// NumPy arrays in every language: Rust `ndarray` views and results and `&mut [f32]`, C and
/// C++ with `antweft: array`, Go slices; DLPack, strided input, lists, errors naming the
/// argument, and results freed with their arrays (memory stays flat). Needs NumPy and
/// ndarray from the network.
#[test]
fn numpy_arrays_cross_in_every_language() {
    if !network("numpy_arrays_cross_in_every_language") {
        return;
    }
    let dir = temp_project(
        "numpy-arrays",
        &[
            (
                "img.rs",
                "//! ```cargo\n//! [dependencies]\n//! ndarray = \"0.16\"\n//! ```\nuse ndarray::{Array2, Array3, ArrayView3, ArrayViewD, ArrayViewMut2, Axis};\n\n/// Normalises an HxWxC u8 image to float32 in [0, 1], channel-first (CxHxW).\npub fn to_chw(img: ArrayView3<u8>) -> Array3<f32> {\n    img.permuted_axes([2, 0, 1]).mapv(|v| v as f32 / 255.0)\n}\n\n/// Mean over the last axis of any array.\npub fn total(x: ArrayViewD<f64>) -> f64 {\n    x.sum()\n}\n\n/// Adds `k` to every item, in place.\npub fn shift(mut m: ArrayViewMut2<f32>, k: f32) {\n    m += k;\n}\n\n/// A 2x3 matrix of i64, rows then columns.\npub fn grid(rows: usize, cols: usize) -> Array2<i64> {\n    Array2::from_shape_fn((rows, cols), |(r, c)| (r * 10 + c) as i64)\n}\n\n/// The column sums of a matrix (a transposed, non-contiguous result internally).\npub fn col_sums(m: ndarray::ArrayView2<f32>) -> ndarray::Array1<f32> {\n    m.sum_axis(Axis(0))\n}\n",
            ),
            (
                "inplace.rs",
                "/// Scales `xs` in place.\npub fn scale(xs: &mut [f32], k: f32) {\n    for x in xs.iter_mut() {\n        *x *= k;\n    }\n}\n",
            ),
            (
                "pre.c",
                "#include <stdint.h>\n#include <stdlib.h>\n#include <stddef.h>\n\n/// Mean of each row of an h x w float image.\n// antweft: array img[h][w], mut out[h]\nvoid row_means(const float *img, size_t h, size_t w, float *out) {\n    for (size_t r = 0; r < h; r++) {\n        float t = 0;\n        for (size_t c = 0; c < w; c++) t += img[r * w + c];\n        out[r] = t / (float)w;\n    }\n}\n\n/// An RGB u8 image to grey (h x w), newly allocated.\n// antweft: array rgb[h][w][3], return[h][w]\n/* antweft: owned */\nuint8_t *grey(const uint8_t *rgb, size_t h, size_t w) {\n    uint8_t *g = malloc(h * w ? h * w : 1);\n    for (size_t i = 0; i < h * w; i++) g[i] = (uint8_t)((rgb[3 * i] * 30 + rgb[3 * i + 1] * 59 + rgb[3 * i + 2] * 11) / 100);\n    return g;\n}\n\n/// The first n squares, and how many it made.\n// antweft: array return[count]\n/* antweft: owned */\nint64_t *squares(int64_t n, size_t *count) {\n    int64_t *s = malloc(sizeof(int64_t) * (size_t)(n > 0 ? n : 1));\n    for (int64_t i = 0; i < n; i++) s[i] = i * i;\n    *count = (size_t)(n > 0 ? n : 0);\n    return s;\n}\n\n/// Dot product of two equal-length vectors.\n// antweft: array a[n], b[n]\ndouble dot(const double *a, const double *b, size_t n) {\n    double t = 0;\n    for (size_t i = 0; i < n; i++) t += a[i] * b[i];\n    return t;\n}\n",
            ),
            (
                "norm.hpp",
                "#pragma once\n#include <cstddef>\n#include <cstdint>\n\nextern \"C\" {\n/// Normalises each row of an n x d matrix to unit length, in place.\n// antweft: array mut m[n][d]\nvoid normalize_rows(float *m, size_t n, size_t d);\n}\n",
            ),
            (
                "norm.cpp",
                "#include \"norm.hpp\"\n#include <cmath>\n#include <vector>\n\nextern \"C\" void normalize_rows(float *m, size_t n, size_t d) {\n    for (size_t r = 0; r < n; r++) {\n        double t = 0;\n        for (size_t c = 0; c < d; c++) t += double(m[r * d + c]) * m[r * d + c];\n        float k = t > 0 ? float(1.0 / std::sqrt(t)) : 0.f;\n        for (size_t c = 0; c < d; c++) m[r * d + c] *= k;\n    }\n}\n",
            ),
            (
                "post.go",
                "package post\n\n// Softmax over each row of an n x k matrix of scores, written into out.\n// antweft: array scores[n][k], mut out[n][k]\nfunc Softmax(scores []float32, out []float32, n, k int) {\n\tfor r := 0; r < n; r++ {\n\t\trow := scores[r*k : (r+1)*k]\n\t\tmx := row[0]\n\t\tfor _, v := range row {\n\t\t\tif v > mx {\n\t\t\t\tmx = v\n\t\t\t}\n\t\t}\n\t\tvar t float32\n\t\tfor c, v := range row {\n\t\t\te := exp32(v - mx)\n\t\t\tout[r*k+c] = e\n\t\t\tt += e\n\t\t}\n\t\tfor c := range row {\n\t\t\tout[r*k+c] /= t\n\t\t}\n\t}\n}\n\nfunc exp32(x float32) float32 {\n\tr, term := float32(1), float32(1)\n\tfor i := 1; i < 30; i++ {\n\t\tterm *= x / float32(i)\n\t\tr += term\n\t}\n\treturn r\n}\n\n// Argmax of each row.\n// antweft: array scores[n][k], return[n]\nfunc Argmax(scores []float32, n, k int) []int64 {\n\tout := make([]int64, n)\n\tfor r := 0; r < n; r++ {\n\t\tbest := 0\n\t\tfor c := 1; c < k; c++ {\n\t\t\tif scores[r*k+c] > scores[r*k+best] {\n\t\t\t\tbest = c\n\t\t\t}\n\t\t}\n\t\tout[r] = int64(best)\n\t}\n\treturn out\n}\n\n// A rows x cols identity-ish grid; the wrong length on purpose when rows is 7.\n// antweft: array return[rows][cols]\nfunc Grid(rows, cols int) []float64 {\n\tif rows == 7 {\n\t\treturn make([]float64, 3)\n\t}\n\treturn make([]float64, rows*cols)\n}\n",
            ),
            (
                "main.py",
                "# /// script\n# dependencies = [\"numpy\"]\n# ///\nimport gc, sys\nimport numpy as np\nimport img, inplace, norm, post, pre\n\n# Rust: ndarray views in, owned arrays out; &mut [f32] written in place.\nim = np.arange(24, dtype=np.uint8).reshape(2, 3, 4)\nchw = img.to_chw(im)\nprint(\"rust\", chw.shape, chw.dtype, np.allclose(chw, im.transpose(2, 0, 1) / 255))\na = np.arange(4, dtype=np.float32); inplace.scale(a, 2); print(\"inplace\", a.tolist())\nprint(\"strided\", img.col_sums(np.arange(6, dtype=np.float32).reshape(2, 3)[:, ::-1]).tolist())\nprint(\"list\", img.col_sums([[1, 2], [3, 4]]).tolist())\n# C: sizes from shapes, a malloc'd result handed over.\nprint(\"c\", pre.grey(np.full((2, 3, 3), 200, dtype=np.uint8)).tolist(), pre.squares(4).tolist())\n# C++: written in place.\nm = np.array([[3, 4], [0, 5]], dtype=np.float32); norm.normalize_rows(m); print(\"cpp\", m.tolist())\n# Go: slices over the caller's memory, a slice result.\nprint(\"go\", post.Argmax(np.array([[1, 9, 3], [7, 0, 0]], dtype=np.float32)).tolist())\n\n# DLPack: an object with only __dlpack__ (as a PyTorch tensor has).\nclass Tensor:\n    def __init__(self, a): self.a = a\n    def __dlpack__(self, **kw): return self.a.__dlpack__(**kw)\n    def __dlpack_device__(self): return self.a.__dlpack_device__()\nprint(\"dlpack\", pre.dot(Tensor(np.arange(3.0)), np.ones(3)))\n# On a GPU (as `__dlpack_device__` says): refused before reading its memory.\nclass GpuTensor(Tensor):\n    def __dlpack_device__(self): return (2, 0)\ntry:\n    pre.dot(GpuTensor(np.arange(3.0)), np.ones(3))\nexcept TypeError as e:\n    print(\"gpu\", e)\n\n# Errors name the argument.\nfor call in (lambda: pre.dot(np.arange(3.0), np.ones(4)),\n             lambda: inplace.scale(np.arange(3.0), 1),\n             lambda: img.to_chw(np.zeros((2, 2), dtype=np.uint8))):\n    try:\n        call()\n    except (TypeError, ValueError) as e:\n        print(type(e).__name__, e)\n\n# Results are freed with their arrays: memory stays flat over many big results.\ndef rss():\n    if sys.platform == \"win32\":\n        import ctypes, ctypes.wintypes as w\n        class C(ctypes.Structure):\n            _fields_ = [(\"cb\", w.DWORD), (\"faults\", w.DWORD)] + [(n, ctypes.c_size_t) for n in (\"peak\", \"ws\", \"a\", \"b\", \"c\", \"d\", \"e\", \"f\")]\n        c = C(); c.cb = ctypes.sizeof(c)\n        ctypes.WinDLL(\"psapi\").GetProcessMemoryInfo(ctypes.WinDLL(\"kernel32\").GetCurrentProcess(), ctypes.byref(c), c.cb)\n        return c.peak / (1 << 20)\n    import resource\n    r = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss\n    return r / (1 << 20) if sys.platform == \"darwin\" else r / 1024\nfor _ in range(20):\n    img.grid(1000, 1000); pre.grey(np.zeros((1000, 1000, 3), dtype=np.uint8)); post.Grid(1000, 1000)\ngc.collect(); before = rss()\nfor _ in range(200):\n    img.grid(1000, 1000); pre.grey(np.zeros((1000, 1000, 3), dtype=np.uint8)); post.Grid(1000, 1000)\ngc.collect()\nprint(\"flat\", rss() - before < 64)\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "rust (4, 2, 3) float32 True",
        "inplace [0.0, 2.0, 4.0, 6.0]",
        "strided [7.0, 5.0, 3.0]",
        "list [4.0, 6.0]",
        "c [[200, 200, 200], [200, 200, 200]] [0, 1, 4, 9]",
        "cpp [[0.6000000238418579, 0.800000011920929], [0.0, 1.0]]",
        "go [1, 0]",
        "dlpack 3.0",
        "gpu dot() argument 'a' is on a CUDA GPU (DLPack device 2:0); Antweft's arrays are CPU memory",
        "ValueError dot() argument 'b' has 4 along axis 0, but `n` is 3 (from argument 'a')",
        "TypeError scale() argument 'xs' is an array of float64 ('d'); it needs float32 ('f')",
        "TypeError to_chw() argument 'img' has 2 dimensions; it needs 3",
        "flat True",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("grey(rgb: NDArray[uint8, (h, w, 3)]) -> NDArray[uint8, (h, w)]"),
        "{check}"
    );
    assert!(
        check.contains("normalize_rows(m: NDArray[float32, (n, d)]) -> None"),
        "{check}"
    );
    let stub = std::fs::read_to_string(dir.join("typings/pre.pyi")).unwrap();
    assert!(
        stub.contains("def row_means(img: npt.ArrayLike, out: npt.NDArray[numpy.float32]) -> None:"),
        "{stub}"
    );
}

/// NumPy arrays in class methods, in every language (Rust views, C and C++ `antweft: array`, Go
/// slices named with their sizes), and Rust callbacks taking arrays.
#[test]
fn arrays_in_methods_in_every_language() {
    let dir = temp_project(
        "array-methods",
        &[
            (
                "img.rs",
                "//! ```cargo\n//! [dependencies]\n//! ndarray = \"0.16\"\n//! ```\nuse ndarray::*;\n\npub struct Scaler { k: f32 }\n\nimpl Scaler {\n    pub fn new(k: f32) -> Scaler { Scaler { k } }\n    pub fn apply(&self, x: ArrayView2<f32>) -> Array2<f32> { x.mapv(|v| v * self.k) }\n    pub fn fill(&self, mut out: ArrayViewMut1<f32>) { out.fill(self.k); }\n}\n\npub fn each_row(x: ArrayView2<f32>, f: impl Fn(Vec<f32>) -> f32) -> Vec<f32> {\n    x.rows().into_iter().map(|r| f(r.to_vec())).collect()\n}\n\n\npub fn with_cb(f: impl Fn(ArrayView1<f32>) -> f32) -> f32 {\n    f(ArrayView1::from(&[1.0f32, 2.0][..]))\n}\n\npub fn with_mut(f: impl Fn(ArrayViewMut1<f32>)) {\n    let mut v = [1.0f32];\n    f(ArrayViewMut1::from(&mut v[..]));\n}\n",
            ),
            (
                "cls.hpp",
                "#pragma once\n#include <cstddef>\n#include <cstdint>\nclass Norm {\npublic:\n    explicit Norm(float k) : k_(k) {}\n    // antweft: array mut m[n]\n    void scale(float *m, size_t n) const { for (size_t i = 0; i < n; i++) m[i] *= k_; }\n    // antweft: array x[n]\n    double sum(const double *x, size_t n) const { double t = 0; for (size_t i = 0; i < n; i++) t += x[i]; return t; }\nprivate:\n    float k_;\n};\n",
            ),
            ("cls.cpp", "#include \"cls.hpp\"\n"),
            (
                "gp.go",
                "package gp\n\ntype Acc struct{ total float64 }\n\nfunc NewAcc() *Acc { return &Acc{} }\n\n// antweft: array xs[n]\nfunc (a *Acc) Add(xs []float64, n int) float64 {\n\tfor _, x := range xs {\n\t\ta.total += x\n\t}\n\treturn a.total\n}\n\nfunc Each(xs []float64, f func(float64) float64) float64 {\n\tt := 0.0\n\tfor _, x := range xs {\n\t\tt += f(x)\n\t}\n\treturn t\n}\n",
            ),
            (
                "cobj.c",
                "#include <stdlib.h>\n#include <stddef.h>\ntypedef struct counter { double t; } Counter;\nCounter *counter_new(void) { return calloc(1, sizeof(Counter)); }\nvoid counter_free(Counter *c) { free(c); }\n// antweft: array xs[n]\ndouble counter_add(Counter *c, const double *xs, size_t n) { for (size_t i = 0; i < n; i++) c->t += xs[i]; return c->t; }\n",
            ),
            (
                "main.py",
                "# /// script\n# dependencies = [\"numpy\"]\n# ///\nimport numpy as np\nfor name, fn in [\n    (\"rust method\", lambda: __import__(\"img\").Scaler(2.0).apply(np.ones((2, 2), np.float32)).tolist()),\n    (\"rust rows\", lambda: __import__(\"img\").each_row(np.ones((2, 3), np.float32), lambda r: sum(r))),\n    (\"rust cb array\", lambda: __import__(\"img\").with_cb(lambda a: float(a.sum()) * 10)),\n    (\"cpp method\", lambda: __import__(\"cls\").Norm(2.0).sum(np.arange(3.0))),\n    (\"go method\", lambda: __import__(\"gp\").Acc().Add(np.arange(3.0))),\n    (\"go fn+cb\", lambda: __import__(\"gp\").Each(np.arange(3.0), lambda x: x * 2)),\n    (\"c method\", lambda: __import__(\"cobj\").Counter().add(np.arange(3.0))),\n]:\n    try:\n        print(name, fn())\n    except Exception as e:\n        print(name, \"ERR\", type(e).__name__, e)\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "--yes", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "rust method [[2.0, 2.0], [2.0, 2.0]]",
        "rust rows [3.0, 3.0]",
        "rust cb array 30.0",
        "cpp method 3.0",
        "go method 3.0",
        "go fn+cb 6.0",
        "c method 3.0",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    let (_, check) = run_in(&dir, &["check"], &[]);
    assert!(
        check.contains("Add(xs: NDArray[float64, (n,)]) -> float"),
        "{check}"
    );
    assert!(
        check.contains("with_mut(f: Callable[[NDArray[float32]], None]) -> None"),
        "{check}"
    );
}

/// Fixed-size array fields in records (C, Rust, Go): two or more dimensions are a NumPy array of
/// that shape, one is a list of that length, both ways; such a record compares by value and
/// isn't hashable. Callbacks: a Rust one gets a NumPy copy of a view (even a non-contiguous
/// one), a C one a list for a `const T *p, size_t n` pair.
#[test]
fn arrays_in_records_and_callbacks() {
    let dir = temp_project(
        "array-records",
        &[
            (
                "crec.c",
                "#include <stddef.h>\n#include <stdint.h>\ntypedef struct { float m[4][3]; int32_t id; double v[3]; } Mat;\n\
                 Mat ident(void) { Mat x = {0}; for (int i = 0; i < 3; i++) x.m[i][i] = 1; x.m[3][0] = 7; x.id = 5; x.v[2] = 9; return x; }\n\
                 double trace(Mat x) { return x.m[0][0] + x.m[1][1] + x.m[2][2] + x.m[3][0] * 100 + x.v[2]; }\n\
                 typedef double (*row_fn)(const float *row, size_t n, void *ctx);\n\
                 double rows(row_fn cb, void *ctx) { float r[3] = {1, 2, 3}; return cb(r, 3, ctx) + cb(r + 1, 2, ctx) + cb(NULL, 0, ctx); }\n",
            ),
            (
                "rrec.rs",
                "//! ```cargo\n//! [dependencies]\n//! ndarray = \"0.16\"\n//! ```\nuse ndarray::{s, Array1, Array2, ArrayView1, ArrayViewMut1, ArrayViewMut2};\n\n\
                 pub struct Mat { pub m: [[f32; 3]; 4], pub id: i32, pub v: [f64; 3] }\n\n\
                 pub fn ident() -> Mat { let mut m = [[0.0; 3]; 4]; for i in 0..3 { m[i][i] = 1.0; } m[3][0] = 7.0; Mat { m, id: 5, v: [0.0, 0.0, 9.0] } }\n\
                 pub fn trace(x: Mat) -> f64 { (x.m[0][0] + x.m[1][1] + x.m[2][2] + x.m[3][0] * 100.0) as f64 + x.v[2] }\n\
                 pub fn columns(f: impl Fn(ArrayView1<f32>) -> f64) -> f64 {\n    let m = Array2::from_shape_vec((3, 2), vec![1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0]).unwrap();\n    \
                 f(m.slice(s![.., 0])) + f(m.slice(s![.., 1]))\n}\n\
                 pub fn make(n: i64, f: impl Fn(i64) -> Array1<f32>) -> f64 { let a = f(n); a.sum() as f64 + a.len() as f64 * 1000.0 }\n\
                 pub fn fill(f: impl Fn(ArrayViewMut2<f64>), g: impl Fn(ArrayViewMut1<f64>)) -> Vec<f64> {\n    \
                 let mut m = Array2::<f64>::zeros((2, 3));\n    f(m.view_mut());\n    g(m.slice_mut(s![.., 1]));\n    m.iter().cloned().collect()\n}\n",
            ),
            (
                "grec.go",
                "package grec\n\ntype Mat struct {\n\tM  [4][3]float32\n\tID int32\n\tV  [3]float64\n}\n\n\
                 func Ident() Mat {\n\tvar m Mat\n\tfor i := 0; i < 3; i++ {\n\t\tm.M[i][i] = 1\n\t}\n\tm.M[3][0] = 7\n\tm.ID = 5\n\tm.V[2] = 9\n\treturn m\n}\n\n\
                 func Trace(x Mat) float64 {\n\treturn float64(x.M[0][0]+x.M[1][1]+x.M[2][2]+x.M[3][0]*100) + x.V[2]\n}\n",
            ),
            (
                "main.py",
                "# /// script\n# dependencies = [\"numpy\"]\n# ///\nimport numpy as np, pickle\nimport crec, rrec, grec\n\
                 for mod, ident, trace, Mat, keys in [\n    (crec, crec.ident, crec.trace, crec.Mat, ('m', 'id', 'v')),\n    \
                 (rrec, rrec.ident, rrec.trace, rrec.Mat, ('m', 'id', 'v')),\n    (grec, grec.Ident, grec.Trace, grec.Mat, ('M', 'ID', 'V')),\n]:\n    \
                 m = ident()\n    a, i, v = (getattr(m, k) for k in keys)\n    print(mod.__name__, a.shape, a.dtype, a[3][0], i, v, trace(m))\n    \
                 m2 = Mat(**{keys[0]: np.full((4, 3), 2, np.float32), keys[1]: 1, keys[2]: [1.0, 2.0, 3.0]})\n    \
                 print(mod.__name__, trace(m2), m == ident(), m2 == m, pickle.loads(pickle.dumps(m)) == m)\n    \
                 try:\n        hash(m)\n    except TypeError:\n        print(mod.__name__, 'unhashable')\n    \
                 for bad in ({keys[0]: np.zeros((3, 3), np.float32), keys[1]: 1, keys[2]: [1.0, 2.0, 3.0]}, {keys[0]: a, keys[1]: 1, keys[2]: [1.0]}):\n        \
                 try:\n            trace(Mat(**bad))\n        except (TypeError, ValueError) as e:\n            print(mod.__name__, type(e).__name__, e)\n\
                 print('c rows', crec.rows(lambda r: (print(r), sum(r))[1]))\n\
                 kept = []\nprint('rust columns', rrec.columns(lambda c: (kept.append(c), float(c.sum()))[1]), kept[0].tolist(), kept[0].dtype)\n\
                 print('rust make', rrec.make(3, lambda n: np.arange(n, dtype=np.float32)), rrec.make(2, lambda n: [1.0, 2.0]))\n\
                 def f(m):\n    m[:] = np.arange(6).reshape(2, 3)\ndef g(c):\n    c *= 100\nprint('rust fill', rrec.fill(f, g))\n\
                 try:\n    rrec.make(3, lambda n: np.zeros(3))\nexcept TypeError as e:\n    print('rust make', e)\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "--yes", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for (m, x, y) in [("crec", "x", "v"), ("rrec", "x", "v"), ("grec", "x", "V")] {
        for want in [
            format!("{m} (4, 3) float32 7.0 5 [0.0, 0.0, 9.0] 712.0"),
            format!("{m} 209.0 True False True"),
            format!("{m} unhashable"),
            format!(
                "{m} ValueError trace() argument '{x}.{}' has 3 along axis 0; it needs 4",
                if m == "grec" { "M" } else { "m" }
            ),
            format!("{m} TypeError trace() argument '{x}.{y}' must have 3 items, not 1"),
        ] {
            let want = want.replace("trace()", if m == "grec" { "Trace()" } else { "trace()" });
            assert!(text.contains(&want), "missing {want:?} in:\n{text}");
        }
    }
    for want in [
        "[1.0, 2.0, 3.0]\n[2.0, 3.0]\n[]\nc rows 11.0",
        "rust columns 21.0 [1.0, 3.0, 5.0] float32",
        "rust make 3003.0 2003.0",
        "rust fill [0.0, 100.0, 2.0, 3.0, 400.0, 5.0]",
        "rust make make() callback result 'f()' is an array of float64 ('d'); it needs float32 ('f')",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    let (_, check) = run_in(&dir, &["check"], &[]);
    for want in [
        "record Mat(m: NDArray[float32], id: int, v: list[float])",
        "rows(cb: Callable[[list[float]], float]) -> float",
    ] {
        assert!(check.contains(want), "missing {want:?} in:\n{check}");
    }
    let stub = std::fs::read_to_string(dir.join("typings/rrec.pyi")).unwrap();
    assert!(stub.contains("    m: npt.NDArray[numpy.float32]"), "{stub}");
    assert!(
        stub.contains("def columns(f: Callable[[npt.NDArray[numpy.float32]], float]) -> float:"),
        "{stub}"
    );
}

/// Rust arrays in a Wasm build: views in, arrays out (also a class method), any dimension, and
/// records with fixed-size array fields; types and shapes are checked as natively, and a
/// function writing into an array is left out with why.
#[test]
fn rust_arrays_cross_into_wasm() {
    let dir = temp_project(
        "wasm-arrays",
        &[
            (
                "wa.rs",
                "//! ```cargo\n//! [dependencies]\n//! ndarray = \"0.16\"\n//! ```\n\
                 use ndarray::{Array1, Array2, ArrayView1, ArrayView2, ArrayViewD, ArrayViewMut1};\n\n\
                 pub struct Mat { pub m: [[f32; 3]; 2], pub v: [i32; 2], pub id: u8 }\n\n\
                 pub fn scale(x: ArrayView2<f32>, k: f32) -> Array2<f32> { x.mapv(|v| v * k) }\n\
                 pub fn total(x: ArrayViewD<f64>) -> f64 { x.sum() }\n\
                 pub fn ones(n: u32) -> Array1<bool> { Array1::from_elem(n as usize, true) }\n\
                 pub fn dot(a: ArrayView1<i64>, b: ArrayView1<i64>) -> i64 { a.dot(&b) }\n\
                 pub fn fill(mut x: ArrayViewMut1<f32>) { x.fill(1.0) }\n\
                 pub fn mat() -> Mat { Mat { m: [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]], v: [7, 8], id: 9 } }\n\
                 pub fn msum(x: Mat) -> f32 { x.m.iter().flatten().sum::<f32>() + x.v[0] as f32 + x.v[1] as f32 }\n\n\
                 pub struct Acc { t: f64 }\nimpl Acc {\n    pub fn new() -> Acc { Acc { t: 0.0 } }\n    \
                 pub fn add(&mut self, x: ArrayView1<f64>) -> f64 { self.t += x.sum(); self.t }\n}\n",
            ),
            (
                "main.py",
                "# /// script\n# dependencies = [\"numpy\"]\n# ///\nimport numpy as np, wa\n\
                 print(wa.scale(np.arange(6, dtype=np.float32).reshape(2, 3), 2.0).tolist())\n\
                 print(wa.scale(np.arange(6, dtype=np.float32).reshape(3, 2).T, 1.0).tolist())\n\
                 print(wa.total(np.ones((2, 2, 2))), wa.ones(3).tolist(), wa.dot([1, 2, 3], np.array([4, 5, 6])))\n\
                 m = wa.mat()\nprint(m.m.shape, m.m.dtype, m.v, m.id, wa.msum(m), m == wa.mat())\n\
                 print(wa.msum(wa.Mat(m=np.ones((2, 3), np.float32), v=[1, 1], id=0)))\n\
                 a = wa.Acc()\na.add(np.ones(3))\nprint(a.add(np.ones(2)))\n\
                 for f in (lambda: wa.scale(np.zeros((2, 2)), 1.0), lambda: wa.scale(np.zeros(3, np.float32), 1.0),\n          \
                 lambda: wa.msum(wa.Mat(m=np.ones((3, 3), np.float32), v=[1, 1], id=0)), lambda: wa.msum(wa.Mat(m=m.m, v=[1], id=0))):\n    \
                 try:\n        print(f())\n    except (TypeError, ValueError) as e:\n        print(type(e).__name__, e)\n\
                 print(hasattr(wa, 'fill'))\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "--wasm", "--yes", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "[[0.0, 2.0, 4.0], [6.0, 8.0, 10.0]]",
        "[[0.0, 2.0, 4.0], [1.0, 3.0, 5.0]]",
        "8.0 [True, True, True] 32",
        "(2, 3) float32 [7, 8] 9 36.0 True",
        "8.0\n5.0",
        "TypeError scale() argument 1 is an array of float64; it needs float32",
        "TypeError scale() argument 1 has 1 dimension; it needs 2",
        "ValueError msum() argument 1 has shape (3, 3); it needs (2, 3)",
        "TypeError msum() argument 1 must have 2 items, not 1",
        "`wa.fill` isn't in the Wasm build: it writes into an array",
        "False",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}

/// `package --abi3`: one `cp311-abi3` wheel whose modules use only the stable ABI
/// (`<name>.abi3.so`); it installs into a venv with no compilers and runs. On Linux the tag is
/// a manylinux one, from what the built files need.
#[test]
fn package_abi3_makes_one_wheel_for_every_python() {
    let dir = temp_project(
        "package-abi3",
        &[
            (
                "main.py",
                "import fast, mathx, gox\nprint(fast.add(1, 2), mathx.twice(3), gox.Neg(4))\n",
            ),
            (
                "fast.rs",
                "/// Adds.\npub fn add(a: i64, b: i64) -> i64 { a + b }\n",
            ),
            ("mathx.c", "int twice(int x) { return x * 2; }\n"),
            ("gox.go", "package gox\n\nfunc Neg(x int64) int64 { return -x }\n"),
            (
                "pyproject.toml",
                "[project]\nname = \"demo-app\"\nversion = \"1.2.0\"\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["package", "--abi3"], &[]);
    if text.contains("free-threaded, which has no stable ABI") {
        return; // a free-threaded Python: no abi3 to make
    }
    assert_eq!(code, Some(0), "{text}");
    let wheel = project_wheel(&dir.join("dist")).unwrap_or_else(|| panic!("no wheel: {text}"));
    let name = wheel.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("demo_app-1.2.0-cp311-abi3-"), "{name}");
    if cfg!(target_os = "linux") {
        assert!(
            name.contains("-manylinux_2_") || name.contains("-musllinux_1_2_"),
            "{name}"
        );
    }
    let suffix = if cfg!(windows) { ".pyd" } else { ".abi3.so" };
    for m in ["fast", "mathx", "gox"] {
        assert!(
            dir.join(".antweft/py").join(format!("{m}{suffix}")).is_file(),
            "{m}{suffix}"
        );
    }
    let py = std::env::var_os("ANTWEFT_PYTHON").map_or_else(python_path, PathBuf::from);
    let venv = dir.join("venv-check");
    assert!(
        Command::new(&py)
            .args(["-m", "venv"])
            .arg(&venv)
            .status()
            .unwrap()
            .success()
    );
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let vpy = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
    let out = Command::new(&vpy)
        .args(["-m", "pip", "install", "-q", "--no-index", "--find-links"])
        .arg(dir.join("dist"))
        .arg(&wheel)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let empty = dir.join("empty-dir");
    std::fs::create_dir_all(&empty).unwrap();
    let out = Command::new(&vpy)
        .args(["-m", "main"])
        .current_dir(&empty)
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "3 6 -4\n", "{}", stderr(&out));
    // A normal run afterwards builds the version-specific modules again.
    let (code, ran) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && ran.lines().any(|l| l == "3 6 -4"), "{ran}");
    assert!(!dir.join(".antweft/py").join(format!("fast{suffix}")).exists() || cfg!(windows));
}

/// `package --ci` writes a workflow building the wheels everywhere (Go set up when there's
/// Go), and won't overwrite one.
#[test]
fn package_ci_writes_a_workflow_for_every_platform() {
    let dir = temp_project(
        "package-ci",
        &[
            ("fast.rs", "pub fn add(a: i64, b: i64) -> i64 { a + b }\n"),
            ("gox.go", "package gox\n\nfunc One() int64 { return 1 }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["package", "--ci", "--abi3"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let wf = std::fs::read_to_string(dir.join(".github/workflows/wheels.yml")).unwrap();
    for want in [
        "antweft package --abi3 --yes",
        "ubuntu-24.04-arm",
        "windows-latest",
        "macos-latest",
        "actions/setup-go@v5",
        "python: [\"3.11\"]",
    ] {
        assert!(wf.contains(want), "{want}:\n{wf}");
    }
    let (code, text) = run_in(&dir, &["package", "--ci"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("already exists"), "{text}");
}

/// `package --abi3` across every kind of value (lists of str, dicts, sets, records, enums,
/// options, callbacks, errors, a class, a C struct and callback, `@antweft.export`): the wheel's
/// stable-ABI modules print what the normal build prints.
#[test]
fn abi3_wheel_carries_every_kind_of_value() {
    let dir = temp_project(
        "abi3-wide",
        &[
            (
                "wide.rs",
                "use std::collections::{HashMap, HashSet};\n\n/// A colour.\npub enum Color { Red = 1, Green = 2 }\n\n/// A point.\npub struct Point { pub x: f64, pub y: f64 }\n\npub fn words(s: &str) -> Vec<String> { s.split(' ').map(String::from).collect() }\npub fn counts(xs: Vec<String>) -> HashMap<String, i64> { let mut m = HashMap::new(); for x in xs { *m.entry(x).or_insert(0) += 1; } m }\npub fn uniq(xs: HashSet<i64>) -> usize { xs.len() }\npub fn mid(a: Point, b: Point) -> Point { Point { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 } }\npub fn flip(c: Color) -> Color { match c { Color::Red => Color::Green, Color::Green => Color::Red } }\npub fn maybe(x: Option<i64>) -> Option<String> { x.map(|v| v.to_string()) }\npub fn apply(xs: &[i64], f: impl Fn(i64) -> i64) -> Vec<i64> { xs.iter().map(|&x| f(x)).collect() }\npub fn fails(x: i64) -> Result<i64, String> { if x < 0 { Err(\"negative\".into()) } else { Ok(x) } }\n\npub struct Counter { n: i64 }\nimpl Counter {\n    pub fn new(start: i64) -> Self { Counter { n: start } }\n    pub fn add(&mut self, k: i64) { self.n += k; }\n    pub fn get(&self) -> i64 { self.n }\n}\n",
            ),
            (
                "cside.c",
                "#include <stddef.h>\n#include <stdint.h>\ntypedef struct { int32_t a; double b; } Pair;\ntypedef int64_t (*map_fn)(int64_t, void *);\ndouble pair_sum(Pair p) { return p.a + p.b; }\nint64_t each(const int64_t *xs, size_t n, map_fn f, void *ctx) { int64_t t = 0; for (size_t i = 0; i < n; i++) t += f(xs[i], ctx); return t; }\nint64_t py_double(int64_t);\nint64_t via_python(int64_t x) { return py_double(x); }\n",
            ),
            (
                "main.py",
                "import antweft\n\n@antweft.export\ndef py_double(x: int) -> int:\n    return 2 * x\n\nimport wide, cside\nprint(wide.words(\"a b a\"), sorted(wide.counts([\"a\", \"b\", \"a\"]).items()), wide.uniq({1, 2, 2}))\nprint(wide.mid(wide.Point(0, 0), wide.Point(2, 4)), wide.flip(wide.Color.Red), wide.maybe(3), wide.maybe(None))\nprint(wide.apply([1, 2], lambda v: v * 10))\ntry:\n    wide.fails(-1)\nexcept antweft.NativeError as e:\n    print(\"NativeError\", e)\nc = wide.Counter(5); c.add(2); print(c.get())\nprint(cside.pair_sum(cside.Pair(1, 0.5)), cside.each([1, 2, 3], lambda v: v + 1), cside.via_python(21))\n",
            ),
            (
                "pyproject.toml",
                "[project]\nname = \"wide\"\nversion = \"1.0.0\"\n",
            ),
        ],
    );
    let want = "['a', 'b', 'a'] [('a', 2), ('b', 1)] 2\nPoint(x=1.0, y=2.0) 2 3 None\n[10, 20]\nNativeError negative\n7\n1.5 9 42\n";
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert!(code == Some(0) && text.contains(want), "{text}");
    let (code, text) = run_in(&dir, &["package", "--abi3"], &[]);
    if text.contains("free-threaded, which has no stable ABI") {
        return;
    }
    assert_eq!(code, Some(0), "{text}");
    let wheel = project_wheel(&dir.join("dist")).unwrap_or_else(|| panic!("no wheel: {text}"));
    let py = std::env::var_os("ANTWEFT_PYTHON").map_or_else(python_path, PathBuf::from);
    let venv = dir.join("venv-check");
    assert!(
        Command::new(&py)
            .args(["-m", "venv"])
            .arg(&venv)
            .status()
            .unwrap()
            .success()
    );
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let vpy = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
    let out = Command::new(&vpy)
        .args(["-m", "pip", "install", "-q", "--no-index", "--find-links"])
        .arg(dir.join("dist"))
        .arg(&wheel)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let empty = dir.join("empty-dir");
    std::fs::create_dir_all(&empty).unwrap();
    let out = Command::new(&vpy)
        .args(["-m", "main"])
        .current_dir(&empty)
        .output()
        .unwrap();
    assert_eq!(stdout(&out), want, "{}", stderr(&out));
}

/// System libraries: zlib through antweft.toml's [c] table (library, include folder, define), the
/// same through a file's own `// antweft: link z` line, and through pkg-config (a stand-in script,
/// so the test needs no .pc files), including the error when pkg-config can't find a package.
#[test]
fn c_files_use_system_libraries() {
    if cfg!(windows) {
        return; // no zlib on Windows runners
    }
    let c = "#include <stdint.h>\n#include <string.h>\n#include <zlib.h>\n#include \"cfg.h\"\n\
             int64_t crc(const char *s) { return (int64_t)crc32(0, (const unsigned char *)s, (unsigned)strlen(s)) + BASE + EXTRA; }\n";
    let main = "import zlib, sysz\nprint(sysz.crc('hello') == zlib.crc32(b'hello') + 10 + 1)\n";
    let dir = temp_project(
        "syslibs-toml",
        &[
            ("sysz.c", c),
            ("inc/cfg.h", "#define BASE 10\n"),
            ("main.py", main),
            (
                "antweft.toml",
                "[c]\ninclude-dirs = [\"inc\"]\nlibraries = [\"z\"]\ndefines = [\"EXTRA=1\"]\n",
            ),
        ],
    );
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "True"), "{out}");
    let (code, out) = run_in(&dir, &["check"], &[]);
    assert_eq!(
        code,
        Some(0),
        "check reads it with the same include folders: {out}"
    );
    assert!(out.contains("crc"), "{out}");

    // Wasm can't link the system's libraries: refused, saying so.
    let (code, out) = run_in(&dir, &["run", "--wasm", "--yes", "main.py"], &[]);
    assert_ne!(code, Some(0), "{out}");
    assert!(
        out.contains("links system libraries (z), which can't be built for Wasm"),
        "{out}"
    );

    // The file says it itself.
    let own = format!("// antweft: link z\n#define EXTRA 1\n{c}");
    let dir = temp_project(
        "syslibs-marker",
        &[
            ("sysz.c", own.as_str()),
            ("cfg.h", "#define BASE 10\n"),
            ("main.py", main),
        ],
    );
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "True"), "{out}");

    // pkg-config, played by a script that knows one package.
    let pc = format!("// antweft: pkg-config fakez\n{c}");
    let dir = temp_project(
        "syslibs-pkgconfig",
        &[
            ("sysz.c", pc.as_str()),
            ("pc/inc/cfg.h", "#define BASE 10\n"),
            ("main.py", main),
        ],
    );
    let inc = dir.join("pc").join("inc");
    let script = dir.join("pc").join("pkg-config");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --*) ;; fakez) ;; *) echo \"Package $a was not found\" >&2; exit 1;; esac; done\n\
             case \"$1\" in --cflags) echo \"-I{} -DEXTRA=1\";; --libs) echo \"-lz\";; esac\n",
            inc.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let pkg = script.to_string_lossy().into_owned();
    let (code, out) = run_in(&dir, &["run", "main.py"], &[("PKG_CONFIG", &pkg)]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "True"), "{out}");

    // A package pkg-config doesn't know: the user's error, naming it and what to install.
    std::fs::write(
        dir.join("sysz.c"),
        format!("// antweft: pkg-config nosuchlib\n{c}"),
    )
    .unwrap();
    let (code, out) = run_in(&dir, &["run", "main.py"], &[("PKG_CONFIG", &pkg)]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("pkg-config can't find nosuchlib"), "{out}");
    assert!(out.contains("development package"), "{out}");
    assert!(!out.contains("bug in Antweft"), "{out}");
}

/// A library folder (`include/` with the API, sources beside it) is one module named after the
/// folder: a C++ class and free functions split across two .cpp files, a C library of three .c
/// files; their tests/ and examples/ (each with a `main`) are left out. `check` shows the API,
/// and both build for Wasm too.
#[test]
fn library_folders_are_one_module() {
    let dir = temp_project(
        "c-lib-folders",
        &[
            (
                "vision/include/vision/vision.hpp",
                "#pragma once\n#include <cstdint>\n#include \"vision/detail.hpp\"\n\
                 extern \"C\" {\nint64_t vision_scale(int64_t x);\n}\n\
                 class Box {\npublic:\n    Box(double w, double h);\n    double area() const;\n    double grow(double k);\nprivate:\n    double w_, h_;\n};\n",
            ),
            (
                "vision/include/vision/detail.hpp",
                "#pragma once\nnamespace vision { constexpr double FACTOR = 3.0; }\n",
            ),
            (
                "vision/src/box.cpp",
                "#include \"vision/vision.hpp\"\nBox::Box(double w, double h) : w_(w), h_(h) {}\ndouble Box::area() const { return w_ * h_; }\n",
            ),
            (
                "vision/src/grow.cpp",
                "#include \"vision/vision.hpp\"\ndouble Box::grow(double k) { w_ *= k; h_ *= k; return area(); }\n\
                 extern \"C\" int64_t vision_scale(int64_t x) { return (int64_t)(x * vision::FACTOR); }\n",
            ),
            (
                "vision/tests/test_box.cpp",
                "#include \"vision/vision.hpp\"\nint main() { return Box(1, 2).area() == 2 ? 0 : 1; }\n",
            ),
            (
                "clib/include/clib.h",
                "#pragma once\n#include <stdint.h>\nint64_t add3(int64_t a, int64_t b, int64_t c);\nint64_t mul2(int64_t a, int64_t b);\n",
            ),
            (
                "clib/src/add.c",
                "#include \"clib.h\"\nint64_t add3(int64_t a, int64_t b, int64_t c) { return a + b + c; }\n",
            ),
            (
                "clib/src/mul.c",
                "#include \"clib.h\"\nint64_t mul2(int64_t a, int64_t b) { return a * b; }\n",
            ),
            (
                "clib/src/util/helper.c",
                "#include <stdint.h>\nint64_t clib_unused(void) { return 0; }\n",
            ),
            (
                "clib/examples/demo.c",
                "#include \"clib.h\"\nint main(void) { return (int)add3(1, 2, 3); }\n",
            ),
            (
                "main.py",
                "import vision, clib\nb = vision.Box(2.0, 3.0)\nprint(b.area(), b.grow(2.0), vision.vision_scale(7), clib.add3(1, 2, 3), clib.mul2(4, 5))\n",
            ),
        ],
    );
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "6.0 24.0 21 6 20"), "{out}");
    let (code, out) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{out}");
    for want in ["vision", "Box", "vision_scale", "clib", "add3", "mul2"] {
        assert!(out.contains(want), "check should show {want}: {out}");
    }
    assert!(!out.contains("test_box"), "{out}");
    assert!(
        out.contains("vision/ (library: 2 sources, 2 headers) → import vision"),
        "{out}"
    );
    // The same libraries built for Wasm (zig compiles every source).
    let (code, out) = run_in(&dir, &["run", "--wasm", "--yes", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "6.0 24.0 21 6 20"), "{out}");
    // An edit to one source rebuilds the module.
    std::fs::write(
        dir.join("clib/src/mul.c"),
        "#include \"clib.h\"\nint64_t mul2(int64_t a, int64_t b) { return a * b * 10; }\n",
    )
    .unwrap();
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "6.0 24.0 21 6 200"), "{out}");
}

/// `[c.modules.<name>]` in antweft.toml: a C++ library in its own layout (headers in
/// `headers/`, sources in nested folders) is one module, natively and for Wasm; its files
/// aren't modules of their own. A glob matching nothing names its line.
#[test]
fn configured_c_libraries_are_one_module() {
    let dir = temp_project(
        "c-modules-table",
        &[
            (
                "third_party/eng/headers/eng/eng.hpp",
                "#pragma once\n#include <cstdint>\nnamespace eng {\nclass Acc {\npublic:\n    explicit Acc(int64_t start);\n    \
                 void add(int64_t x);\n    int64_t total() const;\nprivate:\n    int64_t t_;\n};\nint64_t twice(int64_t x);\n}\n",
            ),
            (
                "third_party/eng/src/core/acc.cpp",
                "#include \"eng/eng.hpp\"\nnamespace eng {\nAcc::Acc(int64_t s) : t_(s) {}\nvoid Acc::add(int64_t x) { t_ += x; }\n\
                 int64_t Acc::total() const { return t_; }\n}\n",
            ),
            (
                "third_party/eng/src/twice.cpp",
                "#include \"eng/eng.hpp\"\nnamespace eng { int64_t twice(int64_t x) { return 2 * x; } }\n",
            ),
            (
                "antweft.toml",
                "[c.modules.engine]\nsources = [\"third_party/eng/src/**/*.cpp\"]\n\
                 api = [\"third_party/eng/headers/eng/*.hpp\"]\ninclude-dirs = [\"third_party/eng/headers\"]\n",
            ),
            (
                "main.py",
                "import engine\na = engine.Acc(5)\na.add(7)\nprint(a.total(), engine.twice(21))\n",
            ),
        ],
    );
    let (code, out) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("(library: 2 sources, 1 headers) → import engine"),
        "{out}"
    );
    assert!(
        !out.contains("import acc") && !out.contains("import twice"),
        "{out}"
    );
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "12 42"), "{out}");
    let (code, out) = run_in(&dir, &["run", "--wasm", "--yes", "main.py"], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.lines().any(|l| l == "12 42"), "{out}");
    std::fs::write(
        dir.join("antweft.toml"),
        "\n[c.modules.engine]\nsources = [\"third_party/eng/src/*.c\"]\napi = [\"third_party/eng/headers/eng/*.hpp\"]\n",
    )
    .unwrap();
    let (code, out) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("sources `third_party/eng/src/*.c` matches no .c/.cc/.cpp/.cxx file"),
        "{out}"
    );
    assert!(out.contains("antweft.toml:2"), "{out}");
}
