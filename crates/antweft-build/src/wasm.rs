//! The Wasm target: each Rust file as a Wasm component, with a Python module of the same
//! name that calls it through wasmtime. C and Go aren't built as Wasm yet.
//!
//! ```text
//! .antweft/wasm/       the cargo workspace: the user's crates and the generated guest crates
//! .antweft/wasm-py/    the components (<module>.wasm), their Python modules, Antweft's runtime
//! ```

use crate::{BuildError, Log, RUNTIME_PY, WASM_PY, errors, write_if_changed};
use antweft_core::{Lang, Module};
use antweft_gen::Names;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const TARGET: &str = "wasm32-wasip2";

/// The wasmtime the Python modules call components with.
pub const WASMTIME_VERSION: &str = "51.0.0";

/// Every wheel of wasmtime 51.0.0 on PyPI and its sha256 (from PyPI). pip runs in
/// hash-checking mode with these, so it refuses any other file, as for zig.
const WASMTIME_WHEELS: [(&str, &str); 11] = [
    (
        "android_26_arm64_v8a",
        "ae46ab75887a5671698116de1cd1996d3a4cdce2a10dcceb412581c9269d083e",
    ),
    (
        "android_26_x86_64",
        "3064481dd2e8ab6c7363ce667827f9f891397f448e4e10c9347393fe80fbb768",
    ),
    (
        "any",
        "e33711a78d289f98cb2302d494eed1f3498585dbdb8c6d86dbfe0c99b6b4bd4c",
    ),
    (
        "macosx_10_13_x86_64",
        "caa082345cef1a9d70d493a105f620e3c881b9e9a515b153b1d4a5e5bc14e5aa",
    ),
    (
        "macosx_11_0_arm64",
        "ace48412f269c8f29eb9f160b5259c7895720f986f99a8e84a625bba2d457913",
    ),
    (
        "manylinux1_x86_64",
        "cb4a48bae3de3c0ca99a67e05debbe4bfe48bea7f25ac71ee42fb3fd681ef93c",
    ),
    (
        "manylinux2014_aarch64",
        "4c1ea115c98b1b0fe6dca5f7feb72691ec570fd153a6f9402920233118cacadb",
    ),
    (
        "musllinux_1_2_aarch64",
        "e830918bde48ba39c514de5e8fe4662ce2810ac9d82dc421daaf550fe7a7dd54",
    ),
    (
        "musllinux_1_2_x86_64",
        "86f7e0d10facc02230a91531ecf09705a0ef81ef17cc96f5880d0655b9e95621",
    ),
    (
        "win_amd64",
        "ee0f1c5da515e1b8caaeb755102421a610704777830771d06290fb1e37a9cc49",
    ),
    (
        "win_arm64",
        "7f5e0f67a886fcf5d5bc218ae7052b34ee52c688d5db11dd5f0fa2d5e39c79fd",
    ),
];

/// Where Antweft keeps its own copy of wasmtime.
pub fn wasmtime_dir() -> PathBuf {
    crate::zig::cache_dir().join(format!("wasmtime-{WASMTIME_VERSION}"))
}

/// Where the Python modules find wasmtime: `Some(None)` when the program's Python has it,
/// `Some(Some(dir))` for Antweft's copy, `None` when neither does.
pub fn wasmtime_found(py: &crate::python::Python) -> Option<Option<PathBuf>> {
    let own = Command::new(&py.executable)
        .args(["-c", "import wasmtime.component"])
        .output()
        .is_ok_and(|o| o.status.success());
    if own {
        return Some(None);
    }
    let dir = wasmtime_dir();
    dir.join("wasmtime")
        .join("__init__.py")
        .is_file()
        .then_some(Some(dir))
}

/// The error that asks to download wasmtime (the CLI offers it, like zig).
pub fn wasmtime_missing() -> BuildError {
    let mut e = BuildError::new(
        "Wasm builds need the `wasmtime` Python package, which isn't installed",
        "running a Wasm build",
        format!(
            "run this again and say yes to download wasmtime {WASMTIME_VERSION} into Antweft's cache \
             (or pass --yes), or `pip install wasmtime=={WASMTIME_VERSION}` into your Python"
        ),
    );
    e.fix = Some(crate::Fix::DownloadWasmtime);
    e
}

/// Download wasmtime into Antweft's cache with the program's pip, hash-checked. The caller
/// has asked the user first.
pub fn download_wasmtime(py: &crate::python::Python, log: Log) -> Result<PathBuf, BuildError> {
    let dir = wasmtime_dir();
    log(&format!(
        "Downloading wasmtime {WASMTIME_VERSION} into Antweft's cache..."
    ));
    let mut reqs = format!("wasmtime=={WASMTIME_VERSION}");
    for (_, hash) in WASMTIME_WHEELS {
        reqs.push_str(&format!(" \\\n    --hash=sha256:{hash}"));
    }
    let file = crate::zig::cache_dir().join(format!("wasmtime-{WASMTIME_VERSION}-hashes.txt"));
    std::fs::create_dir_all(crate::zig::cache_dir())
        .and_then(|()| std::fs::write(&file, reqs + "\n"))
        .map_err(|e| BuildError::io(e, &file))?;
    let out = Command::new(&py.executable)
        .args([
            "-m",
            "pip",
            "install",
            "--quiet",
            "--disable-pip-version-check",
            "--no-deps",
        ])
        .args([
            "--only-binary",
            ":all:",
            "--require-hashes",
            "--upgrade",
            "--target",
        ])
        .arg(&dir)
        .arg("-r")
        .arg(&file)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't run pip: {e}"),
                "downloading wasmtime",
                "install pip for this Python",
            )
        })?;
    let _ = std::fs::remove_file(&file);
    if !out.status.success() {
        let mut e = BuildError::new(
            "downloading wasmtime failed",
            "downloading wasmtime",
            "check your internet connection, then run this again",
        );
        e.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
        return Err(e);
    }
    Ok(dir)
}

/// What a Wasm build produced.
#[derive(Debug, Default)]
pub struct BuiltWasm {
    /// The folder to put on Python's import path.
    pub py_dir: PathBuf,
    /// `(module, function, reason)` for functions the Wasm build leaves out.
    pub left_out: Vec<(String, String, String)>,
}

/// Is Rust's `wasm32-wasip2` target installed? Else the exact command that installs it.
fn require_target() -> Result<(), BuildError> {
    let installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == TARGET)
        })
        .unwrap_or(false);
    if installed {
        return Ok(());
    }
    Err(BuildError::new(
        format!("Rust's `{TARGET}` target isn't installed; Wasm builds need it"),
        "building for Wasm",
        format!("run `rustup target add {TARGET}`, then run this again"),
    ))
}

/// Build every module as a Wasm component, with its Python module.
/// `zig` compiles C files for Wasm; it's needed only when there are C files.
pub fn build_wasm(
    root: &Path,
    modules: &[Module],
    zig: Option<&[String]>,
    color: bool,
    log: Log,
) -> Result<BuiltWasm, BuildError> {
    if let Some(m) = modules.iter().find(|m| m.lang == Lang::Go) {
        let p = m.path.display().to_string();
        let why = "Go needs TinyGo to make a Wasm component, which Antweft doesn't drive yet";
        return Err(BuildError::new(
            format!("`{p}` can't be built for Wasm yet: {why}"),
            p,
            "run without `--wasm`, or move this code to a Rust or C file",
        ));
    }
    require_target()?;
    let out = root.join(".antweft");
    let ws = out.join("wasm");
    let py_dir = out.join("wasm-py");
    for d in [&ws, &py_dir] {
        std::fs::create_dir_all(d).map_err(|e| BuildError::io(e, d))?;
    }
    write_if_changed(&out.join(".gitignore"), "# Generated by Antweft.\n*\n")?;
    write_if_changed(&py_dir.join("antweft").join("__init__.py"), RUNTIME_PY)?;
    write_if_changed(&py_dir.join("antweft").join("_wasm.py"), WASM_PY)?;

    let mut built = BuiltWasm {
        py_dir: py_dir.clone(),
        ..BuiltWasm::default()
    };
    let mut members = Vec::new();
    let mut jobs = Vec::new();
    let mut search: Vec<String> = Vec::new();
    // A C file: compiled for Wasm by zig, and called from a generated Rust crate with the
    // functions that cross; the guest then builds it like a Rust file.
    let c_modules: Vec<Module> = modules
        .iter()
        .filter(|m| m.lang == Lang::C)
        .map(|m| {
            let mut m = m.clone();
            m.functions.retain(|f| match antweft_gen::c_in_wasm(f) {
                None => true,
                Some(why) => {
                    built.left_out.push((m.name.clone(), f.name.clone(), why));
                    false
                }
            });
            m
        })
        .collect();
    for m in &c_modules {
        let names = Names::new(&m.name).expect("checked by the caller");
        let Some(zig) = zig else {
            return Err(BuildError::new(
                "C files need zig to build for Wasm",
                m.path.display().to_string(),
                "run `antweft doctor --yes` to download zig, then run this again",
            ));
        };
        let lib = format!("antweft_c_{}", names.module.replace('-', "_"));
        let dir = ws.join(format!("c-{}", m.name));
        // A C++ file's classes stay native for now: its extern "C" functions cross.
        for c in &m.classes {
            built.left_out.push((
                m.name.clone(),
                c.name.clone(),
                "C++ classes don't cross into Wasm yet".into(),
            ));
        }
        // C++ links zig's libc++ for WASI.
        if crate::c::is_cpp(&m.path) && !search.iter().any(|f| f.contains("libc++")) {
            for a in wasi_libcxx(zig, &ws)? {
                search.push("-C".into());
                search.push(format!("link-arg={}", a.display()));
            }
        }
        // Its functions are renamed `antweft_c_<name>` in the Wasm code: the component exports
        // their plain names itself.
        let symbols: Vec<String> = m
            .functions
            .iter()
            .map(|f| f.native_name.clone().unwrap_or_else(|| f.name.clone()))
            .collect();
        compile_c_for_wasm(root, &m.path, zig, &dir, &lib, &symbols)?;
        search.push("-L".into());
        search.push(format!("native={}", dir.display()));
        let user_dir = format!("user-{}", m.name);
        let guest_dir = format!("guest-{}", m.name);
        let src = ws.join(&user_dir).join("lib.rs");
        write_if_changed(&src, &antweft_gen::c_wasm_user(m, &lib))?;
        write_if_changed(
            &ws.join(&user_dir).join("Cargo.toml"),
            &antweft_gen::user_crate_manifest(&names, &src, false, None),
        )?;
        let (manifest, guest) = antweft_gen::wasm_guest(&names, m, &user_dir);
        write_if_changed(&ws.join(&guest_dir).join("Cargo.toml"), &manifest)?;
        write_if_changed(&ws.join(&guest_dir).join("lib.rs"), &guest)?;
        write_if_changed(
            &ws.join(&guest_dir).join("world.wit"),
            &antweft_gen::wit_world(&names, m),
        )?;
        members.push(user_dir);
        members.push(guest_dir);
    }
    for m in modules.iter().filter(|m| m.lang == Lang::Rust) {
        let names = Names::new(&m.name).expect("checked by the caller");
        for f in &m.functions {
            if let Some(why) = antweft_gen::not_built_yet(f).or_else(|| antweft_gen::not_in_wasm(f)) {
                built.left_out.push((m.name.clone(), f.name.clone(), why));
            }
        }
        if let Some(c) = &m.cargo {
            return Err(BuildError::new(
                format!(
                    "`{}` is a crate folder; Wasm builds take single .rs files for now",
                    c.dir.display()
                ),
                c.dir.display().to_string(),
                "build it natively (without --wasm)",
            ));
        }
        let user_dir = format!("user-{}", m.name);
        let guest_dir = format!("guest-{}", m.name);
        let source = root.join(&m.path);
        write_if_changed(
            &ws.join(&user_dir).join("Cargo.toml"),
            &antweft_gen::user_crate_manifest(
                &names,
                &source,
                false,
                crate::deps::rust_dependencies(root, m)?.as_deref(),
            ),
        )?;
        let (manifest, lib) = antweft_gen::wasm_guest(&names, m, &user_dir);
        write_if_changed(&ws.join(&guest_dir).join("Cargo.toml"), &manifest)?;
        write_if_changed(&ws.join(&guest_dir).join("lib.rs"), &lib)?;
        write_if_changed(
            &ws.join(&guest_dir).join("world.wit"),
            &antweft_gen::wit_world(&names, m),
        )?;
        members.push(user_dir);
        members.push(guest_dir);
        jobs.push((m, names));
    }
    write_if_changed(&ws.join("Cargo.toml"), &antweft_gen::workspace_manifest(&members))?;
    write_if_changed(
        &ws.join(".cargo").join("config.toml"),
        &antweft_gen::cargo_config(root, &search),
    )?;

    let target_dir = ws.join("target");
    if !target_dir.join(TARGET).join("release").is_dir() {
        log("Building for Wasm for the first time; later runs reuse it.");
    }
    // Not `--offline`: the guest crates fetch `wit-bindgen` from crates.io the first time.
    let output = Command::new("cargo")
        .arg("build")
        .arg("--release")
        .arg("--quiet")
        .arg(if color {
            "--message-format=json-diagnostic-rendered-ansi"
        } else {
            "--message-format=json"
        })
        .args(["--color", if color { "always" } else { "never" }])
        .arg("--manifest-path")
        .arg(ws.join("Cargo.toml"))
        .args(["--target", TARGET])
        .arg("--target-dir")
        .arg(&target_dir)
        .current_dir(&ws)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start cargo: {e}"),
                "building for Wasm",
                "install Rust from https://rustup.rs, open a new terminal, then run this again",
            )
        })?;
    let parsed = errors::parse_cargo(
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    );
    if !output.status.success() {
        return Err(errors::cargo_failure(&parsed, modules, &ws, "antweft_wasm_"));
    }
    let c_jobs: Vec<(&Module, Names)> = c_modules
        .iter()
        .map(|m| (m, Names::new(&m.name).expect("checked by the caller")))
        .collect();
    for (m, names) in jobs.into_iter().chain(c_jobs) {
        let wasm = target_dir
            .join(TARGET)
            .join("release")
            .join(format!("antweft_wasm_{}.wasm", names.module.replace('-', "_")));
        let dest = py_dir.join(format!("{}.wasm", m.name));
        std::fs::copy(&wasm, &dest).map_err(|e| BuildError::io(e, &wasm))?;
        write_if_changed(
            &py_dir.join(format!("{}.py", m.name)),
            &antweft_gen::wasm_python(&names, m),
        )?;
    }
    if !modules.is_empty() {
        log(&format!(
            "Built {} for Wasm.",
            modules
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(built)
}

/// A C file as a static library of Wasm code (`dir/lib<lib>.a`), compiled by zig for WASI.
/// Each of `symbols` is renamed `antweft_c_<name>`.
fn compile_c_for_wasm(
    root: &Path,
    file: &Path,
    zig: &[String],
    dir: &Path,
    lib: &str,
    symbols: &[String],
) -> Result<(), BuildError> {
    std::fs::create_dir_all(dir).map_err(|e| BuildError::io(e, dir))?;
    let source = root.join(file);
    let obj = dir.join(format!("{lib}.o"));
    let archive = dir.join(format!("lib{lib}.a"));
    let renames: Vec<String> = symbols.iter().map(|n| format!("-D{n}=antweft_c_{n}")).collect();
    let cpp = crate::c::is_cpp(file);
    // libc++ for WASI is built without exceptions, so C++ is too.
    let std = if cpp {
        let text = std::fs::read_to_string(&source).unwrap_or_default();
        vec![
            format!("-std={}", crate::c::cpp_std(&text)),
            "-fno-exceptions".into(),
        ]
    } else {
        Vec::new()
    };
    // The flags are part of what's built: a function added or removed rebuilds it.
    let stamp = dir.join("flags");
    let flags = renames.iter().chain(&std).cloned().collect::<Vec<_>>().join("\n");
    if crate::newer_than(&archive, &[&source]) && std::fs::read_to_string(&stamp).is_ok_and(|t| t == flags) {
        return Ok(());
    }
    let include = source
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.to_path_buf());
    let run = |args: &[String], what: &str| -> Result<(), BuildError> {
        let out = Command::new(&zig[0])
            .args(&zig[1..])
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|e| {
                BuildError::new(
                    format!("couldn't start zig: {e}"),
                    what.to_string(),
                    "run `antweft doctor`",
                )
            })?;
        if out.status.success() {
            return Ok(());
        }
        let f = file.display().to_string();
        let mut e = BuildError::new(
            format!("`{f}` doesn't compile for Wasm"),
            f,
            "fix the errors shown above, then run this again",
        );
        e.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
        Err(e)
    };
    let s = |p: &Path| p.to_string_lossy().into_owned();
    run(
        &[
            if cpp { "c++".into() } else { "cc".into() },
            "-target".into(),
            "wasm32-wasi".into(),
            "-O2".into(),
            "-c".into(),
            format!("-I{}", s(&include)),
        ]
        .into_iter()
        .chain(std)
        .chain(renames.iter().cloned())
        .chain([s(&source), "-o".into(), s(&obj)])
        .collect::<Vec<_>>(),
        "compiling C for Wasm",
    )?;
    let _ = std::fs::remove_file(&archive);
    run(
        &["ar".into(), "rcs".into(), s(&archive), s(&obj)],
        "archiving C for Wasm",
    )?;
    write_if_changed(&stamp, &flags)
}

/// zig's libc++ and libc++abi for WASI, which a C++ file in a Wasm build links: found by having
/// zig link a one-line program and reading the archives from its link line (zig builds them
/// into its cache the first time).
fn wasi_libcxx(zig: &[String], ws: &Path) -> Result<Vec<PathBuf>, BuildError> {
    let dir = ws.join("libcxx");
    std::fs::create_dir_all(&dir).map_err(|e| BuildError::io(e, &dir))?;
    let src = dir.join("probe.cpp");
    write_if_changed(&src, "int main(void) { return 0; }\n")?;
    let out = Command::new(&zig[0])
        .args(&zig[1..])
        .args(["build-exe", "-target", "wasm32-wasi", "-lc++", "--verbose-link"])
        .arg(&src)
        .arg(format!("-femit-bin={}", dir.join("probe.wasm").display()))
        .current_dir(&dir)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start zig: {e}"),
                "building C++ for Wasm",
                "run `antweft doctor`",
            )
        })?;
    let text = String::from_utf8_lossy(&out.stderr);
    let found: Vec<PathBuf> = text
        .split_whitespace()
        .filter(|w| w.ends_with("libc++.a") || w.ends_with("libc++abi.a"))
        .map(PathBuf::from)
        .collect();
    // libc++ for WASI still names the exception entry points; a throw traps (Python sees
    // `antweft.RustPanic`, as for any trap in the component).
    let stub = dir.join("no_exceptions.c");
    write_if_changed(
        &stub,
        "/* Generated by Antweft: C++ exceptions can't be thrown in this Wasm build; a throw traps. */\n\
         void *__cxa_allocate_exception(unsigned long size) { (void)size; __builtin_trap(); }\n\
         void __cxa_throw(void *e, void *type, void (*dtor)(void *)) { (void)e; (void)type; (void)dtor; __builtin_trap(); }\n",
    )?;
    let stub_obj = dir.join("no_exceptions.o");
    let ok = Command::new(&zig[0])
        .args(&zig[1..])
        .args(["cc", "-target", "wasm32-wasi", "-O2", "-c"])
        .arg(&stub)
        .arg("-o")
        .arg(&stub_obj)
        .status()
        .is_ok_and(|s| s.success());
    let mut found = found;
    if ok {
        found.push(stub_obj);
    }
    if found.len() < 3 {
        let mut e = BuildError::bug(
            "zig didn't build libc++ for WASI",
            "building C++ for Wasm",
            text.into_owned(),
        );
        e.next = "run without --wasm, or update zig".into();
        return Err(e);
    }
    Ok(found)
}
