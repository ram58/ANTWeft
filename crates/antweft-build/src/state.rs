//! Rebuild only on change: the fast path for a run where nothing changed.
//!
//! After a successful build, `.antweft/state.json` records:
//! - a key: Antweft's version, the settings that change a build, and which Python runs it;
//! - the source files found, and a hash of the content of every input: the sources, a `.h` next
//!   to a `.c`, and every file the compilers report as read (cargo's dep-info, so `mod other;`
//!   counts; `-MMD` for C, so local headers count);
//! - the built modules.
//!
//! The next `antweft run` checks that record before anything else. If it all matches, Python
//! starts right away: no scanning, no toolchain calls, no cargo.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};

const FILE: &str = "state.json";

/// Environment variables that change what a build produces or which Python runs it.
const ENV: &[&str] = &[
    "ANTWEFT_PYTHON",
    "ANTWEFT_CC",
    "ANTWEFT_ZIG",
    "ANTWEFT_WINDOWS_TOOLCHAIN",
    "ANTWEFT_INTERNAL_BREAK_GENERATED",
    "ANTWEFT_LOCKED",
    "VIRTUAL_ENV",
    "CC",
    // pkg-config finds system libraries' .pc files through these.
    "PKG_CONFIG",
    "PKG_CONFIG_PATH",
];

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
struct State {
    key: String,
    sources: Vec<String>,
    /// Path (relative to the project when inside it) to content hash.
    inputs: BTreeMap<String, String>,
    /// Built files, relative to the project.
    outputs: Vec<String>,
    /// The Python to run.
    python: PathBuf,
}

fn hash_bytes(bytes: &[u8]) -> String {
    // DefaultHasher is stable within one build of Antweft, and the key holds the version.
    let mut h = DefaultHasher::new();
    h.write(bytes);
    format!("{:016x}", h.finish())
}

fn hash_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| hash_bytes(&b))
}

/// The Python that would run, found without starting it: the first candidate that exists, in
/// the order `python::find` tries them.
fn python_identity(root: &Path) -> String {
    let path = crate::python::locate(root);
    let meta = path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| format!("{} {:?}", m.len(), m.modified().ok()))
        .unwrap_or_default();
    format!("{path:?} {meta}")
}

fn key(root: &Path, version: &str) -> String {
    // The antweft binary itself too: a new build of Antweft may generate different code.
    let me = std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| format!("{} {:?}", m.len(), m.modified().ok()))
        .unwrap_or_default();
    let mut text = format!(
        "{version}\n{me}\n{}\nlocked={}\nsanitize={}\n",
        python_identity(root),
        crate::lock::locked(),
        crate::toolchain::sanitize()
    );
    for var in ENV {
        text.push_str(&format!("{var}={:?}\n", std::env::var_os(var)));
    }
    // antweft.toml's settings change the build the same way.
    let config = std::fs::read(root.join(antweft_core::config::FILE)).unwrap_or_default();
    text.push_str(&format!("config={}\n", hash_bytes(&config)));
    hash_bytes(text.as_bytes())
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .map(antweft_core::project::display)
        .unwrap_or_else(|_| antweft_core::project::display(p))
}

fn resolve(root: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

/// If nothing changed since the last successful build, the Python to run.
pub fn fresh(root: &Path, version: &str, sources: &[PathBuf]) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(".antweft").join(FILE)).ok()?;
    let state: State = serde_json::from_str(&text).ok()?;
    let found: Vec<String> = sources
        .iter()
        .map(|s| antweft_core::project::display(s))
        .collect();
    if state.key != key(root, version) || state.sources != found || !state.python.is_file() {
        return None;
    }
    let outputs_there = state.outputs.iter().all(|o| root.join(o).is_file());
    let inputs_same = state
        .inputs
        .iter()
        .all(|(p, h)| hash_file(&resolve(root, p)).as_deref() == Some(h.as_str()));
    (outputs_there && inputs_same).then_some(state.python)
}

/// Forget the last build, before starting a new one, so a failed build is never "fresh".
pub fn forget(root: &Path) {
    let _ = std::fs::remove_file(root.join(".antweft").join(FILE));
}

/// Record a successful build.
pub fn save(
    root: &Path,
    version: &str,
    sources: &[PathBuf],
    inputs: &[PathBuf],
    outputs: &[PathBuf],
    python: &Path,
) {
    let hidden = root.join(".antweft");
    let mut hashed = BTreeMap::new();
    for i in inputs {
        let abs = resolve(root, &i.to_string_lossy());
        // Generated files are derived from the sources; only the user's files count.
        if abs.starts_with(&hidden) {
            continue;
        }
        if let Some(h) = hash_file(&abs) {
            hashed.insert(rel(root, &abs), h);
        }
    }
    let state = State {
        key: key(root, version),
        sources: sources
            .iter()
            .map(|s| antweft_core::project::display(s))
            .collect(),
        inputs: hashed,
        outputs: outputs.iter().map(|o| rel(root, o)).collect(),
        python: python.to_path_buf(),
    };
    let _ = std::fs::create_dir_all(&hidden);
    if let Ok(text) = serde_json::to_string_pretty(&state) {
        let _ = std::fs::write(hidden.join(FILE), text);
    }
}

/// One language's own record of its last successful build: a key for the settings
/// and generated manifests, and a content hash of every file the compiler read. When it all
/// matches, the language skips its compiler entirely (cargo's own no-op check costs 0.1-0.3 s).
#[derive(Serialize, Deserialize)]
struct Lane {
    key: String,
    inputs: BTreeMap<String, String>,
}

/// Does the record at `stamp` match `key`, with every input it lists unchanged?
pub(crate) fn lane_fresh(stamp: &Path, key: &str) -> bool {
    let Some(lane) = std::fs::read_to_string(stamp)
        .ok()
        .and_then(|t| serde_json::from_str::<Lane>(&t).ok())
    else {
        return false;
    };
    lane.key == hash_bytes(key.as_bytes())
        && !lane.inputs.is_empty()
        && lane
            .inputs
            .iter()
            .all(|(p, h)| hash_file(Path::new(p)).as_deref() == Some(h.as_str()))
}

/// Record a successful build of one language; `inputs` are absolute paths.
pub(crate) fn lane_save(stamp: &Path, key: &str, inputs: &[PathBuf]) {
    let inputs: BTreeMap<String, String> = inputs
        .iter()
        .filter_map(|p| Some((p.to_string_lossy().into_owned(), hash_file(p)?)))
        .collect();
    let lane = Lane {
        key: hash_bytes(key.as_bytes()),
        inputs,
    };
    if let Ok(text) = serde_json::to_string(&lane) {
        let _ = std::fs::write(stamp, text);
    }
}

/// The files a Makefile-style dependency file lists (cargo's dep-info, or `cc -MMD`).
pub(crate) fn dep_file(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out = Vec::new();
    for rule in text.lines() {
        // `target: dep dep ...`. Windows paths contain `C:\`, so split at ": ", not ':'.
        let Some((_, deps)) = rule.split_once(": ") else {
            continue;
        };
        let mut cur = String::new();
        let mut chars = deps.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    cur.push(' ');
                    chars.next();
                }
                ' ' | '\t' => {
                    if !cur.is_empty() {
                        out.push(PathBuf::from(std::mem::take(&mut cur)));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(PathBuf::from(cur));
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dependency_files() {
        let dir = std::env::temp_dir().join(format!("antweft-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.join("x.d");
        std::fs::write(
            &d,
            "/p/out.a: /p/.antweft/rust/fast-shim/lib.rs /p/fast.rs /p/my\\ dir/helper.rs\n\n\
             build/m.o: m.c \\\n  inc/m.h\n",
        )
        .unwrap();
        let deps = dep_file(&d);
        let shown: Vec<String> = deps.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(
            shown,
            vec![
                "/p/.antweft/rust/fast-shim/lib.rs",
                "/p/fast.rs",
                "/p/my dir/helper.rs",
                "inc/m.h",
                "m.c"
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fresh_only_when_nothing_changed() {
        let root = std::env::temp_dir().join(format!("antweft-state-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".antweft/py")).unwrap();
        std::fs::write(root.join("fast.rs"), "pub fn a() {}").unwrap();
        std::fs::write(root.join(".antweft/py/fast.so"), "built").unwrap();
        let py = std::env::current_exe().unwrap(); // any existing file stands in for Python
        let sources = vec![PathBuf::from("fast.rs")];
        let inputs = vec![root.join("fast.rs"), root.join(".antweft/rust/fast-shim/lib.rs")];
        let outputs = vec![root.join(".antweft/py/fast.so")];
        save(&root, "v1", &sources, &inputs, &outputs, &py);
        assert_eq!(fresh(&root, "v1", &sources), Some(py.clone()));
        assert_eq!(
            fresh(&root, "v2", &sources),
            None,
            "a new Antweft version rebuilds"
        );
        assert_eq!(fresh(&root, "v1", &[]), None, "a removed source rebuilds");
        std::fs::write(root.join("fast.rs"), "pub fn b() {}").unwrap();
        assert_eq!(fresh(&root, "v1", &sources), None, "an edited source rebuilds");
        save(&root, "v1", &sources, &inputs, &outputs, &py);
        std::fs::remove_file(root.join(".antweft/py/fast.so")).unwrap();
        assert_eq!(fresh(&root, "v1", &sources), None, "a missing module rebuilds");
        let _ = std::fs::remove_dir_all(root);
    }
}
