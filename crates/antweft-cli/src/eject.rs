//! `antweft eject`: a standard Python package that builds the same modules without
//! Antweft, so nobody is locked in.
//!
//! ```text
//! <out>/pyproject.toml   setuptools
//! <out>/setup.py         runs cargo and go, then compiles each extension with setuptools
//! <out>/src/             a copy of the project (its .rs, .c, .h, .go, .py files and the rest)
//! <out>/rust/            the Cargo workspace Antweft generated, with relative paths, and its Cargo.lock
//! <out>/go/              the Go module Antweft generated, with the Go files copied in
//! <out>/ext/             each module's C extension source
//! <out>/antweft/         Antweft's small runtime package (exceptions, `antweft.library`)
//! <out>/typings/         the type stubs
//! ```
//!
//! `pip install <out>` builds it with the system's C compiler (setuptools'), Rust and Go. Not yet:
//! projects whose files call each other through the shared C core, and Wasm builds.

use crate::report::Report;
use antweft_core::{Lang, project};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Folders never copied into `src/`.
const SKIP: &[&str] = &[
    ".antweft",
    ".git",
    ".venv",
    "venv",
    "target",
    "node_modules",
    "__pycache__",
    "dist",
    "typings",
];

pub fn run(path: &Path, out: Option<&Path>, yes: bool) -> ExitCode {
    let folder = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    let fail = |what: String, next: &str| {
        eprintln!(
            "{}",
            Report {
                what,
                location: "antweft eject".into(),
                next: next.into(),
            }
        );
        ExitCode::FAILURE
    };
    if !folder.is_dir() {
        return fail(
            format!("there's no folder at `{}`", project::display(folder)),
            "pass the project folder, e.g. `antweft eject .`",
        );
    }
    let root = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let dest = out.map_or_else(|| root.join("ejected"), Path::to_path_buf);
    let dest = std::path::absolute(&dest).unwrap_or(dest);
    if dest.exists() && std::fs::read_dir(&dest).is_ok_and(|mut d| d.next().is_some()) {
        return fail(
            format!("`{}` already exists and isn't empty", project::display(&dest)),
            "pass an empty or new folder with --out, or delete that one",
        );
    }
    // A fresh build, so what's ejected matches the sources.
    if let Err(code) = crate::run::prepare(&root, yes, false) {
        return code;
    }
    match eject(&root, &dest) {
        Ok(modules) => {
            eprintln!(
                "Ejected {} to {}. Build it without Antweft: `pip install {}`.",
                modules.join(", "),
                project::display(&dest),
                project::display(&dest)
            );
            ExitCode::SUCCESS
        }
        Err((what, next)) => {
            let _ = std::fs::remove_dir_all(&dest);
            fail(what, &next)
        }
    }
}

type Failure = (String, String);

fn io(e: std::io::Error, p: &Path) -> Failure {
    (
        format!("couldn't write `{}`: {e}", p.display()),
        "check the folder is writable".into(),
    )
}

fn write(p: &Path, text: &str) -> Result<(), Failure> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| io(e, d))?;
    }
    std::fs::write(p, text).map_err(|e| io(e, p))
}

/// Copy `from` into `to`, skipping generated and environment folders (and `to` itself).
fn copy_tree(from: &Path, to: &Path, skip_also: &Path) -> Result<(), Failure> {
    std::fs::create_dir_all(to).map_err(|e| io(e, to))?;
    let mut entries: Vec<_> = std::fs::read_dir(from)
        .map_err(|e| io(e, from))?
        .flatten()
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if SKIP.contains(&name.as_str()) {
            continue;
        }
        let ft = e.file_type().map_err(|e| io(e, &p))?;
        // Never copy the output into itself. Compared resolved: `/var` and `/private/var` are
        // the same folder on macOS.
        if ft.is_dir() && p.canonicalize().ok().as_deref() == Some(skip_also) {
            continue;
        }
        if ft.is_dir() {
            copy_tree(&p, &to.join(&name), skip_also)?;
        } else if ft.is_file() {
            std::fs::copy(&p, to.join(&name)).map_err(|e| io(e, &p))?;
        }
    }
    Ok(())
}

fn eject(root: &Path, dest: &Path) -> Result<Vec<String>, Failure> {
    let hidden = root.join(".antweft");
    let found = project::discover(root).map_err(|e| io(e, root))?;
    let libraries: serde_json::Map<String, serde_json::Value> =
        std::fs::read_to_string(hidden.join("py").join("antweft").join("_libraries.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
    let go_modules: Vec<&project::SourceFile> = found.files.iter().filter(|f| f.lang == Lang::Go).collect();
    // Anything in `_libraries.json` that isn't a Go module is the shared C core.
    if libraries
        .keys()
        .any(|k| !go_modules.iter().any(|f| &f.module == k))
    {
        return Err((
            "this project's files call each other through the shared C core, which eject doesn't support yet"
                .into(),
            "use `antweft package` for a wheel, or keep building with Antweft".into(),
        ));
    }
    let root_s = root.to_string_lossy().into_owned();
    let sep = std::path::MAIN_SEPARATOR;

    // src/: the whole project.
    std::fs::create_dir_all(dest).map_err(|e| io(e, dest))?;
    let dest_resolved = dest.canonicalize().map_err(|e| io(e, dest))?;
    copy_tree(root, &dest.join("src"), &dest_resolved)?;

    // rust/: the generated workspace, with the project's absolute paths made relative.
    let rust_modules: Vec<&project::SourceFile> =
        found.files.iter().filter(|f| f.lang == Lang::Rust).collect();
    if !rust_modules.is_empty() {
        let from = hidden.join("rust");
        let to = dest.join("rust");
        for entry in walk(&from)? {
            let rel = entry.strip_prefix(&from).expect("inside");
            let first = rel
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            if matches!(first.as_deref(), Some("target" | ".cargo")) || rel == Path::new("antweft-stamp.json")
            {
                continue;
            }
            let text = std::fs::read_to_string(&entry).map_err(|e| io(e, &entry))?;
            // A crate's `[lib] path` (and a `path` dependency) pointed into the project.
            let text = text
                .replace(&format!("{root_s}{sep}"), "../../src/")
                .replace(&root_s, "../../src");
            write(&to.join(rel), &text)?;
        }
    }

    // go/: the generated module, with the Go files copied where the overlay mapped them.
    let mut go_stem = None;
    if !go_modules.is_empty() {
        let from = hidden.join("go");
        let to = dest.join("go");
        for entry in walk(&from)? {
            let rel = entry.strip_prefix(&from).expect("inside");
            let name = rel.to_string_lossy();
            if name.ends_with("overlay.json") || name.ends_with("build.cmd") || name.ends_with(".antweft") {
                continue;
            }
            std::fs::create_dir_all(to.join(rel).parent().expect("a file")).map_err(|e| io(e, &to))?;
            std::fs::copy(&entry, to.join(rel)).map_err(|e| io(e, &entry))?;
        }
        let overlay: serde_json::Value = std::fs::read_to_string(from.join("overlay.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if let Some(map) = overlay["Replace"].as_object() {
            for (target, source) in map {
                let target = Path::new(target);
                let rel = target.strip_prefix(&from).map_err(|_| {
                    (
                        format!("unexpected Go overlay entry `{}`", target.display()),
                        "this is a bug in Antweft; run `antweft bug-report`".to_string(),
                    )
                })?;
                let source = Path::new(source.as_str().unwrap_or_default());
                std::fs::create_dir_all(to.join(rel).parent().expect("a file")).map_err(|e| io(e, &to))?;
                std::fs::copy(source, to.join(rel)).map_err(|e| io(e, source))?;
            }
        }
        // The shared Go library's stem: `libantweft_go_x.dylib` → `antweft_go_x`.
        go_stem = libraries.values().next().and_then(|v| v.as_str()).map(|f| {
            let f = f.strip_prefix("lib").unwrap_or(f);
            f.rsplit_once('.').map_or(f, |(s, _)| s).to_string()
        });
    }

    // ext/: each module's extension source.
    let mut modules = Vec::new();
    for f in &found.files {
        let c = hidden.join("build").join(format!("{}.c", f.module));
        let text = std::fs::read_to_string(&c).map_err(|e| io(e, &c))?;
        write(&dest.join("ext").join(format!("{}.c", f.module)), &text)?;
        modules.push(f.module.clone());
    }

    // antweft/: the runtime package, and typings/.
    let runtime = hidden.join("py").join("antweft");
    for name in ["__init__.py", "_libraries.json"] {
        if let Ok(t) = std::fs::read_to_string(runtime.join(name)) {
            write(&dest.join("antweft").join(name), &t)?;
        }
    }
    let typings = root.join("typings");
    if typings.is_dir() {
        copy_tree(&typings, &dest.join("typings"), &dest_resolved)?;
    }

    let name = root
        .file_name()
        .map_or_else(|| "project".to_string(), |n| n.to_string_lossy().into_owned());
    write(&dest.join("pyproject.toml"), &pyproject(&name))?;
    write(
        &dest.join("setup.py"),
        &setup_py(&found.files, go_stem.as_deref()),
    )?;
    write(&dest.join("README.md"), &readme(&name, &modules))?;
    // When it's inside the project, Antweft mustn't scan its copies as more modules.
    write(
        &dest.join(project::SKIP_MARKER),
        "Antweft doesn't scan a folder holding this file (it's an `antweft eject` output).\n",
    )?;
    Ok(modules)
}

/// Every file under `dir`, recursively.
fn walk(dir: &Path) -> Result<Vec<PathBuf>, Failure> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| io(e, &d))?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn pyproject(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!(
        "# Ejected from Antweft {}. Yours now: edit freely.\n\
         [build-system]\nrequires = [\"setuptools>=68\"]\nbuild-backend = \"setuptools.build_meta\"\n\n\
         [project]\nname = \"{name}\"\nversion = \"0.0.0\"\nrequires-python = \">=3.11\"\n",
        crate::VERSION
    )
}

fn py_str(s: &str) -> String {
    serde_json::to_string(s).expect("a string")
}

fn setup_py(files: &[project::SourceFile], go_stem: Option<&str>) -> String {
    let mut exts = String::new();
    for f in files {
        let m = &f.module;
        let src = format!("src/{}", project::display(&f.path));
        let line = match f.lang {
            Lang::Rust => format!("    rust_extension({}),\n", py_str(m)),
            Lang::C => {
                let dir = Path::new(&src)
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                format!(
                    "    Extension({}, sources=[{}, {}], include_dirs=[{}]),\n",
                    py_str(m),
                    py_str(&format!("ext/{m}.c")),
                    py_str(&src),
                    py_str(&dir)
                )
            }
            Lang::Go => format!(
                "    Extension({}, sources=[{}]),\n",
                py_str(m),
                py_str(&format!("ext/{m}.c"))
            ),
        };
        exts.push_str(&line);
    }
    let go = go_stem.map_or("None".to_string(), py_str);
    let rust_modules = format!(
        "[{}]",
        files
            .iter()
            .filter(|f| f.lang == Lang::Rust)
            .map(|f| py_str(&f.module))
            .collect::<Vec<_>>()
            .join(", ")
    );
    format!(
        r#"# Ejected from Antweft {version}. Yours now: edit freely.
#
# `pip install .` runs cargo (the Rust modules' shims, rust/) and go (the shared Go library,
# go/), then compiles each module's extension (ext/) with setuptools' C compiler.
import os
import re
import shutil
import subprocess
import sys

from setuptools import Extension, setup
from setuptools.command.build_ext import build_ext

HERE = os.path.dirname(os.path.abspath(__file__))
# The Rust and Go libraries are built for this machine only; a universal2 macOS Python would
# otherwise also link an x86_64 (or arm64) slice they don't have.
if sys.platform == "darwin" and "ARCHFLAGS" not in os.environ:
    import platform
    os.environ["ARCHFLAGS"] = "-arch " + platform.machine()
GO_STEM = {go}
RUST_STATIC_LIBS = []  # filled from rustc's native-static-libs note
RUST_MODULES = {rust_modules}


def staticlib(module):
    name = "antweft_shim_" + module
    release = os.path.join(HERE, "rust", "target", "release")
    return os.path.join(release, name + ".lib" if sys.platform == "win32" else "lib" + name + ".a")


def rust_extension(module):
    return Extension(module, sources=["ext/" + module + ".c"], extra_objects=[staticlib(module)])


class Build(build_ext):
    def build_extensions(self):
        # MSVC compiles C as C11 only when asked; the extensions use C11 (`_Thread_local`).
        if self.compiler.compiler_type == "msvc":
            for ext in self.extensions:
                ext.extra_compile_args = ["/std:c11"] + list(ext.extra_compile_args or [])
        super().build_extensions()

    def run(self):
        if os.path.isdir(os.path.join(HERE, "rust")):
            # Panic locations name the user's file (`fast.rs:12`), as under Antweft.
            remap = " ".join("--remap-path-prefix=user-%s/../../src/=" % m for m in RUST_MODULES)
            flags = os.environ.get("RUSTFLAGS", "") + " --print=native-static-libs " + remap
            env = dict(os.environ, RUSTFLAGS=flags.strip(), CARGO_TERM_COLOR="never")
            out = subprocess.run(
                ["cargo", "build", "--release", "--manifest-path", os.path.join(HERE, "rust", "Cargo.toml"),
                 "--target-dir", os.path.join(HERE, "rust", "target")],
                env=env, stderr=subprocess.PIPE, text=True,
            )
            sys.stderr.write(out.stderr)
            if out.returncode:
                raise SystemExit("cargo build failed")
            plain = re.sub(r"\x1b\[[0-9;]*m", "", out.stderr)  # no colour codes in link flags
            notes = re.findall(r"native-static-libs: (.*)", plain)
            if notes:
                RUST_STATIC_LIBS[:] = sorted(set(notes[-1].split()), key=notes[-1].split().index)
            for ext in self.extensions:
                if any(o.endswith((".a", ".lib")) for o in ext.extra_objects):
                    ext.extra_link_args += RUST_STATIC_LIBS
        super().run()
        if GO_STEM:
            lib = GO_STEM + ".dll" if sys.platform == "win32" else (
                "lib" + GO_STEM + (".dylib" if sys.platform == "darwin" else ".so"))
            dest = os.path.join(os.path.abspath(self.build_lib), lib)
            env = dict(os.environ, CGO_ENABLED="1", GOFLAGS="-mod=mod")
            subprocess.check_call(
                ["go", "build", "-buildmode=c-shared", "-trimpath", "-buildvcs=false", "-o", dest, "./main"],
                cwd=os.path.join(HERE, "go"), env=env,
            )
            # The extensions load the Go library from their own folder.
            for leftover in (os.path.splitext(dest)[0] + ".h",):
                if os.path.exists(leftover):
                    os.remove(leftover)
            if self.inplace:
                shutil.copy(dest, HERE)


setup(
    ext_modules=[
{exts}    ],
    packages=["antweft"],
    package_data={{"antweft": ["_libraries.json"]}},
    cmdclass={{"build_ext": Build}},
)
"#,
        version = crate::VERSION,
        rust_modules = rust_modules,
    )
}

fn readme(name: &str, modules: &[String]) -> String {
    format!(
        "# {name} (ejected from Antweft)\n\n\
         A standard Python package building the native modules {} without Antweft.\n\n\
         Build and install it with `pip install .` (needs a C compiler, and Rust and Go if the project has\n\
         them). `src/` is your project as it was; edit the files there.\n\n\
         - `rust/`: the Cargo workspace: each Rust file is a crate (`user-<module>`), and the C-ABI shims\n  \
           Python calls are a second crate (`shim-<module>`). Its `Cargo.lock` keeps the versions Antweft built with.\n\
         - `go/`: the Go module: every Go file in one shared library (one Go runtime per process).\n\
         - `ext/`: each module's CPython extension, in C.\n\
         - `antweft/`: Antweft's small runtime (`antweft.NativeError`, `antweft.RustPanic`, `antweft.library`).\n\
         - `typings/`: type stubs for editors.\n",
        modules.join(", ")
    )
}
