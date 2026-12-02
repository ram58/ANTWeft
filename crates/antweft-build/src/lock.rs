//! `antweft.lock`: what a build resolved, committed next to the code, so a clean
//! checkout builds the same dependency versions, and `--locked` proves the toolchains match.
//!
//! ```toml
//! # antweft.lock — written by Antweft. Commit it; don't edit it.
//! version = 1
//!
//! [toolchains]
//! rust = "1.100.1"
//! go = "1.27.4"
//! python = "3.13"
//!
//! [rust]
//! cargo_lock = '''...'''      # the hidden workspace's Cargo.lock
//!
//! [go]
//! intent = '''...'''          # the go.mod Antweft generated (the `antweft: require` lines)
//! go_mod = '''...'''          # go.mod as Go left it (with indirect requirements)
//! go_sum = '''...'''
//!
//! [python]
//! requirements = ["requests>=2.31"]   # as the program wrote them
//! resolved = '''...'''        # the exact versions installed (pip freeze)
//! ```
//!
//! Antweft writes it when the project names dependencies (a `cargo` block, an
//! `antweft: require` line), or when it already exists. Before building, a lock's files are
//! put back into `.antweft/` when they're missing there (after `antweft clean`, or on a fresh
//! checkout), so cargo and Go pick the same versions. With `--locked` (or `ANTWEFT_LOCKED=1`),
//! the lock must exist, the toolchains must match it, cargo runs `--locked` and Go
//! `-mod=readonly`, and the lock is never rewritten.

use crate::BuildError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "antweft.lock";
const VERSION: u32 = 1;
const HEADER: &str = "# antweft.lock: written by Antweft. Commit it; don't edit it.\n# It pins the dependency versions your files name, and records the toolchains they built with.\n";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub version: u32,
    #[serde(default)]
    pub toolchains: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust: Option<RustLock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go: Option<GoLock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<PythonLock>,
}

/// The Python packages the program asked for, and the exact versions that were installed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PythonLock {
    pub requirements: Vec<String>,
    /// `pip freeze` output: one `name==version` per line.
    pub resolved: String,
}

/// Record the Python packages in the lock, keeping everything else in it.
pub fn set_python(root: &Path, python: PythonLock) -> Result<(), BuildError> {
    let mut lock = read(root)?.unwrap_or(Lock {
        version: VERSION,
        ..Lock::default()
    });
    lock.python = Some(python);
    write(root, &lock)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustLock {
    pub cargo_lock: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoLock {
    pub intent: String,
    pub go_mod: String,
    #[serde(default)]
    pub go_sum: String,
}

static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--locked` on the command line.
pub fn set_locked(on: bool) {
    LOCKED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Is this build `--locked`: the flag, or `ANTWEFT_LOCKED=1` (for CI configuration)?
pub fn locked() -> bool {
    LOCKED.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var_os("ANTWEFT_LOCKED").is_some_and(|v| !v.is_empty() && v != "0")
}

pub fn path(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// The project's lock, if it has one.
pub fn read(root: &Path) -> Result<Option<Lock>, BuildError> {
    let p = path(root);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(BuildError::io(e, &p)),
    };
    let lock: Lock = toml::from_str(&text).map_err(|e| {
        BuildError::new(
            format!("{FILE} can't be read: {}", e.message().trim_end()),
            FILE,
            format!("delete {FILE} and build again to write a new one (without --locked)"),
        )
    })?;
    if lock.version != VERSION {
        return Err(BuildError::new(
            format!(
                "{FILE} is version {}; this Antweft writes version {VERSION}",
                lock.version
            ),
            FILE,
            "build with the Antweft that wrote it, or delete it and build again",
        ));
    }
    Ok(Some(lock))
}

pub fn write(root: &Path, lock: &Lock) -> Result<(), BuildError> {
    let body = toml::to_string(lock).expect("a lock serializes");
    crate::write_if_changed(&path(root), &format!("{HEADER}\n{body}"))
}

/// Put the lock's resolved files back into `.antweft/` where they're missing, before building.
pub fn restore(root: &Path, lock: &Lock) -> Result<(), BuildError> {
    let out = root.join(".antweft");
    if let Some(r) = &lock.rust {
        let p = out.join("rust").join("Cargo.lock");
        if !p.is_file() {
            crate::write_if_changed(&p, &r.cargo_lock)?;
        }
    }
    if let Some(g) = &lock.go {
        let dir = out.join("go");
        if !dir.join("go.mod.antweft").is_file() {
            crate::write_if_changed(&dir.join("go.mod"), &g.go_mod)?;
            crate::write_if_changed(&dir.join("go.sum"), &g.go_sum)?;
            crate::write_if_changed(&dir.join("go.mod.antweft"), &g.intent)?;
        }
    }
    Ok(())
}

/// With `--locked`: the toolchains this build uses must be the ones the lock recorded.
pub fn check_toolchains(lock: &Lock, now: &BTreeMap<String, String>) -> Result<(), BuildError> {
    let diffs: Vec<String> = lock
        .toolchains
        .iter()
        .filter_map(|(k, want)| match now.get(k) {
            Some(have) if have != want => Some(format!("{k}: locked {want}, found {have}")),
            _ => None,
        })
        .collect();
    if diffs.is_empty() {
        return Ok(());
    }
    Err(BuildError::new(
        format!(
            "--locked: the toolchains differ from {FILE} ({})",
            diffs.join("; ")
        ),
        FILE,
        "install the locked versions, or build without --locked to update the lock",
    ))
}

/// The lock for what was just built: `None` when the project names no dependencies and has
/// no lock yet (a lock nobody needs isn't written).
pub fn current(
    root: &Path,
    toolchains: BTreeMap<String, String>,
    rust_deps: bool,
    go_deps: bool,
    had_lock: bool,
) -> Option<Lock> {
    if !(rust_deps || go_deps || had_lock) {
        return None;
    }
    let out = root.join(".antweft");
    let read = |p: PathBuf| std::fs::read_to_string(p).ok();
    let rust = read(out.join("rust").join("Cargo.lock")).map(|cargo_lock| RustLock { cargo_lock });
    let go_dir = out.join("go");
    let go = match (read(go_dir.join("go.mod.antweft")), read(go_dir.join("go.mod"))) {
        (Some(intent), Some(go_mod)) if go_deps || had_lock => Some(GoLock {
            intent,
            go_mod,
            go_sum: read(go_dir.join("go.sum")).unwrap_or_default(),
        }),
        _ => None,
    };
    // The Python packages are recorded separately (`set_python`); keep them.
    let python = self::read(root).ok().flatten().and_then(|l| l.python);
    Some(Lock {
        version: VERSION,
        toolchains,
        rust,
        go,
        python,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_checks_toolchains() {
        let dir = std::env::temp_dir().join(format!("antweft-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = BTreeMap::new();
        t.insert("rust".to_string(), "1.100.1".to_string());
        let lock = Lock {
            version: VERSION,
            toolchains: t.clone(),
            rust: Some(RustLock {
                cargo_lock: "# lock\n[[package]]\nname = \"itoa\"\n".into(),
            }),
            go: None,
            python: None,
        };
        write(&dir, &lock).unwrap();
        assert_eq!(read(&dir).unwrap(), Some(lock.clone()));
        assert!(check_toolchains(&lock, &t).is_ok());
        let mut other = t.clone();
        other.insert("rust".into(), "1.99.0".into());
        let e = check_toolchains(&lock, &other).unwrap_err();
        assert!(
            e.what.contains("rust: locked 1.100.1, found 1.99.0"),
            "{}",
            e.what
        );
        restore(&dir, &lock).unwrap();
        assert!(
            std::fs::read_to_string(dir.join(".antweft/rust/Cargo.lock"))
                .unwrap()
                .contains("itoa")
        );
        std::fs::write(path(&dir), "version = 9\n").unwrap();
        assert!(read(&dir).unwrap_err().what.contains("version 9"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
