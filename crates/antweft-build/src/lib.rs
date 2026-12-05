//! Drives the toolchains and keeps errors pointing at the user's own files.
//!
//! - Builds with cargo and a C compiler (zig cc, or the system's `cc` on macOS and Linux), and
//!   picks the Windows toolchain itself: msvc when Visual Studio or Build Tools are found,
//!   otherwise gnullvm with zig's libunwind.
//! - Skips work whose inputs are unchanged, by content hash.
//! - Maps every compiler error to the user's file and line; an error inside generated code is
//!   reported as Antweft's own bug.
//!
//! Layout of the hidden folder:
//!
//! ```text
//! .antweft/rust/     the Rust workspace (antweft-gen) and its target/ folder
//! .antweft/build/    generated C, link commands, the Rust native-library list
//! .antweft/py/       the built extension modules; `antweft run` puts this on Python's path
//! ```

mod c;
pub mod core;
pub mod cpp;
mod deps;
mod errors;
mod exports;
pub mod go;
pub mod lock;
pub mod pydeps;
pub mod python;
pub mod state;
pub mod syslibs;
pub mod toolchain;
pub mod wasm;
pub mod zig;

pub use c::{c_shims, cpp_header, is_cpp, long_bits, preprocess, preprocess_with, same_file};

use antweft_core::{Lang, Module};
use antweft_gen::Names;
use python::Python;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime};
use toolchain::{CCompiler, Toolchain, Windows};

/// Every generated shim crate's name starts with this (`antweft_gen::Names`).
const SHIM_PREFIX: &str = "antweft_shim_";

/// Where bug reports go.
pub const ISSUES: &str = "https://github.com/ram58/ANTWeft/issues";

/// Antweft's Python runtime package, written next to the built modules.
pub(crate) const RUNTIME_PY: &str = include_str!("../../../python/antweft/__init__.py");
/// The runtime half of a Wasm build's Python modules.
pub(crate) const WASM_PY: &str = include_str!("../../../python/antweft/_wasm.py");

/// A build problem in the "what happened / where / what next" shape, plus any compiler output
/// the user needs to see first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError {
    pub what: String,
    pub location: String,
    pub next: String,
    /// Compiler output, printed before the summary (or, for a bug, kept for the bug report).
    pub details: Option<String>,
    /// The problem is in Antweft, not in the user's code: the details stay out of the user's
    /// way and go into the bug report instead.
    pub bug: bool,
    /// Something Antweft can do about it, with the user's consent.
    pub fix: Option<Fix>,
    /// Errors from the other languages, built at the same time: shown before this one, in
    /// the order Rust, C, Go.
    pub more: Box<[BuildError]>,
}

/// A fix Antweft can apply itself once the user agrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// Download zig into Antweft's cache (see `zig::download`).
    DownloadZig,
    /// Download wasmtime into Antweft's cache (see `wasm::download_wasmtime`, M6).
    DownloadWasmtime,
}

impl BuildError {
    pub fn new(what: impl Into<String>, location: impl Into<String>, next: impl Into<String>) -> Self {
        BuildError {
            what: what.into(),
            location: location.into(),
            next: next.into(),
            details: None,
            bug: false,
            fix: None,
            more: Box::default(),
        }
    }

    /// An error in Antweft itself, e.g. generated code that doesn't compile.
    pub fn bug(what: impl Into<String>, location: impl Into<String>, details: impl Into<String>) -> Self {
        BuildError {
            what: what.into(),
            location: location.into(),
            next: format!(
                "this is a bug in Antweft, not in your code; run `antweft bug-report`, check the file \
                 it writes, and attach it to an issue at {ISSUES}"
            ),
            details: Some(details.into()),
            bug: true,
            fix: None,
            more: Box::default(),
        }
    }

    pub fn io(e: std::io::Error, _path: &Path) -> Self {
        BuildError::new(
            format!("couldn't write Antweft's build files: {e}"),
            "the hidden .antweft/ folder",
            "check that the project folder is writable, or run `antweft clean` and try again",
        )
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.what)
    }
}

/// What a build did.
#[derive(Debug, Default)]
pub struct Built {
    /// The folder to put on Python's import path.
    pub py_dir: PathBuf,
    /// Modules whose extension was (re)linked this time.
    pub linked: Vec<String>,
    /// `(module, function, reason)` for functions `check` accepts but this version can't build.
    pub not_built: Vec<(String, String, String)>,
    /// Every file the build read: sources, headers, files cargo and the C compiler report.
    pub inputs: Vec<PathBuf>,
    /// Every file `antweft run` needs from the build: the modules and the runtime package.
    pub outputs: Vec<PathBuf>,
}

/// Progress messages, shown while a build runs.
pub type Log<'a> = &'a mut dyn FnMut(&str);

/// Build every module (Rust and C) found under `root`, an absolute path.
pub fn build(
    root: &Path,
    modules: &[Module],
    py: &Python,
    tc: &Toolchain,
    color: bool,
    log: Log,
) -> Result<Built, BuildError> {
    // cgo builds for MinGW and the sanitizer for MSVC: on Windows the two can't meet.
    if tc.cc.is_msvc_clang()
        && let Some(m) = modules.iter().find(|m| m.lang == antweft_core::Lang::Go)
    {
        return Err(BuildError::new(
            "Go files can't be built with --sanitize on Windows: cgo needs MinGW, and the sanitizer MSVC",
            m.path.display().to_string(),
            "run Go code under --sanitize on Linux or macOS, or leave it out here with antweft.toml's `exclude`",
        ));
    }
    let out = root.join(".antweft");
    let build_dir = out.join("build");
    let py_dir = out.join("py");
    for d in [&build_dir, &py_dir] {
        std::fs::create_dir_all(d).map_err(|e| BuildError::io(e, d))?;
    }
    // Sanitized on Windows: ASan's runtime DLL beside the modules, and the launcher Python runs
    // in, which has that runtime from the start (see `asan_launcher`).
    if tc.cc.is_msvc_clang() {
        let dll = toolchain::windows_asan_runtime()?;
        copy_if_changed(&dll, &py_dir)?;
        copy_if_changed(&dll, &build_dir)?;
        asan_launcher(&build_dir, py, tc)?;
    }
    // Keep everything in here out of version control, without touching the user's files.
    write_if_changed(&out.join(".gitignore"), "# Generated by Antweft.\n*\n")?;
    // `antweft.lock`: its resolved files go back where they're missing, and with
    // --locked the toolchains must match it.
    let lock = lock::read(root)?;
    let toolchains = toolchain_versions(py, tc, modules)?;
    if lock::locked() {
        let Some(l) = &lock else {
            return Err(BuildError::new(
                format!("--locked, but there's no {}", lock::FILE),
                root.display().to_string(),
                format!(
                    "build once without --locked to write {}, and commit it",
                    lock::FILE
                ),
            ));
        };
        lock::check_toolchains(l, &toolchains)?;
    }
    if let Some(l) = &lock {
        lock::restore(root, l)?;
    }
    // The runtime package (`antweft.RustPanic`, `antweft.NativeError`) the modules import.
    write_if_changed(&py_dir.join("antweft").join("__init__.py"), RUNTIME_PY)?;
    // The shared native core, when files call each other through C.
    let rust_abi: Vec<(String, antweft_scan_rust::CAbi)> = modules
        .iter()
        .filter(|m| m.lang == Lang::Rust)
        .map(|m| (m.name.clone(), rust_c_abi(root, m)))
        .collect();
    let cgo = modules.iter().any(|m| {
        m.lang == Lang::Go && std::fs::read_to_string(root.join(&m.path)).is_ok_and(|t| go::uses_cgo(&t))
    });
    // Python functions native code calls by name (`@antweft.export`).
    let py_exports = antweft_core::exports::scan(root).map_err(|e| {
        BuildError::new(
            e.message,
            format!("{}:{}", antweft_core::project::display(&e.file), e.line),
            "fix the function, or remove `@antweft.export` from it",
        )
    })?;
    let native = core::NativeCore::plan(root, modules, &py_dir, &rust_abi, cgo, !py_exports.is_empty())?;
    let export_names: Vec<&str> = py_exports.iter().map(|e| e.name.as_str()).collect();
    write_native_manifest(root, &build_dir, modules, native.as_ref(), &export_names)?;
    let mut keep = native.as_ref().map(core::NativeCore::files).unwrap_or_default();
    if modules.iter().any(|m| m.lang == Lang::Go) {
        keep.push(go::library_name(&go::library_stem(root, modules)));
    }
    if tc.cc.is_msvc_clang() {
        keep.push("clang_rt.asan_dynamic-x86_64.dll".into());
    }
    remove_stale_modules(&py_dir, modules, &py.ext_suffix, &keep);
    remove_set_aside(&build_dir);

    let mut built = Built {
        py_dir: py_dir.clone(),
        ..Built::default()
    };
    for m in modules {
        if Names::new(&m.name).is_none() {
            return Err(BuildError::new(
                format!("`{}` needs a plain ASCII file name for now", m.path.display()),
                m.path.display().to_string(),
                "rename the file using letters, digits and underscores",
            ));
        }
        for f in &m.functions {
            if let Some(why) = antweft_gen::not_built_yet(f) {
                built.not_built.push((m.name.clone(), f.name.clone(), why));
            }
        }
    }
    let started = Instant::now();
    let of = |lang| {
        modules
            .iter()
            .filter(|m| m.lang == lang)
            .cloned()
            .collect::<Vec<Module>>()
    };
    let (rust, c, go) = (of(Lang::Rust), of(Lang::C), of(Lang::Go));
    let warm = start_warm_up(tc, log);
    // The exported Python functions' library, before anything that links it.
    if let Some(n) = native.as_ref().filter(|_| !py_exports.is_empty()) {
        warm.wait()?;
        exports::build(&py_exports, n, py, tc, &build_dir)?;
    }
    // The three languages build at the same time; each one's progress lines come
    // back whole through a channel, and its results are merged in the order Rust, C, Go.
    let parts: Vec<Result<Built, BuildError>> = std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let warm = &warm;
        let native = native.as_ref();
        let lane = |lang: Lang, mods: Vec<Module>| {
            let tx = tx.clone();
            let py_dir = py_dir.clone();
            scope.spawn(move || {
                let mut log = |line: &str| {
                    let _ = tx.send(line.to_string());
                };
                let mut part = Built {
                    py_dir,
                    ..Built::default()
                };
                match lang {
                    Lang::Rust => build_rust(root, &mods, py, tc, color, &mut log, &mut part, warm, native),
                    Lang::C => c::build_c(root, &mods, py, tc, color, &mut log, &mut part, warm, native),
                    _ => go::build_go(root, &mods, py, tc, &mut log, &mut part, warm, native),
                }
                .map(|()| part)
            })
        };
        // With a shared native core the languages depend on each other: C's libraries first,
        // then Rust (which links them and may export its own), then Go (which links both).
        let joined = |h: std::thread::ScopedJoinHandle<'_, Result<Built, BuildError>>| {
            h.join()
                .unwrap_or_else(|_| Err(BuildError::bug("a build thread panicked", "building", "")))
        };
        if let Some(n) = native {
            // A language whose libraries failed stops the ones that need them, so the user sees
            // the first real error, not a cascade of link errors after it.
            let mut parts = Vec::new();
            // C files calling Rust (and those calling them) come after Rust.
            let (c_late, c_early): (Vec<Module>, Vec<Module>) = c.into_iter().partition(|m| {
                n.lib_of(&m.name)
                    .is_some_and(|l| n.after_rust.iter().any(|a| a == l))
            });
            for (lang, mods) in [
                (Lang::C, c_early),
                (Lang::Rust, rust),
                (Lang::C, c_late),
                (Lang::Go, go),
            ] {
                let done = joined(lane(lang, mods));
                let failed = done.is_err();
                parts.push(done);
                if failed {
                    break;
                }
            }
            drop(tx);
            for line in rx {
                log(&line);
            }
            return parts;
        }
        let lanes = [lane(Lang::Rust, rust), lane(Lang::C, c), lane(Lang::Go, go)];
        drop(tx);
        for line in rx {
            log(&line);
        }
        lanes.into_iter().map(joined).collect()
    });
    let mut errors = Vec::new();
    for part in parts {
        match part {
            Ok(p) => {
                built.linked.extend(p.linked);
                built.not_built.extend(p.not_built);
                built.inputs.extend(p.inputs);
                built.outputs.extend(p.outputs);
            }
            Err(e) => errors.push(e),
        }
    }
    if !errors.is_empty() {
        // The first error leads (it's the one a fix can be offered for); the rest come with it.
        let mut first = errors.remove(0);
        first.more = errors.into_boxed_slice();
        return Err(first);
    }
    // `antweft.library(name)` reads this: each C-ABI library's file, by its library name and
    // by its module's name, and every Go module's shared Go library (for `ctypes` users).
    let mut libraries = serde_json::Map::new();
    if let Some(core) = &native {
        for (module, lib) in core.c_libs.iter().chain(&core.rust_libs) {
            let file = serde_json::Value::String(core.file(lib));
            libraries.insert(lib.clone(), file.clone());
            libraries.insert(module.clone(), file);
        }
    }
    for m in modules.iter().filter(|m| m.lang == Lang::Go) {
        libraries.insert(
            m.name.clone(),
            serde_json::Value::String(go::library_name(&go::library_stem(root, modules))),
        );
    }
    let libraries_json = py_dir.join("antweft").join("_libraries.json");
    write_if_changed(
        &libraries_json,
        &serde_json::to_string_pretty(&libraries).expect("serializes"),
    )?;
    built.outputs.push(libraries_json);
    check_imports(py, &built, modules)?;
    if !lock::locked() {
        let names_deps = |lang: Lang, has: fn(&str) -> bool| {
            modules
                .iter()
                .filter(|m| m.lang == lang)
                .any(|m| std::fs::read_to_string(root.join(&m.path)).is_ok_and(|t| has(&t)))
        };
        let rust_deps = names_deps(Lang::Rust, |t| {
            matches!(antweft_core::cargo_block(t), Ok(Some(_)))
        }) || modules.iter().any(|m| m.cargo.is_some());
        // Go dependencies: `antweft: require` lines, or imports Go resolved by itself.
        let go_dir = out.join("go");
        let go_deps = names_deps(Lang::Go, |t| {
            antweft_core::go_requires(t).is_ok_and(|r| !r.is_empty())
        }) || std::fs::read_to_string(go_dir.join("go.mod")).ok()
            != std::fs::read_to_string(go_dir.join("go.mod.antweft")).ok();
        if let Some(new) = lock::current(root, toolchains, rust_deps, go_deps, lock.is_some()) {
            lock::write(root, &new)?;
        }
    }
    if lock::path(root).is_file() {
        built.inputs.push(lock::path(root));
    }
    built.outputs.extend(write_stubs(root, modules)?);
    built.outputs.push(py_dir.join("antweft").join("__init__.py"));
    for m in modules {
        built
            .outputs
            .push(py_dir.join(format!("{}{}", m.name, py.ext_suffix)));
        let source = root.join(&m.path);
        let header = source.with_extension("h");
        if header.is_file() {
            built.inputs.push(header);
        }
        built.inputs.push(source);
    }
    if !built.linked.is_empty() {
        log(&format!(
            "Built {} in {:.1} s.",
            built.linked.join(", "),
            started.elapsed().as_secs_f64()
        ));
    }
    Ok(built)
}

/// The crate rustc names in its messages for a module's own code: the user's crate folder's
/// library, or the crate Antweft made from the file.
pub(crate) fn user_crate_name(m: &Module) -> Option<String> {
    match &m.cargo {
        Some(c) => Some(c.lib.clone()),
        None => Names::new(&m.name).map(|n| n.user_crate),
    }
}

/// The versions `antweft.lock` records: Rust and Python always, Go when there's Go code, and the
/// C compiler when there's C.
fn toolchain_versions(
    py: &Python,
    tc: &Toolchain,
    modules: &[Module],
) -> Result<std::collections::BTreeMap<String, String>, BuildError> {
    let mut v = std::collections::BTreeMap::new();
    let has = |lang| modules.iter().any(|m| m.lang == lang);
    if has(Lang::Rust) {
        let r = tc.rustc_version.trim();
        v.insert(
            "rust".to_string(),
            r.strip_prefix("rustc ").unwrap_or(r).to_string(),
        );
    }
    v.insert(
        "python".to_string(),
        format!(
            "{}.{}{}",
            py.version.0,
            py.version.1,
            if py.gil_disabled { "t" } else { "" }
        ),
    );
    if has(Lang::Go) {
        v.insert("go".to_string(), go::find_go()?.1);
    }
    if has(Lang::C) {
        v.insert("c".to_string(), tc.cc.describe());
    }
    Ok(v)
}

/// Writes `typings/<module>.pyi` for every module, where pyright and Pylance find
/// them with no configuration. Only files Antweft wrote (they start with
/// [`antweft_gen::STUB_HEADER`]) are ever replaced or removed, so a user's own stub for a
/// module wins. `typings/.gitignore` lists the generated files, unless the user has their own.
pub fn write_stubs(root: &Path, modules: &[Module]) -> Result<Vec<PathBuf>, BuildError> {
    let dir = root.join("typings");
    let ours = |p: &Path| std::fs::read_to_string(p).is_ok_and(|t| t.starts_with(antweft_gen::STUB_HEADER));
    let mut written = Vec::new();
    for m in modules {
        let path = dir.join(format!("{}.pyi", m.name));
        if path.exists() && !ours(&path) {
            continue;
        }
        std::fs::create_dir_all(&dir).map_err(|e| BuildError::io(e, &dir))?;
        write_if_changed(&path, &antweft_gen::stub(m))?;
        written.push(path);
    }
    // Stubs for modules that are gone.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "pyi") && !written.contains(&p) && ours(&p) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let ignore = dir.join(".gitignore");
    let user_ignore = ignore.exists() && !ours(&ignore);
    if !user_ignore {
        if written.is_empty() {
            let _ = std::fs::remove_file(&ignore);
            let _ = std::fs::remove_dir(&dir); // only if now empty
        } else {
            let mut text = format!(
                "{} (type stubs for your editor). Don't edit.\n/.gitignore\n",
                antweft_gen::STUB_HEADER
            );
            for p in &written {
                let name = p.file_name().expect("a file").to_string_lossy();
                text.push_str(&format!("/{name}\n"));
            }
            write_if_changed(&ignore, &text)?;
        }
    }
    Ok(written)
}

#[allow(clippy::too_many_arguments)]
fn build_rust(
    root: &Path,
    modules: &[Module],
    py: &Python,
    tc: &Toolchain,
    color: bool,
    log: Log,
    built: &mut Built,
    warm: &WarmUp,
    native: Option<&core::NativeCore>,
) -> Result<(), BuildError> {
    let out = root.join(".antweft");
    let rust_dir = out.join("rust");
    let build_dir = out.join("build");
    let py_dir = out.join("py");
    if modules.is_empty() {
        let _ = std::fs::remove_dir_all(&rust_dir);
        return Ok(());
    }
    std::fs::create_dir_all(&rust_dir).map_err(|e| BuildError::io(e, &rust_dir))?;

    // 1. Generate the Rust workspace and each module's C extension source.
    let mut members = Vec::new();
    let mut jobs = Vec::new();
    let mut with_deps: Vec<&Module> = Vec::new();
    let mut crate_manifests: Vec<PathBuf> = Vec::new();
    for m in modules {
        let names = Names::new(&m.name).expect("checked in build()");
        // Prefixed, so no module name can collide with cargo's own `target` folder.
        let user_dir = format!("user-{}", m.name);
        let shim_dir = format!("shim-{}", m.name);
        let source = root.join(&m.path);
        // A crate folder: its own Cargo.toml builds it; the shim depends on it. Exporting C
        // functions, the shim and the crate are one C-ABI library, as for a single file.
        if let Some(c) = &m.cargo {
            let exporter = native.is_some_and(|n| n.rust_libs.iter().any(|(mm, _)| *mm == m.name));
            let dir = root.join(&c.dir);
            crate_manifests.push(dir.join("Cargo.toml"));
            // Its dependencies may need fetching.
            with_deps.push(m);
            // Its dependencies (Tokio for async functions, ndarray for arrays) shape the shim.
            let cargo_toml = std::fs::read_to_string(dir.join("Cargo.toml")).ok();
            let (manifest, lib) = antweft_gen::shim_crate_on(
                &names,
                m,
                &c.package,
                &dir.to_string_lossy(),
                exporter,
                cargo_toml.as_deref(),
            );
            write_if_changed(&rust_dir.join(&shim_dir).join("Cargo.toml"), &manifest)?;
            write_if_changed(
                &rust_dir.join(&shim_dir).join("lib.rs"),
                &break_for_tests("rust", lib),
            )?;
            let ext_c = build_dir.join(format!("{}.c", m.name));
            write_if_changed(&ext_c, &antweft_gen::python_extension(&names, m))?;
            members.push(shim_dir);
            jobs.push((m, names, ext_c));
            continue;
        }
        let deps = deps::rust_dependencies(root, m)?;
        if deps.is_some() {
            with_deps.push(m);
        }
        write_if_changed(
            &rust_dir.join(&user_dir).join("Cargo.toml"),
            &antweft_gen::user_crate_manifest(&names, &source, false, deps.as_deref()),
        )?;
        // A file exporting C functions: its shims and its code are one C-ABI library, which the
        // Python module, C and Go all link, so its statics exist once.
        let exporter = native.is_some_and(|n| n.rust_libs.iter().any(|(mm, _)| *mm == m.name));
        let (manifest, lib) = antweft_gen::shim_crate(&names, m, &user_dir, exporter, deps.as_deref());
        write_if_changed(&rust_dir.join(&shim_dir).join("Cargo.toml"), &manifest)?;
        write_if_changed(
            &rust_dir.join(&shim_dir).join("lib.rs"),
            &break_for_tests("rust", lib),
        )?;
        let ext_c = build_dir.join(format!("{}.c", m.name));
        write_if_changed(&ext_c, &antweft_gen::python_extension(&names, m))?;
        members.push(user_dir);
        members.push(shim_dir);
        jobs.push((m, names, ext_c));
    }
    write_if_changed(
        &rust_dir.join("Cargo.toml"),
        &antweft_gen::workspace_manifest(&members),
    )?;
    write_if_changed(
        &rust_dir.join(".cargo").join("config.toml"),
        &antweft_gen::cargo_config(root, &core_rustflags(native)),
    )?;
    remove_stale_crates(&rust_dir, &members);

    // 2. cargo builds every user crate and shim in one go.
    let target_dir = rust_dir.join("target");
    let lib_dir = target_dir.join(&tc.rust_target).join("release");
    let staticlib_of = |names: &Names| {
        lib_dir.join(if tc.rust_target.ends_with("msvc") {
            format!("{}.lib", names.shim_crate)
        } else {
            format!("lib{}.a", names.shim_crate)
        })
    };
    let dep_files: Vec<PathBuf> = jobs
        .iter()
        .map(|(_, names, _)| {
            let stem = if tc.rust_target.ends_with("msvc") {
                names.shim_crate.clone()
            } else {
                format!("lib{}", names.shim_crate)
            };
            lib_dir.join(format!("{stem}.d"))
        })
        .collect();
    // Skip cargo when nothing it reads changed: the settings and every manifest
    // are in the key, and every file cargo's dep-info lists is hashed.
    let stamp = rust_dir.join("antweft-stamp.json");
    let mut key = format!("{}\n{:?}\n{:?}\n", tc.rust_target, user_rustflags(), tc.macos_min);
    for f in [
        rust_dir.join("Cargo.toml"),
        rust_dir.join(".cargo").join("config.toml"),
    ]
    .into_iter()
    .chain(members.iter().map(|m| rust_dir.join(m).join("Cargo.toml")))
    .chain(crate_manifests.iter().cloned())
    {
        key.push_str(&std::fs::read_to_string(&f).unwrap_or_default());
    }
    // A Rust file exporting C functions is also built as a C-ABI library.
    let cdylibs: Vec<(PathBuf, PathBuf, String)> = native
        .map(|n| {
            jobs.iter()
                .filter_map(|(m, names, _)| {
                    let lib = n.rust_libs.iter().find(|(mm, _)| *mm == m.name)?.1.clone();
                    let built = lib_dir.join(if cfg!(windows) {
                        format!("{}.dll", names.shim_crate)
                    } else if cfg!(target_os = "macos") {
                        format!("lib{}.dylib", names.shim_crate)
                    } else {
                        format!("lib{}.so", names.shim_crate)
                    });
                    Some((built, n.path(&lib), lib))
                })
                .collect()
        })
        .unwrap_or_default();
    // What cargo makes for each module: the C-ABI library for a file exporting C functions,
    // else the static library linked into its Python module.
    let exporter_lib = |m: &Module| {
        native.and_then(|n| {
            n.rust_libs
                .iter()
                .find(|(mm, _)| *mm == m.name)
                .map(|(_, l)| (n, l.clone()))
        })
    };
    let artifact_of = |m: &Module, names: &Names| match exporter_lib(m) {
        Some(_) => cdylibs
            .iter()
            .find(|(_, _, l)| Some(l) == exporter_lib(m).map(|(_, l)| l).as_ref())
            .map_or_else(|| staticlib_of(names), |(b, _, _)| b.clone()),
        None => staticlib_of(names),
    };
    let libs_there = jobs.iter().all(|(m, n, _)| artifact_of(m, n).is_file());
    if !(libs_there && state::lane_fresh(&stamp, &key)) {
        let _ = std::fs::remove_file(&stamp);
        if !lib_dir.is_dir() {
            log("Building the Rust code for the first time; later runs reuse it.");
        }
        let before: Vec<Option<SystemTime>> = jobs
            .iter()
            .map(|(m, n, _)| modified(&artifact_of(m, n)))
            .collect();
        let mut cargo = Command::new("cargo");
        cargo
            .arg("build")
            .arg("--release")
            .arg("--quiet")
            // JSON, so each message says which crate it came from (the error mapper needs that).
            .arg(if color {
                "--message-format=json-diagnostic-rendered-ansi"
            } else {
                "--message-format=json"
            })
            .args(["--color", if color { "always" } else { "never" }])
            .arg("--manifest-path")
            .arg(rust_dir.join("Cargo.toml"))
            .args(["--target", &tc.rust_target])
            .arg("--target-dir")
            .arg(&target_dir)
            // From inside the workspace, so cargo reads its .cargo/config.toml.
            .current_dir(&rust_dir);
        // Offline unless a file names dependencies: then cargo may
        // fetch them from crates.io, once; `Cargo.lock` keeps the versions it picked.
        if lock::locked() {
            cargo.arg("--locked");
        }
        if with_deps.is_empty() {
            cargo.arg("--offline");
        } else if !rust_dir.join("Cargo.lock").is_file() {
            log("Fetching the Rust dependencies named in your files…");
        }
        // RUSTFLAGS from the environment replaces the config file's flags, which would drop the
        // path remap: add it to the user's flags instead.
        if let Some(flags) = user_rustflags() {
            let mut all = flags;
            all.push("--remap-path-prefix".into());
            all.push(antweft_gen::remap_arg(root));
            cargo
                .env_remove("RUSTFLAGS")
                .env("CARGO_ENCODED_RUSTFLAGS", all.join("\u{1f}"));
        }
        if let Some(v) = &tc.macos_min {
            cargo.env("MACOSX_DEPLOYMENT_TARGET", v);
        }
        let output = cargo.output().map_err(|e| {
            BuildError::new(
                format!("couldn't start cargo: {e}"),
                "building the Rust code",
                "install Rust from https://rustup.rs, open a new terminal, then run this again",
            )
        })?;
        let parsed = errors::parse_cargo(
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        );
        if !output.status.success() {
            if !with_deps.is_empty()
                && let Some(err) = errors::dependency_failure(&parsed, modules, &with_deps, &rust_dir)
            {
                return Err(err);
            }
            return Err(errors::cargo_failure(&parsed, modules, &rust_dir, SHIM_PREFIX));
        }
        // Warnings about the user's code. cargo repeats them on every run, so show them only when
        // something was actually compiled.
        let recompiled = jobs
            .iter()
            .zip(&before)
            .any(|((m, n, _), t)| modified(&artifact_of(m, n)) != *t);
        let warnings = errors::user_warnings(&parsed, SHIM_PREFIX);
        if recompiled && !warnings.is_empty() {
            log(&warnings);
        }
        let read: Vec<PathBuf> = dep_files.iter().flat_map(|d| state::dep_file(d)).collect();
        state::lane_save(&stamp, &key, &read);
    }
    // Every file each crate read, from cargo's dep-info (so `mod other;` counts too).
    for d in &dep_files {
        built.inputs.extend(state::dep_file(d));
    }
    // A crate folder's manifest: a changed dependency or feature must rebuild.
    built.inputs.extend(crate_manifests);
    for (from, to, lib) in &cdylibs {
        install_library(from, to, lib, &build_dir)?;
    }
    let mut natives = native_libs(&build_dir, tc)?;
    if let Some(n) = native {
        natives.extend(n.link_flags(n.c_names_before_rust()));
    }
    let core_inputs: Vec<PathBuf> = native
        .map(|n| n.c_names_before_rust().map(|l| n.path(l)).collect())
        .unwrap_or_default();

    // 3. Link each module's extension when its inputs changed.
    warm.wait()?;
    for (m, names, ext_c) in jobs {
        // Linked with its static library, or, for a file exporting C functions, with its C-ABI
        // library (which holds the shims too).
        let (staticlib, own) = match exporter_lib(m) {
            Some((n, l)) => (n.path(&l), n.link_flags([l.as_str()])),
            None => (staticlib_of(&names), Vec::new()),
        };
        let objects: Vec<&Path> = if own.is_empty() {
            vec![&staticlib]
        } else {
            Vec::new()
        };
        let mut natives = natives.clone();
        natives.extend(own);
        let ext = py_dir.join(format!("{}{}", m.name, py.ext_suffix));
        let fresh = build_dir.join(format!("{}.new{}", m.name, py.ext_suffix));
        let cmd = link_command(tc, py, &ext_c, &objects, &fresh, &natives, &build_dir)?;
        let cmd_file = build_dir.join(format!("{}.link", m.name));
        let cmd_text = cmd.join("\n");
        let same_cmd = std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text);
        let mut inputs: Vec<&Path> = vec![&ext_c, &staticlib];
        inputs.extend(core_inputs.iter().map(PathBuf::as_path));
        if same_cmd && newer_than(&ext, &inputs) {
            continue;
        }
        let output = Command::new(&cmd[0])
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
        if !output.status.success() {
            return Err(BuildError::bug(
                format!("linking the Python module `{}` failed", m.name),
                format!("{} with {}", m.path.display(), tc.cc.describe()),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ),
            ));
        }
        install_module(&fresh, &ext, &build_dir, &m.name)?;
        write_if_changed(&cmd_file, &cmd_text)?;
        built.linked.push(m.name.clone());
    }
    Ok(())
}

/// Move a freshly linked module into place. On Windows a module that a running program has
/// imported is locked: it can't be overwritten, but it can be moved aside, and the running
/// program keeps using it. Moved-aside files are deleted on a later build.
pub(crate) fn install_module(
    fresh: &Path,
    dest: &Path,
    build_dir: &Path,
    module: &str,
) -> Result<(), BuildError> {
    if std::fs::rename(fresh, dest).is_ok() {
        return Ok(());
    }
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let aside = build_dir.join(format!("{module}.old-{stamp}"));
    let replaced =
        (!dest.exists() || std::fs::rename(dest, &aside).is_ok()) && std::fs::rename(fresh, dest).is_ok();
    if replaced {
        return Ok(());
    }
    Err(BuildError::new(
        format!("couldn't replace the built module `{module}`: a running program may still be using it"),
        format!("`import {module}`"),
        "close any running program (or Python shell) that imported it, then run this again",
    ))
}

/// Delete modules moved aside by `install_module`; ones still in use stay until a later build.
fn remove_set_aside(build_dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(build_dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().contains(".old-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// The user's own rustflags from the environment, if any (cargo prefers
/// `CARGO_ENCODED_RUSTFLAGS`, then `RUSTFLAGS`).
fn user_rustflags() -> Option<Vec<String>> {
    if let Ok(enc) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
        return Some(
            enc.split('\u{1f}')
                .filter(|f| !f.is_empty())
                .map(String::from)
                .collect(),
        );
    }
    std::env::var("RUSTFLAGS")
        .ok()
        .map(|f| f.split_whitespace().map(String::from).collect())
}

/// `.antweft/build/native.json`: the shared native core as `antweft eject` rebuilds it without
/// Antweft: each library in link order (its kind, source, C++ standard, and the libraries it
/// uses), and each Rust C-ABI library with its shim crate. Removed when there's no core.
fn write_native_manifest(
    root: &Path,
    build_dir: &Path,
    modules: &[Module],
    native: Option<&core::NativeCore>,
    exports: &[&str],
) -> Result<(), BuildError> {
    let path = build_dir.join("native.json");
    let Some(n) = native else {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    };
    let has_exports = n.c_names().any(|l| l == core::EXPORTS_LIB);
    let mut libs = Vec::new();
    for (module, lib) in &n.c_libs {
        if module.is_empty() {
            libs.push(serde_json::json!({"lib": lib, "kind": "exports"}));
            continue;
        }
        let Some(m) = modules.iter().find(|m| &m.name == module) else {
            continue;
        };
        let cpp = c::is_cpp(&m.path);
        let text = c::module_text(root, m);
        let has_classes = |h: &Path| {
            std::fs::read_to_string(root.join(h))
                .is_ok_and(|t| cpp::needs_wrappers(&cpp::classes_of(&t, c::free_functions_cross(root, m, h))))
        };
        let classes = match &m.c_lib {
            Some(l) => cpp && l.api.iter().any(|h| has_classes(h)),
            None => cpp && c::cpp_header(root, &m.path).is_some_and(|h| has_classes(&h)),
        };
        let mut uses: Vec<String> = n
            .c_uses
            .iter()
            .find(|(mm, _)| mm == module)
            .map(|(_, u)| u.clone())
            .unwrap_or_default();
        // The exported Python functions' library, when the file names one of them.
        let names_one = exports.iter().any(|e| {
            text.match_indices(e).any(|(i, _)| {
                let ident = |c: char| c.is_alphanumeric() || c == '_';
                !text[..i].chars().next_back().is_some_and(ident)
                    && !text[i + e.len()..].chars().next().is_some_and(ident)
            })
        });
        if has_exports && names_one {
            uses.push(core::EXPORTS_LIB.to_string());
        }
        libs.push(serde_json::json!({
            "lib": lib,
            "module": module,
            "kind": if cpp { "cpp" } else { "c" },
            "source": antweft_core::project::display(&m.path),
            "header": c::cpp_header(root, &m.path).map(|h| antweft_core::project::display(&h)),
            "std": cpp.then(|| c::cpp_std(&text)),
            // A library folder: every source, its API headers and include folders.
            "sources": m.c_lib.as_ref().map(|l| l.sources.iter().map(|s| antweft_core::project::display(s)).collect::<Vec<_>>()),
            "api": m.c_lib.as_ref().map(|l| l.api.iter().map(|s| antweft_core::project::display(s)).collect::<Vec<_>>()),
            "include_dirs": m.c_lib.as_ref().map(|l| l.include_dirs.iter().map(|s| antweft_core::project::display(s)).collect::<Vec<_>>()),
            // Which of those headers have classes: their wrappers are `<module>.<i>.classes.cpp`.
            "class_api": m.c_lib.as_ref().map(|l| l.api.iter().enumerate().filter(|(_, h)| cpp && has_classes(h)).map(|(i, _)| i).collect::<Vec<_>>()),
            "classes": classes,
            "uses": uses,
            "after_rust": n.after_rust.iter().any(|a| a == lib),
            "rust_uses": n.c_rust_uses.iter().find(|(mm, _)| mm == module).map(|(_, u)| u.clone()).unwrap_or_default(),
        }));
    }
    let rust: Vec<serde_json::Value> = n
        .rust_libs
        .iter()
        .filter_map(|(module, lib)| {
            let names = Names::new(module)?;
            Some(serde_json::json!({"module": module, "lib": lib, "shim": names.shim_crate, "file": n.file(lib)}))
        })
        .collect();
    let text =
        serde_json::to_string_pretty(&serde_json::json!({"libs": libs, "rust": rust})).expect("serializes");
    write_if_changed(&path, &text)
}

/// rustflags for the shared native core: where the C libraries are, which to link, and an rpath
/// for a C-ABI library Rust builds.
fn core_rustflags(native: Option<&core::NativeCore>) -> Vec<String> {
    let Some(n) = native else { return Vec::new() };
    let mut f = vec!["-L".to_string(), format!("native={}", n.dir.display())];
    for lib in n.c_names_before_rust() {
        if cfg!(windows) {
            f.push("-l".into());
            f.push(format!("dylib={lib}"));
        } else {
            // By full path, like everything else linking the core (see `NativeCore::link_arg`).
            f.push("-C".into());
            f.push(format!("link-arg={}", n.path(lib).display()));
        }
    }
    if let Some(r) = core::rpath() {
        f.push("-C".into());
        f.push(format!("link-arg={r}"));
    }
    f
}

/// Copy a C-ABI library cargo built to its place, named `lib<name>`, when it changed. On macOS
/// its install name becomes `@rpath/lib<name>.dylib`, so what links to it finds it by rpath.
fn install_library(from: &Path, to: &Path, lib: &str, build_dir: &Path) -> Result<(), BuildError> {
    if newer_than(to, &[from]) {
        return Ok(());
    }
    let fresh = build_dir.join(format!("{}.new", core::lib_file(lib)));
    std::fs::copy(from, &fresh).map_err(|e| BuildError::io(e, &fresh))?;
    if cfg!(target_os = "macos") {
        let ok = Command::new("install_name_tool")
            .arg("-id")
            .arg(format!("@rpath/{}", core::lib_file(lib)))
            .arg(&fresh)
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            return Err(BuildError::new(
                format!("couldn't set the name of the library `{}`", core::lib_file(lib)),
                "building a Rust C-ABI library",
                "install Apple's command line tools with `xcode-select --install`, then run this again",
            ));
        }
    }
    if cfg!(windows) {
        // The import library rustc wrote beside the DLL (`x.dll.a` with gnullvm, `x.dll.lib`
        // with msvc), for `-l<name>`.
        let stem = from
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if let Some(implib) = [format!("{stem}.dll.a"), format!("{stem}.dll.lib")]
            .iter()
            .map(|n| from.with_file_name(n))
            .find(|p| p.is_file())
        {
            core::install_implib(&implib, to, lib)?;
        }
    }
    std::fs::rename(&fresh, to).map_err(|e| BuildError::io(e, to))
}

/// zig's Windows C runtime being built in the background (gnullvm path only; 3).
/// Every language that links waits for it; the first to wait joins it, and the rest see its result.
pub(crate) struct WarmUp(std::sync::Mutex<Warm>);

pub(crate) enum Warm {
    Running(std::thread::JoinHandle<Result<(), BuildError>>),
    Done(Result<(), BuildError>),
}

impl WarmUp {
    fn done() -> Self {
        WarmUp(std::sync::Mutex::new(Warm::Done(Ok(()))))
    }

    /// Wait until zig's C runtime is ready.
    pub(crate) fn wait(&self) -> Result<(), BuildError> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Warm::Running(_) = &*state {
            let Warm::Running(handle) = std::mem::replace(&mut *state, Warm::Done(Ok(()))) else {
                unreachable!()
            };
            let result = handle
                .join()
                .unwrap_or_else(|_| Err(BuildError::bug("warming zig panicked", "warming zig", "")));
            *state = Warm::Done(result);
        }
        match &*state {
            Warm::Done(r) => r.clone(),
            Warm::Running(_) => unreachable!(),
        }
    }
}

/// On the gnullvm path, start building zig's mingw C runtime (1-4 minutes once per PC: about 70 s
/// on a 4-CPU runner, 175 s on a 2-CPU server; R1c)
/// while cargo compiles; linking waits for it.
fn start_warm_up(tc: &Toolchain, log: Log) -> WarmUp {
    let (Some(Windows::Gnullvm), CCompiler::Zig { command, .. }) = (tc.windows, &tc.cc) else {
        return WarmUp::done();
    };
    if zig::mingw_ready(command) {
        return WarmUp::done();
    }
    log(
        "zig is preparing its Windows C runtime: 1 to 4 minutes, once per PC. \
         (Installing Build Tools for Visual Studio makes this step unnecessary.)",
    );
    let zig = command.clone();
    WarmUp(std::sync::Mutex::new(Warm::Running(std::thread::spawn(
        move || zig::warm_mingw(&zig),
    ))))
}

/// Tests only: `ANTWEFT_INTERNAL_BREAK_GENERATED=rust` (or `c`) makes the generated code fail to
/// compile, to prove that Antweft's own bugs are reported as such and keep generated code out of
/// sight (the "no `.antweft/` path in any message" test).
pub(crate) fn break_for_tests(lang: &str, mut code: String) -> String {
    if std::env::var("ANTWEFT_INTERNAL_BREAK_GENERATED").is_ok_and(|v| v == lang) {
        code.push_str(if lang == "rust" {
            "\ncompile_error!(\"deliberately broken by ANTWEFT_INTERNAL_BREAK_GENERATED\");\n"
        } else {
            "\n#error deliberately broken by ANTWEFT_INTERNAL_BREAK_GENERATED\n"
        });
    }
    code
}

/// Copy `file` into `dir` unless the copy there is already the same size.
fn copy_if_changed(file: &Path, dir: &Path) -> Result<(), BuildError> {
    let dest = dir.join(file.file_name().expect("a file"));
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    if size(&dest) != size(file) {
        std::fs::copy(file, &dest).map_err(|e| BuildError::io(e, &dest))?;
    }
    Ok(())
}

/// The program `--sanitize` runs Python with on Windows: `python-asan.exe` in `build_dir`, the
/// target Python's own `python.exe` rebuilt with AddressSanitizer. Windows can't load ASan's
/// runtime after the process has started allocating, so it must be there from the start; the
/// launcher then runs the real Python (named by `ANTWEFT_REAL_PYTHON`) through its embedding
/// API, so its standard library, virtual environment and `sys.executable` are the real one's.
/// Python's DLLs are copied beside it, where Windows looks first.
pub fn asan_launcher_path(build_dir: &Path) -> PathBuf {
    build_dir.join("python-asan.exe")
}

fn asan_launcher(build_dir: &Path, py: &Python, tc: &Toolchain) -> Result<(), BuildError> {
    const LAUNCHER: &str = r#"/* Generated by Antweft: python.exe built with AddressSanitizer, for --sanitize on Windows. */
#define PY_SSIZE_T_CLEAN
#include <Python.h>
#include <stdlib.h>

int wmain(int argc, wchar_t **argv) {
    PyConfig c;
    PyStatus st;
    PyConfig_InitPythonConfig(&c);
    const wchar_t *real = _wgetenv(L"ANTWEFT_REAL_PYTHON");
    if (real && *real) {
        st = PyConfig_SetString(&c, &c.executable, real);
        if (PyStatus_Exception(st)) goto fail;
        st = PyConfig_SetString(&c, &c.program_name, real);
        if (PyStatus_Exception(st)) goto fail;
    }
    st = PyConfig_SetArgv(&c, argc, argv);
    if (PyStatus_Exception(st)) goto fail;
    st = Py_InitializeFromConfig(&c);
    if (PyStatus_Exception(st)) goto fail;
    PyConfig_Clear(&c);
    return Py_RunMain();
fail:
    PyConfig_Clear(&c);
    if (PyStatus_IsExit(st)) return st.exitcode;
    Py_ExitStatusException(st);
}
"#;
    let src = build_dir.join("python-asan.c");
    write_if_changed(&src, LAUNCHER)?;
    // Python's DLLs (python3XY.dll, the C runtime it ships) beside the launcher.
    if let Ok(entries) = std::fs::read_dir(&py.base_prefix) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                copy_if_changed(&p, build_dir)?;
            }
        }
    }
    let exe = asan_launcher_path(build_dir);
    let t = if py.gil_disabled { "t" } else { "" };
    let lib = py
        .base_prefix
        .join("libs")
        .join(format!("python{}{}{t}.lib", py.version.0, py.version.1));
    let mut cmd = tc.cc.command();
    cmd.push("-O1".into());
    cmd.push(format!("-I{}", py.include.display()));
    cmd.push(src.to_string_lossy().into_owned());
    cmd.push(lib.to_string_lossy().into_owned());
    cmd.extend(["-o".into(), exe.to_string_lossy().into_owned()]);
    let stamp = build_dir.join("python-asan.cmd");
    let text = cmd.join(
        "
",
    );
    if exe.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|s| s == text) {
        return Ok(());
    }
    let out = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(build_dir)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start `{}`: {e}", cmd[0]),
                "building Python with AddressSanitizer",
                "run `antweft doctor` to check the toolchains",
            )
        })?;
    if !out.status.success() {
        return Err(BuildError::bug(
            "Python's launcher doesn't build with AddressSanitizer",
            "--sanitize address",
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        ));
    }
    write_if_changed(&stamp, &text)
}

/// Load every freshly linked module in the target Python, so a module that can't load is
/// reported now, as a build error, not later as an `ImportError` naming a path in `.antweft/`.
fn check_imports(py: &Python, built: &Built, modules: &[Module]) -> Result<(), BuildError> {
    if built.linked.is_empty() {
        return Ok(());
    }
    const SCRIPT: &str = "import json, sys\n\
        sys.path.insert(0, sys.argv[1])\n\
        bad = {}\n\
        for name in sys.argv[2:]:\n\
        \x20   try:\n\
        \x20       __import__(name)\n\
        \x20   except BaseException as e:\n\
        \x20       bad[name] = f'{type(e).__name__}: {e}'\n\
        print(json.dumps(bad))\n";
    // Sanitized on Windows: the ASan launcher, as `antweft run` starts Python.
    let launcher = built
        .py_dir
        .parent()
        .map(|out| asan_launcher_path(&out.join("build")))
        .filter(|l| toolchain::sanitize() && cfg!(windows) && l.is_file());
    let mut cmd = Command::new(launcher.as_deref().unwrap_or(&py.executable));
    cmd.args(["-I", "-c", SCRIPT])
        .arg(&built.py_dir)
        .args(&built.linked);
    // Sanitized modules load with the sanitizer's runtime, as `antweft run` starts Python.
    if toolchain::sanitize()
        && let Ok(env) = toolchain::sanitize_env(&py.executable)
    {
        cmd.envs(env);
    }
    let out = cmd.output().map_err(|e| {
        BuildError::new(
            format!("couldn't start Python: {e}"),
            "checking the built modules",
            "set ANTWEFT_PYTHON to the Python to use",
        )
    })?;
    let bad: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&out.stdout).unwrap_or_default();
    if let Some((name, msg)) = bad.into_iter().next() {
        // Don't keep a module that can't load: the next run rebuilds it.
        let _ = std::fs::remove_file(built.py_dir.join(format!("{name}{}", py.ext_suffix)));
        let module = modules
            .iter()
            .find(|m| m.name == name)
            .expect("linked modules come from `modules`");
        return Err(errors::import_failure(&msg, module, modules));
    }
    Ok(())
}

/// Write `text` to `path` unless it already holds exactly that, so timestamps only move when
/// the content does.
pub(crate) fn write_if_changed(path: &Path, text: &str) -> Result<(), BuildError> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| BuildError::io(e, dir))?;
    }
    std::fs::write(path, text).map_err(|e| BuildError::io(e, path))
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub(crate) fn newer_than(out: &Path, inputs: &[&Path]) -> bool {
    let Some(t) = modified(out) else { return false };
    inputs.iter().all(|i| modified(i).is_some_and(|ti| ti <= t))
}

/// Remove crates whose source file is gone.
fn remove_stale_crates(rust_dir: &Path, members: &[String]) {
    if let Ok(entries) = std::fs::read_dir(rust_dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() && name != "target" && !name.starts_with('.') && !members.contains(&name) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Remove built modules whose source file is gone, so a deleted `fast.rs` can't still be
/// imported.
fn remove_stale_modules(py_dir: &Path, modules: &[Module], suffix: &str, keep_files: &[String]) {
    if let Ok(entries) = std::fs::read_dir(py_dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // The project's Go library and the native core's libraries stay too: deleting the Go
            // library rebuilt every Go module on any change anywhere.
            let keep =
                modules.iter().any(|m| name == format!("{}{suffix}", m.name)) || keep_files.contains(&name);
            if !keep && e.path().is_file() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The system libraries a Rust static library needs at link time, from
/// `rustc --print native-static-libs`. They depend only on the Rust version and target, so the
/// answer is kept in `.antweft/build/`.
fn native_libs(build_dir: &Path, tc: &Toolchain) -> Result<Vec<String>, BuildError> {
    let key = format!("{} {}", tc.rustc_version, tc.rust_target);
    let cache = build_dir.join("native-libs.txt");
    if let Ok(text) = std::fs::read_to_string(&cache)
        && let Some((k, libs)) = text.split_once('\n')
        && k == key
    {
        return Ok(libs.split_whitespace().map(String::from).collect());
    }
    let probe_dir = build_dir.join("probe");
    std::fs::create_dir_all(&probe_dir).map_err(|e| BuildError::io(e, &probe_dir))?;
    write_if_changed(&probe_dir.join("probe.rs"), "pub fn probe() {}\n")?;
    let output = Command::new("rustc")
        .args([
            "--crate-type",
            "staticlib",
            "--edition",
            "2024",
            "--color",
            "never",
        ])
        .args(["--target", &tc.rust_target])
        .args(["--print", "native-static-libs", "probe.rs", "-o"])
        .arg(if tc.rust_target.ends_with("msvc") {
            "probe.lib"
        } else {
            "libprobe.a"
        })
        .current_dir(&probe_dir)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start rustc: {e}"),
                "asking Rust which system libraries it needs",
                "install Rust from https://rustup.rs",
            )
        })?;
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    let Some(line) = stderr
        .lines()
        .find_map(|l| l.split_once("native-static-libs:").map(|(_, r)| r.to_string()))
    else {
        return Err(BuildError::bug(
            "Rust didn't say which system libraries its static libraries need",
            "asking Rust which system libraries it needs",
            stderr,
        ));
    };
    let libs = linker_flags(&line);
    let _ = std::fs::remove_dir_all(&probe_dir);
    write_if_changed(&cache, &format!("{key}\n{}\n", libs.join(" ")))?;
    Ok(libs)
}

/// Turn rustc's native-static-libs line into C compiler flags (R1's `native_libs_to_zig`).
fn linker_flags(note: &str) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    let toks: Vec<&str> = note.split_whitespace().collect();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t == "-framework" && i + 1 < toks.len() {
            flags.push(t.into());
            flags.push(toks[i + 1].into());
            i += 2;
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if let Some(lib) = lower.strip_prefix("/defaultlib:") {
            flags.push(format!("-l{}", lib.trim_end_matches(".lib")));
        } else if let Some(lib) = t.strip_suffix(".lib") {
            flags.push(format!("-l{lib}"));
        } else if let Some(lib) = t.strip_prefix("-l:") {
            let lib = lib.strip_prefix("lib").unwrap_or(lib);
            flags.push(format!("-l{}", lib.strip_suffix(".a").unwrap_or(lib)));
        } else if t.starts_with("-l") {
            flags.push(t.into());
        }
        i += 1;
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut j = 0;
    while j < flags.len() {
        if flags[j] == "-framework" {
            out.push(flags[j].clone());
            out.push(flags[j + 1].clone());
            j += 2;
            continue;
        }
        if seen.insert(flags[j].clone()) {
            out.push(flags[j].clone());
        }
        j += 1;
    }
    out
}

/// The full command that compiles `ext_c` and links it with `staticlib` into `ext`.
pub(crate) fn link_command(
    tc: &Toolchain,
    py: &Python,
    ext_c: &Path,
    objects: &[&Path],
    ext: &Path,
    natives: &[String],
    build_dir: &Path,
) -> Result<Vec<String>, BuildError> {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut cmd = tc.cc.command();
    cmd.extend(["-O2", "-shared"].map(String::from));
    cmd.extend(tc.cc.pic());
    if py.gil_disabled {
        cmd.push("-DPy_GIL_DISABLED=1".into());
    }
    if crate::toolchain::abi3() {
        cmd.push(crate::toolchain::LIMITED_API.into());
    }
    cmd.push(format!("-I{}", s(&py.include)));
    cmd.push(s(ext_c));
    cmd.extend(objects.iter().map(|o| s(o)));
    cmd.extend(["-o".into(), s(ext)]);
    if cfg!(windows) {
        cmd.push(s(&py.windows_import_lib()));
        if tc.windows == Some(Windows::Gnullvm) {
            // zig's mingw has no libsynchronization.a, which Rust's std needs.
            cmd.push(format!("-L{}", s(&windows_import_libs(tc, build_dir)?)));
            cmd.push("-lunwind".into());
        }
    } else if cfg!(target_os = "macos") {
        // Python's own symbols come from the process that loads the module.
        cmd.push("-Wl,-undefined,dynamic_lookup".into());
    }
    cmd.extend(natives.iter().cloned());
    Ok(cmd)
}

/// Import libraries zig's mingw lacks, generated from a `.def` with `zig dlltool`.
fn windows_import_libs(tc: &Toolchain, build_dir: &Path) -> Result<PathBuf, BuildError> {
    let dir = build_dir.join("implib");
    let lib = dir.join("libsynchronization.a");
    if lib.is_file() {
        return Ok(dir);
    }
    let def = dir.join("synchronization.def");
    write_if_changed(
        &def,
        "LIBRARY api-ms-win-core-synch-l1-2-0.dll\nEXPORTS\n    WaitOnAddress\n    WakeByAddressAll\n    WakeByAddressSingle\n",
    )?;
    let CCompiler::Zig { command, .. } = &tc.cc else {
        unreachable!("gnullvm always links with zig");
    };
    let ok = Command::new(&command[0])
        .args(&command[1..])
        .arg("dlltool")
        .arg("-d")
        .arg(&def)
        .arg("-l")
        .arg(&lib)
        .args(["-m", "i386:x86-64"])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(BuildError::bug(
            "zig couldn't make the Windows import library Rust needs (synchronization)",
            "preparing the gnullvm toolchain",
            "zig dlltool failed",
        ));
    }
    Ok(dir)
}

/// The C functions a Rust module exports and declares: its file's, or, for a crate folder,
/// those of every `.rs` file under its `src/`.
pub fn rust_c_abi(root: &Path, m: &Module) -> antweft_scan_rust::CAbi {
    let files: Vec<PathBuf> = match &m.cargo {
        Some(c) => {
            let mut out = Vec::new();
            let mut stack = vec![root.join(&c.dir).join("src")];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                entries.sort();
                for p in entries {
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|e| e == "rs") {
                        out.push(p);
                    }
                }
            }
            out
        }
        None => vec![root.join(&m.path)],
    };
    let mut abi = antweft_scan_rust::CAbi::default();
    for f in files {
        let one = antweft_scan_rust::c_abi(&std::fs::read_to_string(&f).unwrap_or_default());
        abi.imports.extend(one.imports);
        abi.exports.extend(one.exports);
    }
    abi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_libs_become_compiler_flags() {
        assert_eq!(
            linker_flags("-lSystem -framework CoreFoundation -lc -lm -lc"),
            vec!["-lSystem", "-framework", "CoreFoundation", "-lc", "-lm"]
        );
        assert_eq!(
            linker_flags("kernel32.lib ntdll.lib /defaultlib:msvcrt"),
            vec!["-lkernel32", "-lntdll", "-lmsvcrt"]
        );
        assert_eq!(
            linker_flags("-l:libpthread.a -lgcc_s"),
            vec!["-lpthread", "-lgcc_s"]
        );
    }

    #[test]
    fn write_if_changed_keeps_timestamps() {
        let dir = std::env::temp_dir().join(format!("antweft-build-{}", std::process::id()));
        let p = dir.join("x.txt");
        write_if_changed(&p, "one").unwrap();
        let t1 = modified(&p).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_if_changed(&p, "one").unwrap();
        assert_eq!(modified(&p).unwrap(), t1);
        write_if_changed(&p, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        let _ = std::fs::remove_dir_all(dir);
    }
}
