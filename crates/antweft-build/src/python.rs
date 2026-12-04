//! Which Python runs `main.py`, and what it needs from an extension module.
//!
//! Antweft asks that Python itself for its headers and extension suffix, so the module always
//! matches the interpreter.

use crate::BuildError;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The oldest Python Antweft supports.
pub const MIN_PYTHON: (u32, u32) = (3, 11);

const QUERY: &str = r#"
import json, struct, sys, sysconfig
print(json.dumps({
    "executable": sys.executable,
    "version": list(sys.version_info[:2]),
    "include": sysconfig.get_paths()["include"],
    "ext_suffix": sysconfig.get_config_var("EXT_SUFFIX"),
    "base_prefix": sys.base_prefix,
    "pointer_bits": struct.calcsize("P") * 8,
    "gil_disabled": bool(sysconfig.get_config_var("Py_GIL_DISABLED")),
    "macos_target": str(sysconfig.get_config_var("MACOSX_DEPLOYMENT_TARGET") or ""),
}))
"#;

#[derive(Debug, Clone, Deserialize)]
pub struct Python {
    /// The command that starts it, e.g. `["python3"]` or `["py", "-3"]`.
    #[serde(skip)]
    pub command: Vec<String>,
    pub executable: PathBuf,
    pub version: (u32, u32),
    pub include: PathBuf,
    pub ext_suffix: String,
    pub base_prefix: PathBuf,
    pub pointer_bits: u32,
    pub gil_disabled: bool,
    /// The oldest macOS this Python supports ("" elsewhere).
    #[serde(default)]
    pub macos_target: String,
}

impl Python {
    /// The import library extensions link against on Windows, e.g. `...\libs\python313.lib`.
    pub fn windows_import_lib(&self) -> PathBuf {
        if crate::toolchain::abi3() {
            // The stable ABI's import library, the same for every Python 3.
            return self.base_prefix.join("libs").join("python3.lib");
        }
        let t = if self.gil_disabled { "t" } else { "" };
        self.base_prefix
            .join("libs")
            .join(format!("python{}{}{t}.lib", self.version.0, self.version.1))
    }

    /// For a package: the oldest macOS the modules should run on, the same as this
    /// Python's own, and at least 11.0 on arm64 (the first macOS for Apple silicon). `None`
    /// off macOS.
    pub fn macos_min(&self) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let parse = |v: &str| -> (u32, u32) {
            let mut p = v.split('.').map(|x| x.parse().unwrap_or(0));
            (p.next().unwrap_or(0), p.next().unwrap_or(0))
        };
        let floor = if cfg!(target_arch = "aarch64") {
            (11, 0)
        } else {
            (10, 13)
        };
        let (major, minor) = parse(&self.macos_target).max(floor);
        Some(format!("{major}.{minor}"))
    }

    /// Short description for messages, e.g. "Python 3.13 (/usr/bin/python3)".
    pub fn describe(&self) -> String {
        format!(
            "Python {}.{} ({})",
            self.version.0,
            self.version.1,
            self.executable.display()
        )
    }

    /// Are Python's C headers installed? Every module Antweft builds includes `Python.h`, and
    /// Debian/Ubuntu ship Python without it.
    pub fn headers(&self) -> Result<(), BuildError> {
        if self.include.join("Python.h").is_file() {
            return Ok(());
        }
        let (major, minor) = self.version;
        let next = if cfg!(target_os = "linux") {
            format!(
                "install them, then run this again: `sudo apt install python3-dev` on Debian/Ubuntu \
                 (or `python{major}.{minor}-dev` if you use that exact version), \
                 `sudo dnf install python3-devel` on Fedora/RHEL"
            )
        } else {
            format!(
                "reinstall Python {major}.{minor} from https://www.python.org/downloads/, then run this again"
            )
        };
        Err(BuildError::new(
            format!(
                "Python {major}.{minor}'s C headers aren't installed (there's no Python.h in {})",
                self.include.display()
            ),
            "checking Python",
            next,
        ))
    }
}

/// Where to look, in order: `ANTWEFT_PYTHON`, the active virtual environment, a `.venv` in the
/// project folder, the virtual environment Antweft itself is installed in (`venv/bin/antweft` run
/// without activating it), then `python3`/`python` on `PATH` (`python`/`py -3` on Windows).
fn candidates(root: &Path) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    // The project's own environment, made from the Python chosen below, once it holds the
    // packages the program asked for.
    if let Some(p) = crate::pydeps::project_python() {
        return vec![vec![p.to_string_lossy().into_owned()]];
    }
    if let Some(p) = antweft_core::config::setting("ANTWEFT_PYTHON") {
        return vec![vec![p]];
    }
    let venv_python = |venv: &Path| {
        if cfg!(windows) {
            venv.join("Scripts").join("python.exe")
        } else {
            venv.join("bin").join("python")
        }
    };
    if let Ok(v) = std::env::var("VIRTUAL_ENV")
        && !v.is_empty()
    {
        out.push(vec![venv_python(Path::new(&v)).to_string_lossy().into_owned()]);
    }
    let local = venv_python(&root.join(".venv"));
    if local.is_file() {
        out.push(vec![local.to_string_lossy().into_owned()]);
    }
    if let Some(own) = own_venv().map(|v| venv_python(&v))
        && own.is_file()
    {
        out.push(vec![own.to_string_lossy().into_owned()]);
    }
    if cfg!(windows) {
        // Found on PATH here: Windows would look in antweft.exe's own folder first, and find a
        // pipx environment's python.exe, which `own_venv` just ruled out.
        for (name, args) in [("python", &[][..]), ("py", &["-3"][..])] {
            if let Some(exe) = on_path(&format!("{name}.exe")) {
                let mut cmd = vec![exe.to_string_lossy().into_owned()];
                cmd.extend(args.iter().map(|a| a.to_string()));
                out.push(cmd);
            }
        }
    } else {
        out.push(vec!["python3".into()]);
        out.push(vec!["python".into()]);
    }
    out
}

/// `exe` in the first `PATH` folder that has it.
fn on_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
}

/// The virtual environment whose `bin/` (`Scripts\` on Windows) holds the running `antweft`, if
/// any: where the user ran `pip install antweft`, so where their other packages are. Not a pipx
/// or `uv tool` environment, which holds Antweft alone.
fn own_venv() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let venv = exe.parent()?.parent()?;
    let is_venv = venv.join("pyvenv.cfg").is_file();
    let tool_only = venv.join("pipx_metadata.json").is_file() || venv.join("uv-receipt.toml").is_file();
    (is_venv && !tool_only).then(|| venv.to_path_buf())
}

/// The Python `find` would try first, located without starting it: the first candidate that
/// exists. Cheap, for the fast path's check that the environment hasn't changed.
pub fn locate(root: &Path) -> Option<PathBuf> {
    for cmd in candidates(root) {
        let name = Path::new(&cmd[0]);
        if name.components().count() > 1 {
            if name.is_file() {
                return Some(name.to_path_buf());
            }
            continue;
        }
        let exe = if cfg!(windows) {
            format!("{}.exe", cmd[0])
        } else {
            cmd[0].clone()
        };
        if let Some(found) = on_path(&exe) {
            return Some(found);
        }
    }
    None
}

/// Find the Python that will run the program and ask it about itself.
pub fn find(root: &Path) -> Result<Python, BuildError> {
    let mut tried = Vec::new();
    for cmd in candidates(root) {
        tried.push(cmd.join(" "));
        let Ok(out) = Command::new(&cmd[0])
            .args(&cmd[1..])
            .args(["-I", "-c", QUERY])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue; // e.g. the Windows Store placeholder `python.exe`
        }
        let Ok(mut py) = serde_json::from_slice::<Python>(&out.stdout) else {
            continue;
        };
        py.command = cmd;
        if py.version < MIN_PYTHON {
            return Err(BuildError::new(
                format!(
                    "Antweft needs Python {}.{} or newer, and found {}",
                    MIN_PYTHON.0,
                    MIN_PYTHON.1,
                    py.describe()
                ),
                "finding Python",
                "activate a virtual environment with a newer Python, or set ANTWEFT_PYTHON to one",
            ));
        }
        if py.pointer_bits != 64 {
            return Err(BuildError::new(
                format!(
                    "{} is a 32-bit Python; Antweft supports 64-bit only",
                    py.describe()
                ),
                "finding Python",
                "install a 64-bit Python, or set ANTWEFT_PYTHON to one",
            ));
        }
        if crate::toolchain::abi3() {
            if py.gil_disabled {
                return Err(BuildError::new(
                    format!("{} is free-threaded, which has no stable ABI yet", py.describe()),
                    "antweft package --abi3",
                    "package without --abi3 (one wheel per Python), or use a Python with the GIL",
                ));
            }
            py.ext_suffix = if cfg!(windows) {
                ".pyd".into()
            } else {
                ".abi3.so".into()
            };
        }
        return Ok(py);
    }
    Err(BuildError::new(
        if tried.is_empty() {
            "couldn't find Python: none is on PATH".to_string()
        } else {
            format!("couldn't find Python (tried {})", tried.join(", "))
        },
        "finding Python",
        "install Python 3.11 or newer from python.org, or set ANTWEFT_PYTHON to the one to use",
    ))
}
