//! System libraries for C and C++: the `[c]` table in `antweft.toml` (every file) plus a file's own
//! `// antweft: pkg-config zlib` and `// antweft: link z` lines, turned into compiler and linker flags.
//!
//! Compile flags go to the scanner's preprocessing, the file's compile and its C++ class wrappers;
//! link flags to the extension or the native core's shared library. Every library folder (named,
//! or from pkg-config's `-L`) is also an rpath, so a library outside the system folders (Homebrew,
//! /opt) loads at run time without `LD_LIBRARY_PATH`.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

use antweft_core::config::NativeLibs;

use crate::BuildError;

/// Flags for one C or C++ file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SysFlags {
    pub compile: Vec<String>,
    pub link: Vec<String>,
}

/// What one file asks for itself, from its `// antweft: pkg-config ...` and `// antweft: link ...`
/// lines (also inside `/* */` blocks: any line whose text after the comment marker starts so).
pub fn file_markers(source: &str) -> NativeLibs {
    let mut out = NativeLibs::default();
    for line in source.lines() {
        let t = line.trim_start().trim_start_matches(['/', '*', ' ', '\t']);
        let Some(rest) = t.strip_prefix("antweft:") else {
            continue;
        };
        let rest = rest.trim_start();
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        if let Some(names) = rest.strip_prefix("pkg-config ") {
            out.pkg_config.extend(words(names.trim_end_matches("*/")));
        } else if let Some(libs) = rest.strip_prefix("link ") {
            out.libraries.extend(words(libs.trim_end_matches("*/")));
        }
    }
    out
}

/// The project's `[c]` settings merged with `file`'s own lines (`file` relative to `root`).
pub fn wanted(root: &Path, file: &Path) -> NativeLibs {
    wanted_by(root, std::slice::from_ref(&file.to_path_buf()))
}

/// The project's `[c]` settings merged with the lines of every file (a library's sources).
pub fn wanted_by(root: &Path, files: &[std::path::PathBuf]) -> NativeLibs {
    let mut libs = antweft_core::config::current().c.clone();
    for file in files {
        let source = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        let own = file_markers(&source);
        for n in own.pkg_config {
            if !libs.pkg_config.contains(&n) {
                libs.pkg_config.push(n);
            }
        }
        for l in own.libraries {
            if !libs.libraries.contains(&l) {
                libs.libraries.push(l);
            }
        }
    }
    libs
}

/// The flags for a library's sources together.
pub fn for_files(root: &Path, files: &[std::path::PathBuf]) -> Result<SysFlags, BuildError> {
    flags(root, &wanted_by(root, files))
}

/// The flags for `file` (relative to `root`).
pub fn for_file(root: &Path, file: &Path) -> Result<SysFlags, BuildError> {
    flags(root, &wanted(root, file))
}

/// The flags `libs` asks for; folders are relative to `root`.
pub fn flags(root: &Path, libs: &NativeLibs) -> Result<SysFlags, BuildError> {
    let mut f = SysFlags::default();
    if libs.is_empty() {
        return Ok(f);
    }
    let folder = |d: &String| {
        let p = Path::new(d);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    };
    for d in &libs.include_dirs {
        f.compile.push(format!("-I{}", folder(d).display()));
    }
    for d in &libs.defines {
        f.compile.push(format!("-D{d}"));
    }
    f.compile.extend(libs.cflags.iter().cloned());
    let mut lib_dirs: Vec<String> = libs
        .library_dirs
        .iter()
        .map(|d| folder(d).display().to_string())
        .collect();
    let mut link_rest: Vec<String> = Vec::new();
    if !libs.pkg_config.is_empty() {
        let (cflags, ldflags) = pkg_config(&libs.pkg_config)?;
        f.compile.extend(cflags);
        for flag in ldflags {
            match flag.strip_prefix("-L") {
                Some(d) if !d.is_empty() => lib_dirs.push(d.to_string()),
                _ => link_rest.push(flag),
            }
        }
    }
    for d in &lib_dirs {
        f.link.push(format!("-L{d}"));
        if !cfg!(windows) {
            f.link.push(format!("-Wl,-rpath,{d}"));
        }
    }
    f.link.extend(libs.libraries.iter().map(|l| format!("-l{l}")));
    f.link.extend(link_rest);
    f.link.extend(libs.ldflags.iter().cloned());
    Ok(f)
}

/// pkg-config's `--cflags` and `--libs` output.
type PkgFlags = (Vec<String>, Vec<String>);

/// `pkg-config --cflags` and `--libs` for `names`, asked once per set of names per process.
fn pkg_config(names: &[String]) -> Result<PkgFlags, BuildError> {
    static SEEN: Mutex<Option<HashMap<Vec<String>, PkgFlags>>> = Mutex::new(None);
    if let Some(hit) = SEEN.lock().unwrap().get_or_insert_default().get(names) {
        return Ok(hit.clone());
    }
    let program = std::env::var("PKG_CONFIG").unwrap_or_else(|_| "pkg-config".into());
    let ask = |what: &str| -> Result<Vec<String>, BuildError> {
        let out = Command::new(&program)
            .arg(what)
            .args(names)
            .output()
            .map_err(|_| {
                BuildError::new(
                    format!(
                        "`pkg-config` isn't installed, and the C code asks for {}",
                        names.join(", ")
                    ),
                    "finding system libraries",
                    "install it (`brew install pkg-config`, `apt install pkg-config`), or name the library's \
                 folders and names in antweft.toml's [c] table (include-dirs, library-dirs, libraries)",
                )
            })?;
        if !out.status.success() {
            let mut err = BuildError::new(
                format!("pkg-config can't find {}", names.join(", ")),
                "finding system libraries",
                "install the library's development package (e.g. `apt install zlib1g-dev`, `brew install zlib`), \
                 or set PKG_CONFIG_PATH to the folder with its .pc file",
            );
            err.details = Some(String::from_utf8_lossy(&out.stderr).into_owned());
            return Err(err);
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .map(String::from)
            .collect())
    };
    let found = (ask("--cflags")?, ask("--libs")?);
    SEEN.lock()
        .unwrap()
        .get_or_insert_default()
        .insert(names.to_vec(), found.clone());
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_in_line_and_block_comments() {
        let src =
            "// antweft: pkg-config zlib  openssl\n/* antweft: link m z */\n * antweft: link png\nint x;\n";
        let m = file_markers(src);
        assert_eq!(m.pkg_config, ["zlib", "openssl"]);
        assert_eq!(m.libraries, ["m", "z", "png"]);
    }

    #[test]
    fn folders_become_absolute_and_rpaths() {
        let libs = NativeLibs {
            include_dirs: vec!["inc".into()],
            library_dirs: vec!["/opt/x/lib".into()],
            libraries: vec!["x".into()],
            defines: vec!["A=1".into()],
            ..NativeLibs::default()
        };
        let f = flags(Path::new("/p"), &libs).unwrap();
        assert_eq!(
            f.compile,
            [
                format!("-I{}", Path::new("/p").join("inc").display()),
                "-DA=1".into()
            ]
        );
        assert!(f.link.contains(&"-L/opt/x/lib".to_string()));
        assert!(f.link.contains(&"-lx".to_string()));
        assert_eq!(f.link.iter().any(|l| l.contains("rpath")), !cfg!(windows));
    }
}
