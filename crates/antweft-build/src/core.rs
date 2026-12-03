//! The shared native core: Rust and Go code calling C in the same
//! project, and Go or `ctypes` calling Rust's C-ABI exports.
//!
//! - Each C file is built as a shared library, `lib<name>` in `.antweft/py/`, and its own
//!   Python module links to that library, so Python, Rust and Go share one copy of its globals
//!   (no split brain).
//! - A Rust file with `#[no_mangle] pub extern "C"` functions is also built as `lib<name>`.
//! - Rust modules and cgo link against those libraries; every library finds the others next to
//!   itself through an rpath, so nothing needs `LD_LIBRARY_PATH`.
//!
//! `name` is the file name without a leading `lib`: `core_ring.c` and `libcore_ring.c` both
//! give `libcore_ring.so`, which is what `-lcore_ring` finds.

use crate::BuildError;
use antweft_core::{Lang, Module};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct NativeCore {
    /// The folder the libraries go in: the built modules' own folder.
    pub dir: PathBuf,
    /// C modules built as libraries: (module, library name).
    pub c_libs: Vec<(String, String)>,
    /// Rust modules that export C functions: (module, library name).
    pub rust_libs: Vec<(String, String)>,
    /// C modules calling other C modules' functions: (module, the libraries it
    /// uses). `c_libs` is in dependency order: a library comes after those it uses.
    pub c_uses: Vec<(String, Vec<String>)>,
    /// C modules calling Rust files' C-ABI functions: (module, the Rust libraries it uses).
    pub c_rust_uses: Vec<(String, Vec<String>)>,
    /// C libraries built after Rust: they call Rust, directly or through another C library.
    /// Rust doesn't link them.
    pub after_rust: Vec<String>,
}

/// `core_ring` for `core_ring.c` and for `libcore_ring.c`.
pub fn lib_name(module: &str) -> String {
    match module.strip_prefix("lib") {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => module.to_string(),
    }
}

/// The library of `@antweft.export` functions, which native code calls by name.
pub const EXPORTS_LIB: &str = "antweft_exports";

/// The library's file name on this platform.
pub fn lib_file(name: &str) -> String {
    if cfg!(windows) {
        format!("lib{name}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    }
}

/// Where a library finds its neighbours at run time: the folder it was loaded from. Windows
/// already looks there for a module's DLLs.
pub fn rpath() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("-Wl,-rpath,@loader_path")
    } else if cfg!(windows) {
        None
    } else {
        Some("-Wl,-rpath,$ORIGIN")
    }
}

/// Flags that make a shared library findable by that name through the rpath.
pub fn id_flags(name: &str) -> Vec<String> {
    if cfg!(target_os = "macos") {
        vec![format!("-Wl,-install_name,@rpath/{}", lib_file(name))]
    } else if cfg!(windows) {
        Vec::new()
    } else {
        vec![format!("-Wl,-soname,{}", lib_file(name))]
    }
}

impl NativeCore {
    /// The core this project needs, if any: when a Rust file declares C functions or a Go file
    /// uses cgo while there are C files, or when a Rust file exports C functions.
    pub fn plan(
        root: &Path,
        modules: &[Module],
        dir: &Path,
        rust_abi: &[(String, antweft_scan_rust::CAbi)],
        cgo: bool,
        exports: bool,
    ) -> Result<Option<NativeCore>, BuildError> {
        let has_c = modules.iter().any(|m| m.lang == Lang::C);
        let c_uses = c_uses(root, modules)?;
        let imports_c = rust_abi.iter().any(|(_, a)| !a.imports.is_empty());
        let exporters: Vec<&String> = rust_abi
            .iter()
            .filter(|(_, a)| !a.exports.is_empty())
            .map(|(m, _)| m)
            .collect();
        // A C++ file is always a library: only the C++ driver links its standard library.
        let has_cpp = modules
            .iter()
            .any(|m| m.lang == Lang::C && crate::c::is_cpp(&m.path));
        if !((has_c && (imports_c || cgo || !c_uses.is_empty() || has_cpp))
            || !exporters.is_empty()
            || exports)
        {
            return Ok(None);
        }
        let mut core = NativeCore {
            dir: dir.to_path_buf(),
            ..NativeCore::default()
        };
        // The `@antweft.export` functions' library comes first: every other library may use it.
        if exports {
            core.c_libs.push((String::new(), EXPORTS_LIB.to_string()));
        }
        for m in c_build_order(modules, &c_uses, root)? {
            core.c_libs.push((m.name.clone(), lib_name(&m.name)));
        }
        core.c_uses = c_uses
            .into_iter()
            .map(|(m, used)| (m, used.iter().map(|u| lib_name(u)).collect()))
            .collect();
        for m in exporters {
            core.rust_libs.push((m.clone(), lib_name(m)));
        }
        // C files calling Rust's C-ABI functions: built after Rust, as is any C library calling
        // them. Rust calling one of those would be a cycle.
        for m in modules.iter().filter(|m| m.lang == Lang::C) {
            let src = std::fs::read_to_string(root.join(&m.path)).unwrap_or_default();
            let calls = antweft_scan_c::called_functions(&src);
            let used: Vec<String> = rust_abi
                .iter()
                .filter(|(_, abi)| abi.exports.iter().any(|e| calls.contains(e)))
                .map(|(rm, _)| lib_name(rm))
                .collect();
            if !used.is_empty() {
                core.c_rust_uses.push((m.name.clone(), used));
            }
        }
        let mut late: Vec<String> = core.c_rust_uses.iter().map(|(m, _)| lib_name(m)).collect();
        loop {
            let more: Vec<String> = core
                .c_uses
                .iter()
                .filter(|(m, used)| !late.contains(&lib_name(m)) && used.iter().any(|u| late.contains(u)))
                .map(|(m, _)| lib_name(m))
                .collect();
            if more.is_empty() {
                break;
            }
            late.extend(more);
        }
        for (rm, abi) in rust_abi {
            let late_defines: Vec<(&Module, String)> = modules
                .iter()
                .filter(|m| m.lang == Lang::C && late.contains(&lib_name(&m.name)))
                .flat_map(|m| c_defines(m).into_iter().map(move |d| (m, d)))
                .collect();
            if let Some((m, f)) = late_defines.iter().find(|(_, d)| abi.imports.contains(d)) {
                let rust_path = modules
                    .iter()
                    .find(|x| &x.name == rm)
                    .map(|x| antweft_core::project::display(&x.path))
                    .unwrap_or_else(|| rm.clone());
                return Err(BuildError::new(
                    format!(
                        "`{rust_path}` calls `{f}` in `{}`, which calls back into Rust: a cycle the libraries can't be linked in",
                        antweft_core::project::display(&m.path)
                    ),
                    rust_path,
                    "move the functions one side needs into a third file both can call",
                ));
            }
        }
        core.after_rust = late;
        // Two files may not make the same library (`libfoo.c` and `foo.rs`).
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (module, lib) in core.c_libs.iter().chain(&core.rust_libs) {
            if let Some((other, _)) = seen.iter().find(|(_, l)| *l == lib) {
                let path = |n: &str| {
                    modules
                        .iter()
                        .find(|m| m.name == n)
                        .map(|m| antweft_core::project::display(&m.path))
                        .unwrap_or_else(|| n.to_string())
                };
                return Err(BuildError::new(
                    format!(
                        "`{}` and `{}` would both build the library `{}`",
                        path(other),
                        path(module),
                        lib_file(lib)
                    ),
                    root.display().to_string(),
                    "rename one of them",
                ));
            }
            seen.push((module, lib));
        }
        Ok(Some(core))
    }

    /// The library a C or Rust module is built as, if it is.
    pub fn lib_of(&self, module: &str) -> Option<&str> {
        self.c_libs
            .iter()
            .chain(&self.rust_libs)
            .find(|(m, _)| m == module)
            .map(|(_, l)| l.as_str())
    }

    pub fn path(&self, lib: &str) -> PathBuf {
        self.dir.join(self.file(lib))
    }

    /// The library's file name. On Windows a Rust library keeps the name rustc built it as
    /// (`risk_matcher.dll`, not `librisk_matcher.dll`): its import library records that name,
    /// so Go and C linking against it look for that file (otherwise: error 126). A copy
    /// under a second name would load a second instance, with its own statics.
    pub fn file(&self, lib: &str) -> String {
        if cfg!(windows)
            && let Some((module, _)) = self.rust_libs.iter().find(|(_, l)| l == lib)
            && let Some(names) = antweft_gen::Names::new(module)
        {
            return format!("{}.dll", names.shim_crate);
        }
        lib_file(lib)
    }

    /// Linker flags to use `libs`, found next to the module at run time.
    pub fn link_flags<'a>(&self, libs: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut f = vec![format!("-L{}", self.dir.display())];
        for l in libs {
            f.push(self.link_arg(l));
        }
        f.extend(rpath().map(String::from));
        f
    }

    /// How a linker is given one of the project's libraries. A C library goes by its full path
    /// (it records its own soname / install name): `-lutil` would find glibc's libutil first under
    /// zig, which resolves its bundled libc names before `-L`. A Rust library
    /// on Linux has no soname, so it goes by name, which is what then gets recorded.
    pub fn link_arg(&self, lib: &str) -> String {
        let is_c = self.c_libs.iter().any(|(_, l)| l == lib);
        if cfg!(windows) {
            // The import library, by path: `-lutil` can find another `util` first here too.
            self.dir.join(format!("{lib}.lib")).to_string_lossy().into_owned()
        } else if !is_c && cfg!(target_os = "linux") {
            format!("-l{lib}")
        } else {
            self.path(lib).to_string_lossy().into_owned()
        }
    }

    pub fn c_names(&self) -> impl Iterator<Item = &str> {
        self.c_libs.iter().map(|(_, l)| l.as_str())
    }

    /// The C libraries built before Rust, which Rust links.
    pub fn c_names_before_rust(&self) -> impl Iterator<Item = &str> {
        self.c_names().filter(|l| !self.after_rust.iter().any(|a| a == l))
    }

    pub fn rust_names(&self) -> impl Iterator<Item = &str> {
        self.rust_libs.iter().map(|(_, l)| l.as_str())
    }

    /// Every library file, so stale-file cleanup leaves them alone.
    pub fn files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for l in self.c_names().chain(self.rust_names()) {
            out.push(self.file(l));
            // Its import libraries (see `install_implib`): a build that doesn't relink the library
            // still links against them.
            if cfg!(windows) {
                out.push(format!("lib{l}.dll.a"));
                out.push(format!("{l}.lib"));
            }
        }
        out
    }
}

/// Put a Windows import library beside the DLL `dll` under both names `-l<name>` looks for:
/// `lib<name>.dll.a` (MinGW: cgo, gnullvm) and `<name>.lib` (msvc: rustc, zig's msvc target).
/// Both are the same COFF import archive.
pub(crate) fn install_implib(implib: &Path, dll: &Path, name: &str) -> Result<(), BuildError> {
    for file in [format!("lib{name}.dll.a"), format!("{name}.lib")] {
        let dest = dll.with_file_name(file);
        if dest != implib {
            std::fs::copy(implib, &dest).map_err(|e| BuildError::io(e, &dest))?;
        }
    }
    Ok(())
}

/// Every function a C module defines: the ones Python calls, the skipped ones, class functions.
fn c_defines(m: &Module) -> std::collections::BTreeSet<String> {
    let mut names: std::collections::BTreeSet<String> = m.skipped.iter().map(|s| s.name.clone()).collect();
    let mut add = |f: &antweft_core::Function| {
        names.insert(f.native_name.clone().unwrap_or_else(|| f.name.clone()));
    };
    for f in &m.functions {
        add(f);
    }
    for c in &m.classes {
        for f in c
            .constructor
            .iter()
            .chain(&c.statics)
            .chain(c.methods.iter().map(|x| &x.function))
        {
            add(f);
        }
    }
    names
}

/// Which C modules call functions another C module defines: (module, used modules).
fn c_uses(root: &Path, modules: &[Module]) -> Result<Vec<(String, Vec<String>)>, BuildError> {
    let c: Vec<&Module> = modules.iter().filter(|m| m.lang == Lang::C).collect();
    if c.len() < 2 {
        return Ok(Vec::new());
    }
    let defines: Vec<(&Module, std::collections::BTreeSet<String>)> =
        c.iter().map(|m| (*m, c_defines(m))).collect();
    let mut out = Vec::new();
    for m in &c {
        let src = std::fs::read_to_string(root.join(&m.path))
            .map_err(|e| BuildError::io(e, &root.join(&m.path)))?;
        let calls = antweft_scan_c::called_functions(&src);
        let own = &defines.iter().find(|(d, _)| d.name == m.name).expect("listed").1;
        let used: Vec<String> = defines
            .iter()
            .filter(|(d, defs)| {
                d.name != m.name && calls.iter().any(|f| defs.contains(f) && !own.contains(f))
            })
            .map(|(d, _)| d.name.clone())
            .collect();
        if !used.is_empty() {
            out.push((m.name.clone(), used));
        }
    }
    Ok(out)
}

/// C modules ordered so each comes after the ones it uses; a cycle is the user's to break.
fn c_build_order<'a>(
    modules: &'a [Module],
    uses: &[(String, Vec<String>)],
    root: &Path,
) -> Result<Vec<&'a Module>, BuildError> {
    let c: Vec<&Module> = modules.iter().filter(|m| m.lang == Lang::C).collect();
    let deps = |name: &str| {
        uses.iter()
            .find(|(m, _)| m == name)
            .map(|(_, u)| u.clone())
            .unwrap_or_default()
    };
    let mut done: Vec<&Module> = Vec::new();
    while done.len() < c.len() {
        let ready: Vec<&Module> = c
            .iter()
            .filter(|m| !done.iter().any(|d| d.name == m.name))
            .filter(|m| deps(&m.name).iter().all(|u| done.iter().any(|d| &d.name == u)))
            .copied()
            .collect();
        if ready.is_empty() {
            let stuck: Vec<String> = c
                .iter()
                .filter(|m| !done.iter().any(|d| d.name == m.name))
                .map(|m| antweft_core::project::display(&m.path))
                .collect();
            return Err(BuildError::new(
                format!("{} call each other's functions in a cycle", stuck.join(" and ")),
                root.display().to_string(),
                "move the functions they share into a third C file both call",
            ));
        }
        done.extend(ready);
    }
    Ok(done)
}
