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
    // Rust and C go through cargo and the Wasm component path; Go files are WASI modules of
    // their own, built by Go itself.
    let needs_cargo = modules.iter().any(|m| m.lang != Lang::Go);
    if needs_cargo {
        require_target()?;
    }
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
    // Go: each file a WASI module (GOOS=wasip1, //go:wasmexport), with its Python module.
    for m in modules.iter().filter(|m| m.lang == Lang::Go) {
        build_go_wasm(root, m, &ws, &py_dir, &mut built)?;
    }
    if !needs_cargo {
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
        return Ok(built);
    }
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
    // Each C file's generated crate, read as Rust (see below).
    let mut c_rust: Vec<Module> = Vec::new();
    for m in &c_modules {
        let names = Names::new(&m.name).expect("checked by the caller");
        let sources = crate::c::module_sources(m);
        refuse_system_libraries(root, &m.path, &sources)?;
        let Some(zig) = zig else {
            return Err(BuildError::new(
                "C files need zig to build for Wasm",
                m.path.display().to_string(),
                "run `antweft doctor --yes` to download zig, then run this again",
            ));
        };
        let lib = format!("antweft_c_{}", names.module.replace('-', "_"));
        let dir = ws.join(format!("c-{}", m.name));
        // C++ links zig's libc++ for WASI.
        if crate::c::is_cpp(&m.path) && !search.iter().any(|f| f.contains("libc++")) {
            for a in wasi_libcxx(zig, &ws)? {
                search.push("-C".into());
                search.push(format!("link-arg={}", a.display()));
            }
        }
        // Its functions are renamed `antweft_c_<name>` in the Wasm code: the component exports
        // their plain names itself.
        let sym = |f: &antweft_core::Function| f.native_name.clone().unwrap_or_else(|| f.name.clone());
        let mut symbols: Vec<String> = m.functions.iter().map(sym).collect();
        // A C++ file's classes: their generated extern "C" functions, built without exceptions.
        let mut extra = Vec::new();
        // The headers whose classes and free functions cross: a library's API, or the file's own.
        let headers: Vec<PathBuf> = match &m.c_lib {
            Some(l) => l.api.clone(),
            None if crate::c::is_cpp(&m.path) => crate::c::cpp_header(root, &m.path).into_iter().collect(),
            None => Vec::new(),
        };
        for (k, header) in headers.iter().enumerate() {
            let Ok(text) = std::fs::read_to_string(root.join(header)) else {
                continue;
            };
            let classes = crate::cpp::classes_of(&text, crate::c::free_functions_cross(root, m, header));
            if !crate::cpp::needs_wrappers(&classes) {
                continue;
            }
            let wrappers = dir.join(format!("classes{k}.cpp"));
            std::fs::create_dir_all(&dir).map_err(|e| BuildError::io(e, &dir))?;
            write_if_changed(
                &wrappers,
                &crate::cpp::cpp_wrappers_no_exceptions(
                    &root.join(header).to_string_lossy().replace('\\', "/"),
                    &classes,
                ),
            )?;
            extra.push(wrappers);
        }
        if !extra.is_empty() {
            for c in &m.classes {
                symbols.extend(c.constructor.iter().map(sym));
                symbols.extend(c.drop.iter().cloned());
                symbols.extend(c.methods.iter().map(|x| sym(&x.function)));
                symbols.extend(c.statics.iter().map(sym));
            }
        }
        let include_dirs: Vec<PathBuf> = m
            .c_lib
            .as_ref()
            .map(|l| l.include_dirs.iter().map(|d| root.join(d)).collect())
            .unwrap_or_default();
        compile_c_for_wasm(root, &sources, &include_dirs, zig, &dir, &lib, &symbols, &extra)?;
        search.push("-L".into());
        search.push(format!("native={}", dir.display()));
        let user_dir = format!("user-{}", m.name);
        let guest_dir = format!("guest-{}", m.name);
        let src = ws.join(&user_dir).join("lib.rs");
        let (text, left) = antweft_gen::c_wasm_user_with_classes(m, &lib);
        for (name, why) in left {
            built.left_out.push((m.name.clone(), name, why));
        }
        write_if_changed(&src, &text)?;
        write_if_changed(
            &ws.join(&user_dir).join("Cargo.toml"),
            &antweft_gen::user_crate_manifest(&names, &src, false, None),
        )?;
        // The generated crate, read as Rust: its classes become the component's resources.
        let mut rm = antweft_scan_rust::scan(&m.name, &m.path, &text).map_err(|e| {
            BuildError::bug(
                "the generated Rust for a C file doesn't parse",
                m.path.display().to_string(),
                e.message,
            )
        })?;
        rm.path = m.path.clone();
        let (manifest, guest) = antweft_gen::wasm_guest(&names, &rm, &user_dir, None);
        write_if_changed(&ws.join(&guest_dir).join("Cargo.toml"), &manifest)?;
        write_if_changed(&ws.join(&guest_dir).join("lib.rs"), &guest)?;
        write_if_changed(
            &ws.join(&guest_dir).join("world.wit"),
            &antweft_gen::wit_world(&names, &rm),
        )?;
        c_rust.push(rm);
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
        let guest_dir = format!("guest-{}", m.name);
        // A crate folder: the guest depends on it, built from its own Cargo.toml for Wasm.
        if let Some(c) = &m.cargo {
            let dir = root.join(&c.dir);
            let deps = std::fs::read_to_string(dir.join("Cargo.toml")).ok();
            let (manifest, lib) =
                antweft_gen::wasm_guest_on(&names, m, &c.package, &dir.to_string_lossy(), deps.as_deref());
            write_if_changed(&ws.join(&guest_dir).join("Cargo.toml"), &manifest)?;
            write_if_changed(&ws.join(&guest_dir).join("lib.rs"), &lib)?;
            write_if_changed(
                &ws.join(&guest_dir).join("world.wit"),
                &antweft_gen::wit_world(&names, m),
            )?;
            members.push(guest_dir);
            jobs.push((m, names));
            continue;
        }
        let user_dir = format!("user-{}", m.name);
        let source = root.join(&m.path);
        let deps = crate::deps::rust_dependencies(root, m)?;
        write_if_changed(
            &ws.join(&user_dir).join("Cargo.toml"),
            &antweft_gen::user_crate_manifest(&names, &source, false, deps.as_deref()),
        )?;
        let (manifest, lib) = antweft_gen::wasm_guest(&names, m, &user_dir, deps.as_deref());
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
    let c_jobs: Vec<(&Module, Names)> = c_rust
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

/// System libraries are this machine's native code, which Wasm can't link: a file that links one
/// is refused. Its include folders, defines and compile flags still apply (returned).
fn refuse_system_libraries(
    root: &Path,
    file: &Path,
    sources: &[PathBuf],
) -> Result<antweft_core::config::NativeLibs, BuildError> {
    let sys = crate::syslibs::wanted_by(root, sources);
    let linked: Vec<&String> = sys.pkg_config.iter().chain(&sys.libraries).collect();
    if !linked.is_empty() || !sys.library_dirs.is_empty() || !sys.ldflags.is_empty() {
        let f = file.display().to_string();
        return Err(BuildError::new(
            format!(
                "`{f}` links system libraries ({}), which can't be built for Wasm",
                if linked.is_empty() {
                    "library-dirs/ldflags".to_string()
                } else {
                    linked.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                }
            ),
            f,
            "run it without --wasm, or remove the libraries from antweft.toml's [c] and the file's `// antweft:` lines",
        ));
    }
    Ok(sys)
}

/// A C file (or a library's sources) as a static library of Wasm code (`dir/lib<lib>.a`),
/// compiled by zig for WASI. Each of `symbols` is renamed `antweft_c_<name>`.
#[allow(clippy::too_many_arguments)]
fn compile_c_for_wasm(
    root: &Path,
    sources: &[PathBuf],
    include_dirs: &[PathBuf],
    zig: &[String],
    dir: &Path,
    lib: &str,
    symbols: &[String],
    extra: &[PathBuf],
) -> Result<(), BuildError> {
    std::fs::create_dir_all(dir).map_err(|e| BuildError::io(e, dir))?;
    let sys = crate::syslibs::wanted_by(root, sources);
    let sys_compile = crate::syslibs::flags(root, &sys)?.compile;
    let first = sources[0].clone();
    let archive = dir.join(format!("lib{lib}.a"));
    let renames: Vec<String> = symbols.iter().map(|n| format!("-D{n}=antweft_c_{n}")).collect();
    // libc++ for WASI is built without exceptions, so C++ is too. The standard is the first C++
    // source's choice.
    let cpp_std = sources
        .iter()
        .find(|s| crate::c::is_cpp(s))
        .map(|s| crate::c::cpp_std(&std::fs::read_to_string(root.join(s)).unwrap_or_default()))
        .unwrap_or_else(|| "c++20".into());
    let cpp_flags = vec![format!("-std={cpp_std}"), "-fno-exceptions".to_string()];
    // Each file's own folder, then the library's include folders.
    let mut includes: Vec<String> = Vec::new();
    for d in sources
        .iter()
        .map(|s| {
            root.join(s)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.to_path_buf())
        })
        .chain(include_dirs.iter().cloned())
    {
        let flag = format!("-I{}", d.to_string_lossy());
        if !includes.contains(&flag) {
            includes.push(flag);
        }
    }
    // The flags are part of what's built: a function added or removed rebuilds it.
    let stamp = dir.join("flags");
    let flags = renames
        .iter()
        .chain(&cpp_flags)
        .chain(&sys_compile)
        .chain(&includes)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let all: Vec<PathBuf> = sources
        .iter()
        .map(|s| root.join(s))
        .chain(extra.iter().cloned())
        .collect();
    let mut inputs: Vec<&Path> = all.iter().map(PathBuf::as_path).collect();
    // A library's headers too.
    let headers: Vec<PathBuf> = include_dirs
        .iter()
        .flat_map(|d| {
            std::fs::read_dir(d)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|e| e.path())
        })
        .filter(|p| p.is_file())
        .collect();
    inputs.extend(headers.iter().map(PathBuf::as_path));
    if crate::newer_than(&archive, &inputs) && std::fs::read_to_string(&stamp).is_ok_and(|t| t == flags) {
        return Ok(());
    }
    let run = |args: &[String], what: &str, file: &Path| -> Result<(), BuildError> {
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
        let f = file.strip_prefix(root).unwrap_or(file).display().to_string();
        let mut e = BuildError::new(
            format!("`{f}` doesn't compile for Wasm"),
            f,
            "fix the errors shown above, then run this again",
        );
        e.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
        Err(e)
    };
    let s = |p: &Path| p.to_string_lossy().into_owned();
    // The sources, and any generated C++ beside them (class wrappers), into one archive.
    let mut objs = Vec::new();
    for (k, src) in all.iter().enumerate() {
        let o = dir.join(format!("{lib}_{k}.o"));
        let cpp = crate::c::is_cpp(src);
        run(
            &[
                if cpp { "c++".into() } else { "cc".into() },
                "-target".into(),
                "wasm32-wasi".into(),
                "-O2".into(),
                "-c".into(),
            ]
            .into_iter()
            .chain(includes.iter().cloned())
            .chain(if cpp { cpp_flags.clone() } else { Vec::new() })
            .chain(sys_compile.iter().cloned())
            .chain(renames.iter().cloned())
            .chain([s(src), "-o".into(), s(&o)])
            .collect::<Vec<_>>(),
            "compiling C for Wasm",
            src,
        )?;
        objs.push(s(&o));
    }
    let _ = std::fs::remove_file(&archive);
    run(
        &["ar".into(), "rcs".into(), s(&archive)]
            .into_iter()
            .chain(objs)
            .collect::<Vec<_>>(),
        "archiving C for Wasm",
        &root.join(&first),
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

/// A Go file as a WASI module: its package copied beside a generated `main` package of
/// `//go:wasmexport` wrappers, built by Go (1.24 or newer) for `wasip1`, with its Python module.
fn build_go_wasm(
    root: &Path,
    m: &Module,
    ws: &Path,
    py_dir: &Path,
    built: &mut BuiltWasm,
) -> Result<(), BuildError> {
    let shown = m.path.display().to_string();
    let refuse = |why: &str| {
        BuildError::new(
            format!("`{shown}` can't be built for Wasm yet: {why}"),
            shown.clone(),
            "run without `--wasm`",
        )
    };
    let text =
        std::fs::read_to_string(root.join(&m.path)).map_err(|e| BuildError::io(e, &root.join(&m.path)))?;
    if m.go_mod.is_some() {
        return Err(refuse("Go module folders don't build for Wasm yet"));
    }
    if crate::go::uses_cgo(&text) {
        return Err(refuse("cgo needs a C toolchain inside Wasm"));
    }
    if antweft_core::go_requires(&text).is_ok_and(|r| !r.is_empty()) {
        return Err(refuse("Go files with dependencies don't build for Wasm yet"));
    }
    let (go, version) = crate::go::find_go()?;
    let mut v = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    if (v.next().unwrap_or(0), v.next().unwrap_or(0)) < (1, 24) {
        return Err(BuildError::new(
            format!("Go {version} can't build `{shown}` for Wasm: `//go:wasmexport` needs Go 1.24 or newer"),
            shown.clone(),
            "install a newer Go from https://go.dev/dl",
        ));
    }
    let dir = ws.join(format!("go-{}", m.name));
    let file = m
        .path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    write_if_changed(&dir.join("go.mod"), "module antweft.local/wasmgo\n\ngo 1.24\n")?;
    write_if_changed(&dir.join("user").join(&file), &text)?;
    let wasm_name = format!("{}.wasm", m.name);
    let (main_go, python, left) = antweft_gen::go_wasm(
        m,
        m.go_package.as_deref().unwrap_or("user"),
        "antweft.local/wasmgo/user",
        &wasm_name,
    );
    for (name, why) in left {
        built.left_out.push((m.name.clone(), name, why));
    }
    write_if_changed(&dir.join("main").join("main.go"), &main_go)?;
    let dest = py_dir.join(&wasm_name);
    let out = Command::new(&go)
        .args([
            "build",
            "-buildmode=c-shared",
            "-trimpath",
            "-buildvcs=false",
            "-o",
        ])
        .arg(&dest)
        .arg("./main")
        .current_dir(&dir)
        .env("GOOS", "wasip1")
        .env("GOARCH", "wasm")
        .env("CGO_ENABLED", "0")
        .env("GOTOOLCHAIN", "local")
        .env("GOFLAGS", "-mod=mod")
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start go: {e}"),
                shown.clone(),
                "run `antweft doctor`",
            )
        })?;
    if !out.status.success() {
        let mut e = BuildError::new(
            format!("`{shown}` doesn't build for Wasm"),
            shown.clone(),
            "fix the errors shown above, then run this again",
        );
        e.details = Some(
            String::from_utf8_lossy(&out.stderr)
                .replace(&format!("user/{file}"), &shown)
                .replace("user\\", ""),
        );
        return Err(e);
    }
    write_if_changed(&py_dir.join(format!("{}.py", m.name)), &python)
}
