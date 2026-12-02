//! Helpers every CLI test binary shares: running `antweft`, temporary projects, fixtures,
//! and the lock that gives the memory gate the machine to itself.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn antweft(args: &[&str]) -> Output {
    let _machine = shared_machine();
    Command::new(env!("CARGO_BIN_EXE_antweft"))
        .args(args)
        .output()
        .expect("failed to start antweft")
}

// Windows' `\r\n` becomes `\n`, so expected output is written once.
pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

pub fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n")
}

pub fn fixtures() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .expect("tests/fixtures exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// Copy a fixture into its own temporary folder, so tests running in parallel never share a
/// `.antweft/` folder.
pub fn copy_fixture(dir: &Path, tag: &str) -> PathBuf {
    let name = dir.file_name().unwrap().to_string_lossy();
    let dest = test_root().join(format!("{}-fixture-{tag}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).unwrap();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), dest.join(e.file_name())).unwrap();
        }
    }
    dest
}

/// Builds and runs share the machine; the memory gate needs it alone (with 60
/// builds alongside, RSS drifted past its limit with no leak, on Linux and macOS). Every run
/// holds this shared; `lists_dont_leak` holds it exclusively.
pub static MACHINE: std::sync::RwLock<()> = std::sync::RwLock::new(());

pub fn shared_machine() -> std::sync::RwLockReadGuard<'static, ()> {
    MACHINE.read().unwrap_or_else(|e| e.into_inner())
}

pub fn run_fixtures(tag: &str, env: &[(&str, &str)]) {
    let dirs = fixtures();
    assert!(!dirs.is_empty());
    for fixture in dirs {
        let _machine = shared_machine();
        let dir = copy_fixture(&fixture, tag);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_antweft"));
        cmd.args(["run", "main.py"]).current_dir(&dir);
        // Fixtures print non-ASCII text; Windows Python writes cp1252 to a pipe unless told
        // otherwise. (`antweft run` itself leaves this alone, so programs behave as with
        // `python main.py`.)
        cmd.env("PYTHONIOENCODING", "utf-8");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        let expected = std::fs::read_to_string(fixture.join("expected_stdout.txt"))
            .unwrap()
            .replace("\r\n", "\n");
        assert!(out.status.success(), "{fixture:?}: {}", stderr(&out));
        // Python on Windows prints \r\n.
        assert_eq!(stdout(&out).replace("\r\n", "\n"), expected, "{fixture:?}");

        // A second run builds nothing and prints nothing extra.
        let again = cmd.output().unwrap();
        assert!(again.status.success());
        assert_eq!(stdout(&again).replace("\r\n", "\n"), expected, "{fixture:?}");
        assert!(
            !stderr(&again).contains("Built "),
            "rebuilt on a warm run: {}",
            stderr(&again)
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Where the tests' projects go: `<temp>/antweft-tests/<pid>-<name>`. Each project builds its
/// own Rust target, so they're big; the first call removes other runs' folders more than an hour
/// old (they once filled 41 GB of a disk), keeping a concurrent run's and the
/// last run's for looking at.
pub fn test_root() -> PathBuf {
    static CLEAN: std::sync::Once = std::sync::Once::new();
    let root = std::env::temp_dir().join("antweft-tests");
    CLEAN.call_once(|| {
        let me = format!("{}-", std::process::id());
        let hour = std::time::Duration::from_secs(3600);
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > hour);
            if old && !e.file_name().to_string_lossy().starts_with(&me) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    });
    root
}

pub fn temp_project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = test_root().join(format!("{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

/// Tests that crash a Python process on purpose run in CI, or with `ANTWEFT_TEST_CRASHES=1`:
/// on a developer's Mac every crash opens macOS's "Python quit unexpectedly" dialog.
pub fn crash_tests_enabled() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("ANTWEFT_TEST_CRASHES").is_some()
}

/// Run `antweft <args>` in `dir`; returns (exit code, stdout + stderr).
pub fn run_in(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
    let _machine = shared_machine();
    run_alone_in(dir, args, env)
}

/// `run_in` without taking the machine: for a test that already holds it exclusively.
pub fn run_alone_in(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_antweft"));
    cmd.args(args).current_dir(dir).env("PYTHONIOENCODING", "utf-8");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let text = format!("{}{}", stdout(&out), stderr(&out));
    // Antweft keeps the details of its own bugs out of the message. Printed here, a failing
    // test shows them (the test harness shows a test's output only when it fails).
    if text.contains("this is a bug in Antweft")
        && let Ok(details) = std::fs::read_to_string(dir.join(".antweft").join("last-bug.txt"))
    {
        eprintln!("--- saved bug details ---\n{details}");
    }
    (out.status.code(), text)
}

/// A path inside the hidden folder, e.g. `.antweft/build/x.c`. Naming the folder itself
/// ("delete .antweft/ and ...") is fine.
pub fn names_a_hidden_path(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest.find(".antweft") {
        let after = &rest[i + ".antweft".len()..];
        let mut chars = after.chars();
        if matches!(chars.next(), Some('/' | '\\')) && chars.next().is_some_and(|c| !c.is_whitespace()) {
            let line_start = text[..text.len() - rest.len() + i]
                .rfind('\n')
                .map_or(0, |n| n + 1);
            let line_end = text[line_start..]
                .find('\n')
                .map_or(text.len(), |n| line_start + n);
            return Some(text[line_start..line_end].to_string());
        }
        rest = after;
    }
    None
}

/// The Python the tests run with, as an absolute path (so PATH can be emptied).
pub fn python_path() -> PathBuf {
    let names: &[&str] = if cfg!(windows) {
        &["python.exe"]
    } else {
        &["python3", "python"]
    };
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        for n in names {
            let p = dir.join(n);
            if p.is_file() {
                return p;
            }
        }
    }
    panic!("no Python on PATH");
}

/// The project's wheel in `dist` (not Antweft's runtime wheel beside it).
pub fn project_wheel(dist: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dist)
        .ok()?
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.extension().is_some_and(|e| e == "whl")
                && !p
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("antweft_runtime-")
        })
}

/// Can this machine reach crates.io and the Go module proxy? Tests that fetch dependencies
/// need them; without them (or with `ANTWEFT_TEST_OFFLINE` set) they're skipped, and say so.
pub fn network(test: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let reachable = std::env::var_os("ANTWEFT_TEST_OFFLINE").is_none()
        && ["index.crates.io:443", "proxy.golang.org:443"]
            .iter()
            .all(|host| {
                host.to_socket_addrs()
                    .ok()
                    .and_then(|mut a| a.next())
                    .is_some_and(|addr| {
                        TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(5)).is_ok()
                    })
            });
    if !reachable {
        eprintln!("skipped {test}: needs the network (crates.io and proxy.golang.org)");
    }
    reachable
}
