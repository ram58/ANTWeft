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
//! `pip install <out>` builds it with the system's C compiler (setuptools'), Rust and Go. A project
//! with a shared native core (files calling each other, C++ classes, `@antweft.export`) also gets
//! `CMakeLists.txt`, which `setup.py` runs first for the C and C++ libraries (`cmake` comes from
//! PyPI as a build requirement). `--cmake` writes it for any project; `--bazel` adds Bazel files
//! for the C and C++ libraries. Not yet: Wasm builds.

use crate::report::Report;
use antweft_core::config::NativeLibs;
use antweft_core::{Lang, project};
use std::collections::BTreeMap;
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

pub fn run(path: &Path, out: Option<&Path>, yes: bool, cmake: bool, bazel: bool) -> ExitCode {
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
    match eject(&root, &dest, cmake, bazel) {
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

fn eject(root: &Path, dest: &Path, want_cmake: bool, want_bazel: bool) -> Result<Vec<String>, Failure> {
    let hidden = root.join(".antweft");
    let found = project::discover(root).map_err(|e| io(e, root))?;
    let libraries: serde_json::Map<String, serde_json::Value> =
        std::fs::read_to_string(hidden.join("py").join("antweft").join("_libraries.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
    let go_modules: Vec<&project::SourceFile> = found.files.iter().filter(|f| f.lang == Lang::Go).collect();
    // The shared native core, as the build recorded it.
    let native: serde_json::Value = std::fs::read_to_string(hidden.join("build").join("native.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({"libs": [], "rust": []}));
    let core_libs: Vec<serde_json::Value> = native["libs"].as_array().cloned().unwrap_or_default();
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
        // Looked up by a Go module's name: the map lists the native core's libraries too.
        go_stem = go_modules
            .iter()
            .find_map(|f| libraries.get(&f.module))
            .and_then(|v| v.as_str())
            .map(|f| {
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

    // The shared native core's generated sources, and the C stand-in headers cgo reads.
    for l in &core_libs {
        match l["kind"].as_str() {
            Some("exports") => {
                let from = hidden.join("build").join("antweft_exports.c");
                let text = std::fs::read_to_string(&from).map_err(|e| io(e, &from))?;
                write(&dest.join("ext").join("antweft_exports.c"), &text)?;
            }
            Some("cpp") if l["classes"].as_bool() == Some(true) && l["api"].is_array() => {
                // A library folder: one wrapper file per API header with classes.
                let module = l["module"].as_str().unwrap_or_default();
                let api: Vec<&str> = l["api"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|h| h.as_str())
                    .collect();
                for i in l["class_api"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_u64)
                {
                    let Some(header) = api.get(i as usize) else {
                        continue;
                    };
                    let text =
                        std::fs::read_to_string(root.join(header)).map_err(|e| io(e, &root.join(header)))?;
                    let sources: Vec<PathBuf> = l["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(PathBuf::from))
                        .collect();
                    let free = antweft_build::cpp::free_functions_cross(root, &sources, Path::new(header));
                    let classes = antweft_build::cpp::classes_of(&text, free);
                    write(
                        &dest.join("ext").join(format!("{module}.{i}.classes.cpp")),
                        &antweft_build::cpp::cpp_wrappers(&format!("../src/{header}"), &classes),
                    )?;
                }
            }
            Some("cpp") if l["classes"].as_bool() == Some(true) => {
                let header = l["header"].as_str().unwrap_or_default();
                let text =
                    std::fs::read_to_string(root.join(header)).map_err(|e| io(e, &root.join(header)))?;
                let classes = antweft_build::cpp::classes(&text);
                let module = l["module"].as_str().unwrap_or_default();
                write(
                    &dest.join("ext").join(format!("{module}.classes.cpp")),
                    &antweft_build::cpp::cpp_wrappers(&format!("../src/{header}"), &classes),
                )?;
            }
            _ => {}
        }
    }
    let shims = hidden.join("cshims");
    if shims.is_dir() {
        copy_tree(&shims, &dest.join("cshims"), &dest_resolved)?;
    }
    let c_modules: Vec<&project::SourceFile> = found.files.iter().filter(|f| f.lang == Lang::C).collect();
    // System libraries each C and C++ module asks for, with the project's folders now under src/.
    let syslibs: BTreeMap<String, NativeLibs> = c_modules
        .iter()
        .filter_map(|f| {
            let mut l = antweft_build::syslibs::wanted(root, &f.path);
            for d in l.include_dirs.iter_mut().chain(l.library_dirs.iter_mut()) {
                if Path::new(d.as_str()).is_relative() {
                    *d = format!("src/{}", d.replace('\\', "/"));
                }
            }
            (!l.is_empty()).then(|| (f.module.clone(), l))
        })
        .collect();
    let name = root
        .file_name()
        .map_or_else(|| "project".to_string(), |n| n.to_string_lossy().into_owned());
    let uses_cmake = !core_libs.is_empty();
    if uses_cmake || want_cmake {
        write(
            &dest.join("CMakeLists.txt"),
            &cmake_lists(
                &name,
                &core_libs,
                native["rust"].as_array().map_or(&[][..], Vec::as_slice),
                &c_modules,
                &syslibs,
            ),
        )?;
    }
    if want_bazel {
        // The Python whose headers the @antweft.export library builds with (rules_python's own).
        let py_version = antweft_build::python::find(root).ok().map(|p| p.version);
        let (module, build) = bazel_files(&name, &core_libs, &c_modules, &syslibs, py_version);
        write(&dest.join("MODULE.bazel"), &module)?;
        write(&dest.join("BUILD.bazel"), &build)?;
        // The Bazel version these files were checked with (bazelisk reads it).
        write(&dest.join(".bazelversion"), "8.9.0\n")?;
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

    write(&dest.join("pyproject.toml"), &pyproject(&name, uses_cmake))?;
    write(
        &dest.join("setup.py"),
        &setup_py(&found.files, go_stem.as_deref(), &native, &syslibs),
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

fn pyproject(name: &str, cmake: bool) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!(
        "# Ejected from Antweft {}. Yours now: edit freely.\n\
         [build-system]\nrequires = [\"setuptools>=68\"{}]\nbuild-backend = \"setuptools.build_meta\"\n\n\
         [project]\nname = \"{name}\"\nversion = \"0.0.0\"\nrequires-python = \">=3.11\"\n",
        crate::VERSION,
        // CMake builds the shared native core's C and C++ libraries.
        if cmake { ", \"cmake>=3.20\"" } else { "" }
    )
}

fn py_str(s: &str) -> String {
    serde_json::to_string(s).expect("a string")
}

fn setup_py(
    files: &[project::SourceFile],
    go_stem: Option<&str>,
    native: &serde_json::Value,
    syslibs: &BTreeMap<String, NativeLibs>,
) -> String {
    let libs = native["libs"].as_array().cloned().unwrap_or_default();
    let rust_libs = native["rust"].as_array().cloned().unwrap_or_default();
    let lib_of = |m: &str, list: &[serde_json::Value]| {
        list.iter()
            .find(|l| l["module"].as_str() == Some(m))
            .and_then(|l| l["lib"].as_str())
            .map(String::from)
    };
    let c_lib_names: Vec<String> = libs
        .iter()
        .filter_map(|l| l["lib"].as_str().map(String::from))
        .collect();
    let mut exts = String::new();
    for f in files {
        let m = &f.module;
        let src = format!("src/{}", project::display(&f.path));
        let line = match f.lang {
            // A file exporting C functions: its module links that one library (shims included).
            Lang::Rust => match lib_of(m, &rust_libs) {
                Some(lib) => format!(
                    "    with_libs(Extension({}, sources=[{}]), [{}]),\n",
                    py_str(m),
                    py_str(&format!("ext/{m}.c")),
                    py_str(&lib)
                ),
                None => format!(
                    "    with_libs(rust_extension({}), [{}]),\n",
                    py_str(m),
                    c_lib_names
                        .iter()
                        .map(|l| py_str(l))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            },
            Lang::C => match lib_of(m, &libs) {
                Some(lib) => format!(
                    "    with_libs(Extension({}, sources=[{}]), [{}]),\n",
                    py_str(m),
                    py_str(&format!("ext/{m}.c")),
                    py_str(&lib)
                ),
                None => {
                    let (sources, dirs): (Vec<String>, Vec<String>) = match &f.c_lib {
                        // A library folder: every source, with its include/ folder.
                        Some(l) => (
                            l.sources
                                .iter()
                                .map(|s| format!("src/{}", project::display(s)))
                                .collect(),
                            l.include_dirs
                                .iter()
                                .map(|d| format!("src/{}", project::display(d)))
                                .collect(),
                        ),
                        None => (
                            vec![src.clone()],
                            vec![
                                Path::new(&src)
                                    .parent()
                                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                                    .unwrap_or_default(),
                            ],
                        ),
                    };
                    let list = |v: &[String]| v.iter().map(|x| py_str(x)).collect::<Vec<_>>().join(", ");
                    format!(
                        "    Extension({}, sources=[{}, {}], include_dirs=[{}]),\n",
                        py_str(m),
                        py_str(&format!("ext/{m}.c")),
                        list(&sources),
                        list(&dirs)
                    )
                }
            },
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
    let native_json =
        serde_json::to_string(&serde_json::json!({"libs": libs, "rust": rust_libs})).expect("json");
    let syslibs_json = serde_json::to_string(syslibs).expect("json");
    format!(
        r#"# Ejected from Antweft {version}. Yours now: edit freely.
#
# `pip install .` builds the shared native core's C and C++ libraries with CMake (CMakeLists.txt),
# runs cargo (the Rust modules' shims, rust/) and go (the shared Go library, go/), then compiles
# each module's extension (ext/) with setuptools' C compiler. Every library goes next to the
# modules, and they find each other there.
import json
import os
import re
import shutil
import subprocess
import sys

from setuptools import Extension, setup
from setuptools.command.build_ext import build_ext

HERE = os.path.dirname(os.path.abspath(__file__))
WINDOWS = sys.platform == "win32"
MACOS = sys.platform == "darwin"
# The Rust and Go libraries are built for this machine only; a universal2 macOS Python would
# otherwise also link an x86_64 (or arm64) slice they don't have.
if MACOS and "ARCHFLAGS" not in os.environ:
    import platform
    os.environ["ARCHFLAGS"] = "-arch " + platform.machine()
GO_STEM = {go}
RUST_STATIC_LIBS = []  # filled from rustc's native-static-libs note
RUST_MODULES = {rust_modules}
# The shared native core: C and C++ libraries in link order, and Rust C-ABI libraries.
NATIVE = json.loads({native_json})
RPATH = "-Wl,-rpath,@loader_path" if MACOS else "-Wl,-rpath,$ORIGIN"
# System libraries C and C++ modules ask for (antweft.toml's [c], or a file's own `// antweft:`
# lines); pkg-config runs here, on the machine that builds.
SYSLIBS = json.loads({syslibs_json})


def sys_flags(module):
    """Compile and link flags for a module's system libraries."""
    s = SYSLIBS.get(module)
    if not s:
        return [], []
    compile_args = ["-I" + os.path.join(HERE, d) for d in s["include-dirs"]]
    compile_args += ["-D" + d for d in s["defines"]] + s["cflags"]
    lib_dirs, rest = [os.path.join(HERE, d) for d in s["library-dirs"]], []
    if s["pkg-config"]:
        pc = os.environ.get("PKG_CONFIG", "pkg-config")
        compile_args += subprocess.check_output([pc, "--cflags"] + s["pkg-config"], text=True).split()
        for flag in subprocess.check_output([pc, "--libs"] + s["pkg-config"], text=True).split():
            if flag.startswith("-L") and len(flag) > 2:
                lib_dirs.append(flag[2:])
            else:
                rest.append(flag)
    link_args = []
    for d in lib_dirs:
        link_args += ["-L" + d] + ([] if WINDOWS else ["-Wl,-rpath," + d])
    link_args += ["-l" + l for l in s["libraries"]] + rest + s["ldflags"]
    return compile_args, link_args


def staticlib(module):
    name = "antweft_shim_" + module
    release = os.path.join(HERE, "rust", "target", "release")
    return os.path.join(release, name + ".lib" if WINDOWS else "lib" + name + ".a")


def rust_extension(module):
    return Extension(module, sources=["ext/" + module + ".c"], extra_objects=[staticlib(module)])


def with_libs(ext, libs):
    ext.antweft_libs = libs
    return ext


def rust_lib(lib):
    return next((r for r in NATIVE["rust"] if r["lib"] == lib), None)


def lib_file(lib):
    """The library's file, as Antweft names it."""
    r = rust_lib(lib)
    if r and WINDOWS:
        return r["shim"] + ".dll"  # the name rustc built it with, which its import library records
    return "lib" + lib + (".dll" if WINDOWS else ".dylib" if MACOS else ".so")


def import_lib(lib):
    """What a linker is given for `lib` on Windows: its import library."""
    r = rust_lib(lib)
    return r["shim"] + ".dll.lib" if r else "lib" + lib + ".lib"


def link_name(lib):
    """`lib` for setuptools' `libraries`."""
    if WINDOWS:
        return import_lib(lib)[: -len(".lib")]
    return lib


class Build(build_ext):
    def build_extensions(self):
        # MSVC compiles C as C11 only when asked; the extensions use C11 (`_Thread_local`).
        if self.compiler.compiler_type == "msvc":
            for ext in self.extensions:
                ext.extra_compile_args = ["/std:c11", "/experimental:c11atomics"] + list(ext.extra_compile_args or [])
        super().build_extensions()

    def run(self):
        out = os.path.abspath(self.build_lib)
        os.makedirs(out, exist_ok=True)
        # C files calling Rust are built after it: CMake builds the others first, then the rest.
        early = ["aw_" + l["lib"] for l in NATIVE["libs"] if not l.get("after_rust")]
        late = [l for l in NATIVE["libs"] if l.get("after_rust")]
        if early or (NATIVE["libs"] and not late):
            self.cmake(out, early if late else None)
        if os.path.isdir(os.path.join(HERE, "rust")):
            self.cargo(out)
        if late:
            self.cmake(out, None)
        # Each module finds the libraries it links next to itself.
        for ext in self.extensions:
            compile_args, link_args = sys_flags(ext.name)
            ext.extra_compile_args = list(ext.extra_compile_args or []) + compile_args
            ext.extra_link_args = list(ext.extra_link_args or []) + link_args
            libs = getattr(ext, "antweft_libs", [])
            if libs:
                ext.library_dirs = list(ext.library_dirs or []) + [out]
                ext.libraries = list(ext.libraries or []) + [link_name(lib) for lib in libs]
                if not WINDOWS:
                    ext.extra_link_args = list(ext.extra_link_args or []) + [RPATH]
        super().run()
        if GO_STEM:
            self.go(out)
        if self.inplace:
            for lib in [l["lib"] for l in NATIVE["libs"]] + [r["lib"] for r in NATIVE["rust"]]:
                shutil.copy(os.path.join(out, lib_file(lib)), HERE)

    def cmake(self, out, targets):
        build = os.path.join(os.path.abspath(self.build_temp), "cmake")
        os.makedirs(build, exist_ok=True)
        cmake = shutil.which("cmake") or "cmake"
        config = [cmake, "-S", HERE, "-B", build, "-DCMAKE_BUILD_TYPE=Release", "-DANTWEFT_OUT=" + out,
                  "-DANTWEFT_EXTENSIONS=OFF", "-DPython_EXECUTABLE=" + sys.executable]
        if MACOS:
            import platform
            config.append("-DCMAKE_OSX_ARCHITECTURES=" + platform.machine())
        subprocess.check_call(config)
        only = ["--target"] + [t.replace("-", "_").replace(".", "_") for t in targets] if targets else []
        subprocess.check_call([cmake, "--build", build, "--config", "Release", "--parallel"] + only)

    def cargo(self, out):
        # Panic locations name the user's file (`fast.rs:12`), as under Antweft.
        flags = os.environ.get("RUSTFLAGS", "").split() + ["--print=native-static-libs"]
        flags += ["--remap-path-prefix=user-%s/../../src/=" % m for m in RUST_MODULES]
        # Rust links the C and C++ libraries it calls, by full path (by import library on Windows).
        before = [l for l in NATIVE["libs"] if not l.get("after_rust")]
        if before:
            flags += ["-L", "native=" + out]
            for l in before:
                if WINDOWS:
                    flags += ["-l", "dylib=lib" + l["lib"]]
                else:
                    flags += ["-C", "link-arg=" + os.path.join(out, lib_file(l["lib"]))]
            if not WINDOWS:
                flags += ["-C", "link-arg=" + RPATH]
        env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TERM_COLOR="never")
        env.pop("RUSTFLAGS", None)
        result = subprocess.run(
            ["cargo", "build", "--release", "--manifest-path", os.path.join(HERE, "rust", "Cargo.toml"),
             "--target-dir", os.path.join(HERE, "rust", "target")],
            env=env, stderr=subprocess.PIPE, text=True,
        )
        sys.stderr.write(result.stderr)
        if result.returncode:
            raise SystemExit("cargo build failed")
        plain = re.sub(r"\x1b\[[0-9;]*m", "", result.stderr)  # no colour codes in link flags
        notes = re.findall(r"native-static-libs: (.*)", plain)
        if notes:
            RUST_STATIC_LIBS[:] = sorted(set(notes[-1].split()), key=notes[-1].split().index)
        for ext in self.extensions:
            if any(o.endswith((".a", ".lib")) for o in ext.extra_objects):
                ext.extra_link_args = list(ext.extra_link_args or []) + RUST_STATIC_LIBS
        # A Rust file exporting C functions: its library (shims included), named as Antweft names it.
        release = os.path.join(HERE, "rust", "target", "release")
        for r in NATIVE["rust"]:
            shim = r["shim"]
            if WINDOWS:
                shutil.copy(os.path.join(release, shim + ".dll"), os.path.join(out, shim + ".dll"))
                shutil.copy(os.path.join(release, shim + ".dll.lib"), os.path.join(out, shim + ".dll.lib"))
                continue
            built = os.path.join(release, "lib" + shim + (".dylib" if MACOS else ".so"))
            dest = os.path.join(out, lib_file(r["lib"]))
            shutil.copy(built, dest)
            if MACOS:
                subprocess.check_call(["install_name_tool", "-id", "@rpath/" + os.path.basename(dest), dest])

    def go(self, out):
        lib = GO_STEM + ".dll" if WINDOWS else "lib" + GO_STEM + (".dylib" if MACOS else ".so")
        dest = os.path.join(out, lib)
        # cgo finds the project's headers (and C stand-ins for C++'s), and links the core's libraries.
        dirs = {{os.path.join(HERE, "cshims")}}
        for folder, _, names in os.walk(os.path.join(HERE, "src")):
            if any(n.endswith((".h", ".hh", ".hpp")) for n in names):
                dirs.add(folder)
        cflags = os.environ.get("CGO_CFLAGS", "-O2 -g") + "".join(' "-I%s"' % d for d in sorted(dirs))
        ldflags = os.environ.get("CGO_LDFLAGS", "-O2 -g")
        core = [l["lib"] for l in NATIVE["libs"]] + [r["lib"] for r in NATIVE["rust"]]
        for name in core:
            if WINDOWS:
                ldflags += ' "%s"' % os.path.join(out, import_lib(name))
            else:
                ldflags += ' "-L%s" "-l%s"' % (out, name)
        if core and not WINDOWS:
            ldflags += " " + RPATH
        env = dict(os.environ, CGO_ENABLED="1", GOFLAGS="-mod=mod", CGO_CFLAGS=cflags, CGO_LDFLAGS=ldflags)
        subprocess.check_call(
            ["go", "build", "-buildmode=c-shared", "-trimpath", "-buildvcs=false", "-o", dest, "./main"],
            cwd=os.path.join(HERE, "go"), env=env,
        )
        # The extensions load the Go library from their own folder.
        header = os.path.splitext(dest)[0] + ".h"
        if os.path.exists(header):
            os.remove(header)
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
        native_json = py_str(&native_json),
        syslibs_json = py_str(&syslibs_json),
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

/// The C++ standard as CMake's number: `c++17` → (17, false), `gnu++20` → (20, true).
fn cxx_standard(std: &str) -> (String, bool) {
    let gnu = std.starts_with("gnu");
    let n = std.trim_start_matches("gnu++").trim_start_matches("c++");
    let n = match n {
        "2a" => "20",
        "2b" | "2c" => "23",
        "1z" => "17",
        n => n,
    };
    (n.to_string(), gnu)
}

/// A core library's sources and extra include folders (project-relative): a library folder's
/// every source and `include/`, or the one file.
fn lib_sources(l: &serde_json::Value) -> (Vec<String>, Vec<String>) {
    let strings = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    match l["sources"].as_array() {
        Some(_) => (strings(&l["sources"]), strings(&l["include_dirs"])),
        None => (
            vec![l["source"].as_str().unwrap_or_default().to_string()],
            Vec::new(),
        ),
    }
}

/// The generated C++ class wrappers a core library compiles in (paths in the ejected project).
fn class_wrappers(l: &serde_json::Value) -> Vec<String> {
    if l["classes"].as_bool() != Some(true) {
        return Vec::new();
    }
    let module = l["module"].as_str().unwrap_or_default();
    match l["class_api"].as_array() {
        Some(ix) => ix
            .iter()
            .filter_map(serde_json::Value::as_u64)
            .map(|i| format!("ext/{module}.{i}.classes.cpp"))
            .collect(),
        None => vec![format!("ext/{module}.classes.cpp")],
    }
}

/// The CMake function a target's system libraries go through (antweft.toml's [c], or a file's own
/// `// antweft:` lines): pkg-config packages through `pkg_check_modules`, library folders also as rpaths.
const CMAKE_SYSLIBS: &str = "\n# System libraries a C or C++ file asks for (antweft.toml's [c], or its own `// antweft:` lines).\n\
function(antweft_syslibs t)\n\
\x20 cmake_parse_arguments(A \"\" \"\" \"PKG;INCLUDE;LIBDIRS;LIBS;DEFINES;CFLAGS;LDFLAGS\" ${ARGN})\n\
\x20 if(A_PKG)\n\
\x20   find_package(PkgConfig REQUIRED)\n\
\x20   pkg_check_modules(${t}_pkg REQUIRED IMPORTED_TARGET ${A_PKG})\n\
\x20   target_link_libraries(${t} PRIVATE PkgConfig::${t}_pkg)\n\
\x20 endif()\n\
\x20 if(A_INCLUDE)\n    target_include_directories(${t} PRIVATE ${A_INCLUDE})\n  endif()\n\
\x20 if(A_DEFINES)\n    target_compile_definitions(${t} PRIVATE ${A_DEFINES})\n  endif()\n\
\x20 if(A_CFLAGS)\n    target_compile_options(${t} PRIVATE ${A_CFLAGS})\n  endif()\n\
\x20 foreach(d ${A_LIBDIRS})\n\
\x20   get_filename_component(d \"${d}\" ABSOLUTE BASE_DIR \"${CMAKE_CURRENT_SOURCE_DIR}\")\n\
\x20   target_link_directories(${t} PRIVATE \"${d}\")\n\
\x20   if(UNIX)\n      target_link_options(${t} PRIVATE \"LINKER:-rpath,${d}\")\n    endif()\n\
\x20 endforeach()\n\
\x20 if(A_LIBS)\n    target_link_libraries(${t} PRIVATE ${A_LIBS})\n  endif()\n\
\x20 if(A_LDFLAGS)\n    target_link_options(${t} PRIVATE ${A_LDFLAGS})\n  endif()\n\
endfunction()\n";

/// `CMakeLists.txt`: the shared native core's libraries (named `lib<name>` everywhere, beside
/// each other, finding each other by rpath), and with `ANTWEFT_EXTENSIONS` (on by default) the C
/// and C++ modules' Python extensions. `setup.py` builds only the libraries with it.
fn cmake_lists(
    name: &str,
    libs: &[serde_json::Value],
    rust: &[serde_json::Value],
    c_modules: &[&project::SourceFile],
    syslibs: &BTreeMap<String, NativeLibs>,
) -> String {
    use std::fmt::Write as _;
    // A target's system libraries: a call to antweft_syslibs (defined below when any are used).
    let sys = |t: &str, module: Option<&str>| -> String {
        let Some(l) = module.and_then(|m| syslibs.get(m)) else {
            return String::new();
        };
        let q = |v: &[String]| v.iter().map(|x| format!(" \"{x}\"")).collect::<String>();
        format!(
            "antweft_syslibs({t} PKG{} INCLUDE{} LIBDIRS{} LIBS{} DEFINES{} CFLAGS{} LDFLAGS{})\n",
            q(&l.pkg_config),
            q(&l.include_dirs),
            q(&l.library_dirs),
            q(&l.libraries),
            q(&l.defines),
            q(&l.cflags),
            q(&l.ldflags)
        )
    };
    let target = |s: &str| format!("aw_{}", s.replace(['-', '.'], "_"));
    let mut s = format!(
        "# Ejected from Antweft {version}. Yours now: edit freely.\n\
         # The C and C++ libraries every language links (lib<name>, beside each other), and the C and C++\n\
         # modules' Python extensions. setup.py builds the libraries with this, then Rust, Go and Python.\n\
         cmake_minimum_required(VERSION 3.20)\nproject({proj} LANGUAGES C CXX)\n\n\
         option(ANTWEFT_EXTENSIONS \"Also build the C and C++ modules' Python extensions\" ON)\n\
         if(NOT ANTWEFT_OUT)\n  set(ANTWEFT_OUT \"${{CMAKE_BINARY_DIR}}/out\")\nendif()\n\
         set(CMAKE_POSITION_INDEPENDENT_CODE ON)\n\
         # C11 everywhere; MSVC also needs to be asked for C11 atomics (<stdatomic.h>).\n\
         set(CMAKE_C_STANDARD 11)\n\
         if(MSVC)\n  add_compile_options($<$<COMPILE_LANGUAGE:C>:/experimental:c11atomics>)\nendif()\n\
         set(CMAKE_WINDOWS_EXPORT_ALL_SYMBOLS ON)\n\
         set(CMAKE_SHARED_LIBRARY_PREFIX \"lib\")\nset(CMAKE_IMPORT_LIBRARY_PREFIX \"lib\")\n\
         set(CMAKE_MACOSX_RPATH ON)\nset(CMAKE_BUILD_WITH_INSTALL_NAME_DIR ON)\nset(CMAKE_INSTALL_NAME_DIR \"@rpath\")\n\
         if(APPLE)\n  set(CMAKE_BUILD_RPATH \"@loader_path\")\nelseif(UNIX)\n  set(CMAKE_BUILD_RPATH \"$ORIGIN\")\nendif()\n\
         foreach(kind LIBRARY RUNTIME ARCHIVE)\n  set(CMAKE_${{kind}}_OUTPUT_DIRECTORY \"${{ANTWEFT_OUT}}\")\n\
         \x20 foreach(cfg DEBUG RELEASE RELWITHDEBINFO MINSIZEREL)\n    set(CMAKE_${{kind}}_OUTPUT_DIRECTORY_${{cfg}} \"${{ANTWEFT_OUT}}\")\n\
         \x20 endforeach()\nendforeach()\n\
         find_package(Python 3.11 COMPONENTS Interpreter Development.Module REQUIRED)\n{syslibs_fn}",
        version = crate::VERSION,
        syslibs_fn = if syslibs.is_empty() { "" } else { CMAKE_SYSLIBS },
        proj = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>(),
    );
    // Rust's C-ABI libraries C files call: built by cargo (between the two CMake passes setup.py
    // makes), found in ANTWEFT_OUT.
    let mut imported: Vec<String> = Vec::new();
    for l in libs {
        for r in l["rust_uses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str())
        {
            if imported.iter().any(|i| i == r) {
                continue;
            }
            imported.push(r.to_string());
            let Some(info) = rust.iter().find(|x| x["lib"].as_str() == Some(r)) else {
                continue;
            };
            let shim = info["shim"].as_str().unwrap_or_default();
            let t = target(&format!("rust_{r}"));
            let _ = write!(
                s,
                "\n# lib{r}: a Rust file's C-ABI library, built by cargo.\nadd_library({t} SHARED IMPORTED)\n\
                 if(WIN32)\n  set_target_properties({t} PROPERTIES IMPORTED_LOCATION \"${{ANTWEFT_OUT}}/{shim}.dll\" IMPORTED_IMPLIB \"${{ANTWEFT_OUT}}/{shim}.dll.lib\")\n\
                 else()\n  set_target_properties({t} PROPERTIES IMPORTED_LOCATION \"${{ANTWEFT_OUT}}/lib{r}${{CMAKE_SHARED_LIBRARY_SUFFIX}}\" IMPORTED_NO_SONAME TRUE)\nendif()\n"
            );
        }
    }
    for l in libs {
        let lib = l["lib"].as_str().unwrap_or_default();
        let t = target(lib);
        match l["kind"].as_str() {
            Some("exports") => {
                let _ = write!(
                    s,
                    "\n# The @antweft.export Python functions, for native code to call by name.\n\
                     add_library({t} SHARED ext/antweft_exports.c)\nset_target_properties({t} PROPERTIES OUTPUT_NAME {lib} C_STANDARD 11)\n\
                     target_link_libraries({t} PRIVATE Python::Module)\n"
                );
            }
            Some(kind) => {
                let source = l["source"].as_str().unwrap_or_default();
                let dir = Path::new(source)
                    .parent()
                    .map(project::display)
                    .unwrap_or_default();
                let (srcs, includes) = lib_sources(l);
                let mut srcs: Vec<String> = srcs.iter().map(|x| format!("src/{x}")).collect();
                srcs.extend(class_wrappers(l));
                let mut includes: Vec<String> = includes.iter().map(|d| format!("\"src/{d}\"")).collect();
                includes.push(format!("\"src/{dir}\""));
                let _ = write!(
                    s,
                    "\nadd_library({t} SHARED {})\nset_target_properties({t} PROPERTIES OUTPUT_NAME {lib})\n\
                     target_include_directories({t} PRIVATE {})\n",
                    srcs.join(" "),
                    includes.join(" ")
                );
                s.push_str(&sys(&t, l["module"].as_str()));
                if kind == "cpp" {
                    let (n, gnu) = cxx_standard(l["std"].as_str().unwrap_or("c++20"));
                    let _ = writeln!(
                        s,
                        "set_target_properties({t} PROPERTIES CXX_STANDARD {n} CXX_STANDARD_REQUIRED ON CXX_EXTENSIONS {})",
                        if gnu { "ON" } else { "OFF" }
                    );
                }
                let uses: Vec<String> = l["uses"]
                    .as_array()
                    .map(|u| {
                        u.iter()
                            .filter_map(|x| x.as_str())
                            .map(target)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .chain(
                        l["rust_uses"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|r| r.as_str())
                            .map(|r| target(&format!("rust_{r}"))),
                    )
                    .collect();
                if !uses.is_empty() {
                    let _ = writeln!(s, "target_link_libraries({t} PRIVATE {})", uses.join(" "));
                }
            }
            None => {}
        }
    }
    // The C and C++ modules' extensions: each links its library, or compiles its file in.
    if !c_modules.is_empty() {
        s.push_str("\nif(ANTWEFT_EXTENSIONS)\n");
        for f in c_modules {
            let m = &f.module;
            let lib = libs.iter().find(|l| l["module"].as_str() == Some(m.as_str()));
            let t = format!("aw_module_{m}");
            let src = project::display(&f.path);
            let dir = f.path.parent().map(project::display).unwrap_or_default();
            let mut includes = vec![format!("\"src/{dir}\"")];
            let sources = match (lib, &f.c_lib) {
                (Some(_), _) => format!("ext/{m}.c"),
                (None, Some(cl)) => {
                    includes.extend(
                        cl.include_dirs
                            .iter()
                            .map(|d| format!("\"src/{}\"", project::display(d))),
                    );
                    let all: Vec<String> = cl
                        .sources
                        .iter()
                        .map(|x| format!("src/{}", project::display(x)))
                        .collect();
                    format!("ext/{m}.c {}", all.join(" "))
                }
                (None, None) => format!("ext/{m}.c src/{src}"),
            };
            let _ = write!(
                s,
                "  Python_add_library({t} MODULE WITH_SOABI {sources})\n\
                 \x20 set_target_properties({t} PROPERTIES OUTPUT_NAME {m} PREFIX \"\" C_STANDARD 11)\n\
                 \x20 target_include_directories({t} PRIVATE {})\n",
                includes.join(" ")
            );
            if let Some(l) = lib {
                let _ = writeln!(
                    s,
                    "  target_link_libraries({t} PRIVATE {})",
                    target(l["lib"].as_str().unwrap_or_default())
                );
            } else if syslibs.contains_key(m) {
                s.push_str("  ");
                s.push_str(&sys(&t, Some(m)));
            }
        }
        s.push_str("endif()\n");
    }
    s
}

/// The rules_python release the ejected `MODULE.bazel` names (for Python's headers).
const RULES_PYTHON: &str = "1.5.1";

/// One C or C++ file as Bazel builds it.
struct BazelLib {
    lib: String,
    module: String,
    source: String,
    cpp: bool,
    std: Option<String>,
    uses: Vec<String>,
    /// Its C++ classes' generated `extern "C"` functions.
    wrappers: Vec<String>,
    /// A library folder's other sources and its include folders (project-relative).
    more_sources: Vec<String>,
    include_dirs: Vec<String>,
}

/// `MODULE.bazel` and `BUILD.bazel` for the C and C++ libraries: a `cc_library` per file and a
/// `cc_shared_library` named as Antweft names it. The Python extensions, Rust and Go stay with
/// setup.py. The `@antweft.export` functions' library builds with Python's headers from
/// rules_python, at the version that ejected the project (`py_version`).
fn bazel_files(
    name: &str,
    libs: &[serde_json::Value],
    c_modules: &[&project::SourceFile],
    syslibs: &BTreeMap<String, NativeLibs>,
    py_version: Option<(u32, u32)>,
) -> (String, String) {
    use std::fmt::Write as _;
    let exports = libs.iter().any(|l| l["kind"].as_str() == Some("exports"));
    let mut module = format!(
        "# Ejected from Antweft {}. Yours now: edit freely.\nmodule(name = \"{}\")\n\nbazel_dep(name = \"rules_cc\", version = \"0.2.29\")\nbazel_dep(name = \"platforms\", version = \"1.0.0\")\n",
        crate::VERSION,
        name.chars()
            .map(|c| if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            })
            .collect::<String>()
    );
    let (major, minor) = py_version.unwrap_or((3, 12));
    if exports {
        let _ = write!(
            module,
            "bazel_dep(name = \"rules_python\", version = \"{RULES_PYTHON}\")\n\n\
             # Python's headers for the @antweft.export library: the version that ejected this project.\n\
             python = use_extension(\"@rules_python//python/extensions:python.bzl\", \"python\")\n\
             python.toolchain(python_version = \"{major}.{minor}\", is_default = True)\n"
        );
    }
    let mut b = format!(
        "# Ejected from Antweft {}. Yours now: edit freely.\n# The project's C and C++ files as libraries; setup.py builds the Python modules.\n\
         load(\"@rules_cc//cc:defs.bzl\", \"cc_library\", \"cc_shared_library\")\n",
        crate::VERSION
    );
    let shared_name = |lib: &str| {
        format!(
            "select({{\n        \"@platforms//os:windows\": \"lib{lib}.dll\",\n\
             \x20       \"@platforms//os:macos\": \"lib{lib}.dylib\",\n        \"//conditions:default\": \"lib{lib}.so\",\n    }})"
        )
    };
    if exports {
        // Python's own symbols come from the process that loads it, as for an extension module;
        // Windows links Python's import library.
        let lib = antweft_build::core::EXPORTS_LIB;
        let _ = write!(
            b,
            "\n# The @antweft.export Python functions, for native code to call by name.\ncc_library(\n    name = \"{lib}\",\n    \
             srcs = [\"ext/{lib}.c\"],\n    deps = [\"@rules_python//python/cc:current_py_cc_headers\"] + select({{\n        \
             \"@platforms//os:windows\": [\"@rules_python//python/cc:current_py_cc_libs\"],\n        \"//conditions:default\": [],\n    }}),\n    \
             linkstatic = True,\n)\n\ncc_shared_library(\n    name = \"lib{lib}\",\n    deps = [\":{lib}\"],\n    \
             user_link_flags = select({{\n        \"@platforms//os:macos\": [\"-Wl,-undefined,dynamic_lookup\"],\n        \"//conditions:default\": [],\n    }}),\n    \
             shared_lib_name = {},\n)\n",
            shared_name(lib)
        );
    }
    // A project of plain C files may have no headers: Bazel refuses an empty glob unless told.
    let headers = "glob([\"src/**/*.h\", \"src/**/*.hh\", \"src/**/*.hpp\"], allow_empty = True)";
    // Every C or C++ file: as the core describes it, or a plain module's file on its own.
    let mut entries: Vec<BazelLib> = Vec::new();
    for l in libs {
        let Some(kind @ ("c" | "cpp")) = l["kind"].as_str() else {
            continue;
        };
        let uses: Vec<String> = l["uses"]
            .as_array()
            .map(|u| u.iter().filter_map(|x| x.as_str()).map(String::from).collect())
            .unwrap_or_default();
        entries.push(BazelLib {
            lib: l["lib"].as_str().unwrap_or_default().to_string(),
            module: l["module"].as_str().unwrap_or_default().to_string(),
            source: lib_sources(l).0.first().cloned().unwrap_or_default(),
            cpp: kind == "cpp",
            std: l["std"].as_str().map(String::from),
            uses,
            wrappers: class_wrappers(l),
            more_sources: lib_sources(l).0.into_iter().skip(1).collect(),
            include_dirs: lib_sources(l).1,
        });
    }
    for f in c_modules {
        if !entries.iter().any(|e| e.module == f.module) {
            entries.push(BazelLib {
                lib: f.module.clone(),
                module: f.module.clone(),
                source: f
                    .c_lib
                    .as_ref()
                    .map_or_else(|| project::display(&f.path), |l| project::display(&l.sources[0])),
                cpp: antweft_build::is_cpp(&f.path),
                std: None,
                uses: Vec::new(),
                wrappers: Vec::new(),
                more_sources: f
                    .c_lib
                    .iter()
                    .flat_map(|l| l.sources.iter().skip(1).map(|x| project::display(x)))
                    .collect(),
                include_dirs: f
                    .c_lib
                    .iter()
                    .flat_map(|l| l.include_dirs.iter().map(|x| project::display(x)))
                    .collect(),
            });
        }
    }
    for BazelLib {
        lib,
        module,
        source,
        cpp,
        std,
        uses,
        wrappers,
        more_sources,
        include_dirs,
    } in entries
    {
        let dir = Path::new(&source)
            .parent()
            .map(project::display)
            .unwrap_or_default();
        let mut includes = vec![if dir.is_empty() {
            "\"src\"".to_string()
        } else {
            format!("\"src/{dir}\"")
        }];
        includes.extend(include_dirs.iter().map(|d| format!("\"src/{d}\"")));
        let include = includes.join(", ");
        let mut srcs = vec![format!("\"src/{source}\"")];
        srcs.extend(more_sources.iter().map(|x| format!("\"src/{x}\"")));
        srcs.extend(wrappers.iter().map(|w| format!("\"{w}\"")));
        let mut copts: Vec<String> = match (cpp, std) {
            (true, Some(s)) => vec![format!("-std={s}")],
            (true, None) => vec!["-std=c++20".to_string()],
            _ => Vec::new(),
        };
        // System libraries: Bazel has no pkg-config, so its flags are this machine's, from eject time.
        let mut linkopts: Vec<String> = Vec::new();
        let mut sys_note = String::new();
        if let Some(l) = syslibs.get(&module) {
            match antweft_build::syslibs::flags(Path::new(""), l) {
                Ok(f) => {
                    copts.extend(f.compile);
                    linkopts.extend(f.link);
                    if !l.pkg_config.is_empty() {
                        sys_note = format!(
                            "\n# pkg-config's flags for {} on the machine that ejected this; check them on others.",
                            l.pkg_config.join(", ")
                        );
                    }
                }
                Err(e) => {
                    sys_note = format!("\n# Needs system libraries Antweft couldn't resolve: {}", e.what);
                }
            }
        }
        let list = |v: &[String]| {
            v.iter()
                .map(|x| format!("\"{x}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let copts = if copts.is_empty() {
            String::new()
        } else {
            format!("\n    copts = [{}],", list(&copts))
        };
        let linkopts = if linkopts.is_empty() {
            String::new()
        } else {
            format!("\n    linkopts = [{}],", list(&linkopts))
        };
        let deps: Vec<String> = uses.iter().map(|u| format!("\":{u}\"")).collect();
        let _ = write!(
            b,
            "{sys_note}\ncc_library(\n    name = \"{lib}\",\n    srcs = [{}],\n    hdrs = {headers},\n    includes = [{include}],{copts}{linkopts}\n    deps = [{}],\n    # Only the cc_shared_library below makes lib{lib}.so; without this, both would.\n    linkstatic = True,\n)\n\n\
             cc_shared_library(\n    name = \"lib{lib}\",\n    deps = [\":{lib}\"],\n    dynamic_deps = [{}],\n\
             \x20   shared_lib_name = {},\n)\n",
            srcs.join(", "),
            deps.join(", "),
            uses.iter()
                .map(|u| format!("\":lib{u}\""))
                .collect::<Vec<_>>()
                .join(", "),
            shared_name(&lib)
        );
    }
    (module, b)
}
