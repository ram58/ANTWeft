//! `antweft doctor`: check every toolchain this folder needs and print the exact fix for anything
//! missing. With consent (`--yes`, or answering the question), it downloads zig and warms zig's
//! Windows C runtime, so the first `antweft run` is fast.

use crate::VERSION;
use crate::report::Report;
use antweft_build::toolchain::{self, CCompiler, Windows};
use antweft_build::{BuildError, Fix, python, zig};
use antweft_core::{Lang, project};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, ExitCode};

/// What this folder needs.
struct Needs {
    rust: bool,
    c_compiler: bool,
    go: bool,
}

fn needs(root: &Path) -> Needs {
    let files = project::discover(root).map(|d| d.files).unwrap_or_default();
    Needs {
        rust: files.iter().any(|f| f.lang == Lang::Rust),
        // The Python module is C, so any .rs, .c or .go file needs a C compiler (cgo too).
        c_compiler: !files.is_empty(),
        go: files.iter().any(|f| f.lang == Lang::Go),
    }
}

pub fn run(path: &Path, yes: bool) -> ExitCode {
    let root = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if !root.is_dir() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no folder at `{}`", project::display(path)),
                location: "antweft doctor".into(),
                next: "run it from your project folder, or pass that folder".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let need = needs(&root);
    println!("antweft {VERSION}");
    println!(
        "Checking what {} needs{}.\n",
        project::display(&root),
        match (need.rust, need.go, need.c_compiler) {
            (true, true, _) => " for its Rust, Go and C files",
            (true, false, _) => " for its Rust and C files",
            (false, true, _) => " for its Go files (and the C compiler they need)",
            (false, false, true) => " for its C files",
            (false, false, false) => " (no .rs, .c or .go files yet, so nothing is required)",
        }
    );
    let mut problems = 0;
    let mut row = |ok: Option<bool>, what: String, fix: Option<String>| {
        let mark = match ok {
            Some(true) => "✓",
            Some(false) => "✗",
            None => "·",
        };
        println!("  {mark} {what}");
        if let Some(f) = fix {
            println!("      fix: {f}");
        }
        if ok == Some(false) {
            problems += 1;
        }
    };

    // Python runs the program; it's always needed.
    let py = python::find(&root);
    match &py {
        Ok(p) => {
            row(Some(true), p.describe(), None);
            // Its C headers: every module Antweft builds includes Python.h.
            if let Err(e) = p.headers() {
                if need.c_compiler {
                    row(Some(false), e.what, Some(e.next));
                } else {
                    row(
                        None,
                        format!("{} (needed once there are .rs or .c files)", e.what),
                        Some(e.next),
                    );
                }
            }
        }
        Err(e) => row(Some(false), format!("Python: {}", e.what), Some(e.next.clone())),
    }

    // Rust, for .rs files.
    match toolchain::rust() {
        Ok((host, version)) => {
            row(Some(true), format!("{version} ({host})"), None);
            if cfg!(windows) && need.rust {
                let target = match toolchain::pick_windows() {
                    Ok(Windows::Gnullvm) => "x86_64-pc-windows-gnullvm",
                    _ => "x86_64-pc-windows-msvc",
                };
                if let Err(e) = toolchain::require_rust_target(target) {
                    row(Some(false), e.what, Some(e.next));
                }
            }
        }
        Err(e) if need.rust => row(Some(false), format!("Rust: {}", e.what), Some(e.next)),
        Err(_) => row(
            None,
            "Rust: not installed (only needed for .rs files)".into(),
            None,
        ),
    }

    // The C compiler: for the Python module itself, and for .c files.
    let mut cc = toolchain::c_compiler(py.as_ref().ok());
    if let Err(e) = &cc
        && e.fix == Some(Fix::DownloadZig)
        && let Ok(p) = &py
        && (yes || (need.c_compiler && ask_download()))
    {
        let mut log = |m: &str| println!("  … {m}");
        match zig::download(p, &mut log) {
            Ok(_) => cc = toolchain::c_compiler(Some(p)),
            Err(e) => row(Some(false), e.what.clone(), Some(e.next.clone())),
        }
    }
    match &cc {
        Ok((compiler, windows)) => {
            row(Some(true), format!("C compiler: {}", describe_cc(compiler)), None);
            if let Some(w) = windows {
                let why = match w {
                    Windows::Msvc if toolchain::visual_studio_found() => {
                        "msvc (Visual Studio or Build Tools found)"
                    }
                    Windows::Msvc => "msvc (chosen by ANTWEFT_WINDOWS_TOOLCHAIN)",
                    Windows::Gnullvm => "gnullvm (no Visual Studio needed)",
                };
                row(None, format!("Windows toolchain: {why}"), None);
                if *w == Windows::Gnullvm {
                    // R1c: the msvc path's one-off setup is ~7 s instead of 1-4 minutes.
                    println!(
                        "      tip: installing Build Tools for Visual Studio (\"Desktop development with C++\") \
                         makes first builds much faster: https://visualstudio.microsoft.com/visual-cpp-build-tools/"
                    );
                }
                if *w == Windows::Gnullvm
                    && let CCompiler::Zig { command, .. } = compiler
                {
                    if zig::mingw_ready(command) {
                        row(Some(true), "zig's Windows C runtime is built".into(), None);
                    } else {
                        println!("  … zig is building its Windows C runtime (1 to 4 minutes, once per PC)");
                        match zig::warm_mingw(command) {
                            Ok(()) => row(Some(true), "zig's Windows C runtime is built".into(), None),
                            Err(e) => row(Some(false), e.what, Some(e.next)),
                        }
                    }
                }
            }
        }
        Err(e) if need.c_compiler => row(Some(false), e.what.clone(), Some(e.next.clone())),
        Err(e) => row(
            None,
            format!("{} (needed once there are .rs or .c files)", e.what),
            Some(e.next.clone()),
        ),
    }

    match antweft_build::go::find_go() {
        Ok((go, version)) => row(Some(true), format!("Go {version} ({})", go.display()), None),
        Err(e) if need.go => row(Some(false), e.what, Some(e.next)),
        Err(e) => row(
            None,
            format!("{} (needed once there are .go files)", e.what),
            Some(e.next),
        ),
    }

    println!();
    if problems == 0 {
        println!("Everything this folder needs is ready.");
        ExitCode::SUCCESS
    } else {
        println!(
            "{problems} {} to fix; each line above says how.",
            if problems == 1 { "thing" } else { "things" }
        );
        ExitCode::FAILURE
    }
}

fn describe_cc(cc: &CCompiler) -> String {
    let version = match cc {
        CCompiler::Zig { command, .. } => {
            first_line(command.iter().map(String::as_str).chain(["version"]).collect())
        }
        CCompiler::System { command, .. } => first_line(vec![command.as_str(), "--version"]),
    };
    match version {
        Some(v) => format!("{}, {v}", cc.describe()),
        None => cc.describe(),
    }
}

fn first_line(cmd: Vec<&str>) -> Option<String> {
    let out = Command::new(cmd[0]).args(&cmd[1..]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(|l| l.trim().to_string())
}

/// Ask before downloading zig, when someone is there to answer.
pub fn ask_download() -> bool {
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!(
        "Antweft needs zig to compile C here. Download zig {} ({}) into Antweft's cache? [y/N] ",
        zig::ZIG_VERSION,
        zig::ZIG_DOWNLOAD
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Ask before downloading wasmtime for a Wasm build, as for zig.
pub fn ask_wasmtime() -> bool {
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!(
        "Wasm builds need the `wasmtime` Python package. Download wasmtime {} into Antweft's cache? [y/N] ",
        antweft_build::wasm::WASMTIME_VERSION
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What `offer_fix` did.
pub enum Fixed {
    /// The fix worked: try again.
    Retry,
    /// No fix applies, or the user said no: report the original error.
    No,
    /// The fix failed and its own error is already printed: stop there.
    Failed,
}

/// For `antweft run`: apply a fix the user agreed to, then say what to do next.
pub fn offer_fix(e: &BuildError, py: &python::Python, yes: bool) -> Fixed {
    let asked = match e.fix {
        Some(Fix::DownloadZig) => yes || ask_download(),
        Some(Fix::DownloadWasmtime) => yes || ask_wasmtime(),
        None => false,
    };
    if !asked {
        return Fixed::No;
    }
    let mut log = |m: &str| eprintln!("{m}");
    let done = match e.fix {
        Some(Fix::DownloadWasmtime) => antweft_build::wasm::download_wasmtime(py, &mut log).map(|_| ()),
        _ => zig::download(py, &mut log).map(|_| ()),
    };
    match done {
        Ok(_) => Fixed::Retry,
        Err(err) => {
            if let Some(d) = &err.details {
                eprintln!("{}\n", d.trim_end());
            }
            eprintln!(
                "{}",
                Report {
                    what: err.what,
                    location: err.location,
                    next: err.next,
                }
            );
            Fixed::Failed
        }
    }
}

/// `antweft clean`: delete the hidden folder.
pub fn clean(path: &Path) -> ExitCode {
    let root = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    let hidden = root.join(".antweft");
    if !hidden.is_dir() {
        let place = match project::display(root).as_str() {
            "." | "" => "here".to_string(),
            other => format!("in {other}"),
        };
        println!("Nothing to clean: there's no .antweft/ folder {place}.");
        return ExitCode::SUCCESS;
    }
    let bytes = zig::folder_size(&hidden);
    let size = if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    };
    match std::fs::remove_dir_all(&hidden) {
        Ok(()) => {
            println!("Removed .antweft/ ({size}). The next `antweft run` rebuilds everything.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "{}",
                Report {
                    what: format!("couldn't remove .antweft/: {e}"),
                    location: project::display(root),
                    next: "close programs that may be using its files (e.g. a running Python), then run this again"
                        .into(),
                }
            );
            ExitCode::FAILURE
        }
    }
}
