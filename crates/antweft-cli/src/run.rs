//! `antweft run main.py`: scan the folder, build what changed, then run the program with the
//! built modules importable. `antweft build` is the same without running anything.

use crate::check;
use crate::doctor::Fixed;
use crate::report::Report;
use antweft_build::{BuildError, python, state, toolchain};
use antweft_core::{Lang, project};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub fn run(file: &Path, args: &[String], yes: bool, wasm: bool) -> ExitCode {
    if !file.is_file() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no file at `{}`", project::display(file)),
                location: "antweft run".into(),
                next: "pass the Python file to run, e.g. `antweft run main.py`".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // `absolute`, not `canonicalize`: on Windows the latter gives `\\?\` paths that compilers
    // and error messages handle badly.
    let root = std::path::absolute(parent).unwrap_or_else(|_| parent.to_path_buf());
    if let Err(code) = python_packages(&root, Some(file)) {
        return code;
    }
    let prepared = if wasm {
        prepare_wasm(&root, yes)
    } else {
        prepare(&root, yes, false)
    };
    match prepared {
        Ok(p) => exec_python(&p.python, file, args, p.py_dir.as_deref(), p.wasmtime.as_deref()),
        Err(code) => code,
    }
}

/// The Python packages the script (PEP 723) or pyproject.toml names, installed into
/// `.antweft/venv`, whose Python then runs everything. Nothing happens when none are named.
fn python_packages(root: &Path, script: Option<&Path>) -> Result<(), ExitCode> {
    let reqs = match antweft_build::pydeps::requirements(root, script) {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(()),
        Err(e) => return Err(fail(root, &e)),
    };
    // The environment is made from the Python that would run otherwise. `locate` is enough to
    // name it (and cheap on a warm run); `find` only to explain why there's none.
    let base = match python::locate(root) {
        Some(p) => p,
        None => match python::find(root) {
            Ok(py) => py.executable,
            Err(e) => return Err(fail(root, &e)),
        },
    };
    let mut log = |s: &str| eprintln!("{s}");
    match antweft_build::pydeps::prepare(root, &base, &reqs, &mut log) {
        Ok(_) => Ok(()),
        Err(e) => Err(fail(root, &e)),
    }
}

/// `antweft build [folder]`: everything `run` does before starting Python.
pub fn build(path: &Path, yes: bool, wasm: bool) -> ExitCode {
    let folder = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if !folder.is_dir() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no folder at `{}`", project::display(folder)),
                location: "antweft build".into(),
                next: "pass the project folder, e.g. `antweft build .`".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let root = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    if let Err(code) = python_packages(&root, None) {
        return code;
    }
    let p = match if wasm {
        prepare_wasm(&root, yes)
    } else {
        prepare(&root, yes, false)
    } {
        Ok(p) => p,
        Err(code) => return code,
    };
    let shown = project::display(&root);
    let shown = if shown.is_empty() { ".".to_string() } else { shown };
    if p.modules.is_empty() {
        eprintln!("Nothing to build: there are no .rs or .c files in {shown}.");
    } else {
        let imports: Vec<String> = p.modules.iter().map(|m| format!("import {m}")).collect();
        let state = if p.fresh { "Up to date" } else { "Ready" };
        eprintln!("{state}: {} (type stubs in typings/).", imports.join(", "));
    }
    ExitCode::SUCCESS
}

/// `prepare` for a Wasm build: every Rust file as a Wasm component with a Python module of
/// the same name. Nothing is recorded as fresh: cargo itself skips unchanged work.
pub(crate) fn prepare_wasm(root: &Path, yes: bool) -> Result<Prepared, ExitCode> {
    let py = match python::find(root) {
        Ok(py) => py,
        Err(e) => return Err(fail(root, &e)),
    };
    let wasmtime = match antweft_build::wasm::wasmtime_found(&py) {
        Some(w) => w,
        None => {
            let e = antweft_build::wasm::wasmtime_missing();
            match crate::doctor::offer_fix(&e, &py, yes) {
                Fixed::Retry => antweft_build::wasm::wasmtime_found(&py).flatten(),
                Fixed::No => return Err(fail(root, &e)),
                Fixed::Failed => return Err(ExitCode::FAILURE),
            }
        }
    };
    // C files are scanned with the C compiler, and compiled for Wasm by zig.
    let cc = || toolchain::c_compiler(Some(&py)).map(|(cc, _)| cc);
    let scanned = match check::scan(root, &cc) {
        Ok(s) => s,
        Err(report) => {
            eprintln!("{report}");
            return Err(ExitCode::FAILURE);
        }
    };
    if !scanned.errors.is_empty() {
        for e in &scanned.errors {
            check::print_parse_error(e);
        }
        return Err(ExitCode::FAILURE);
    }
    if let Some(p) = scanned.pending.first() {
        let shown = project::display(&p.path);
        return Err(fail(
            root,
            &BuildError::new(
                format!("`{shown}` can't be built for Wasm: {}", p.reason),
                shown,
                "run without `--wasm`",
            ),
        ));
    }
    let color = std::io::stderr().is_terminal();
    let mut log = |msg: &str| eprintln!("{msg}");
    let zig = scanned
        .modules
        .iter()
        .any(|m| m.lang == antweft_core::Lang::C)
        .then(|| toolchain::find_zig(Some(&py)))
        .flatten();
    let built = match antweft_build::wasm::build_wasm(root, &scanned.modules, zig.as_deref(), color, &mut log)
    {
        Ok(b) => b,
        Err(e) => return Err(fail(root, &e)),
    };
    for (module, function, why) in &built.left_out {
        eprintln!("antweft: `{module}.{function}` isn't in the Wasm build: {why}");
    }
    Ok(Prepared {
        python: py.executable.clone(),
        py_dir: Some(built.py_dir),
        modules: scanned.modules.iter().map(|m| m.name.clone()).collect(),
        fresh: false,
        wasmtime,
    })
}

/// What `prepare` leaves ready for Python.
pub(crate) struct Prepared {
    pub(crate) python: PathBuf,
    /// The built modules' folder, to put on Python's path; `None` without native modules.
    pub(crate) py_dir: Option<PathBuf>,
    /// The modules that can be imported.
    pub(crate) modules: Vec<String>,
    /// Nothing had changed since the last build.
    fresh: bool,
    /// Wasm builds: Antweft's own copy of wasmtime, when the program's Python lacks it.
    pub(crate) wasmtime: Option<PathBuf>,
}

/// Scan, build what changed and write the stubs. On failure the report is already printed.
/// `baseline` builds for the architecture's baseline CPU, for a package; that build
/// isn't recorded as fresh, so the next `antweft run` builds for this machine again.
pub(crate) fn prepare(root: &Path, yes: bool, baseline: bool) -> Result<Prepared, ExitCode> {
    let root = root.to_path_buf();
    let module_names = |files: &[project::SourceFile]| -> Vec<String> {
        let mut names: Vec<String> = files
            .iter()
            .filter_map(|f| f.path.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names.dedup();
        names
    };

    // The fast path: nothing changed since the last successful build, so start Python
    // right away, without scanning, asking Python about itself, or calling any toolchain.
    let files = project::discover(&root).map(|d| d.files).unwrap_or_default();
    let sources: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
    if let Some(python) = state::fresh(&root, crate::VERSION, &sources).filter(|_| !baseline) {
        let py_dir = root.join(".antweft").join("py");
        return Ok(Prepared {
            python,
            py_dir: (!sources.is_empty()).then_some(py_dir),
            modules: module_names(&files),
            fresh: true,
            wasmtime: None,
        });
    }
    state::forget(&root);

    let py = match python::find(&root) {
        Ok(py) => py,
        Err(e) => return Err(fail(&root, &e)),
    };
    // Which toolchains this folder needs: Rust only if there are .rs files, a C compiler for any.
    let has_rust = files.iter().any(|f| f.lang == Lang::Rust);
    let tc = if files.is_empty() {
        None
    } else {
        match toolchain::detect(Some(&py), has_rust) {
            Ok(tc) => Some(tc),
            // zig is missing: download it if the user agrees, then try again.
            Err(e) => match crate::doctor::offer_fix(&e, &py, yes) {
                Fixed::Retry => match toolchain::detect(Some(&py), has_rust) {
                    Ok(tc) => Some(tc),
                    Err(e) => return Err(fail(&root, &e)),
                },
                Fixed::No => return Err(fail(&root, &e)),
                // The download's own error is printed; the original one would only repeat it.
                Fixed::Failed => return Err(ExitCode::FAILURE),
            },
        }
    };
    // A Linux package is linked against glibc 2.17 by zig, so it's a manylinux_2_17 wheel that
    // installs on every Linux from 2014 on. Without zig, offer to download it; declined (or
    // ANTWEFT_CC chosen), the system compiler builds it and the tag says the glibc it needs.
    let mut tc = tc;
    if baseline
        && cfg!(target_os = "linux")
        && antweft_core::config::setting("ANTWEFT_CC").is_none()
        && matches!(
            tc.as_ref().map(|t| &t.cc),
            Some(toolchain::CCompiler::System { .. })
        )
    {
        let mut e = BuildError::new(
            "zig isn't here; a Linux package is built with zig so it installs on every Linux from 2014 on (manylinux_2_17)",
            "antweft package",
            "run with --yes to download it, or set ANTWEFT_CC=system to build with this machine's compiler",
        );
        e.fix = Some(antweft_build::Fix::DownloadZig);
        if matches!(crate::doctor::offer_fix(&e, &py, yes), Fixed::Retry)
            && let Ok(t) = toolchain::detect(Some(&py), has_rust)
        {
            tc = Some(t);
        }
    }
    let tc = tc.map(|tc| {
        if baseline {
            tc.for_package(py.macos_min())
        } else {
            tc
        }
    });
    let cc = || -> Result<_, BuildError> {
        Ok(tc
            .as_ref()
            .expect("a toolchain whenever there are source files")
            .cc
            .clone())
    };
    let scanned = match check::scan(&root, &cc) {
        Ok(s) => s,
        Err(report) => {
            eprintln!("{report}");
            return Err(ExitCode::FAILURE);
        }
    };
    if !scanned.errors.is_empty() {
        for e in &scanned.errors {
            check::print_parse_error(e);
        }
        return Err(ExitCode::FAILURE);
    }
    // Files that won't become modules, and why (bad names, hidden by a .py file, ...).
    for n in &scanned.notes {
        let path = project::display(&n.path);
        let path = if path.is_empty() { ".".to_string() } else { path };
        eprintln!("antweft: note: {path}: {}", n.message);
    }

    let mut py_path = None;
    if let Some(tc) = tc.as_ref().filter(|_| !scanned.modules.is_empty()) {
        let color = std::io::stderr().is_terminal();
        let mut log = |msg: &str| eprintln!("{msg}");
        let built = match antweft_build::build(&root, &scanned.modules, &py, tc, color, &mut log) {
            Ok(b) => b,
            Err(e) => return Err(fail(&root, &e)),
        };
        if !built.linked.is_empty() {
            for (module, function, why) in &built.not_built {
                eprintln!("antweft: `{module}.{function}` isn't built yet: {why}");
            }
            for m in scanned.modules.iter().filter(|m| built.linked.contains(&m.name)) {
                for f in &m.functions {
                    for w in &f.warnings {
                        eprintln!("antweft: warning ({}:{}): {w}", project::display(&m.path), f.line);
                    }
                }
            }
        }
        if !baseline {
            state::save(
                &root,
                crate::VERSION,
                &sources,
                &built.inputs,
                &built.outputs,
                &py.executable,
            );
        }
        py_path = Some(built.py_dir);
    } else if scanned.modules.is_empty() && scanned.pending.is_empty() {
        // Plain Python: remember which Python, so the next run skips looking for it.
        state::save(&root, crate::VERSION, &sources, &[], &[], &py.executable);
    }
    Ok(Prepared {
        python: py.executable.clone(),
        py_dir: py_path,
        modules: scanned.modules.iter().map(|m| m.name.clone()).collect(),
        fresh: false,
        wasmtime: None,
    })
}

fn fail(root: &Path, e: &BuildError) -> ExitCode {
    if e.bug {
        // Generated code never appears in an error: the details go to the bug report.
        crate::bug::record(root, e);
    } else if let Some(d) = &e.details {
        eprintln!("{}", d.trim_end());
        eprintln!();
    }
    eprintln!(
        "{}",
        Report {
            what: e.what.clone(),
            location: e.location.clone(),
            next: e.next.clone(),
        }
    );
    // Languages build at the same time: every one that failed is shown, in the order Rust,
    // C, Go, each with its own "what / where / next".
    for other in &e.more {
        eprintln!();
        let _ = fail(root, other);
    }
    ExitCode::FAILURE
}

/// Start the program with `py_dir` first on its import path and `faulthandler` on, so a crash
/// in native code still names the Python line that called it.
fn exec_python(
    python: &Path,
    file: &Path,
    args: &[String],
    py_dir: Option<&Path>,
    wasmtime: Option<&Path>,
) -> ExitCode {
    // Sanitized on Windows: the launcher with ASan's runtime from the start, running `python`.
    let launcher = py_dir
        .and_then(Path::parent)
        .map(|out| antweft_build::asan_launcher_path(&out.join("build")))
        .filter(|l| antweft_build::toolchain::sanitize() && cfg!(windows) && l.is_file());
    let mut cmd = Command::new(launcher.as_deref().unwrap_or(python));
    // Not with ASan on Windows: it maps its shadow memory by catching access violations, which
    // faulthandler would report as crashes.
    if launcher.is_none() {
        cmd.arg("-X").arg("faulthandler");
    }
    cmd.arg(file).args(args);
    if antweft_build::toolchain::sanitize() {
        match antweft_build::toolchain::sanitize_env(python) {
            Ok(env) => {
                cmd.envs(env);
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    Report {
                        what: e.what,
                        location: e.location,
                        next: e.next,
                    }
                );
                return ExitCode::FAILURE;
            }
        }
    }
    if let Some(w) = wasmtime {
        cmd.env("ANTWEFT_WASMTIME_PATH", w);
    }
    if let Some(dir) = py_dir {
        let mut paths: Vec<PathBuf> = vec![dir.to_path_buf()];
        if let Some(existing) = std::env::var_os("PYTHONPATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        let joined: OsString = std::env::join_paths(paths).unwrap_or_else(|_| dir.as_os_str().to_owned());
        cmd.env("PYTHONPATH", joined);
    }

    // On macOS and Linux, become the Python process: signals, Ctrl-C and the exit code all
    // behave exactly as with `python main.py`.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        eprintln!(
            "{}",
            Report {
                what: format!("couldn't start Python ({}): {err}", python.display()),
                location: "antweft run".into(),
                next: "set ANTWEFT_PYTHON to the Python to use".into(),
            }
        );
        ExitCode::FAILURE
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            // A crash shows up as a large status code; report it as a plain failure.
            Ok(status) => ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
            Err(err) => {
                eprintln!(
                    "{}",
                    Report {
                        what: format!("couldn't start Python ({}): {err}", python.display()),
                        location: "antweft run".into(),
                        next: "set ANTWEFT_PYTHON to the Python to use".into(),
                    }
                );
                ExitCode::FAILURE
            }
        }
    }
}
