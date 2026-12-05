//! Dependencies, the lockfile, SBOM, eject, the sanitizer, fuzzing, crate and module folders,
//! and C files calling each other.
mod common;
use common::*;
use std::path::Path;
use std::process::Command;

// --- Dependencies named in the files -------------------------------------------

const DATA_RS: &str = "//! JSON helpers.
//!
//! ```cargo
//! [dependencies]
//! serde = { version = \"1\", features = [\"derive\"] }
//! serde_json = \"1\"
//! helper = { path = \"helper\" }
//! ```

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Point { x: i64, y: i64 }

pub fn to_json(x: i64, y: i64) -> String {
    serde_json::to_string(&Point { x, y }).unwrap()
}

pub fn sum_json(text: &str) -> Result<i64, String> {
    let p: Point = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(p.x + p.y)
}

pub fn tripled(x: i64) -> i64 { helper::triple(x) }
";

#[test]
fn rust_files_name_their_dependencies_in_a_cargo_block() {
    if !network("rust_files_name_their_dependencies_in_a_cargo_block") {
        return;
    }
    let dir = temp_project(
        "rust-deps",
        &[
            ("data.rs", DATA_RS),
            (
                "helper/Cargo.toml",
                "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            ("helper/src/lib.rs", "pub fn triple(x: i64) -> i64 { x * 3 }\n"),
            (
                "main.py",
                "import data\nprint(data.to_json(1, 2), data.sum_json('{\"x\": 40, \"y\": 2}'), data.tripled(14))\n\
                 try:\n    data.sum_json('nope')\nexcept Exception as e:\n    print(type(e).__name__)\n",
            ),
        ],
    );
    let python = python_path();
    let py = python.to_str().unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", py)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.replace("\r\n", "\n")
            .contains("{\"x\":1,\"y\":2} 42 42\nNativeError\n"),
        "{text}"
    );
    // The helper crate folder is a module of its own too: `import helper` works.
    assert!(text.contains("Built data, helper"), "{text}");

    // A warm run needs no toolchain and no network.
    let empty = dir.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, text) = run_in(
        &dir,
        &["run", "main.py"],
        &[("ANTWEFT_PYTHON", py), ("PATH", empty.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "the warm run needed a toolchain: {text}");

    // A crate that doesn't exist: cargo's message, then Antweft's, naming the file.
    std::fs::write(
        dir.join("data.rs"),
        DATA_RS.replace("serde_json = ", "serde_jsonn = "),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", py)]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no matching package named `serde_jsonn`"), "{text}");
    assert!(text.contains("couldn't be resolved\n  where: data.rs"), "{text}");
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

#[test]
fn cargo_block_mistakes_point_at_the_line() {
    let cases = [
        // (what's wrong, the block's lines, expected message, expected line)
        ("bad TOML", "//! serde = 1\"", "isn't valid TOML", 3),
        (
            "another table",
            "//! serde = \"1\"\n//! [package]\n//! name = \"x\"",
            "not [package]",
            4,
        ),
        (
            "workspace",
            "//! serde = { workspace = true }",
            "`workspace = true`",
            2,
        ),
    ];
    for (i, (what, body, message, line)) in cases.iter().enumerate() {
        let rs = format!("//! ```cargo\n//! [dependencies]\n{body}\n//! ```\npub fn f() -> i64 {{ 1 }}\n");
        let dir = temp_project(
            &format!("cargo-block-{i}"),
            &[("bad.rs", &rs), ("main.py", "import bad\n")],
        );
        let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
        assert_eq!(code, Some(1), "{what}: {text}");
        assert!(text.contains(message), "{what}: {text}");
        assert!(text.contains(&format!("where: bad.rs:{line}")), "{what}: {text}");
    }
    let dir = temp_project(
        "cargo-block-open",
        &[
            (
                "bad.rs",
                "//! ```cargo\n//! [dependencies]\npub fn f() -> i64 { 1 }\n",
            ),
            ("main.py", "import bad\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("no closing ``` line") && text.contains("where: bad.rs:1"),
        "{text}"
    );
}

const IDS_GO: &str = "// antweft: require github.com/google/uuid v1.6.0
package ids

import \"github.com/google/uuid\"

func Version(s string) int {
\tu, err := uuid.Parse(s)
\tif err != nil {
\t\treturn -1
\t}
\treturn int(u.Version())
}
";

#[test]
fn go_files_require_modules() {
    if !network("go_files_require_modules") {
        return;
    }
    let main = "import ids\nprint(ids.Version('6ba7b810-9dad-11d1-80b4-00c04fd430c8'), ids.Version('x'))\n";
    let dir = temp_project("go-deps", &[("ids.go", IDS_GO), ("main.py", main)]);
    let python = python_path();
    let py = python.to_str().unwrap();
    let env = [("ANTWEFT_PYTHON", py)];
    let (code, text) = run_in(&dir, &["run", "main.py"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.replace("\r\n", "\n").starts_with("1 -1\n"), "{text}");

    // Go rewrites go.mod as it builds; that mustn't make every run rebuild.
    let (code, text) = run_in(&dir, &["run", "main.py"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        text.replace("\r\n", "\n"),
        "1 -1\n",
        "the second run rebuilt: {text}"
    );

    // An import no line requires still builds, with the line that pins it.
    std::fs::write(dir.join("ids.go"), IDS_GO.split_once('\n').unwrap().1).unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("ids.go imports `github.com/google/uuid`")
            && text.contains("// antweft: require github.com/google/uuid v"),
        "{text}"
    );

    // A version that doesn't exist names the user's file, not the hidden copy.
    std::fs::write(dir.join("ids.go"), IDS_GO.replace("v1.6.0", "v1.99.0")).unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("couldn't be found or downloaded\n  where: ids.go"),
        "{text}"
    );
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

#[test]
fn go_require_mistakes_are_clear() {
    let dir = temp_project(
        "go-require-conflict",
        &[
            ("ids.go", IDS_GO),
            (
                "more.go",
                "// antweft: require github.com/google/uuid v1.5.0\npackage more\n\nfunc One() int { return 1 }\n",
            ),
            ("main.py", "import more\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("required at two versions: v1.6.0 (ids.go:1) and v1.5.0 (more.go:1)"),
        "{text}"
    );

    std::fs::write(
        dir.join("more.go"),
        "// antweft: require github.com/google/uuid 1.5\npackage more\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("`1.5` isn't a Go module version") && text.contains("where: more.go:1"),
        "{text}"
    );
}

// --- antweft.lock ------------------------------------------------------------------

/// A project naming dependencies gets `antweft.lock`; after `antweft clean` the rebuild uses the
/// versions it records (even an older one); `--locked` refuses a missing lock or a different
/// toolchain.
#[test]
fn the_lockfile_pins_dependencies_and_toolchains() {
    if !network("the_lockfile_pins_dependencies_and_toolchains") {
        return;
    }
    let rs = "//! ```cargo\n//! [dependencies]\n//! itoa = \"1\"\n//! ```\n\
              pub fn fmt(x: i64) -> String { itoa::Buffer::new().format(x).to_string() }\n";
    let dir = temp_project(
        "lockfile",
        &[("n.rs", rs), ("main.py", "import n\nprint(n.fmt(-42))\n")],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let lock_path = dir.join("antweft.lock");
    let lock = std::fs::read_to_string(&lock_path).expect("antweft.lock written");
    assert!(
        lock.contains("name = \"itoa\"") && lock.contains("[toolchains]"),
        "{lock}"
    );

    // Pin an older itoa in the lock; a clean rebuild must use it.
    let start = lock.find("name = \"itoa\"").unwrap();
    let block_end = start + lock[start..].find("[[package]]").unwrap_or(lock.len() - start);
    let pinned = format!(
        "{}name = \"itoa\"\nversion = \"1.0.9\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
         checksum = \"af150ab688ff2122fcef229be89cb50dd66af9e01a4ff320cc137eecc9bacc38\"\n\n{}",
        &lock[..start],
        &lock[block_end..]
    );
    std::fs::write(&lock_path, &pinned).unwrap();
    assert_eq!(run_in(&dir, &["clean", "."], &[]).0, Some(0));
    let (code, text) = run_in(&dir, &["run", "--locked", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let cargo_lock = std::fs::read_to_string(dir.join(".antweft/rust/Cargo.lock")).unwrap();
    assert!(
        cargo_lock.contains("name = \"itoa\"\nversion = \"1.0.9\""),
        "{cargo_lock}"
    );
    assert_eq!(
        std::fs::read_to_string(&lock_path).unwrap(),
        pinned,
        "--locked never rewrites"
    );

    let wrong = pinned.replacen("[toolchains]\n", "[toolchains]\nrust = \"1.0.0\"\n", 1);
    let wrong = if wrong.matches("rust = ").count() > 1 {
        // The lock already had a rust line: replace it instead.
        let i = pinned.find("\nrust = \"").unwrap() + 1;
        let j = i + pinned[i..].find('\n').unwrap();
        format!("{}rust = \"1.0.0\"{}", &pinned[..i], &pinned[j..])
    } else {
        wrong
    };
    std::fs::write(&lock_path, wrong).unwrap();
    let (code, text) = run_in(&dir, &["run", "--locked", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("rust: locked 1.0.0, found"), "{text}");
    std::fs::remove_file(&lock_path).unwrap();
    let (code, text) = run_in(&dir, &["build", "--locked"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("--locked, but there's no antweft.lock"), "{text}");
}

/// A project with no dependencies gets no lockfile.
#[test]
fn no_dependencies_no_lockfile() {
    let dir = temp_project(
        "no-lock",
        &[
            ("fast.rs", "pub fn one() -> i64 { 1 }\n"),
            ("main.py", "import fast\nprint(fast.one())\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!dir.join("antweft.lock").exists());
}

// --- antweft sbom --------------------------------------------------------------------

/// `antweft sbom` builds, then writes a CycloneDX 1.5 BOM listing the sources and the built
/// modules with SHA-256 hashes, and the toolchains as excluded components.
#[test]
fn sbom_lists_sources_builds_and_toolchains() {
    let dir = temp_project(
        "sbom",
        &[
            ("fast.rs", "pub fn one() -> i64 { 1 }\n"),
            ("main.py", "import fast\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["sbom"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let bom: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("sbom.cdx.json")).unwrap()).unwrap();
    assert_eq!(bom["bomFormat"], "CycloneDX");
    assert_eq!(bom["specVersion"], "1.5");
    assert!(bom["serialNumber"].as_str().unwrap().starts_with("urn:uuid:"));
    let comps = bom["components"].as_array().unwrap();
    let find = |name: &str| {
        comps
            .iter()
            .find(|c| c["name"].as_str().is_some_and(|n| n.starts_with(name)))
    };
    let src = find("fast.rs").expect("the source file");
    assert_eq!(src["hashes"][0]["alg"], "SHA-256");
    assert_eq!(src["hashes"][0]["content"].as_str().unwrap().len(), 64);
    assert!(find("fast.").is_some_and(|c| c["properties"][0]["value"] == "built" || c["name"] == "fast.rs"));
    assert!(
        comps.iter().any(|c| c["properties"][0]["value"] == "built"),
        "{comps:?}"
    );
    let rust = find("rust").expect("the Rust toolchain");
    assert_eq!(rust["scope"], "excluded");
}

// --- antweft eject -------------------------------------------------------------------

/// `antweft eject` writes a standard package; `pip install` builds it with no Antweft binary
/// involved, and the program prints exactly what it printed under `antweft run`.
#[test]
fn ejected_projects_build_and_run_without_antweft() {
    if !network("ejected_projects_build_and_run_without_antweft") {
        return;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let dir = temp_project(
        "eject",
        &[(
            "main.py",
            "import fast, mathx, basics\nprint(fast.add(40, 2), basics.Add(1, 2), basics.Runes('h\u{e9}llo'))\n\
             try:\n    fast.add('x', 1)\nexcept TypeError as e:\n    print('TypeError', e)\n",
        )],
    );
    std::fs::copy(src.join("rust-add/fast.rs"), dir.join("fast.rs")).unwrap();
    std::fs::copy(src.join("c-add/mathx.c"), dir.join("mathx.c")).unwrap();
    std::fs::copy(src.join("go-basics/basics.go"), dir.join("basics.go")).unwrap();
    let (code, want) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{want}");
    let want = want
        .lines()
        .filter(|l| !l.starts_with("Built ") && !l.starts_with("Building "))
        .collect::<Vec<_>>()
        .join("\n");

    let out = dir.join("out");
    let (code, text) = run_in(&dir, &["eject", ".", "--out", out.to_str().unwrap()], &[]);
    assert_eq!(code, Some(0), "{text}");
    for f in [
        "pyproject.toml",
        "setup.py",
        "rust/Cargo.toml",
        "go/go.mod",
        "ext/fast.c",
        "src/fast.rs",
        "antweft/__init__.py",
    ] {
        assert!(out.join(f).is_file(), "{f} missing");
    }
    let venv = dir.join("venv-eject");
    let py = python_path();
    assert!(
        Command::new(&py)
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
    assert!(pip.status.success(), "{}", stderr(&pip));
    let run_dir = dir.join("elsewhere");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::copy(dir.join("main.py"), run_dir.join("main.py")).unwrap();
    let got = Command::new(bin.join("python"))
        .arg("main.py")
        .current_dir(&run_dir)
        .env("PYTHONIOENCODING", "utf-8")
        .output()
        .unwrap();
    assert!(got.status.success(), "{}", stderr(&got));
    assert_eq!(stdout(&got).trim_end(), want.trim_end());

    let (code, text) = run_in(&dir, &["eject", ".", "--out", out.to_str().unwrap()], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("already exists and isn't empty"), "{text}");
}

/// A project with a shared native core ejects too: a C file Rust calls, a C++ class, and a C
/// function calling an `@antweft.export` Python function. CMake builds the C and C++ libraries
/// from setup.py, and the installed package prints what `antweft run` printed. `--cmake` and
/// `--bazel` write their files.
#[test]
fn ejected_native_cores_build_and_run_without_antweft() {
    let _machine = shared_machine();
    let dir = temp_project(
        "eject-core",
        &[
            (
                "core.c",
                "#include <stdint.h>\nint64_t twice(int64_t x) { return 2 * x; }\n",
            ),
            (
                "use.rs",
                "unsafe extern \"C\" { fn twice(x: i64) -> i64; }\npub fn four() -> i64 { unsafe { twice(2) } }\n",
            ),
            (
                "shape.hpp",
                "#pragma once\n#include <cstdint>\nclass Square {\npublic:\n    explicit Square(double side);\n    double area() const;\nprivate:\n    double s_;\n};\n",
            ),
            (
                "shape.cpp",
                "#include \"shape.hpp\"\nSquare::Square(double side) : s_(side) {}\ndouble Square::area() const { return s_ * s_; }\n",
            ),
            (
                "ask.c",
                "#include <stdint.h>\nint64_t py_triple(int64_t x);\nint64_t ask(int64_t x) { return py_triple(x) + 1; }\n",
            ),
            (
                "main.py",
                "import antweft\n\n@antweft.export\ndef py_triple(x: int) -> int:\n    return 3 * x\n\n\
                 import use, shape, ask\nprint(use.four(), shape.Square(1.5).area(), ask.ask(5))\n",
            ),
        ],
    );
    let (code, want) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{want}");
    assert!(want.lines().any(|l| l == "4 2.25 16"), "{want}");
    let want = "4 2.25 16".to_string();
    let out = dir.join("out");
    let (code, text) = run_in(
        &dir,
        &["eject", ".", "--out", out.to_str().unwrap(), "--cmake", "--bazel"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let cmake = std::fs::read_to_string(out.join("CMakeLists.txt")).unwrap();
    for t in [
        "add_library(aw_antweft_exports SHARED ext/antweft_exports.c)",
        "add_library(aw_core SHARED src/core.c)",
        "add_library(aw_shape SHARED src/shape.cpp ext/shape.classes.cpp)",
        "target_link_libraries(aw_ask PRIVATE aw_antweft_exports)",
    ] {
        assert!(cmake.contains(t), "missing {t:?}: {cmake}");
    }
    let bazel = std::fs::read_to_string(out.join("BUILD.bazel")).unwrap();
    assert!(bazel.contains("name = \"libshape\""), "{bazel}");
    assert!(out.join("MODULE.bazel").is_file());
    assert!(
        std::fs::read_to_string(out.join("pyproject.toml"))
            .unwrap()
            .contains("cmake>=3.20")
    );

    let venv = dir.join("venv-eject");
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
    assert_eq!(stdout(&got).trim_end(), want);
}

// --- --sanitize address ------------------------------------------------------------

/// Under `--sanitize address`, a heap overflow in a C file is reported with its file and line
/// and the program stops; correct code runs as usual. Linux and Windows (clang for MSVC): macOS
/// needs a Python without the hardened runtime (python.org's has it), which the test machines
/// don't all have.
#[cfg(any(target_os = "linux", windows))]
#[test]
fn the_address_sanitizer_catches_a_c_overflow() {
    let c = "#include <stdint.h>\n#include <stdlib.h>\n\
             int64_t ok(int64_t n) { int64_t *a = malloc(n * sizeof *a); int64_t s = 0; for (int64_t i = 0; i < n; i++) { a[i] = i; s += a[i]; } free(a); return s; }\n\
             int64_t overflow(int64_t n) { int64_t *a = malloc(n * sizeof *a); for (int64_t i = 0; i <= n; i++) a[i] = i; int64_t s = a[0]; free(a); return s; }\n";
    let dir = temp_project(
        "asan",
        &[
            ("bad.c", c),
            (
                "main.py",
                "import bad, sys\nprint('ok', bad.ok(10), flush=True)\nbad.overflow(10)\nprint('not reached')\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "--sanitize", "address", "main.py"], &[]);
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains("ok 45"), "{text}");
    assert!(text.contains("AddressSanitizer: heap-buffer-overflow"), "{text}");
    assert!(text.contains("bad.c:4") && text.contains("in overflow"), "{text}");
    assert!(!text.contains("not reached"), "{text}");
}

/// A package is never built with a sanitizer.
#[test]
fn packages_refuse_the_sanitizer() {
    let dir = temp_project("asan-package", &[("fast.rs", "pub fn one() -> i64 { 1 }\n")]);
    let (code, text) = run_in(&dir, &["package", "--sanitize", "address"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("can't be built with --sanitize"), "{text}");
}

// --- fuzzing the converters --------------------------------------------------------

/// A short fuzz run (tests/gate/fuzz/fuzz.py) on one fixture per language: every call returns
/// or raises an exception Antweft documents. The long run, under ASan, is a separate gate.
#[test]
fn fuzzed_calls_return_or_raise_cleanly() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    for fx in ["rust-records", "c-records", "go-types"] {
        let dir = copy_fixture(&root.join("fixtures").join(fx), "fuzz");
        std::fs::copy(root.join("gate/fuzz/fuzz.py"), dir.join("fuzz.py")).unwrap();
        let (code, text) = run_in(&dir, &["build", "."], &[]);
        assert_eq!(code, Some(0), "{fx}: {text}");
        let (code, text) = run_in(&dir, &["run", "fuzz.py", "400", "3"], &[]);
        assert_eq!(code, Some(0), "{fx}: {text}");
        assert!(text.contains(", 0 failed"), "{fx}: {text}");
    }
}

// --- crate folders ---------------------------------------------------------------------

/// A folder with its own Cargo.toml is one module named after the folder, built from that
/// manifest (its package name, edition and `mod` files); errors in it are the user's. A binary
/// crate and a workspace folder get notes saying why they aren't modules.
#[test]
fn crate_folders_are_modules() {
    let dir = temp_project(
        "crate-folder",
        &[
            (
                "textkit/Cargo.toml",
                "[package]\nname = \"text-kit\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "textkit/src/lib.rs",
                "mod util;\n/// Words in the text.\npub fn words(text: &str) -> usize { util::split(text).len() }\n",
            ),
            (
                "textkit/src/util.rs",
                "pub fn split(t: &str) -> Vec<&str> { t.split_whitespace().collect() }\n",
            ),
            (
                "tool/Cargo.toml",
                "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            ("tool/src/main.rs", "fn main() {}\n"),
            ("ws/Cargo.toml", "[workspace]\nmembers = []\n"),
            (
                "main.py",
                "import textkit\nprint(textkit.words('a b  c'), textkit.words.__doc__.splitlines()[-1])\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("3 Words in the text.\n"), "{text}");
    assert!(text.contains("tool: has a Cargo.toml but no library"), "{text}");
    assert!(text.contains("ws: is a Cargo workspace"), "{text}");

    std::fs::write(
        dir.join("textkit/src/util.rs"),
        "pub fn split(t: &str) -> Vec<&str> { t.split_whitespace().collect::<i32>() }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("textkit/src/util.rs") || text.contains("textkit\\src\\util.rs"),
        "{text}"
    );
    assert!(
        text.contains("doesn't compile") && !text.contains("bug in Antweft"),
        "{text}"
    );
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

/// A crate folder exporting C functions (from its `src/` files, not only the root) is in the
/// shared native core like a single file: C calls it, Python calls both, and the ejected project
/// (setup.py) builds and runs the same.
#[test]
fn crate_folders_export_c_functions() {
    let _machine = shared_machine();
    let dir = temp_project(
        "crate-exports",
        &[
            (
                "fastmath/Cargo.toml",
                "[package]\nname = \"fast-math\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "fastmath/src/lib.rs",
                "mod ops;\npub use ops::fm_double;\n/// Squares it.\npub fn square(x: i64) -> i64 { x * x }\n",
            ),
            (
                "fastmath/src/ops.rs",
                "#[no_mangle]\npub extern \"C\" fn fm_double(x: i64) -> i64 { 2 * x }\n",
            ),
            (
                "user.c",
                "#include <stdint.h>\nint64_t fm_double(int64_t x);\nint64_t quad(int64_t x) { return fm_double(fm_double(x)); }\n",
            ),
            (
                "main.py",
                "import fastmath, user\nprint(fastmath.square(7), user.quad(5))\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.lines().any(|l| l == "49 20"), "{text}");

    let out = dir.join("out");
    let (code, text) = run_in(
        &dir,
        &["eject", ".", "--out", out.to_str().unwrap(), "--yes"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let venv = dir.join("venv-eject");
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
    assert_eq!(stdout(&got).trim_end(), "49 20");
}

/// A folder with its own go.mod is one module: its root package's files together, built from
/// its go.mod; each function's stub names its own file; an error in any of its files is the
/// user's; `package main` gets a note.
#[test]
fn go_module_folders_are_modules() {
    let dir = temp_project(
        "go-module-folder",
        &[
            ("ledger/go.mod", "module example.com/ledger\n\ngo 1.22\n"),
            (
                "ledger/account.go",
                "package ledger\n\n// Account holds a balance.\ntype Account struct{ total int64 }\n\n\
                 // NewAccount starts at zero.\nfunc NewAccount() *Account { return &Account{} }\n\n\
                 // Add adds and returns the total.\nfunc (a *Account) Add(x int64) int64 { a.total += x; return a.total }\n",
            ),
            (
                "ledger/util.go",
                "package ledger\n\n// Twice doubles.\nfunc Twice(x int64) int64 { return 2 * x }\n",
            ),
            ("ledger/util_test.go", "package ledger\n"),
            ("server/go.mod", "module example.com/server\n\ngo 1.22\n"),
            ("server/main.go", "package main\n\nfunc main() {}\n"),
            (
                "main.py",
                "import ledger\na = ledger.Account()\nprint(a.Add(5), a.Add(2), ledger.Twice(21))\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("5 7 42\n"), "{text}");
    assert!(text.contains("server: is a Go `package main` module"), "{text}");
    assert!(
        !text.contains("warning"),
        "no unpinned-import warning for the module folder: {text}"
    );
    let stub = std::fs::read_to_string(dir.join("typings/ledger.pyi")).unwrap();
    assert!(stub.contains("Defined in ledger/util.go:4"), "{stub}");

    std::fs::write(
        dir.join("ledger/util.go"),
        "package ledger\n\nfunc Twice(x int64) int64 { return \"x\" }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("`ledger/util.go` doesn't compile"), "{text}");
    assert!(names_a_hidden_path(&text).is_none(), "{text}");
}

/// In a module folder, a type, its constructor and its methods may be in different files: one
/// class, each method's stub naming its own file and line.
#[test]
fn go_methods_may_be_in_other_files() {
    let dir = temp_project(
        "go-split-class",
        &[
            ("shop/go.mod", "module example.com/shop\n\ngo 1.22\n"),
            (
                "shop/types.go",
                "package shop\n\n// Cart holds items.\ntype Cart struct{ items []Item }\n\n\
                 // Item is one line of a cart.\ntype Item struct {\n\tName  string\n\tPrice int64\n}\n",
            ),
            (
                "shop/new.go",
                "package shop\n\n// NewCart starts empty.\nfunc NewCart() *Cart { return &Cart{} }\n",
            ),
            (
                "shop/methods.go",
                "package shop\n\nimport \"strings\"\n\n// Add puts an item in.\nfunc (c *Cart) Add(it Item) { c.items = append(c.items, it) }\n\n\
                 // Total adds the prices.\nfunc (c *Cart) Total() int64 {\n\tvar t int64\n\tfor _, it := range c.items {\n\t\tt += it.Price\n\t}\n\treturn t\n}\n\n\
                 // Names lists the items.\nfunc (c *Cart) Names() string {\n\tn := []string{}\n\tfor _, it := range c.items {\n\t\tn = append(n, it.Name)\n\t}\n\treturn strings.Join(n, \",\")\n}\n",
            ),
            (
                "main.py",
                "import shop\nc = shop.Cart()\nc.Add(shop.Item(Name='tea', Price=3))\nc.Add(shop.Item(Name='jam', Price=4))\nprint(c.Total(), c.Names())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("7 tea,jam\n"), "{text}");
    let stub = std::fs::read_to_string(dir.join("typings/shop.pyi")).unwrap();
    assert!(stub.contains("Defined in shop/methods.go:6"), "{stub}");
    assert!(stub.contains("Defined in shop/types.go:4"), "{stub}");
    // A file of another package is named, with the one it disagrees with.
    std::fs::write(dir.join("shop/extra.go"), "package other\n").unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("`shop/extra.go` is package `other`"), "{text}");
}

// --- C files calling each other ------------------------------------------------------

/// A C file calling another's function links to it through the shared C core: one copy of the
/// called file's globals. A cycle is refused with what to do.
#[test]
fn c_files_call_each_other() {
    let dir = temp_project(
        "c-to-c",
        &[
            (
                "mathy.c",
                "#include <stdint.h>\nstatic int64_t calls;\nint64_t sq(int64_t x) { calls++; return x * x; }\nint64_t sq_calls(void) { return calls; }\n",
            ),
            (
                "stats.c",
                "#include <stdint.h>\nint64_t sq(int64_t x);\nint64_t sum_squares(int64_t n) { int64_t s = 0; for (int64_t i = 1; i <= n; i++) s += sq(i); return s; }\n",
            ),
            (
                "main.py",
                "import mathy, stats\nprint(stats.sum_squares(3), mathy.sq(4), mathy.sq_calls())\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.starts_with("14 16 4\n"),
        "one copy of mathy's counter: {text}"
    );

    std::fs::write(
        dir.join("mathy.c"),
        "#include <stdint.h>\nint64_t sum_squares(int64_t n);\nint64_t sq(int64_t x) { return x * x + 0 * sum_squares(0); }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("mathy.c and stats.c call each other's functions in a cycle"),
        "{text}"
    );
}

/// Audit: no references or buffers are lost on any path, errors included. Each
/// function is called 2,000 times per argument set; `sys.getallocatedblocks()` must not grow.
#[test]
fn no_path_leaks_references_or_buffers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    for fx in ["rust-records", "c-records", "go-maps"] {
        let dir = copy_fixture(&root.join("fixtures").join(fx), "leaks");
        for f in ["fuzz.py", "leakcheck.py"] {
            std::fs::copy(root.join("gate/fuzz").join(f), dir.join(f)).unwrap();
        }
        let (code, text) = run_in(&dir, &["build", "."], &[]);
        assert_eq!(code, Some(0), "{fx}: {text}");
        let (code, text) = run_in(&dir, &["run", "leakcheck.py", "3"], &[]);
        assert_eq!(code, Some(0), "{fx}: {text}");
        assert!(text.contains(", 0 leaking"), "{fx}: {text}");
    }
}

/// A C++ file needs a header for its `extern "C"` API; without one it gets a note, not a crash.
#[test]
fn cpp_without_a_header_gets_a_note() {
    let dir = temp_project(
        "cpp-no-header",
        &[
            ("lone.cpp", "extern \"C\" int one() { return 1; }\n"),
            ("main.py", "print('ok')\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["check"], &[]);
    assert!(
        text.contains("lone.cpp: is C++ with no header next to it"),
        "{code:?} {text}"
    );
}

/// `--sanitize undefined` stops a signed overflow with its line (Linux; see the ASan test).
#[cfg(target_os = "linux")]
#[test]
fn the_undefined_behaviour_sanitizer_catches_signed_overflow() {
    let dir = temp_project(
        "ubsan",
        &[
            (
                "ub.c",
                "#include <stdint.h>\nint32_t twice(int32_t x) { return x * 2; }\n",
            ),
            (
                "main.py",
                "import ub\nprint('ok', ub.twice(21), flush=True)\nub.twice(2147483647)\nprint('not reached')\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "--sanitize", "address,undefined", "main.py"], &[]);
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains("ok 42"), "{text}");
    assert!(
        text.contains("ub.c:2") && text.contains("signed integer overflow"),
        "{text}"
    );
    assert!(!text.contains("not reached"), "{text}");
}

// --- antweft.toml -----------------------------------------------------------------

const SETTINGS_RS: &str = "pub fn add(a: i64, b: i64) -> i64 { a + b }\n\
                           pub fn debug_dump(x: i64) -> i64 { x }\n\
                           pub fn total(xs: Vec<f64>) -> f64 { xs.iter().sum() }\n";

/// Every per-project setting wins over its default, and an environment variable wins over the
/// file.
#[test]
fn antweft_toml_overrides_the_defaults() {
    let dir = temp_project(
        "settings",
        &[
            (
                "main.py",
                "import fast\nprint(fast.add(2, 3), hasattr(fast, 'debug_dump'))\n",
            ),
            ("fast.rs", SETTINGS_RS),
            ("vendor/odd.c", "this isn't C at all\n"),
            (
                "antweft.toml",
                "exclude = [\"vendor/\"]\n\n[functions]\n\"fast.add\" = { gil = \"release\" }\n\
                 \"fast.debug_dump\" = { skip = true }\n\"fast.total\" = { gil = \"keep\" }\n",
            ),
        ],
    );
    // exclude: vendor/odd.c isn't scanned; skip and gil show in `check`.
    let out = antweft(&["check", dir.to_str().unwrap()]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}{}", stderr(&out));
    assert!(!text.contains("odd.c"), "{text}");
    assert!(
        text.contains("debug_dump") && text.contains("skipped in antweft.toml"),
        "{text}"
    );
    let out = antweft(&["check", "--json", dir.to_str().unwrap()]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let gil = |name: &str| {
        v["modules"][0]["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .map(|f| f["gil"].clone())
            .unwrap()
    };
    assert_eq!(gil("add"), "release");
    assert_eq!(gil("total"), "keep");
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("5 False"), "{text}");

    // python: the file's choice is used (here a Python that doesn't exist)...
    std::fs::write(
        dir.join("antweft.toml"),
        "python = \"no-such-dir/python3\"\nexclude = [\"vendor/\"]\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no-such-dir"), "{text}");
    // ...unless ANTWEFT_PYTHON says otherwise.
    let py = python_path();
    let (code, text) = run_in(
        &dir,
        &["run", "main.py"],
        &[("ANTWEFT_PYTHON", py.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "{text}");
}

/// `cpp-std` sets the standard for every C++ file; a file's own `// antweft: std` still wins.
#[test]
fn antweft_toml_sets_the_cpp_standard() {
    let dir = temp_project(
        "settings-cpp",
        &[
            (
                "main.py",
                "import ver, ver2\nprint(ver.cxx_version(), ver2.cxx_version2())\n",
            ),
            (
                "ver.hpp",
                "#ifdef __cplusplus\nextern \"C\" {\n#endif\nlong cxx_version(void);\n#ifdef __cplusplus\n}\n#endif\n",
            ),
            (
                "ver.cpp",
                "#include \"ver.hpp\"\nlong cxx_version(void) { return __cplusplus; }\n",
            ),
            (
                "ver2.hpp",
                "#ifdef __cplusplus\nextern \"C\" {\n#endif\nlong cxx_version2(void);\n#ifdef __cplusplus\n}\n#endif\n",
            ),
            (
                "ver2.cpp",
                "// antweft: std = c++20\n#include \"ver2.hpp\"\nlong cxx_version2(void) { return __cplusplus; }\n",
            ),
            ("antweft.toml", "cpp-std = \"c++17\"\n"),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("201703 202002"), "{text}");
}

/// A mistake in antweft.toml stops everything, naming the file and line.
#[test]
fn antweft_toml_mistakes_name_their_line() {
    let dir = temp_project(
        "settings-bad",
        &[
            ("main.py", "import fast\n"),
            ("fast.rs", SETTINGS_RS),
            (
                "antweft.toml",
                "# settings\ncc = \"zig\"\nwindows_toolchain = \"msvc\"\n",
            ),
        ],
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("antweft.toml:3"), "{text}");
    assert!(text.contains("windows_toolchain"), "{text}");
    std::fs::write(
        dir.join("antweft.toml"),
        "[functions]\n\"fast.ad\" = { skip = true }\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["check"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("`fast.ad`, but there's no such function"), "{text}");
}

// --- Python packages --------------------------------------------------------------

/// A one-module wheel built here, so installing it needs no network; returns its `file:` URL.
fn tiny_wheel(dir: &Path) -> String {
    let script = "import base64, hashlib, pathlib, sys, zipfile\n\
        out = pathlib.Path(sys.argv[1]) / 'tinypkg-1.0-py3-none-any.whl'\n\
        files = {'tinypkg/__init__.py': 'def greet():\\n    return \"hi from tinypkg\"\\n',\n\
                 'tinypkg-1.0.dist-info/METADATA': 'Metadata-Version: 2.1\\nName: tinypkg\\nVersion: 1.0\\n',\n\
                 'tinypkg-1.0.dist-info/WHEEL': 'Wheel-Version: 1.0\\nGenerator: test\\nRoot-Is-Purelib: true\\nTag: py3-none-any\\n'}\n\
        rec = []\n\
        with zipfile.ZipFile(out, 'w') as z:\n\
        \x20   for n, c in files.items():\n\
        \x20       z.writestr(n, c)\n\
        \x20       d = base64.urlsafe_b64encode(hashlib.sha256(c.encode()).digest()).rstrip(b'=').decode()\n\
        \x20       rec.append(f'{n},sha256={d},{len(c)}')\n\
        \x20   rec.append('tinypkg-1.0.dist-info/RECORD,,')\n\
        \x20   z.writestr('tinypkg-1.0.dist-info/RECORD', '\\n'.join(rec) + '\\n')\n\
        print(out.resolve().as_uri())\n";
    let out = Command::new(python_path())
        .args(["-c", script])
        .arg(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A script's PEP 723 dependencies are installed into .antweft/venv, which runs it; a warm run
/// installs nothing; the lock records the version, and `--locked` installs exactly that after
/// `antweft clean`.
#[test]
fn script_dependencies_are_installed_and_locked() {
    let dir = temp_project(
        "pydeps",
        &[("fast.rs", "pub fn add(a: i64, b: i64) -> i64 { a + b }\n")],
    );
    let url = tiny_wheel(&dir);
    std::fs::write(
        dir.join("main.py"),
        format!(
            "# /// script\n# dependencies = [\"tinypkg @ {url}\"]\n# ///\n\
             import fast, sys, tinypkg\nprint(tinypkg.greet(), fast.add(2, 3), '.antweft' in sys.prefix)\n"
        ),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Installing Python packages (tinypkg"), "{text}");
    assert!(text.contains("hi from tinypkg 5 True"), "{text}");
    let lock = std::fs::read_to_string(dir.join("antweft.lock")).unwrap();
    assert!(lock.contains("[python]") && lock.contains("tinypkg"), "{lock}");
    let (code, text) = run_in(&dir, &["sbom", "."], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(0), "{text}");
    let bom = std::fs::read_to_string(dir.join("sbom.cdx.json")).unwrap();
    assert!(
        bom.contains("pkg:pypi/tinypkg"),
        "the SBOM lists Python packages: {bom}"
    );
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        !text.contains("Installing"),
        "a warm run installs nothing: {text}"
    );
    // After `clean`, --locked installs the locked version; a new requirement needs a new lock.
    let (code, _) = run_in(&dir, &["clean", "."], &[]);
    assert_eq!(code, Some(0));
    let (code, text) = run_in(&dir, &["--locked", "run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("hi from tinypkg 5 True"), "{text}");
    let main = std::fs::read_to_string(dir.join("main.py")).unwrap();
    std::fs::write(
        dir.join("main.py"),
        main.replace("dependencies = [", "dependencies = [\"six\", "),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["--locked", "run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("antweft.lock doesn't record these Python packages"),
        "{text}"
    );
}

/// `[project] dependencies` in pyproject.toml work the same way; a broken `# /// script`
/// block is an error naming the script.
#[test]
fn pyproject_dependencies_are_installed() {
    let dir = temp_project(
        "pydeps-pyproject",
        &[("main.py", "import tinypkg\nprint(tinypkg.greet())\n")],
    );
    let url = tiny_wheel(&dir);
    std::fs::write(
        dir.join("pyproject.toml"),
        format!("[project]\nname = \"demo\"\nversion = \"0\"\ndependencies = [\"tinypkg @ {url}\"]\n"),
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[("ANTWEFT_PYTHON", "")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("hi from tinypkg"), "{text}");
    std::fs::write(
        dir.join("main.py"),
        "# /// script\n# dependencies = [\"x\"]\nimport tinypkg\n",
    )
    .unwrap();
    let (code, text) = run_in(&dir, &["run", "main.py"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no closing `# ///` line"), "{text}");
}

// --- System libraries in an ejected project ---------------------------------------

/// System libraries survive eject: a zlib file in the shared native core (another C file calls it,
/// so CMake builds it, through `antweft_syslibs`) and a plain module whose own `// antweft: link z`
/// reaches setup.py. Installed and run elsewhere, it prints what `antweft run` printed. With a real
/// pkg-config that knows zlib (Linux CI), the same through `pkg-config = ["zlib"]`.
#[test]
fn ejected_projects_keep_their_system_libraries() {
    if cfg!(windows) {
        return; // no zlib on Windows runners
    }
    let _machine = shared_machine();
    let crc = "#include <stdint.h>\n#include <string.h>\n#include <zlib.h>\n#include \"cfg.h\"\n\
               int64_t crc(const char *s) { return (int64_t)crc32(0, (const unsigned char *)s, (unsigned)strlen(s)) + BASE + EXTRA; }\n";
    let real_pkg_config = Command::new("pkg-config")
        .args(["--exists", "zlib"])
        .status()
        .is_ok_and(|s| s.success());
    let mut variants = vec![(
        "libraries",
        "[c]\ninclude-dirs = [\"inc\"]\nlibraries = [\"z\"]\ndefines = [\"EXTRA=1\"]\n",
    )];
    if real_pkg_config {
        variants.push((
            "pkg-config",
            "[c]\ninclude-dirs = [\"inc\"]\npkg-config = [\"zlib\"]\ndefines = [\"EXTRA=1\"]\n",
        ));
    }
    for (how, toml) in variants {
        let dir = temp_project(
            &format!("eject-syslibs-{how}"),
            &[
                ("crcz.c", crc),
                ("inc/cfg.h", "#define BASE 10\n"),
                (
                    "use.c",
                    "#include <stdint.h>\nint64_t crc(const char *s);\nint64_t crc_plus(const char *s) { return crc(s) + 100; }\n",
                ),
                (
                    "plain.c",
                    "// antweft: link z\n#include <zlib.h>\nint zmajor(void) { return ZLIB_VERNUM >> 12; }\nconst char *zver(void) { return zlibVersion(); }\n",
                ),
                (
                    "main.py",
                    "import zlib, crcz, use, plain\n\
                     print(use.crc_plus('hello') == zlib.crc32(b'hello') + 111, plain.zmajor() >= 1, bool(plain.zver()))\n",
                ),
                ("antweft.toml", toml),
            ],
        );
        let (code, native) = run_in(&dir, &["run", "main.py"], &[]);
        assert_eq!(code, Some(0), "{how}: {native}");
        assert!(native.lines().any(|l| l == "True True True"), "{how}: {native}");
        let out = dir.join("out");
        let (code, text) = run_in(
            &dir,
            &["eject", ".", "--out", out.to_str().unwrap(), "--bazel"],
            &[],
        );
        assert_eq!(code, Some(0), "{text}");
        let cmake = std::fs::read_to_string(out.join("CMakeLists.txt")).unwrap();
        assert!(cmake.contains("function(antweft_syslibs t)"), "{cmake}");
        assert!(cmake.contains("antweft_syslibs(aw_crcz PKG"), "{cmake}");
        assert!(cmake.contains("INCLUDE \"src/inc\""), "{cmake}");
        let setup = std::fs::read_to_string(out.join("setup.py")).unwrap();
        assert!(setup.contains("def sys_flags(module):"), "{setup}");
        let bazel = std::fs::read_to_string(out.join("BUILD.bazel")).unwrap();
        assert!(bazel.contains("\"-lz\""), "{bazel}");
        assert!(bazel.contains("\"-Isrc/inc\""), "{bazel}");

        let venv = dir.join("venv-eject");
        assert!(
            Command::new(python_path())
                .args(["-m", "venv"])
                .arg(&venv)
                .status()
                .unwrap()
                .success()
        );
        let bin = venv.join("bin");
        let pip = Command::new(bin.join("python"))
            .args(["-m", "pip", "install", "-q"])
            .arg(&out)
            .output()
            .unwrap();
        assert!(pip.status.success(), "{how}: {}{}", stdout(&pip), stderr(&pip));
        let run_dir = dir.join("elsewhere");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::copy(dir.join("main.py"), run_dir.join("main.py")).unwrap();
        let got = Command::new(bin.join("python"))
            .arg("main.py")
            .current_dir(&run_dir)
            .output()
            .unwrap();
        assert!(got.status.success(), "{how}: {}", stderr(&got));
        assert_eq!(stdout(&got).trim_end(), "True True True", "{how}");
    }
}

/// Library folders survive eject: a C++ library (in the shared native core, so CMake builds it
/// from every source with its classes) beside a C library, and a C library alone (a plain
/// setuptools extension). Installed and run elsewhere, each prints what `antweft run` printed.
#[test]
fn ejected_library_folders_build_and_run() {
    let _machine = shared_machine();
    let clib: &[(&str, &str)] = &[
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
    ];
    let vision: &[(&str, &str)] = &[
        (
            "vision/include/vision/vision.hpp",
            "#pragma once\n#include <cstdint>\nextern \"C\" {\nint64_t vision_scale(int64_t x);\n}\n\
             class Box {\npublic:\n    Box(double w, double h);\n    double area() const;\nprivate:\n    double w_, h_;\n};\n",
        ),
        (
            "vision/src/box.cpp",
            "#include \"vision/vision.hpp\"\nBox::Box(double w, double h) : w_(w), h_(h) {}\ndouble Box::area() const { return w_ * h_; }\n",
        ),
        (
            "vision/src/scale.cpp",
            "#include \"vision/vision.hpp\"\nextern \"C\" int64_t vision_scale(int64_t x) { return 3 * x; }\n",
        ),
    ];
    let both_main = "import vision, clib\nprint(vision.Box(2.0, 3.0).area(), vision.vision_scale(7), clib.add3(1, 2, 3), clib.mul2(4, 5))\n";
    let c_main = "import clib\nprint(clib.add3(1, 2, 3), clib.mul2(4, 5))\n";
    let mut both: Vec<(&str, &str)> = clib.iter().chain(vision).copied().collect();
    both.push(("main.py", both_main));
    let mut c_only: Vec<(&str, &str)> = clib.to_vec();
    c_only.push(("main.py", c_main));
    for (name, files, want) in [
        ("eject-libs-core", both, "6.0 21 6 20"),
        ("eject-libs-c", c_only, "6 20"),
    ] {
        let dir = temp_project(name, &files);
        let (code, native) = run_in(&dir, &["run", "main.py"], &[]);
        assert_eq!(code, Some(0), "{name}: {native}");
        assert!(native.lines().any(|l| l == want), "{name}: {native}");
        let out = dir.join("out");
        let (code, text) = run_in(
            &dir,
            &["eject", ".", "--out", out.to_str().unwrap(), "--bazel"],
            &[],
        );
        assert_eq!(code, Some(0), "{name}: {text}");
        let bazel = std::fs::read_to_string(out.join("BUILD.bazel")).unwrap();
        assert!(bazel.contains("\"src/clib/src/mul.c\""), "{bazel}");
        assert!(bazel.contains("\"src/clib/include\""), "{bazel}");
        let venv = dir.join("venv-eject");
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
        assert!(pip.status.success(), "{name}: {}{}", stdout(&pip), stderr(&pip));
        let run_dir = dir.join("elsewhere");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::copy(dir.join("main.py"), run_dir.join("main.py")).unwrap();
        let got = Command::new(bin.join("python"))
            .arg("main.py")
            .current_dir(&run_dir)
            .output()
            .unwrap();
        assert!(got.status.success(), "{name}: {}", stderr(&got));
        assert_eq!(stdout(&got).trim_end(), want, "{name}");
    }
}
