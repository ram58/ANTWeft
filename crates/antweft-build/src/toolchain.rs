//! Finding Rust and a C compiler, and picking the Windows toolchain.

use crate::BuildError;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How the generated extension is compiled and linked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CCompiler {
    /// `zig cc`, with an explicit target on Windows. `command` is e.g. `["zig"]` or
    /// `["python", "-m", "ziglang"]`.
    Zig {
        command: Vec<String>,
        target: Option<String>,
        /// Extra flags after `cc` (packages).
        flags: Vec<String>,
    },
    /// The system's `cc` (macOS and Linux), the one Rust itself links with.
    System { command: String, flags: Vec<String> },
}

impl CCompiler {
    /// The command to run, up to and including `cc`, with the target on Windows.
    pub fn command(&self) -> Vec<String> {
        match self {
            CCompiler::Zig {
                command,
                target,
                flags,
            } => {
                let mut c = command.clone();
                c.push("cc".into());
                if let Some(t) = target {
                    c.push("-target".into());
                    c.push(t.clone());
                }
                c.extend(flags.iter().cloned());
                c
            }
            CCompiler::System { command, flags } => {
                let mut c = vec![command.clone()];
                c.extend(flags.iter().cloned());
                c
            }
        }
    }

    /// The C++ driver of the same compiler: `zig c++`, `$CXX`, or the
    /// system compiler's C++ name (`cc` → `c++`, `clang` → `clang++`, `gcc` → `g++`).
    pub fn cxx_command(&self) -> Vec<String> {
        match self {
            CCompiler::Zig {
                command,
                target,
                flags,
            } => {
                let mut c = command.clone();
                c.push("c++".into());
                if let Some(t) = target {
                    // zig's libc++ clashes with MSVC's own headers (`type_info`), so C++ builds
                    // for MinGW, as cgo does. A C++ file is always its own DLL behind a C
                    // interface, so its C++ runtime stays inside it.
                    let t = match t.strip_suffix("-windows-msvc") {
                        Some(arch) => format!("{arch}-windows-gnu"),
                        None => t.clone(),
                    };
                    c.push("-target".into());
                    c.push(t);
                }
                c.extend(flags.iter().cloned());
                c
            }
            CCompiler::System { command, flags } => {
                let cxx = std::env::var("CXX")
                    .ok()
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| {
                        let p = std::path::Path::new(command);
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        // `clang.exe` → `clang++.exe` on Windows.
                        let (stem, exe) = match name.strip_suffix(".exe") {
                            Some(s) => (s.to_string(), ".exe"),
                            None => (name.clone(), ""),
                        };
                        let swapped = match stem.as_str() {
                            "cc" => "c++".to_string(),
                            n if n.ends_with("clang") => format!("{n}++"),
                            n if n.ends_with("gcc") => format!("{}g++", &n[..n.len() - 3]),
                            _ => "c++".to_string(),
                        };
                        p.with_file_name(format!("{swapped}{exe}"))
                            .to_string_lossy()
                            .into_owned()
                    });
                let mut c = vec![cxx];
                c.extend(flags.iter().cloned());
                c
            }
        }
    }

    /// Clang for MSVC on Windows (`--sanitize`): no `-fPIC` (it refuses it), and the MSVC linker's
    /// own flags for import libraries and `.def` files.
    pub fn is_msvc_clang(&self) -> bool {
        cfg!(windows) && matches!(self, CCompiler::System { .. })
    }

    /// `-fPIC`, where the compiler takes it.
    pub fn pic(&self) -> Vec<String> {
        if self.is_msvc_clang() {
            Vec::new()
        } else {
            vec!["-fPIC".into()]
        }
    }

    /// The linker flag writing a DLL's import library to `path`.
    pub fn implib_flag(&self, path: &Path) -> String {
        if self.is_msvc_clang() {
            format!("-Wl,/IMPLIB:{}", path.display())
        } else {
            format!("-Wl,--out-implib,{}", path.display())
        }
    }

    /// The linker argument for a `.def` file listing what a DLL exports.
    pub fn def_arg(&self, def: &Path) -> String {
        if self.is_msvc_clang() {
            format!("-Wl,/DEF:{}", def.display())
        } else {
            def.to_string_lossy().into_owned()
        }
    }

    pub fn describe(&self) -> String {
        match self {
            CCompiler::Zig { target, .. } => match target {
                Some(t) => format!("zig cc ({t})"),
                None => "zig cc".into(),
            },
            CCompiler::System { command, .. } => command.clone(),
        }
    }
}

/// The Windows toolchain Antweft picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Windows {
    /// Visual Studio or Build Tools were found.
    Msvc,
    /// No Visual Studio: Rust's gnullvm target with zig's libunwind.
    Gnullvm,
}

#[derive(Debug, Clone)]
pub struct Toolchain {
    /// The Rust target the shims are built for.
    pub rust_target: String,
    pub rustc_version: String,
    pub windows: Option<Windows>,
    pub cc: CCompiler,
    /// The oldest macOS the build supports, when packaging; `None` builds for
    /// this Mac's own version, the compilers' default.
    pub macos_min: Option<String>,
}

impl Toolchain {
    /// The same toolchain, building for machines other than this one (a package):
    /// the architecture's baseline CPU (zig otherwise tunes for this machine) and,
    /// on macOS, `macos_min` as the oldest macOS (the compilers otherwise use this Mac's).
    pub fn for_package(mut self, macos_min: Option<String>) -> Toolchain {
        // On macOS, Apple's clang when it's there: it honours the oldest macOS everywhere,
        // while zig only takes it as an explicit target, and then can't find the system's
        // libraries for cgo's link (`-lresolv`).
        if macos_min.is_some()
            && antweft_core::config::setting("ANTWEFT_CC").as_deref() != Some("zig")
            && let Some(cc) = find_system_cc()
        {
            self.cc = cc;
        }
        match &mut self.cc {
            CCompiler::Zig { target, flags, .. } => {
                flags.push("-mcpu=baseline".to_string());
                // Linux: link against glibc 2.17's symbols, so the wheel is manylinux_2_17 and
                // installs on every Linux from 2014 on (zig carries every glibc's stubs).
                if cfg!(target_os = "linux") && target.is_none() && !cfg!(target_env = "musl") {
                    let arch = if cfg!(target_arch = "aarch64") {
                        "aarch64"
                    } else {
                        "x86_64"
                    };
                    *target = Some(format!("{arch}-linux-gnu.{MANYLINUX_GLIBC}"));
                }
                // zig ignores -mmacosx-version-min and the environment: the oldest macOS
                // is part of its target (`aarch64-macos.11.0`).
                if let (Some(v), None) = (&macos_min, &target) {
                    let arch = if cfg!(target_arch = "aarch64") {
                        "aarch64"
                    } else {
                        "x86_64"
                    };
                    *target = Some(format!("{arch}-macos.{v}"));
                }
            }
            CCompiler::System { flags, .. } => {
                // gcc and clang already default to the baseline CPU.
                if let Some(v) = &macos_min {
                    flags.push(format!("-mmacosx-version-min={v}"));
                }
            }
        }
        self.macos_min = macos_min;
        self
    }

    /// A one-line summary for build logs.
    pub fn describe(&self) -> String {
        format!(
            "{} · {} · {}",
            self.rustc_version,
            self.rust_target,
            self.cc.describe()
        )
    }
}

fn run(cmd: &[String], args: &[&str]) -> Option<String> {
    let out = Command::new(&cmd[0]).args(&cmd[1..]).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Find the toolchains. `need_rust` is false for projects with only C files, which don't need
/// Rust installed; then `rust_target` and `rustc_version` are empty.
pub fn detect(python: Option<&crate::python::Python>, need_rust: bool) -> Result<Toolchain, BuildError> {
    let (mut rust_target, rustc_version) = if need_rust {
        rust()?
    } else {
        (String::new(), String::new())
    };
    // Check everything Rust needs before looking for (and maybe downloading) zig, so a user isn't
    // told about a missing Rust target only after a 100 MB download.
    if cfg!(windows) && need_rust {
        rust_target = match pick_windows()? {
            Windows::Msvc => "x86_64-pc-windows-msvc",
            Windows::Gnullvm => "x86_64-pc-windows-gnullvm",
        }
        .to_string();
        require_rust_target(&rust_target)?;
    }
    // Every module includes Python.h: check it before building, and before downloading zig.
    if let Some(py) = python {
        py.headers()?;
    }
    let (cc, windows) = c_compiler(python)?;
    Ok(Toolchain {
        rust_target,
        rustc_version,
        windows,
        cc,
        macos_min: None,
    })
}

/// rustc's host target and version, checking it's new enough.
pub fn rust() -> Result<(String, String), BuildError> {
    let rustc = vec!["rustc".to_string()];
    let Some(vv) = run(&rustc, &["-vV"]) else {
        // rustup is there but has no toolchain to run (`--default-toolchain none`): its `rustc`
        // exists and fails. Say so, not "isn't installed".
        if run(&["rustup".to_string()], &["--version"]).is_some() {
            return Err(BuildError::new(
                "rustup is installed, but has no default Rust toolchain",
                "finding the Rust toolchain",
                "run `rustup default stable`, then run this again",
            ));
        }
        return Err(BuildError::new(
            "Rust isn't installed, or `rustc` isn't on PATH",
            "finding the Rust toolchain",
            "install Rust from https://rustup.rs, open a new terminal, then run this again",
        ));
    };
    let field = |name: &str| {
        vv.lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let host = field("host:");
    let release = field("release:");
    let (min_major, min_minor) = antweft_gen::MIN_RUST;
    let mut parts = release.split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if (major, minor) < (min_major, min_minor) {
        return Err(BuildError::new(
            format!("Antweft needs Rust {min_major}.{min_minor} or newer, and found {release}"),
            "finding the Rust toolchain",
            "run `rustup update`, then run this again",
        ));
    }
    if cfg!(windows) && !host.starts_with("x86_64-") {
        return Err(BuildError::new(
            format!("Antweft supports 64-bit x86 Windows for now, and this Rust is for {host}"),
            "finding the Rust toolchain",
            "use an x86_64 Rust toolchain (`rustup default stable-x86_64-pc-windows-msvc`)",
        ));
    }
    Ok((host, format!("rustc {release}")))
}

/// The C compiler for the extension (and for C files), and on Windows the toolchain choice.
/// `python` lets zig be found through the `ziglang` package too.
static ABI3: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `antweft package --abi3`: modules use only CPython's stable ABI, so one build runs on every
/// CPython from 3.11 (`<name>.abi3.so`, or `.pyd` on Windows).
pub fn set_abi3(on: bool) {
    ABI3.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn abi3() -> bool {
    ABI3.load(std::sync::atomic::Ordering::Relaxed)
}

/// The glibc a Linux package is linked against: `manylinux_2_17`, as old as Rust's std supports.
pub const MANYLINUX_GLIBC: &str = "2.17";

/// The define that limits generated C to the stable ABI of Python 3.11.
pub const LIMITED_API: &str = "-DPy_LIMITED_API=0x030B0000";

static SANITIZE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const ADDRESS: u8 = 1;
const UNDEFINED: u8 = 2;

/// `--sanitize address` and `undefined` (v5): C files and every generated C
/// extension are built with the sanitizers by the system compiler (zig ships no sanitizer
/// runtime), and Python runs with their runtime preloaded.
pub fn set_sanitize(address: bool, undefined: bool) {
    let bits = if address { ADDRESS } else { 0 } | if undefined { UNDEFINED } else { 0 };
    SANITIZE.store(bits, std::sync::atomic::Ordering::Relaxed);
}

pub fn sanitize() -> bool {
    SANITIZE.load(std::sync::atomic::Ordering::Relaxed) != 0
}

fn sanitizing(kind: u8) -> bool {
    SANITIZE.load(std::sync::atomic::Ordering::Relaxed) & kind != 0
}

/// The compiler flags the chosen sanitizers add. Undefined behaviour stops the program, like a
/// memory error does.
pub fn sanitize_flags() -> Vec<String> {
    let mut kinds = Vec::new();
    if sanitizing(ADDRESS) {
        kinds.push("address");
    }
    if sanitizing(UNDEFINED) {
        kinds.push("undefined");
    }
    let mut f = vec![format!("-fsanitize={}", kinds.join(","))];
    if sanitizing(UNDEFINED) {
        f.push("-fno-sanitize-recover=undefined".into());
    }
    f.extend(["-fno-omit-frame-pointer".to_string(), "-g".to_string()]);
    f
}

/// A sanitizer flag, which cgo's C doesn't get (Go needs its own `-asan` mode).
pub fn is_sanitize_flag(a: &str) -> bool {
    a.starts_with("-fsanitize") || a.starts_with("-fno-sanitize") || a == "-fno-omit-frame-pointer"
}

/// What Python needs to run sanitized modules: the ASan runtime preloaded (Python itself isn't
/// built with it), the system allocator (so ASan sees Python's objects too), and options that
/// stop at the first error. Leak checking is off: Python keeps memory on purpose at exit.
pub fn sanitize_env(python: &Path) -> Result<Vec<(String, String)>, BuildError> {
    if cfg!(windows) {
        return windows_sanitize_env(python);
    }
    if cfg!(target_os = "macos") && hardened(python) {
        return Err(BuildError::new(
            format!(
                "`{}` is signed with macOS's hardened runtime, which ignores the sanitizer runtime \
                 Antweft preloads (the python.org installers are built this way)",
                python.display()
            ),
            "--sanitize address",
            "use a Python without it, e.g. from uv (`uv python install 3.13`) or Homebrew, with \
             ANTWEFT_PYTHON=<its path>",
        ));
    }
    let Some(CCompiler::System { command, .. }) = find_system_cc() else {
        return Err(sanitize_needs_cc());
    };
    let var = if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    };
    let find = |names: &[&str]| {
        names.iter().find_map(|n| {
            let p = run(
                std::slice::from_ref(&command),
                &[&format!("-print-file-name={n}")],
            )?;
            let p = PathBuf::from(p.trim());
            (p.is_absolute() && p.exists()).then_some(p)
        })
    };
    let missing = |what: &str, package: &str| {
        BuildError::new(
            format!("can't find the {what} runtime of `{command}`"),
            "--sanitize",
            format!(
                "install your compiler's sanitizer runtime (for gcc, the {package} package), then run this again"
            ),
        )
    };
    let gcc = run(std::slice::from_ref(&command), &["--version"])
        .is_some_and(|v| v.contains("Free Software Foundation"));
    let mut runtimes = Vec::new();
    if sanitizing(ADDRESS) {
        let names: &[&str] = if cfg!(target_os = "macos") {
            &["libclang_rt.asan_osx_dynamic.dylib"]
        } else {
            &[
                "libasan.so",
                "libclang_rt.asan.so",
                "libclang_rt.asan-x86_64.so",
                "libclang_rt.asan-aarch64.so",
            ]
        };
        runtimes.push(find(names).ok_or_else(|| missing("AddressSanitizer", "libasan"))?);
    }
    // clang's ASan runtime carries UBSan's handlers too; gcc's UBSan is a library of its own.
    if sanitizing(UNDEFINED) && (gcc || !sanitizing(ADDRESS)) {
        let names: &[&str] = if cfg!(target_os = "macos") {
            &["libclang_rt.ubsan_osx_dynamic.dylib"]
        } else {
            &[
                "libubsan.so",
                "libclang_rt.ubsan_standalone.so",
                "libclang_rt.ubsan_standalone-x86_64.so",
                "libclang_rt.ubsan_standalone-aarch64.so",
            ]
        };
        runtimes.push(find(names).ok_or_else(|| missing("UndefinedBehaviorSanitizer", "libubsan"))?);
    }
    let runtime = std::env::join_paths(&runtimes).unwrap_or_default();
    let mut options = "detect_leaks=0:halt_on_error=1:abort_on_error=0".to_string();
    if let Ok(user) = std::env::var("ASAN_OPTIONS")
        && !user.is_empty()
    {
        options = format!("{options}:{user}"); // later options win
    }
    let mut ub = "halt_on_error=1:print_stacktrace=1".to_string();
    if let Ok(user) = std::env::var("UBSAN_OPTIONS")
        && !user.is_empty()
    {
        ub = format!("{ub}:{user}");
    }
    Ok(vec![
        (var.to_string(), runtime.to_string_lossy().into_owned()),
        ("PYTHONMALLOC".to_string(), "malloc".to_string()),
        ("ASAN_OPTIONS".to_string(), options),
        ("UBSAN_OPTIONS".to_string(), ub),
    ])
}

/// clang for Windows: Visual Studio's (its LLVM component), else LLVM's own installation, else
/// `clang` on PATH.
fn windows_clang() -> Option<PathBuf> {
    let vs = std::env::var_os("ProgramFiles(x86)").and_then(|pf| {
        let vswhere = PathBuf::from(pf).join("Microsoft Visual Studio/Installer/vswhere.exe");
        let cmd = vec![vswhere.to_string_lossy().into_owned()];
        let out = run(
            &cmd,
            &[
                "-latest",
                "-products",
                "*",
                "-find",
                "VC\\Tools\\Llvm\\x64\\bin\\clang.exe",
            ],
        )?;
        out.lines().map(|l| PathBuf::from(l.trim())).find(|p| p.is_file())
    });
    let llvm = std::env::var_os("ProgramFiles")
        .map(|pf| PathBuf::from(pf).join("LLVM").join("bin").join("clang.exe"))
        .filter(|p| p.is_file());
    let on_path = || {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|d| d.join("clang.exe"))
            .find(|p| p.is_file())
    };
    vs.or(llvm).or_else(on_path)
}

/// Windows: clang's ASan runtime DLL, which the build puts beside the modules (Python loads an
/// extension's DLLs from its own folder, not from PATH).
pub fn windows_asan_runtime() -> Result<PathBuf, BuildError> {
    let missing = || {
        BuildError::new(
            "can't find clang's AddressSanitizer runtime (clang_rt.asan_dynamic-x86_64.dll)",
            "--sanitize address",
            "repair the clang install (Visual Studio Installer's \"C++ Clang Compiler for Windows\", or LLVM)",
        )
    };
    let clang = windows_clang().ok_or_else(missing)?;
    let cmd = vec![clang.to_string_lossy().into_owned()];
    let resource = run(&cmd, &["-print-resource-dir"]).ok_or_else(missing)?;
    let dir = PathBuf::from(resource.trim()).join("lib").join("windows");
    // Visual Studio keeps the DLL beside clang.exe; LLVM in the resource folder.
    let dll = "clang_rt.asan_dynamic-x86_64.dll";
    [dir, clang.parent().map(Path::to_path_buf).unwrap_or_default()]
        .into_iter()
        .map(|d| d.join(dll))
        .find(|p| p.is_file())
        .ok_or_else(missing)
}

/// Windows: the ASan runtime's folder on PATH too (for anything else that loads it), and the
/// same options as elsewhere.
fn windows_sanitize_env(python: &Path) -> Result<Vec<(String, String)>, BuildError> {
    let runtime = windows_asan_runtime()?;
    // Python's own folder, where `python3XY.dll` is: a virtual environment's `pyvenv.cfg`
    // names it as `home`.
    let dir = python.parent().map(Path::to_path_buf).unwrap_or_default();
    let home = [
        dir.join("pyvenv.cfg"),
        dir.parent().map(|d| d.join("pyvenv.cfg")).unwrap_or_default(),
    ]
    .iter()
    .find_map(|cfg| {
        let text = std::fs::read_to_string(cfg).ok()?;
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "home").then(|| PathBuf::from(v.trim()))
        })
    })
    .unwrap_or(dir);
    let mut paths = vec![runtime.parent().map(Path::to_path_buf).unwrap_or_default(), home];
    if let Some(p) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&p));
    }
    let path = std::env::join_paths(paths).unwrap_or_default();
    let mut options = "detect_leaks=0:halt_on_error=1:abort_on_error=0".to_string();
    if let Ok(user) = std::env::var("ASAN_OPTIONS")
        && !user.is_empty()
    {
        options = format!("{options}:{user}");
    }
    Ok(vec![
        // The real Python, which the ASan launcher runs (`antweft_build::asan_launcher_path`).
        (
            "ANTWEFT_REAL_PYTHON".to_string(),
            python.to_string_lossy().into_owned(),
        ),
        ("PATH".to_string(), path.to_string_lossy().into_owned()),
        ("PYTHONMALLOC".to_string(), "malloc".to_string()),
        ("ASAN_OPTIONS".to_string(), options),
    ])
}

/// Is this Python (or the framework app it re-executes) signed with the hardened runtime?
fn hardened(python: &Path) -> bool {
    let real = std::fs::canonicalize(python).unwrap_or_else(|_| python.to_path_buf());
    let mut candidates = vec![real.clone()];
    // A framework build's `python3.x` re-executes Resources/Python.app/Contents/MacOS/Python.
    if let Some(version_dir) = real.parent().and_then(Path::parent) {
        candidates.push(version_dir.join("Resources/Python.app/Contents/MacOS/Python"));
    }
    candidates.iter().filter(|p| p.is_file()).any(|p| {
        std::process::Command::new("codesign")
            .args(["-d", "--verbose=2"])
            .arg(p)
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stderr).contains("(runtime)"))
    })
}

fn sanitize_needs_cc() -> BuildError {
    BuildError::new(
        "--sanitize needs the system C compiler (clang or gcc); zig has no sanitizer runtime",
        "--sanitize address",
        if cfg!(target_os = "macos") {
            "install Apple's command line tools with `xcode-select --install`"
        } else {
            "install clang or gcc (for example `sudo apt install gcc`)"
        },
    )
}

pub fn c_compiler(
    python: Option<&crate::python::Python>,
) -> Result<(CCompiler, Option<Windows>), BuildError> {
    if sanitize() {
        if cfg!(windows) {
            // Visual Studio's clang (or LLVM's) for MSVC, with the DLL C runtime: an
            // instrumented DLL in an uninstrumented python.exe needs ASan's dynamic runtime.
            if sanitizing(UNDEFINED) {
                return Err(BuildError::new(
                    "--sanitize undefined isn't available on Windows (clang has no UBSan runtime for DLLs there)",
                    "--sanitize undefined",
                    "use --sanitize address on Windows, and undefined on Linux or macOS",
                ));
            }
            let Some(clang) = windows_clang() else {
                return Err(BuildError::new(
                    "--sanitize on Windows needs clang for MSVC; it wasn't found",
                    "--sanitize address",
                    "add \"C++ Clang Compiler for Windows\" in the Visual Studio Installer, or install LLVM \
                     (`winget install LLVM.LLVM`), then run this again",
                ));
            };
            // `-D_DLL` too: clang's link step picks ASan's dynamic-runtime thunk only when it sees
            // it (or `/MD`); otherwise its static one clashes with the DLL C runtime's malloc.
            let flags = [
                "--target=x86_64-pc-windows-msvc",
                "-fms-runtime-lib=dll",
                "-D_DLL",
                "-fsanitize=address",
                "-fno-omit-frame-pointer",
                "-g",
            ]
            .map(String::from)
            .to_vec();
            return Ok((
                CCompiler::System {
                    command: clang.to_string_lossy().into_owned(),
                    flags,
                },
                Some(Windows::Msvc),
            ));
        }
        let Some(CCompiler::System { command, .. }) = find_system_cc() else {
            return Err(sanitize_needs_cc());
        };
        let flags = sanitize_flags();
        return Ok((CCompiler::System { command, flags }, None));
    }
    if cfg!(windows) {
        let windows = pick_windows()?;
        let zig_target = match windows {
            Windows::Msvc => "x86_64-windows-msvc",
            Windows::Gnullvm => "x86_64-windows-gnu",
        };
        let zig = find_zig(python).ok_or_else(zig_missing)?;
        return Ok((
            CCompiler::Zig {
                command: zig,
                target: Some(zig_target.into()),
                flags: Vec::new(),
            },
            Some(windows),
        ));
    }

    let choice = antweft_core::config::setting("ANTWEFT_CC").unwrap_or_default();
    let zig = || {
        find_zig(python).map(|command| CCompiler::Zig {
            command,
            target: None,
            flags: Vec::new(),
        })
    };
    let cc = match choice.as_str() {
        "zig" => zig(),
        "system" => find_system_cc(),
        // macOS: Apple's clang first. cgo calls the compiler many
        // times, and each `zig cc` call has a fixed cost: Go built 4x slower with zig. Packages
        // need clang anyway, to target older macOS. Without Apple's tools, zig as before.
        _ if cfg!(target_os = "macos") => find_system_cc().or_else(zig),
        _ => zig().or_else(find_system_cc),
    };
    let Some(cc) = cc else {
        let system = if cfg!(target_os = "macos") {
            "install Apple's command line tools with `xcode-select --install`"
        } else {
            "install your system's C compiler, e.g. `sudo apt install gcc`"
        };
        let mut e = BuildError::new(
            "no C compiler found",
            "finding a C compiler",
            format!(
                "{system}; or run `antweft doctor --yes` to download zig {} ({}) into Antweft's cache",
                crate::zig::ZIG_VERSION,
                crate::zig::ZIG_DOWNLOAD
            ),
        );
        e.fix = Some(crate::Fix::DownloadZig);
        return Err(e);
    };
    Ok((cc, None))
}

/// zig: `ANTWEFT_ZIG`, on PATH, the one Antweft downloaded, or the `ziglang` package in the
/// target Python.
pub fn find_zig(python: Option<&crate::python::Python>) -> Option<Vec<String>> {
    if let Some(z) = antweft_core::config::setting("ANTWEFT_ZIG") {
        return Some(vec![z]);
    }
    let plain = vec!["zig".to_string()];
    if run(&plain, &["version"]).is_some() {
        return Some(plain);
    }
    if let Some(exe) = crate::zig::downloaded() {
        return Some(vec![exe.to_string_lossy().into_owned()]);
    }
    let mut via_python = python?.command.clone();
    via_python.extend(["-m".to_string(), "ziglang".to_string()]);
    run(&via_python, &["version"]).map(|_| via_python)
}

fn find_system_cc() -> Option<CCompiler> {
    let cc = std::env::var("CC")
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or("cc".into());
    run(std::slice::from_ref(&cc), &["--version"]).map(|_| CCompiler::System {
        command: cc,
        flags: Vec::new(),
    })
}

fn zig_missing() -> BuildError {
    let mut e = BuildError::new(
        "zig isn't installed; on Windows Antweft uses it to compile C and link Python modules",
        "finding a C compiler",
        format!(
            "run `antweft doctor --yes` to download zig {} ({}) into Antweft's cache, or install it \
             yourself with `winget install zig.zig`",
            crate::zig::ZIG_VERSION,
            crate::zig::ZIG_DOWNLOAD
        ),
    );
    e.fix = Some(crate::Fix::DownloadZig);
    e
}

/// msvc when Visual Studio or Build Tools are found, otherwise gnullvm. `ANTWEFT_WINDOWS_TOOLCHAIN`
/// (`msvc` or `gnullvm`) overrides the choice, e.g. to test the gnullvm path on a machine with
/// Visual Studio.
pub fn pick_windows() -> Result<Windows, BuildError> {
    match antweft_core::config::setting("ANTWEFT_WINDOWS_TOOLCHAIN")
        .unwrap_or_default()
        .as_str()
    {
        "msvc" => return Ok(Windows::Msvc),
        "gnullvm" => return Ok(Windows::Gnullvm),
        "" => {}
        other => {
            return Err(BuildError::new(
                format!("ANTWEFT_WINDOWS_TOOLCHAIN is `{other}`"),
                "picking the Windows toolchain",
                "set it to `msvc` or `gnullvm`, or unset it to let Antweft choose",
            ));
        }
    }
    Ok(if visual_studio_found() {
        Windows::Msvc
    } else {
        Windows::Gnullvm
    })
}

pub fn visual_studio_found() -> bool {
    let Some(pf) = std::env::var_os("ProgramFiles(x86)") else {
        return false;
    };
    let vswhere = PathBuf::from(pf).join("Microsoft Visual Studio/Installer/vswhere.exe");
    let cmd = vec![vswhere.to_string_lossy().into_owned()];
    run(
        &cmd,
        &[
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ],
    )
    .is_some_and(|out| !out.trim().is_empty())
}

/// The Rust standard library for `target` must be installed.
pub fn require_rust_target(target: &str) -> Result<(), BuildError> {
    let rustc = vec!["rustc".to_string()];
    let sysroot = run(&rustc, &["--print", "sysroot"]).unwrap_or_default();
    let dir = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(target)
        .join("lib");
    if dir.is_dir() {
        return Ok(());
    }
    Err(BuildError::new(
        format!("Rust's standard library for `{target}` isn't installed"),
        "finding the Rust toolchain",
        format!("run `rustup target add {target}`, then run this again"),
    ))
}
