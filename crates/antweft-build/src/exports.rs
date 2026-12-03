//! Builds the library of `@antweft.export` functions (`antweft_exports`) into the shared native
//! core, before the languages that call them. It uses Python's C API, so it links the way an
//! extension module does.

use crate::core::{EXPORTS_LIB, NativeCore};
use crate::python::Python;
use crate::toolchain::Toolchain;
use crate::{BuildError, newer_than, write_if_changed};
use antweft_core::exports::PyExport;
use std::path::Path;
use std::process::Command;

pub(crate) fn build(
    exports: &[PyExport],
    native: &NativeCore,
    py: &Python,
    tc: &Toolchain,
    build_dir: &Path,
) -> Result<(), BuildError> {
    let src = build_dir.join(format!("{EXPORTS_LIB}.c"));
    write_if_changed(&src, &antweft_gen::exports_library(exports))?;
    let dest = native.path(EXPORTS_LIB);
    let staging = build_dir.join("staging");
    std::fs::create_dir_all(&staging).map_err(|e| BuildError::io(e, &staging))?;
    let fresh = staging.join(crate::core::lib_file(EXPORTS_LIB));
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut cmd = tc.cc.command();
    cmd.extend(["-O2", "-shared", "-fPIC"].map(String::from));
    if py.gil_disabled {
        cmd.push("-DPy_GIL_DISABLED=1".into());
    }
    if crate::toolchain::abi3() {
        cmd.push(crate::toolchain::LIMITED_API.into());
    }
    cmd.push(format!("-I{}", s(&py.include)));
    cmd.push(s(&src));
    cmd.extend(["-o".into(), s(&fresh)]);
    cmd.extend(crate::core::id_flags(EXPORTS_LIB));
    let implib = dest.with_file_name(format!("lib{EXPORTS_LIB}.dll.a"));
    if cfg!(windows) {
        cmd.push(s(&py.windows_import_lib()));
        cmd.push(format!("-Wl,--out-implib,{}", implib.display()));
    } else if cfg!(target_os = "macos") {
        // Python's own symbols come from the process, as for an extension module.
        cmd.push("-Wl,-undefined,dynamic_lookup".into());
    }
    let cmd_file = build_dir.join(format!("{EXPORTS_LIB}.libcmd"));
    let cmd_text = cmd.join("\n");
    if std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text) && newer_than(&dest, &[&src]) {
        return Ok(());
    }
    let out = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(build_dir)
        .output()
        .map_err(|e| {
            BuildError::new(
                format!("couldn't start `{}`: {e}", cmd[0]),
                "building the @antweft.export functions",
                "run `antweft doctor` to check the toolchains",
            )
        })?;
    if !out.status.success() {
        return Err(BuildError::bug(
            "the library of @antweft.export functions doesn't build",
            "the generated antweft_exports.c",
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        ));
    }
    std::fs::rename(&fresh, &dest).map_err(|e| BuildError::io(e, &dest))?;
    if cfg!(windows) {
        crate::core::install_implib(&implib, &dest, EXPORTS_LIB)?;
    }
    write_if_changed(&cmd_file, &cmd_text)
}
