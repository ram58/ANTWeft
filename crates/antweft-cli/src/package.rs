//! `antweft package [folder]`: build for a baseline CPU, then write a wheel holding
//! the built modules, Antweft's runtime package, the type stubs and the project's Python files.
//! Installing it needs no Antweft and no compilers. The wheel itself is written by
//! `package.py`, run with the project's Python (zip, hashes and TOML from its standard library).

use crate::report::Report;
use antweft_core::project;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const SCRIPT: &str = include_str!("package.py");

/// Folders whose `.py` files aren't the project's own code.
const SKIP_DIRS: &[&str] = &[
    "__pycache__",
    "typings",
    "target",
    "node_modules",
    "dist",
    "build",
    "venv",
    "env",
];

pub fn run(path: &Path, out: Option<&Path>, yes: bool, abi3: bool) -> ExitCode {
    antweft_build::toolchain::set_abi3(abi3);
    if antweft_build::toolchain::sanitize() {
        eprintln!(
            "{}",
            Report {
                what:
                    "a package can't be built with --sanitize: its modules would need the sanitizer runtime"
                        .into(),
                location: "antweft package".into(),
                next: "use --sanitize with `antweft run` to test, and package without it".into(),
            }
        );
        return ExitCode::FAILURE;
    }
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
                location: "antweft package".into(),
                next: "pass the project folder, e.g. `antweft package .`".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let root = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    if let Some(flags) = std::env::var("RUSTFLAGS")
        .ok()
        .filter(|f| f.contains("target-cpu=native"))
    {
        eprintln!(
            "antweft: warning: RUSTFLAGS ({flags}) builds for this machine's CPU; \
             the package may crash on older machines"
        );
    }
    let p = match crate::run::prepare(&root, yes, true) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let py_dir = p
        .py_dir
        .clone()
        .unwrap_or_else(|| root.join(".antweft").join("py"));
    let stubs: Vec<PathBuf> = p
        .modules
        .iter()
        .map(|m| root.join("typings").join(format!("{m}.pyi")))
        .filter(|s| s.is_file())
        .collect();
    let mut python = Vec::new();
    python_files(&root, &root, &mut python);
    python.sort();
    let out = out.map_or_else(
        || root.join("dist"),
        |o| std::path::absolute(o).unwrap_or(o.to_path_buf()),
    );
    let args = serde_json::json!({
        "root": root,
        "py_dir": py_dir,
        "stubs": stubs,
        "python": python,
        "out": out,
        "abi3": abi3,
    });
    // -I: the project's own files (a `json.py`, say) must not shadow the standard library.
    let result = Command::new(&p.python)
        .arg("-I")
        .arg("-c")
        .arg(SCRIPT)
        .arg(args.to_string())
        .output();
    match result {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let mut lines = text.lines();
            let show = |w: &str| {
                Path::new(w)
                    .strip_prefix(&root)
                    .map(project::display)
                    .unwrap_or_else(|_| w.to_string())
            };
            let wheel = show(lines.next().unwrap_or_default());
            let runtime = show(lines.next().unwrap_or_default());
            for note in lines {
                eprintln!("antweft: {note}");
            }
            let dist = Path::new(&wheel)
                .parent()
                .map(project::display)
                .unwrap_or_else(|| "dist".into());
            // Its bill of materials, next to it : `<wheel>.cdx.json`.
            let wheel_path = root.join(&wheel);
            let sbom = wheel_path.with_extension("cdx.json");
            let mut bom = crate::sbom::bom(&root, &p.python);
            if let Some(name) = wheel_path.file_name() {
                // The wheel itself is a component too, with its hash.
                if let (Some(list), Ok(bytes)) =
                    (bom["components"].as_array_mut(), std::fs::read(&wheel_path))
                {
                    list.push(serde_json::json!({
                        "type": "file",
                        "bom-ref": format!("wheel:{}", name.to_string_lossy()),
                        "name": name.to_string_lossy(),
                        "hashes": [{"alg": "SHA-256", "content": crate::sbom::sha256_hex(&bytes)}],
                        "properties": [{"name": "antweft:role", "value": "package"}],
                    }));
                }
            }
            let _ = std::fs::write(
                &sbom,
                serde_json::to_string_pretty(&bom).expect("serializes") + "\n",
            );
            eprintln!("Packaged: {wheel}");
            eprintln!(
                "     and: {runtime} (Antweft's runtime, which it depends on; also on PyPI as antweft-runtime)"
            );
            eprintln!("    SBOM: {} (CycloneDX 1.5)", show(&sbom.to_string_lossy()));
            eprintln!(
                "Install with `pip install {wheel}` (pip fetches antweft-runtime from PyPI), or offline with \
                 `pip install --find-links {dist} {wheel}`; it needs no compilers."
            );
            ExitCode::SUCCESS
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let what = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("the wheel couldn't be written")
                .trim_start_matches("error: ")
                .to_string();
            eprintln!(
                "{}",
                Report {
                    what,
                    location: "antweft package".into(),
                    next: "fix the problem above, then run this again".into(),
                }
            );
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!(
                "{}",
                Report {
                    what: format!("couldn't start Python ({}): {e}", p.python.display()),
                    location: "antweft package".into(),
                    next: "run `antweft doctor` to check Python".into(),
                }
            );
            ExitCode::FAILURE
        }
    }
}

/// The project's `.py` files, relative to `root`: hidden folders, virtual environments and
/// generated or build folders are left out.
fn python_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let venv = path.join("pyvenv.cfg").is_file();
            if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) && !venv {
                python_files(root, &path, out);
            }
        } else if name.ends_with(".py")
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(project::display(rel));
        }
    }
}

/// `antweft package --ci`: writes `.github/workflows/wheels.yml`, which builds the project's
/// wheels on GitHub's Linux (x86_64 and arm64), macOS and Windows machines, each with
/// `antweft package`, and keeps them as the run's artifacts. With `abi3`, one wheel per
/// platform; otherwise one per Python version too.
pub fn write_ci(path: &Path, abi3: bool) -> ExitCode {
    let root = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    let mut go = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() && !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                stack.push(p);
            } else if name.ends_with(".go") {
                go = true;
            }
        }
    }
    let file = root.join(".github").join("workflows").join("wheels.yml");
    if file.exists() {
        eprintln!(
            "{}",
            Report {
                what: format!("{} already exists", project::display(&file)),
                location: "antweft package --ci".into(),
                next: "delete or rename it to write a new one".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let text = ci_workflow(abi3, go);
    if let Err(e) = std::fs::create_dir_all(file.parent().expect("has a parent"))
        .and_then(|_| std::fs::write(&file, text))
    {
        eprintln!(
            "{}",
            Report {
                what: format!("couldn't write {}: {e}", project::display(&file)),
                location: "antweft package --ci".into(),
                next: "check the folder is writable".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    eprintln!("Wrote {}.", project::display(&file));
    eprintln!(
        "Push it: each run builds {} and keeps them as the run's artifacts (`wheels-*`).",
        if abi3 {
            "one wheel per platform (CPython 3.11 and newer)"
        } else {
            "a wheel per platform and Python version"
        }
    );
    ExitCode::SUCCESS
}

/// The workflow `write_ci` writes.
pub fn ci_workflow(abi3: bool, go: bool) -> String {
    let pythons = if abi3 {
        "[\"3.11\"]"
    } else {
        "[\"3.11\", \"3.12\", \"3.13\", \"3.14\"]"
    };
    let flag = if abi3 { " --abi3" } else { "" };
    let setup_go = if go {
        "      - uses: actions/setup-go@v5\n        with:\n          go-version: stable\n"
    } else {
        ""
    };
    format!(
        "# Generated by `antweft package --ci{flag}`: builds the wheels on every platform.\n\
         name: Wheels\n\
         \n\
         on:\n  push:\n    tags: [\"v*\"]\n  workflow_dispatch:\n\
         \n\
         permissions:\n  contents: read\n\
         \n\
         jobs:\n\
         \x20 wheels:\n\
         \x20   name: ${{{{ matrix.os }}}} · Python ${{{{ matrix.python }}}}\n\
         \x20   strategy:\n\
         \x20     fail-fast: false\n\
         \x20     matrix:\n\
         \x20       os: [ubuntu-latest, ubuntu-24.04-arm, macos-latest, windows-latest]\n\
         \x20       python: {pythons}\n\
         \x20   runs-on: ${{{{ matrix.os }}}}\n\
         \x20   steps:\n\
         \x20     - uses: actions/checkout@v4\n\
         \x20     - uses: actions/setup-python@v5\n\
         \x20       with:\n\
         \x20         python-version: ${{{{ matrix.python }}}}\n\
         {setup_go}\
         \x20     - name: Build the wheel\n\
         \x20       shell: bash\n\
         \x20       run: |\n\
         \x20         python -m pip install antweft\n\
         \x20         antweft package{flag} --yes\n\
         \x20     - uses: actions/upload-artifact@v4\n\
         \x20       with:\n\
         \x20         name: wheels-${{{{ matrix.os }}}}-${{{{ matrix.python }}}}\n\
         \x20         path: dist/*\n"
    )
}
