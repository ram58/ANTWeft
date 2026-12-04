//! The antweft binary: commands, `check`, errors, doctor, warm runs, and the types.
mod common;
use common::*;
use std::path::Path;
use std::process::Command;

#[test]
fn version_names_the_build() {
    let out = antweft(&["--version"]);
    assert!(out.status.success());
    let text = stdout(&out);
    // e.g. "antweft 0.1.0 (4e2d0df, aarch64-apple-darwin)"
    let want = format!("antweft {} (", env!("CARGO_PKG_VERSION"));
    assert!(text.starts_with(&want), "got: {text}");
    assert!(text.trim_end().ends_with(')'), "got: {text}");
}

/// Cargo.toml, the runtime's `__version__` and the tool wheel's pin on antweft-runtime move together:
/// a release with them apart would install a runtime the binary wasn't built with.
#[test]
fn version_numbers_agree() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let v = env!("CARGO_PKG_VERSION");
    let init = std::fs::read_to_string(root.join("python/antweft/__init__.py")).unwrap();
    assert!(
        init.contains(&format!("__version__ = \"{v}\"")),
        "python/antweft/__init__.py isn't at {v}"
    );
    let pyproject = std::fs::read_to_string(root.join("pyproject.toml")).unwrap();
    assert!(
        pyproject.contains(&format!("\"antweft-runtime=={v}\"")),
        "pyproject.toml must require antweft-runtime=={v}"
    );
}

#[test]
fn help_lists_the_m1_commands() {
    let out = antweft(&["--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    for cmd in ["run", "check", "doctor", "clean", "bug-report"] {
        assert!(text.contains(cmd), "`{cmd}` missing from help:\n{text}");
    }
}

#[test]
fn no_command_is_a_usage_error() {
    let out = antweft(&[]);
    assert_eq!(out.status.code(), Some(2), "clap's usage-error code");
}

#[test]
fn fixtures_are_well_formed() {
    let dirs = fixtures();
    assert!(!dirs.is_empty());
    for dir in dirs {
        assert!(dir.join("main.py").is_file(), "{dir:?} has no main.py");
        assert!(
            dir.join("expected_stdout.txt").is_file(),
            "{dir:?} has no expected_stdout.txt"
        );
        let native = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| {
            matches!(
                e.path().extension().and_then(|x| x.to_str()),
                Some("rs" | "c" | "go")
            )
        });
        assert!(native, "{dir:?} has no .rs, .c or .go file");
    }
}

#[test]
fn fixtures_run() {
    run_fixtures("default", &[]);
}

/// The no-zig path on macOS and Linux: the system C compiler that Rust itself links with.
#[test]
#[cfg(unix)]
fn fixtures_run_with_the_system_c_compiler() {
    run_fixtures("system-cc", &[("ANTWEFT_CC", "system")]);
}

/// macOS defaults to Apple's clang, so zig, its fallback, gets its own run
/// there; elsewhere the default run already uses zig.
#[test]
fn fixtures_run_with_zig() {
    if cfg!(target_os = "macos") {
        run_fixtures("zig", &[("ANTWEFT_CC", "zig")]);
    }
}

#[test]
fn run_on_a_missing_file_fails_clearly() {
    let out = antweft(&["run", "no-such-file.py"]);
    assert_eq!(out.status.code(), Some(1));
    let text = stderr(&out);
    assert!(
        text.starts_with("error: there's no file at `no-such-file.py`"),
        "{text}"
    );
    assert!(text.contains("next:  pass the Python file to run"), "{text}");
}

#[test]
fn run_without_native_files_just_runs_python() {
    let dir = temp_project(
        "run-plain",
        &[("main.py", "import sys\nprint('hi', sys.argv[1:])\n")],
    );
    let _machine = shared_machine();
    let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(["run", "main.py", "--flag", "x"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out).trim_end(), "hi ['--flag', 'x']");
}

#[test]
fn run_passes_the_exit_code_through() {
    let dir = temp_project("run-exit", &[("main.py", "raise SystemExit(3)\n")]);
    let _machine = shared_machine();
    let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(["run", "main.py"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn run_reports_rust_compile_errors_against_the_users_file() {
    let dir = temp_project(
        "run-broken",
        &[
            ("main.py", "import fast\n"),
            (
                "fast.rs",
                "pub fn add(a: i64, b: i64) -> i64 {\n    a + \"b\"\n}\n",
            ),
        ],
    );
    let _machine = shared_machine();
    let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(["run", "main.py"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = stderr(&out);
    assert!(
        text.contains("fast.rs:2:"),
        "rustc's message names the user's line: {text}"
    );
    assert!(
        text.contains("error: `fast.rs` doesn't compile\n  where: fast.rs\n"),
        "{text}"
    );
}

#[test]
fn run_builds_strings_and_explains_skipped_functions() {
    let dir = temp_project(
        "run-skipped",
        &[
            (
                "main.py",
                "import fast\nprint(fast.add(1, 2), fast.count('héllo'))\ntry:\n    fast.names\nexcept AttributeError as e:\n    print(e)\n",
            ),
            ("fast.rs", FAST_RS),
        ],
    );
    let _machine = shared_machine();
    let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(["run", "main.py"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out).replace("\r\n", "\n"),
        "3 6\nfast.names isn't available from Python: parameter `v`: `(i64, i64)`; tuples aren't carried \
         (fast.rs:3); run `antweft check` for details\n"
    );
}

const FAST_RS: &str = "pub fn add(a: i64, b: i64) -> i64 { a + b }
pub fn count(text: &str) -> usize { text.len() }
pub fn names(v: (i64, i64)) -> i64 { v.0 }
";

#[test]
fn check_lists_exports_skips_and_notes() {
    let dir = temp_project(
        "check-human",
        &[
            ("main.py", "import fast\n"),
            ("fast.rs", FAST_RS),
            ("img.c", "int x(void) { return 1; }\n"),
            ("my-lib.rs", ""),
        ],
    );
    let out = antweft(&["check", dir.to_str().unwrap()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    for want in [
        "fast.rs → import fast",
        "✓ add(a: int, b: int) -> int",
        "keeps the GIL",
        "✓ count(text: str) -> int",
        "releases the GIL from 16 KiB",
        "✗ names   skipped (fast.rs:3)",
        "parameter `v`: `(i64, i64)`; tuples aren't carried",
        "img.c → import img",
        "✓ x() -> int",
        "my-lib.rs: `my-lib` isn't a valid Python module name",
        "1 Rust module, 1 C module, 3 functions ready, 1 skipped",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}

#[test]
fn check_accepts_a_file_and_scans_its_folder() {
    let dir = temp_project("check-file", &[("main.py", ""), ("fast.rs", FAST_RS)]);
    let out = antweft(&["check", dir.join("main.py").to_str().unwrap()]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("fast.rs → import fast"));
}

#[test]
fn check_json_is_machine_readable() {
    let dir = temp_project("check-json", &[("fast.rs", FAST_RS)]);
    let out = antweft(&["check", "--json", dir.to_str().unwrap()]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid JSON");
    let m = &v["modules"][0];
    assert_eq!(m["name"], "fast");
    assert_eq!(m["lang"], "rust");
    assert_eq!(m["functions"][0]["name"], "add");
    assert_eq!(m["functions"][0]["params"][0]["ty"]["kind"], "int");
    assert_eq!(m["functions"][0]["params"][0]["ty"]["bits"], 64);
    assert_eq!(m["functions"][0]["gil"], "keep");
    assert_eq!(m["functions"][1]["gil"]["release_at_size"]["bytes"], 16384);
    assert_eq!(m["skipped"][0]["name"], "names");
    assert_eq!(m["skipped"][0]["line"], 3);
}

#[test]
fn check_reports_syntax_errors_with_location_and_fails() {
    let dir = temp_project(
        "check-syntax",
        &[
            ("good.rs", "pub fn ok() {}\n"),
            ("bad.rs", "pub fn ok() {}\npub fn broken( {\n"),
        ],
    );
    let out = antweft(&["check", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("error: `bad.rs` isn't valid Rust"), "{err}");
    assert!(err.contains("  where: bad.rs:2:"), "{err}");
    assert!(err.contains("  next:  "), "{err}");
    // The good file is still listed.
    assert!(stdout(&out).contains("good.rs → import good"));
}

#[test]
fn check_on_an_empty_folder_says_what_to_do() {
    let dir = temp_project("check-empty", &[("main.py", "")]);
    let out = antweft(&["check", dir.to_str().unwrap()]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("No .rs or .c files found"));
}

#[test]
fn check_on_a_missing_folder_fails_clearly() {
    let out = antweft(&["check", "/definitely/not/here"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("there's no folder at"));
}

#[test]
fn check_works_on_the_rust_fixture() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/rust-add");
    let out = antweft(&["check", dir.to_str().unwrap()]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("✓ add(a: int, b: int) -> int"));
}

#[test]
fn check_shows_c_skips_and_warnings() {
    let dir = temp_project(
        "check-c",
        &[(
            "img.c",
            "#include <stdint.h>\nstruct px { int r; };\nlong scale(long x) { return x; }\n\
             int blur(struct px *p) { return 0; }\nstatic int hidden(void) { return 0; }\n",
        )],
    );
    let out = antweft(&["check", dir.to_str().unwrap()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    for want in [
        "img.c → import img",
        "✓ scale(x: int) -> int",
        "warning (img.c:3): `long` is 32-bit on Windows but 64-bit on macOS and Linux",
        "✗ blur   skipped (img.c:4)",
        "parameter `p` is `struct px *`, a struct the function may read and change",
        "1 C module, 1 function ready, 1 skipped",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(
        !text.contains("hidden"),
        "static functions aren't exports:\n{text}"
    );
}

#[test]
fn run_reports_c_compile_errors_against_the_users_file() {
    let dir = temp_project(
        "run-c-broken",
        &[
            ("main.py", "import mathx\n"),
            ("mathx.c", "int twice(int x) {\n    return x * 2\n}\n"),
        ],
    );
    let _machine = shared_machine();
    let out = Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(["run", "main.py"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = stderr(&out);
    assert!(
        text.contains("mathx.c:2:"),
        "the compiler names the user's line: {text}"
    );
    assert!(
        text.contains("error: `mathx.c` doesn't compile\n  where: mathx.c\n"),
        "{text}"
    );
}

/// Languages build at the same time: when Rust and C both fail, both errors are
/// shown, Rust's first, each pointing at the user's own file.
#[test]
fn errors_from_two_languages_are_both_shown_in_order() {
    let dir = temp_project(
        "run-two-broken",
        &[
            ("main.py", "import mathx, fast\n"),
            ("mathx.c", "int twice(int x) {\n    return x * 2\n}\n"),
            (
                "fast.rs",
                "pub fn add(a: i64, b: i64) -> i64 {\n    a + b + \"x\"\n}\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    let rust = text
        .find("error: `fast.rs` doesn't compile")
        .unwrap_or_else(|| panic!("{text}"));
    let c = text
        .find("error: `mathx.c` doesn't compile")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(rust < c, "Rust's error comes first: {text}");
    assert!(
        text.contains("mathx.c:2:") && text.contains("fast.rs:2:"),
        "{text}"
    );
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

#[test]
fn hidden_path_detector() {
    assert!(names_a_hidden_path("see /x/.antweft/build/a.c:3").is_some());
    assert!(names_a_hidden_path(r"C:\p\.antweft\py\m.pyd").is_some());
    assert!(names_a_hidden_path("delete .antweft/ and run again").is_none());
    assert!(names_a_hidden_path("the hidden .antweft/ folder").is_none());
}

/// (name, file, source, `antweft run main.py` arguments, extra environment)
type Case<'a> = (&'a str, &'a str, String, Vec<&'a str>, Vec<(&'a str, &'a str)>);

/// no error message ever names a path inside `.antweft/`.
#[test]
fn no_message_names_a_path_inside_dot_antweft() {
    const MAIN: &str = "import sys\nimport m\nprint(getattr(m, sys.argv[1])(*map(eval, sys.argv[2:])))\n";
    let rust_ok = "pub fn add(a: i64, b: i64) -> i64 { a + b }\n\
                   pub fn boom() -> i64 { panic!(\"no\") }\n\
                   pub fn fails() -> Result<i64, String> { Err(\"bad\".into()) }\n\
                   pub fn names(v: Vec<String>) -> usize { v.len() }\n";
    let c_ok = "#include <stdint.h>\n#include <stddef.h>\nint64_t add(int64_t a, int64_t b) { return a + b; }\n\
                long legacy(long x) { return x; }\n\
                int crash(int x) { int *volatile p = NULL; return *p + x; }\n";
    let cases: Vec<Case> = vec![
        (
            "rust type error",
            "m.rs",
            "pub fn f() -> i64 { \"x\" }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "rust syntax error",
            "m.rs",
            "pub fn f( -> i64 { 1 }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "rust borrow error",
            "m.rs",
            "pub fn f() -> usize { let v = vec![1]; let r = &v; drop(v); r.len() }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "rust warning",
            "m.rs",
            "pub fn f() -> i64 { let unused = 1; 2 }\n".into(),
            vec!["f"],
            vec![],
        ),
        ("rust panic", "m.rs", rust_ok.into(), vec!["boom"], vec![]),
        ("rust Err", "m.rs", rust_ok.into(), vec!["fails"], vec![]),
        (
            "skipped function",
            "m.rs",
            rust_ok.into(),
            vec!["names", "[]"],
            vec![],
        ),
        (
            "wrong argument type",
            "m.rs",
            rust_ok.into(),
            vec!["add", "'x'", "1"],
            vec![],
        ),
        (
            "error type without Display",
            "m.rs",
            "pub struct E;\npub fn f() -> Result<i64, E> { Err(E) }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "Antweft bug in Rust glue",
            "m.rs",
            rust_ok.into(),
            vec!["add", "1", "2"],
            vec![("ANTWEFT_INTERNAL_BREAK_GENERATED", "rust")],
        ),
        (
            "c syntax error",
            "m.c",
            "int f(void) { return 1 }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "c missing include",
            "m.c",
            "#include \"nope.h\"\nint f(void) { return 1; }\n".into(),
            vec!["f"],
            vec![],
        ),
        (
            "c undefined function",
            "m.c",
            "int helper_nowhere(int);\nint f(void) { return helper_nowhere(1); }\n".into(),
            vec!["f"],
            vec![],
        ),
        ("c long warning", "m.c", c_ok.into(), vec!["legacy", "3"], vec![]),
        ("c crash", "m.c", c_ok.into(), vec!["crash", "1"], vec![]), // skipped below unless enabled
        (
            "Antweft bug in C glue",
            "m.c",
            c_ok.into(),
            vec!["add", "1", "2"],
            vec![("ANTWEFT_INTERNAL_BREAK_GENERATED", "c")],
        ),
    ];
    let mut failures = Vec::new();
    for (i, (name, file, source, args, env)) in cases.iter().enumerate() {
        if *name == "c crash" && !crash_tests_enabled() {
            continue;
        }
        let dir = temp_project(&format!("hidden-{i}"), &[("main.py", MAIN), (file, source)]);
        let mut run_args = vec!["run", "main.py"];
        run_args.extend(args);
        let (_, text) = run_in(&dir, &run_args, env);
        let (_, check) = run_in(&dir, &["check"], env);
        let (_, report) = run_in(&dir, &["bug-report"], &[]);
        // Python 3.14's faulthandler adds a C stack dump after the traceback, one line per
        // binary, which names the module file. That's Python's raw crash dump, not an Antweft or
        // compiler message, and it helps bug reports, so it's left as it is.
        let text: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("Binary file \""))
            .collect::<Vec<_>>()
            .join("\n");
        for (what, out) in [("run", &text), ("check", &check), ("bug-report", &report)] {
            if let Some(line) = names_a_hidden_path(out) {
                failures.push(format!("{name} ({what}): {line}\n--- full output ---\n{out}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn error_type_without_display_points_at_the_users_function() {
    let dir = temp_project(
        "display",
        &[
            ("main.py", "import fast\n"),
            (
                "fast.rs",
                "#[derive(Debug)]\npub struct MyErr;\n\npub fn parse(s: &str) -> Result<i64, MyErr> {\n    s.parse().map_err(|_| MyErr)\n}\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1));
    assert!(
        text.contains("error: `fast.parse` returns `Result<i64, MyErr>`, and its error type must implement `std::fmt::Display`\n  where: fast.rs:4\n"),
        "{text}"
    );
    assert!(
        !text.contains("shim"),
        "generated code stays out of sight: {text}"
    );
}

#[test]
fn antweft_bugs_say_so_and_the_report_collects_them() {
    let dir = temp_project(
        "bug",
        &[
            ("main.py", "import mathx\n"),
            ("mathx.c", "int one(void) { return 1; }\n"),
        ],
    );
    let (code, text) = run_in(
        &dir,
        &["run", "main.py"],
        &[("ANTWEFT_INTERNAL_BREAK_GENERATED", "c")],
    );
    assert_eq!(code, Some(1));
    assert!(
        text.contains("this is a bug in Antweft, not in your code; run `antweft bug-report`"),
        "{text}"
    );
    assert!(
        !text.contains("#error"),
        "the compiler output goes to the report, not the screen: {text}"
    );
    let (code, text) = run_in(&dir, &["bug-report"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let report = std::fs::read_to_string(dir.join("antweft-bug-report.md")).unwrap();
    let version = format!("- antweft {}", env!("CARGO_PKG_VERSION"));
    for want in [
        "## Environment",
        version.as_str(),
        "## Last failure",
        "deliberately broken",
        "## Generated code",
    ] {
        assert!(report.contains(want), "missing {want:?} in report:\n{report}");
    }
}

#[test]
fn a_crash_in_c_names_the_native_function() {
    if !crash_tests_enabled() {
        eprintln!("skipped: set ANTWEFT_TEST_CRASHES=1 to run (it crashes Python on purpose)");
        return;
    }
    let dir = temp_project(
        "crash",
        &[
            ("main.py", "import mathx\nmathx.crash(1)\n"),
            (
                "mathx.c",
                "#include <stddef.h>\nint crash(int x) {\n    int *volatile p = NULL;\n    return *p + x;\n}\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_ne!(code, Some(0));
    assert!(
        text.contains("antweft: the crash happened in native code, inside mathx.crash (mathx.c:2)"),
        "{text}"
    );
    assert!(
        text.contains("main.py"),
        "faulthandler still names the Python line: {text}"
    );
}

#[test]
fn a_c_function_nothing_defines_is_the_users_to_fix() {
    let dir = temp_project(
        "undefined",
        &[
            ("main.py", "import mathx\n"),
            (
                "mathx.c",
                "int helper_nowhere(int);\nint f(void) { return helper_nowhere(1); }\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1));
    assert!(
        text.contains("error: `mathx.c` uses `helper_nowhere`, but nothing defines it"),
        "{text}"
    );
}

#[test]
fn doctor_reports_whats_ready() {
    let dir = temp_project("doctor-ok", &[("main.py", ""), ("fast.rs", FAST_RS)]);
    let (code, text) = run_in(&dir, &["doctor"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "for its Rust and C files",
        "✓ Python 3.",
        "✓ rustc 1.",
        "✓ C compiler: ",
        "Everything this folder needs is ready.",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}

/// a missing toolchain prints the exact fix.
#[test]
fn doctor_prints_the_exact_fix_for_missing_toolchains() {
    let dir = temp_project("doctor-missing", &[("main.py", ""), ("fast.rs", FAST_RS)]);
    let empty = dir.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let python = python_path();
    let cache = dir.join("cache");
    let env = [
        ("PATH", empty.to_str().unwrap()),
        ("ANTWEFT_PYTHON", python.to_str().unwrap()),
        ("ANTWEFT_CC", "zig"),
        ("ANTWEFT_CACHE_DIR", cache.to_str().unwrap()),
    ];
    let _machine = shared_machine();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_antweft"));
    cmd.args(["doctor"])
        .current_dir(&dir)
        .stdin(std::process::Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("✗ Rust: Rust isn't installed, or `rustc` isn't on PATH"),
        "{text}"
    );
    assert!(
        text.contains("fix: install Rust from https://rustup.rs"),
        "{text}"
    );
    assert!(
        text.contains("`antweft doctor --yes` to download zig 0.17.1"),
        "{text}"
    );
    assert!(
        text.contains("2 things to fix; each line above says how."),
        "{text}"
    );
}

#[test]
fn clean_removes_the_hidden_folder() {
    let dir = temp_project("clean", &[("main.py", ""), (".antweft/build/x.o", "data")]);
    let (code, text) = run_in(&dir, &["clean"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("Removed .antweft/ (1 KB)."), "{text}");
    assert!(!dir.join(".antweft").exists());
    let (code, text) = run_in(&dir, &["clean"], &[]);
    assert_eq!(code, Some(0));
    assert_eq!(text.trim(), "Nothing to clean: there's no .antweft/ folder here.");
}

/// a rerun with no changes skips every build. Proved by running it with
/// no toolchain on PATH at all: any build step would fail.
#[test]
fn rerun_with_no_changes_skips_every_build() {
    let dir = temp_project(
        "fast-path",
        &[
            (
                "main.py",
                "import fast, mathx\nprint(fast.add(40, 2), mathx.base())\n",
            ),
            (
                "fast.rs",
                "mod helper;\npub fn add(a: i64, b: i64) -> i64 { helper::id(a) + b }\n",
            ),
            ("helper.rs", "pub fn id(x: i64) -> i64 { x }\n"),
            ("config.h", "#define BASE 7\n"),
            (
                "mathx.c",
                "#include <stdint.h>\n#include \"config.h\"\nint64_t base(void) { return BASE; }\n",
            ),
        ],
    );
    let python = python_path();
    let py = python.to_str().unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", py)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.replace("\r\n", "\n").starts_with("42 7\n"), "{text}");

    let empty = dir.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let no_tools = [("ANTWEFT_PYTHON", py), ("PATH", empty.to_str().unwrap())];
    let (code, text) = run_in(&dir, &["run", "main.py"], &no_tools);
    assert_eq!(code, Some(0), "the warm run needed a toolchain: {text}");
    assert_eq!(
        text.replace("\r\n", "\n"),
        "42 7\n",
        "a warm run prints only the program's output"
    );

    // Changes the fast path must notice: a file reached only through `mod`, and a header the
    // C file includes.
    std::fs::write(dir.join("helper.rs"), "pub fn id(x: i64) -> i64 { x + 1 }\n").unwrap();
    std::fs::write(dir.join("config.h"), "#define BASE 8\n").unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", py)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("43 8"), "both changes rebuilt: {text}");
}

// --- Fixes -------------------------------------------------

/// A writable buffer must not change while Rust holds it as `&[u8]`: calls taking a
/// `bytearray` keep the GIL, so no other Python thread can write to it during the call.
#[test]
fn writable_buffers_cant_change_during_a_call() {
    let rs = "pub fn changed(data: &[u8]) -> bool {\n\
              \x20   let first = unsafe { std::ptr::read_volatile(&data[0]) };\n\
              \x20   let start = std::time::Instant::now();\n\
              \x20   while start.elapsed().as_millis() < 5 {\n\
              \x20       if unsafe { std::ptr::read_volatile(&data[0]) } != first { return true; }\n\
              \x20   }\n\
              \x20   false\n\
              }\n";
    let py = "import sys, threading, fast\n\
              sys.setswitchinterval(0.0001)\n\
              buf = bytearray(1 << 20)\n\
              stop = False\n\
              def writer():\n\
              \x20   while not stop:\n\
              \x20       buf[0] = (buf[0] + 1) % 256\n\
              t = threading.Thread(target=writer)\n\
              t.start()\n\
              changed = sum(fast.changed(buf) for _ in range(40))\n\
              stop = True\n\
              t.join()\n\
              print('changed during a call:', changed)\n";
    let dir = temp_project("audit-bytearray", &[("main.py", py), ("fast.rs", rs)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("changed during a call: 0"), "{text}");
}

/// a call taking a callback releases the GIL, so the GIL can't keep a writable
/// buffer still: the call reads a private copy, while another thread writes the whole time.
#[test]
fn writable_buffers_stay_still_when_a_callback_releases_the_gil() {
    let rs = "pub fn changed(data: &[u8], f: impl Fn()) -> bool {\n\
              \x20   let first = unsafe { std::ptr::read_volatile(&data[0]) };\n\
              \x20   for _ in 0..200 {\n\
              \x20       f();\n\
              \x20       if unsafe { std::ptr::read_volatile(&data[0]) } != first { return true; }\n\
              \x20   }\n\
              \x20   false\n\
              }\n";
    let py = "import sys, threading, time, fast\n\
              sys.setswitchinterval(0.0001)\n\
              buf = bytearray(1 << 20)\n\
              stop = False\n\
              def writer():\n\
              \x20   while not stop:\n\
              \x20       buf[0] = (buf[0] + 1) % 256\n\
              t = threading.Thread(target=writer)\n\
              t.start()\n\
              changed = sum(fast.changed(buf, lambda: time.sleep(0)) for _ in range(20))\n\
              stop = True\n\
              t.join()\n\
              print('changed during a call:', changed)\n";
    let dir = temp_project("callback-bytearray", &[("main.py", py), ("fast.rs", rs)]);
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("changed during a call: 0"), "{text}");
}

#[test]
fn raw_identifiers_become_plain_python_names() {
    let dir = temp_project(
        "audit-raw",
        &[
            (
                "main.py",
                "import fast\nf = getattr(fast, 'type')\nprint(f(5), f(**{'in': 6}))\n",
            ),
            ("fast.rs", "pub fn r#type(r#in: i64) -> i64 { r#in }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("5 6"), "{text}");
}

#[test]
fn rustflags_from_the_environment_keep_paths_short() {
    let dir = temp_project(
        "audit-rustflags",
        &[
            (
                "main.py",
                "import fast\ntry:\n    fast.boom()\nexcept Exception as e:\n    print(e)\n",
            ),
            ("fast.rs", "pub fn boom() -> i64 { panic!(\"no\") }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("RUSTFLAGS", "-C debug-assertions")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("no (fast.rs:1)"),
        "the panic names fast.rs, not a full path: {text}"
    );
}

#[test]
fn reserved_and_hidden_modules_are_explained_by_run() {
    let dir = temp_project(
        "audit-names",
        &[
            (
                "main.py",
                "import json, fast\nprint(json.dumps([fast.add(1, 2)]))\n",
            ),
            ("json.rs", "pub fn x() {}\n"),
            ("fast.py", "def add(a, b):\n    return a + b\n"),
            ("fast.rs", "pub fn add(a: i64, b: i64) -> i64 { a * b }\n"),
            ("target.rs", "pub fn t() -> i64 { 1 }\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("[3]"), "the real json and fast.py: {text}");
    assert!(
        text.contains("antweft: note: json.rs: `json` is the name of a Python standard library module"),
        "{text}"
    );
    assert!(
        text.contains("antweft: note: fast.rs: fast.py is also `import fast`"),
        "{text}"
    );
    // `target.rs` builds next to cargo's own target folder without trouble.
    std::fs::write(dir.join("main.py"), "import target\nprint(target.t())\n").unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains('1'), "{text}");
}

#[test]
fn a_c_function_from_another_project_file_is_named() {
    let dir = temp_project(
        "audit-multifile",
        &[
            ("main.py", "import mathx\nprint(mathx.f())\n"),
            ("util.c", "int helper(int x) { return x; }\n"),
            ("mathx.c", "int helper(int);\nint f(void) { return helper(1); }\n"),
        ],
    );
    // Since this works: util.c becomes a shared library mathx.c links to.
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("1\n"), "{text}");
}

// ---, -----------------------------------------------------------

/// Finding 8: a Python without its C headers (Ubuntu without `python3-dev`) is the user's
/// setup to fix, not an Antweft bug, and `doctor` must not call the folder ready. A wrapper
/// script stands in for that Python: the real one, reporting an include folder with no Python.h.
#[cfg(unix)]
#[test]
fn missing_python_headers_are_reported_with_the_package_to_install() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_project(
        "noheaders",
        &[
            ("main.py", "import mathx\n"),
            ("mathx.c", "int one(void) { return 1; }\n"),
        ],
    );
    let real = python_path();
    let fake = dir.join("fake-python");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nif [ \"$1\" = -I ] && [ \"$2\" = -c ]; then\n  \
             '{}' \"$@\" | sed 's#\"include\": \"[^\"]*\"#\"include\": \"/nonexistent/include\"#'\n\
             else\n  exec '{}' \"$@\"\nfi\n",
            real.display(),
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = [("ANTWEFT_PYTHON", fake.to_str().unwrap())];

    let (code, text) = run_in(&dir, &["doctor"], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("✗ Python 3.") && text.contains("C headers aren't installed"),
        "{text}"
    );
    assert!(!text.contains("Everything this folder needs is ready"), "{text}");

    let (code, text) = run_in(&dir, &["run", "main.py"], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("there's no Python.h in /nonexistent/include"),
        "{text}"
    );
    assert!(
        !text.contains("bug in Antweft"),
        "a missing package isn't Antweft's bug: {text}"
    );
    if cfg!(target_os = "linux") {
        assert!(text.contains("python3-dev"), "{text}");
    }
}

// --- new types are found and shown; those not built yet are explained -----------

#[test]
fn m2_types_are_shown_by_check_and_run_builds_the_rest() {
    let dir = temp_project(
        "m2mix",
        &[
            (
                "fast.rs",
                "pub struct Point { pub x: f64, pub y: f64 }\npub enum Color { Red, Green = 5 }\n\
                 pub fn add(a: i64, b: i64) -> i64 { a + b }\n\
                 pub fn centroid(_points: &[Point]) -> Option<Point> { None }\n\
                 pub fn paint(c: Color) -> Color { c }\n\
                 pub struct Range { pub from: i64, pub to: i64 }\n\
                 pub fn span(r: Range) -> i64 { r.to - r.from }\n",
            ),
            (
                "geo.c",
                "#include <stddef.h>\ntypedef struct { double x, y; } Vec2;\n\
                 double total(const double *xs, size_t n) { return n ? xs[0] : 0; }\n\
                 int twice(int x) { return 2 * x; }\n",
            ),
            (
                "main.py",
                "import fast, geo\nprint(fast.add(40, 2), geo.twice(21), fast.paint(5).name, fast.centroid([]))\ntry:\n    fast.span\n\
                 except AttributeError as e:\n    print('AttributeError:', e)\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "✓ centroid(_points: list[Point]) -> Point | None",
        "· span(r: Range) -> int",
        "✓ paint(c: Color) -> Color",
        "record Point(x: float, y: float)   (fast.rs:1)",
        "enum Color: Red = 0, Green = 5   (fast.rs:2)",
        "✓ total(xs: list[float]) -> float",
        "5 functions ready, 0 skipped · 1 not built yet",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }

    let (code, text) = run_in(&dir, &["check", "--json"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let fast = v["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "fast")
        .unwrap();
    let centroid = fast["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "centroid")
        .unwrap();
    assert_eq!(centroid["params"][0]["ty"]["kind"], "list");
    assert_eq!(centroid["params"][0]["ty"]["borrowed"], true);
    assert_eq!(centroid["params"][0]["ty"]["item"]["kind"], "record");
    assert_eq!(centroid["params"][0]["ty"]["item"]["fields"][1]["name"], "y");
    assert_eq!(centroid["result"]["kind"], "option");

    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let text = text.replace("\r\n", "\n");
    assert!(
        text.contains("42 42 Green None\n"),
        "enums and records are built: {text}"
    );
    assert!(
        text.contains(
            "AttributeError: fast.span isn't available from Python: its record `Range` has a field named `from`, a Python keyword"
        ),
        "{text}"
    );
    assert!(text.contains("antweft: `fast.span` isn't built yet"), "{text}");
    assert!(!text.contains("fast.paint"), "{text}");
    assert!(!text.contains("geo.total"), "lists are built: {text}");
}

// --- lists don't leak ------------------------------------------------------------

/// About 1,000,000 calls passing and returning lists, buffers, options, enums, records and Go
/// values (error paths included) leave memory flat. The
/// script fails if RSS grows 5% (or 8 MiB) or tracemalloc grows 64 KiB; removing
/// `antweft: owned` from its C file makes it fail (+9 MiB), so it does catch leaks.
#[test]
fn lists_dont_leak() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gate/leaks");
    let dir = temp_project("leaks", &[]);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["lists.rs", "arrays.c", "gostuff.go", "main.py"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    // It runs with nothing else building or running alongside (see `MACHINE`), and with
    // glibc's per-thread pools capped, as the stress gate does. A real leak (no
    // `antweft: owned`) still fails.
    let _alone = MACHINE.write().unwrap_or_else(|e| e.into_inner());
    let (code, text) = run_alone_in(&dir, &["run", "main.py"], &[("MALLOC_ARENA_MAX", "2")]);
    assert_eq!(code, Some(0), "{text}");
    // The gate's own size, about 1,000,000 calls (the script's default): shorter runs mostly
    // measure allocator warm-up once Go shares the process.
    assert!(text.contains(" calls: RSS ") && text.contains("PASS"), "{text}");
}

// --- `antweft build` and the stubs --------------------------------------------

#[test]
fn build_writes_stubs_and_run_reuses_the_build() {
    let dir = temp_project(
        "build",
        &[
            (
                "fast.rs",
                "pub struct Point { pub x: f64, pub y: f64 }\n\
                 pub fn add(a: i64, b: i64) -> i64 { a + b }\n\
                 pub fn norm(p: &Point) -> f64 { p.x.hypot(p.y) }\n",
            ),
            (
                "main.py",
                "import fast\nprint(fast.add(40, 2), fast.norm(fast.Point(3, 4)))\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["build"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("Ready: import fast (type stubs in typings/)."),
        "{text}"
    );
    let stub = std::fs::read_to_string(dir.join("typings/fast.pyi")).unwrap();
    assert!(stub.starts_with("# Generated by Antweft from fast.rs."), "{stub}");
    assert!(
        stub.contains("@dataclass(frozen=True)\nclass Point:\n    x: float\n    y: float\n"),
        "{stub}"
    );
    assert!(stub.contains("def norm(p: Point) -> float:"), "{stub}");
    let ignore = std::fs::read_to_string(dir.join("typings/.gitignore")).unwrap();
    assert!(
        ignore.contains("/fast.pyi") && ignore.contains("/.gitignore"),
        "{ignore}"
    );

    // Nothing changed: up to date, and `run` starts Python without building.
    let (code, text) = run_in(&dir, &["build", "."], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Up to date: import fast"), "{text}");
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        text.replace("\r\n", "\n"),
        "42 5.0\n",
        "the fast path builds nothing"
    );

    // A user's own stub for a module is never replaced; a deleted module's stub is removed.
    std::fs::write(dir.join("other.c"), "int twice(int x) { return 2 * x; }\n").unwrap();
    std::fs::write(dir.join("typings/other.pyi"), "def twice(x: int) -> int: ...\n").unwrap();
    std::fs::remove_file(dir.join("fast.rs")).unwrap();
    let (code, text) = run_in(&dir, &["build"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        std::fs::read_to_string(dir.join("typings/other.pyi")).unwrap(),
        "def twice(x: int) -> int: ...\n"
    );
    assert!(
        !dir.join("typings/fast.pyi").exists(),
        "a deleted module's stub goes too"
    );

    // A failing build exits 1 with the usual report.
    std::fs::write(dir.join("broken.rs"), "pub fn f( -> i64 { 1 }\n").unwrap();
    let (code, text) = run_in(&dir, &["build"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("broken.rs"), "{text}");
}

// --- GIL annotations -----------------------------------------------------------

#[test]
fn check_shows_gil_annotations() {
    let dir = temp_project(
        "gilmarks",
        &[
            (
                "sim.rs",
                "// antweft: release-gil\npub fn simulate(steps: u64) -> u64 { steps }\n\
                 /// antweft: keep-gil\npub fn total(xs: &[f64]) -> f64 { xs.iter().sum() }\n\
                 pub fn count(s: &str) -> usize { s.len() }\n",
            ),
            (
                "fast.c",
                "/* antweft: release-gil */\nint twice(int x) { return 2 * x; }\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(0), "{text}");
    // Columns are padded to the longest signature, so match each line by its two ends.
    for (sig, gil) in [
        (
            "✓ simulate(steps: int) -> int",
            "releases the GIL (antweft: release-gil)",
        ),
        (
            "✓ total(xs: list[float]) -> float",
            "keeps the GIL (antweft: keep-gil)",
        ),
        ("✓ count(s: str) -> int", "releases the GIL from 16 KiB"),
        (
            "✓ twice(x: int) -> int",
            "releases the GIL (antweft: release-gil)",
        ),
    ] {
        assert!(
            text.lines()
                .any(|l| l.trim_start().starts_with(sig) && l.trim_end().ends_with(gil)),
            "missing {sig:?} ... {gil:?} in:\n{text}"
        );
    }
    let (code, text) = run_in(&dir, &["check", "--json"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("\"gil_mark\": \"release-gil\""), "{text}");
}

/// `venv/bin/antweft run main.py` without activating the venv uses that venv's Python, where the
/// user's packages are (found with a real PyTorch venv: the system Python had no torch).
#[test]
fn antweft_in_a_venv_uses_that_venvs_python() {
    let dir = temp_project("own-venv", &[("main.py", "print('hi')\n")]);
    let venv = dir.join("env");
    let made = Command::new(python_path())
        .args(["-m", "venv", "--without-pip"])
        .arg(&venv)
        .status()
        .unwrap();
    assert!(made.success());
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let exe = bin.join(if cfg!(windows) { "antweft.exe" } else { "antweft" });
    std::fs::copy(env!("CARGO_BIN_EXE_antweft"), &exe).unwrap();
    let doctor = |dir: &Path| {
        let out = Command::new(&exe)
            .arg("doctor")
            .current_dir(dir)
            .env_remove("VIRTUAL_ENV")
            .env_remove("ANTWEFT_PYTHON")
            .output()
            .unwrap();
        stdout(&out) + &stderr(&out)
    };
    let text = doctor(&dir);
    let want = bin.to_string_lossy().into_owned();
    assert!(
        text.contains(&want),
        "expected the venv's Python ({want}):\n{text}"
    );
    // A pipx (or `uv tool`) environment holds Antweft alone: not the user's Python.
    std::fs::write(venv.join("pipx_metadata.json"), "{}").unwrap();
    let text = doctor(&dir);
    assert!(!text.contains(&want), "a pipx environment was used:\n{text}");
}

#[test]
fn c_table_names_are_checked() {
    let dir = temp_project(
        "c-table-bad",
        &[
            ("main.py", "print(1)\n"),
            ("antweft.toml", "[c]\nlibraries = [\"-lz\"]\n"),
        ],
    );
    let (code, out) = run_in(&dir, &["run", "main.py"], &[]);
    assert_ne!(code, Some(0), "{out}");
    assert!(out.contains("`-lz` in [c] libraries isn't a name"), "{out}");
    assert!(out.contains("antweft.toml"), "{out}");
}
