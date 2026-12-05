//! The C path: preprocess for scanning, compile the user's file, link the extension.
//!
//! There is no shim: the generated extension calls the user's functions directly. The user's
//! `.c` is compiled on its own, from the project folder with its relative path, so its warnings
//! and errors read `mathx.c:3:5`, exactly as the user would see them from their compiler.

use crate::python::Python;
use crate::toolchain::{CCompiler, Toolchain};
use crate::{BuildError, Built, Log, link_command, newer_than, write_if_changed};
use antweft_core::Module;
use antweft_gen::Names;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The width of C `long` on this platform (32-bit on Windows).
pub fn long_bits() -> u8 {
    if cfg!(windows) { 32 } else { 64 }
}

/// Preprocess `file` (relative to `root`) and keep only its own lines (`antweft_scan_c::own_lines`
/// does the keeping; this runs the compiler). Returns the compiler's full `-E` output.
pub fn preprocess(cc: &CCompiler, root: &Path, file: &Path) -> Result<String, BuildError> {
    let sys = crate::syslibs::for_file(root, file)?;
    preprocess_with(cc, root, file, &[], &sys.compile)
}

/// [`preprocess`], with extra folders for `#include "..."` (a cgo preamble's headers sit next
/// to the Go file, not next to the copy being preprocessed).
pub fn preprocess_with(
    cc: &CCompiler,
    root: &Path,
    file: &Path,
    include: &[&Path],
    flags: &[String],
) -> Result<String, BuildError> {
    let mut cmd = cc.command();
    cmd.push("-E".into());
    for dir in include {
        cmd.push(format!("-I{}", dir.display()));
    }
    // System libraries' include folders and defines (`syslibs`), as the compile will have them.
    cmd.extend(flags.iter().cloned());
    if file
        .extension()
        .is_some_and(|e| e == "h" || e == "hpp" || e == "hh")
    {
        cmd.extend(["-x".into(), "c".into()]);
    }
    cmd.push(file.to_string_lossy().into_owned());
    let out = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(root)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start the C compiler `{}`: {e}", cmd[0]),
                "scanning C files",
                "run `antweft doctor` to check the toolchains",
            )
        })?;
    if !out.status.success() {
        let shown = file.display();
        let mut err = BuildError::new(
            format!("`{shown}` couldn't be preprocessed"),
            shown.to_string(),
            "fix the error shown above (often a missing #include), then run this again",
        );
        err.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
        return Err(err);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Is this a C++ file?
/// A C module's source text: its file, or every source of a library folder together (for
/// finding which functions it calls).
pub(crate) fn module_text(root: &Path, m: &antweft_core::Module) -> String {
    match &m.c_lib {
        Some(l) => l
            .sources
            .iter()
            .map(|s| std::fs::read_to_string(root.join(s)).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n"),
        None => std::fs::read_to_string(root.join(&m.path)).unwrap_or_default(),
    }
}

pub fn is_cpp(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| matches!(e.to_str(), Some("cpp" | "cc" | "cxx")))
}

/// A C++ file's header: the same stem with `.hpp`, `.hh` or `.h`.
pub fn cpp_header(root: &Path, path: &Path) -> Option<PathBuf> {
    ["hpp", "hh", "h"]
        .iter()
        .map(|e| path.with_extension(e))
        .find(|h| root.join(h).is_file())
}

/// The C++ standard a C++ file chose (`// antweft: std = c++17`), else `cpp-std` in
/// antweft.toml, else C++20.
pub(crate) fn cpp_std(source: &str) -> String {
    source
        .lines()
        .take_while(|l| l.trim().is_empty() || l.trim_start().starts_with("//"))
        .find_map(|l| {
            let t = l.trim_start().trim_start_matches('/').trim();
            let v = t
                .strip_prefix("antweft:")?
                .trim()
                .strip_prefix("std")?
                .trim()
                .trim_start_matches('=')
                .trim();
            Some(v.trim_matches('"').to_string())
        })
        .filter(|v| v.starts_with("c++") || v.starts_with("gnu++"))
        .or_else(|| antweft_core::config::current().cpp_std.clone())
        .unwrap_or_else(|| "c++20".into())
}

/// C stand-ins for the C++ names of the C headers (`<cstdint>` → `<stdint.h>`), so a C++ header
/// that includes them outside `#ifdef __cplusplus` still reads as C: for scanning, for cgo.
/// Never on a C++ compile, where the real ones are wanted.
pub fn c_shims(root: &Path) -> Result<PathBuf, BuildError> {
    const SHIMS: &[(&str, &str)] = &[
        ("cstdint", "stdint.h"),
        ("cstddef", "stddef.h"),
        ("cstdlib", "stdlib.h"),
        ("cstdio", "stdio.h"),
        ("cstring", "string.h"),
        ("cmath", "math.h"),
        ("climits", "limits.h"),
        ("cfloat", "float.h"),
        ("cstdbool", "stdbool.h"),
        ("cassert", "assert.h"),
        ("cerrno", "errno.h"),
        ("cctype", "ctype.h"),
        ("ctime", "time.h"),
        ("cinttypes", "inttypes.h"),
        ("cstdarg", "stdarg.h"),
    ];
    // C++-only headers a C++ header may include outside `#ifdef __cplusplus`: empty when read
    // as C (the C++ declarations that need them are read by `cpp::classes`, not as C).
    const CXX_ONLY: &[&str] = &[
        "string",
        "string_view",
        "vector",
        "array",
        "map",
        "unordered_map",
        "set",
        "unordered_set",
        "list",
        "deque",
        "memory",
        "optional",
        "variant",
        "functional",
        "utility",
        "algorithm",
        "numeric",
        "tuple",
        "stdexcept",
        "exception",
        "new",
        "iostream",
        "ostream",
        "istream",
        "sstream",
        "fstream",
        "iosfwd",
        "mutex",
        "atomic",
        "thread",
        "chrono",
        "span",
        "type_traits",
        "limits",
        "initializer_list",
    ];
    let dir = root.join(".antweft").join("cshims");
    for (cxx, c) in SHIMS {
        write_if_changed(
            &dir.join(cxx),
            &format!("/* Generated by Antweft: <{cxx}> read as C. */\n#include <{c}>\n"),
        )?;
    }
    for cxx in CXX_ONLY.iter().filter(|h| !h.ends_with(".h")) {
        write_if_changed(
            &dir.join(cxx),
            &format!("/* Generated by Antweft: <{cxx}> is C++ only; empty when read as C. */\n"),
        )?;
    }
    Ok(dir)
}

/// Does a line marker's path name `file`? Compilers write it as given, relative or absolute.
pub fn same_file(root: &Path, marker: &str, file: &Path) -> bool {
    if marker.starts_with('<') {
        return false; // <built-in>, <command line>
    }
    let a = root.join(marker);
    let b = root.join(file);
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_c(
    root: &Path,
    modules: &[Module],
    py: &Python,
    tc: &Toolchain,
    color: bool,
    log: Log,
    built: &mut Built,
    warm: &crate::WarmUp,
    native: Option<&crate::core::NativeCore>,
) -> Result<(), BuildError> {
    let build_dir = root.join(".antweft").join("build");
    // With the shared C core, a library is linked after those it uses.
    let ordered: Vec<&Module> = match native {
        Some(n) => n
            .c_libs
            .iter()
            .filter_map(|(mm, _)| modules.iter().find(|m| &m.name == mm))
            .collect(),
        None => modules.iter().collect(),
    };
    for m in ordered {
        let names = Names::new(&m.name).expect("checked in build()");
        let ext_c = build_dir.join(format!("{}.c", m.name));
        write_if_changed(
            &ext_c,
            &crate::break_for_tests("c", antweft_gen::python_extension(&names, m)),
        )?;

        // 1. The user's file (or a library folder's every source), as they wrote it.
        let cpp = is_cpp(&m.path);
        let source = root.join(&m.path);
        let header: PathBuf = if cpp {
            cpp_header(root, &m.path).map_or_else(|| source.with_extension("hpp"), |h| root.join(h))
        } else {
            source.with_extension("h")
        };
        let (sources, sys, mut flags) = match &m.c_lib {
            Some(l) => (
                l.sources.clone(),
                crate::syslibs::for_files(root, &l.sources)?,
                l.include_dirs
                    .iter()
                    .map(|d| format!("-I{}", root.join(d).display()))
                    .collect::<Vec<_>>(),
            ),
            None => (
                vec![m.path.clone()],
                crate::syslibs::for_file(root, &m.path)?,
                Vec::new(),
            ),
        };
        flags.extend(sys.compile.iter().cloned());
        let mut objs_owned: Vec<PathBuf> = Vec::new();
        for (i, src) in sources.iter().enumerate() {
            let (tag, own_header) = match &m.c_lib {
                Some(_) => (format!("{}.{i}", m.name), None),
                None => (m.name.clone(), header.is_file().then_some(header.as_path())),
            };
            let (obj, deps) =
                compile_source(tc, root, &build_dir, src, &tag, &flags, own_header, color, log)?;
            // The headers it includes (from -MMD), for the fast path.
            built.inputs.extend(
                crate::state::dep_file(&deps)
                    .into_iter()
                    .map(|d| if d.is_absolute() { d } else { root.join(d) }),
            );
            objs_owned.push(obj);
        }

        // 2. The extension, linked with it.
        warm.wait()?;
        let ext = built.py_dir.join(format!("{}{}", m.name, py.ext_suffix));
        // C code commonly uses <math.h>; glibc keeps it in a separate libm.
        let mut extra: Vec<String> = if cfg!(target_os = "linux") {
            vec![String::from("-lm")]
        } else {
            Vec::new()
        };
        // System libraries it asked for (pkg-config, [c] in antweft.toml, `// antweft: link`).
        extra.extend(sys.link.iter().cloned());
        // The shared native core: the file is its own shared library,
        // which Rust, Go and this module all link to, so its globals exist once.
        let lib = native.and_then(|n| n.lib_of(&m.name).map(|l| (n, l.to_string())));
        let objects: Vec<&Path> = match &lib {
            Some((n, name)) => {
                // The project's other C libraries this file calls.
                let mut lib_extra = extra.clone();
                if let Some((_, used)) = n.c_uses.iter().find(|(mm, _)| *mm == m.name) {
                    lib_extra.extend(n.link_flags(used.iter().map(String::as_str)));
                }
                // The Rust files' C-ABI libraries it calls (built before it).
                if let Some((_, used)) = n.c_rust_uses.iter().find(|(mm, _)| *mm == m.name) {
                    lib_extra.extend(n.link_flags(used.iter().map(String::as_str)));
                }
                // The `@antweft.export` Python functions it may call.
                if n.c_names().any(|l| l == crate::core::EXPORTS_LIB) {
                    lib_extra.extend(n.link_flags([crate::core::EXPORTS_LIB]));
                }
                // A C++ file's classes: their `extern "C"` functions, in the same library.
                let mut objs: Vec<&Path> = objs_owned.iter().map(PathBuf::as_path).collect();
                let mut class_objs: Vec<PathBuf> = Vec::new();
                match &m.c_lib {
                    Some(l) => {
                        for (i, h) in l.api.iter().enumerate() {
                            let tag = format!("{}.{i}", m.name);
                            class_objs.extend(cpp_class_wrappers(
                                tc,
                                root,
                                &build_dir,
                                &tag,
                                m,
                                &root.join(h),
                                &flags,
                            )?);
                        }
                    }
                    None if cpp => {
                        class_objs.extend(cpp_class_wrappers(
                            tc, root, &build_dir, &m.name, m, &header, &flags,
                        )?);
                    }
                    None => {}
                }
                objs.extend(class_objs.iter().map(PathBuf::as_path));
                shared_library(tc, &objs, &n.path(name), name, &lib_extra, &build_dir, m)?;
                extra.extend(n.link_flags([name.as_str()]));
                Vec::new()
            }
            None => objs_owned.iter().map(PathBuf::as_path).collect(),
        };
        let fresh = build_dir.join(format!("{}.new{}", m.name, py.ext_suffix));
        let cmd = link_command(tc, py, &ext_c, &objects, &fresh, &extra, &build_dir)?;
        let link_file = build_dir.join(format!("{}.link", m.name));
        let link_text = cmd.join("\n");
        let same_link = std::fs::read_to_string(&link_file).is_ok_and(|t| t == link_text);
        let lib_path = lib.as_ref().map(|(n, name)| n.path(name));
        let mut link_inputs: Vec<&Path> = vec![&ext_c];
        link_inputs.extend(objs_owned.iter().map(PathBuf::as_path));
        if let Some(p) = &lib_path {
            link_inputs.push(p);
        }
        if same_link && newer_than(&ext, &link_inputs) {
            continue;
        }
        let out = Command::new(&cmd[0])
            .args(&cmd[1..])
            .current_dir(&build_dir)
            .output()
            .map_err(|e| {
                BuildError::new(
                    format!("couldn't start `{}`: {e}", cmd[0]),
                    "linking the Python extension",
                    "run `antweft doctor` to check the toolchains",
                )
            })?;
        if !out.status.success() {
            let output = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            // On Windows every symbol must resolve at link time, so a missing one shows up here.
            if output.contains("undefined symbol: ") {
                return Err(crate::errors::import_failure(&output, m, modules));
            }
            return Err(crate::errors::extension_failure(
                &output,
                m,
                &format!("Antweft's generated module for `{}` doesn't compile", m.name),
            ));
        }
        crate::install_module(&fresh, &ext, &build_dir, &m.name)?;
        write_if_changed(&link_file, &link_text)?;
        built.linked.push(m.name.clone());
    }
    Ok(())
}

/// A module-definition file exporting every function a C file defines: those Python calls, the
/// skipped ones (Rust or Go may still call them), destructors and class functions.
fn def_file(m: &antweft_core::Module) -> String {
    let mut fns: Vec<&antweft_core::Function> = m.functions.iter().collect();
    // A C file's skipped functions are still its symbols; a C++ file's skipped members aren't.
    let mut names: std::collections::BTreeSet<String> = if is_cpp(&m.path) {
        Default::default()
    } else {
        m.skipped.iter().map(|s| s.name.clone()).collect()
    };
    for c in &m.classes {
        fns.extend(
            c.constructor
                .iter()
                .chain(c.statics.iter())
                .chain(c.methods.iter().map(|x| &x.function)),
        );
        names.extend(c.drop.iter().cloned());
    }
    for f in fns {
        names.insert(f.native_name.clone().unwrap_or_else(|| f.name.clone()));
        names.extend(f.free_with.iter().cloned());
        names.extend(f.closes.iter().cloned());
    }
    let mut out = String::from("EXPORTS\n");
    for n in names {
        out.push_str(&format!("    {n}\n"));
    }
    out
}

/// Link one C file's object as the shared library `lib<name>`, when it
/// changed. It's replaced only after a successful link, by rename.
fn shared_library(
    tc: &Toolchain,
    objs: &[&Path],
    dest: &Path,
    name: &str,
    extra: &[String],
    build_dir: &Path,
    m: &antweft_core::Module,
) -> Result<(), BuildError> {
    // Linked under its final name in a staging folder, then moved into place: on Windows the
    // import library records the name the DLL was linked as, and everything linked against it
    // looks for that file (a `.new` name gave error 126).
    let staging = build_dir.join("staging");
    std::fs::create_dir_all(&staging).map_err(|e| BuildError::io(e, &staging))?;
    let fresh = staging.join(crate::core::lib_file(name));
    // A C++ file links with the C++ driver, which brings its standard library.
    let mut cmd = if is_cpp(&m.path) {
        tc.cc.cxx_command()
    } else {
        tc.cc.command()
    };
    cmd.push("-shared".into());
    cmd.extend(tc.cc.pic());
    cmd.extend(objs.iter().map(|o| o.to_string_lossy().into_owned()));
    cmd.extend(["-o".into(), fresh.to_string_lossy().into_owned()]);
    cmd.extend(crate::core::id_flags(name));
    // The C compiler's own target: `rust_target` is empty in a project with only C files.
    // C++ builds for MinGW (see `cxx_command`), which exports every function by itself.
    // (clang for MSVC, under `--sanitize`, builds C++ for MSVC too: it needs the list as well.)
    if tc.windows == Some(crate::toolchain::Windows::Msvc) && (!is_cpp(&m.path) || tc.cc.is_msvc_clang()) {
        // lld-link exports nothing that isn't `__declspec(dllexport)` (MinGW exports everything):
        // list every function the file defines, so Rust, Go and Python all find them.
        let def = build_dir.join(format!("{name}.def"));
        write_if_changed(&def, &def_file(m))?;
        cmd.push(tc.cc.def_arg(&def));
    }
    if cfg!(windows) {
        // An import library beside it, so `-l<name>` links on Windows too.
        let implib = dest.with_file_name(format!("lib{name}.dll.a"));
        cmd.push(tc.cc.implib_flag(&implib));
    }
    cmd.extend(extra.iter().cloned());
    // Not `<name>.lib`: on Windows that is an import library's name, which the linker may find.
    let cmd_file = build_dir.join(format!("{}.libcmd", m.name));
    let cmd_text = cmd.join("\n");
    let same = std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text);
    if same && newer_than(dest, objs) {
        return Ok(());
    }
    let out = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(build_dir)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start `{}`: {e}", cmd[0]),
                "linking a C library",
                "run `antweft doctor` to check the toolchains",
            )
        })?;
    if !out.status.success() {
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        // A function it calls that nothing defines: the user's to fix, named.
        if let Some(e) = crate::errors::undefined_symbol_error(&output, m, &[]) {
            return Err(e);
        }
        let f = m.path.display().to_string();
        let mut err = BuildError::new(
            format!(
                "`{f}` doesn't link as the shared library `{}`",
                crate::core::lib_file(name)
            ),
            f,
            "fix the errors shown above, then run this again",
        );
        err.details = Some(output);
        return Err(err);
    }
    std::fs::rename(&fresh, dest).map_err(|e| BuildError::io(e, dest))?;
    if cfg!(windows) {
        let implib = dest.with_file_name(format!("lib{name}.dll.a"));
        crate::core::install_implib(&implib, dest, name)?;
    }
    write_if_changed(&cmd_file, &cmd_text)?;
    Ok(())
}

/// Compile one C or C++ source to `<tag>.user.o` (skipped when nothing it read has changed);
/// returns the object and its `-MMD` dependency file. `own_header` (a file's same-named header)
/// counts as an input even before the first compile has recorded what it includes.
#[allow(clippy::too_many_arguments)]
fn compile_source(
    tc: &Toolchain,
    root: &Path,
    build_dir: &Path,
    src: &Path,
    tag: &str,
    flags: &[String],
    own_header: Option<&Path>,
    color: bool,
    log: Log,
) -> Result<(PathBuf, PathBuf), BuildError> {
    let obj = build_dir.join(format!("{tag}.user.o"));
    let cpp = is_cpp(src);
    let mut cmd = if cpp { tc.cc.cxx_command() } else { tc.cc.command() };
    let deps = build_dir.join(format!("{tag}.user.d"));
    cmd.extend(["-c", "-O2"].map(String::from));
    cmd.extend(tc.cc.pic());
    if cpp {
        let text = std::fs::read_to_string(root.join(src)).unwrap_or_default();
        cmd.push(format!("-std={}", cpp_std(&text)));
    }
    cmd.extend(flags.iter().cloned());
    cmd.extend(["-MMD", "-MF"].map(String::from));
    cmd.push(deps.to_string_lossy().into_owned());
    if color {
        cmd.push("-fdiagnostics-color=always".into());
    }
    cmd.push(src.to_string_lossy().into_owned());
    cmd.push("-o".into());
    cmd.push(obj.to_string_lossy().into_owned());
    let source = root.join(src);
    // Every header the last compile read (from -MMD), so editing an included header
    // recompiles too, not just the .c and its same-named .h.
    let included: Vec<PathBuf> = crate::state::dep_file(&deps)
        .into_iter()
        .map(|d| if d.is_absolute() { d } else { root.join(d) })
        .collect();
    let mut inputs: Vec<&Path> = vec![&source];
    inputs.extend(own_header);
    inputs.extend(included.iter().map(PathBuf::as_path));
    let cmd_file = build_dir.join(format!("{tag}.compile"));
    let cmd_text = cmd.join("\n");
    let same_cmd = std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text);
    if !(same_cmd && newer_than(&obj, &inputs)) {
        let out = Command::new(&cmd[0])
            .args(&cmd[1..])
            .current_dir(root)
            .output()
            .map_err(|e| {
                BuildError::new(
                    format!("couldn't start the C compiler `{}`: {e}", cmd[0]),
                    "compiling C",
                    "run `antweft doctor` to check the toolchains",
                )
            })?;
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        if !out.status.success() {
            let f = src.display().to_string();
            let mut err = BuildError::new(
                format!("`{f}` doesn't compile"),
                f,
                "fix the errors shown above, then run this again",
            );
            err.details = Some(stderr);
            return Err(err);
        }
        if !stderr.trim().is_empty() {
            log(stderr.trim_end()); // warnings about the user's code
        }
        write_if_changed(&cmd_file, &cmd_text)?;
    }
    Ok((obj, deps))
}

/// The module's sources: a library folder's, or its one file.
pub fn module_sources(m: &antweft_core::Module) -> Vec<PathBuf> {
    match &m.c_lib {
        Some(l) => l.sources.clone(),
        None => vec![m.path.clone()],
    }
}

/// Whether `header`'s functions outside `extern "C"` are C++ functions for this module (see
/// [`crate::cpp::free_functions_cross`]).
pub fn free_functions_cross(root: &Path, m: &antweft_core::Module, header: &Path) -> bool {
    crate::cpp::free_functions_cross(root, &module_sources(m), header)
}

/// A C++ file's classes as `extern "C"` functions (see `cpp`), compiled beside it with the same
/// standard; `None` when its header has no class Python can make.
fn cpp_class_wrappers(
    tc: &Toolchain,
    root: &Path,
    build_dir: &Path,
    tag: &str,
    m: &antweft_core::Module,
    header: &Path,
    flags: &[String],
) -> Result<Option<PathBuf>, BuildError> {
    let Ok(text) = std::fs::read_to_string(header) else {
        return Ok(None);
    };
    let classes = crate::cpp::classes_of(&text, free_functions_cross(root, m, header));
    if !crate::cpp::needs_wrappers(&classes) {
        return Ok(None);
    }
    let src = build_dir.join(format!("{tag}.classes.cpp"));
    let include = header.to_string_lossy().replace('\\', "/");
    write_if_changed(&src, &crate::cpp::cpp_wrappers(&include, &classes))?;
    let obj = build_dir.join(format!("{tag}.classes.o"));
    let user = std::fs::read_to_string(root.join(&m.path)).unwrap_or_default();
    let mut cmd = tc.cc.cxx_command();
    cmd.extend(["-c", "-O2"].map(String::from));
    cmd.extend(tc.cc.pic());
    cmd.push(format!("-std={}", cpp_std(&user)));
    cmd.extend(flags.iter().cloned());
    cmd.push(src.to_string_lossy().into_owned());
    cmd.extend(["-o".into(), obj.to_string_lossy().into_owned()]);
    let cmd_file = build_dir.join(format!("{tag}.classes.compile"));
    let cmd_text = cmd.join("\n");
    if std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text) && newer_than(&obj, &[&src, header]) {
        return Ok(Some(obj));
    }
    let out = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(root)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start the C++ compiler `{}`: {e}", cmd[0]),
                "compiling C++",
                "run `antweft doctor` to check the toolchains",
            )
        })?;
    if !out.status.success() {
        let shown = header.strip_prefix(root).unwrap_or(header).display().to_string();
        let mut err = BuildError::new(
            format!("the C++ classes in `{shown}` can't be wrapped for Python"),
            shown,
            "check that each public constructor and method is declared as written, or mark the class's \
             members private to leave them out",
        );
        err.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
        return Err(err);
    }
    write_if_changed(&cmd_file, &cmd_text)?;
    Ok(Some(obj))
}
