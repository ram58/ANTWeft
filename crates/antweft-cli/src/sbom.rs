//! `antweft sbom`: a CycloneDX 1.5 software bill of materials for a project, from
//! what a build resolved and produced.
//!
//! - **Components:** the project's source files (SHA-256), the Rust crates in the hidden
//!   workspace's `Cargo.lock` (purl, crates.io checksum, licence when cargo knows it), the Go
//!   modules in the generated `go.mod` (purl, `go.sum` hash as a property), the Python packages
//!   in `antweft.lock` (purl), and the built
//!   modules and libraries (SHA-256).
//! - **Toolchains** (rustc, Go, Python, the C compiler) are components with scope `excluded`:
//!   used to build, not shipped.
//! - **Dependencies:** the project depends on every crate and Go module.
//!
//! It builds first (as `antweft build` does), so it always describes the current sources.

use crate::report::Report;
use antweft_core::project;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub fn run(path: &Path, out: Option<&Path>, yes: bool) -> ExitCode {
    let folder = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if !folder.is_dir() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no folder at `{}`", project::display(folder)),
                location: "antweft sbom".into(),
                next: "pass the project folder, e.g. `antweft sbom .`".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let root = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let prepared = match crate::run::prepare(&root, yes, false) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let bom = bom(&root, &prepared.python);
    let dest = out.map_or_else(|| root.join("sbom.cdx.json"), Path::to_path_buf);
    let text = serde_json::to_string_pretty(&bom).expect("serializes") + "\n";
    if let Err(e) = std::fs::write(&dest, text) {
        eprintln!(
            "{}",
            Report {
                what: format!("couldn't write `{}`: {e}", dest.display()),
                location: "antweft sbom".into(),
                next: "check the folder is writable, or pass --out".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let n = bom["components"].as_array().map_or(0, Vec::len);
    eprintln!(
        "Wrote {} ({n} components, CycloneDX 1.5).",
        project::display(&dest)
    );
    ExitCode::SUCCESS
}

/// The bill of materials for `root`, after a build.
pub(crate) fn bom(root: &Path, python: &Path) -> Value {
    let mut components: Vec<Value> = Vec::new();
    let mut depends: Vec<String> = Vec::new();

    // The project's own source files.
    if let Ok(found) = project::discover(root) {
        for f in &found.files {
            let p = root.join(&f.path);
            let rel = project::display(&f.path);
            let mut c = json!({
                "type": "file",
                "bom-ref": format!("file:{rel}"),
                "name": rel,
                "properties": [{"name": "antweft:language", "value": format!("{:?}", f.lang).to_lowercase()}],
            });
            if let Some(h) = sha256_file(&p) {
                c["hashes"] = json!([{"alg": "SHA-256", "content": h}]);
            }
            components.push(c);
        }
    }

    // Rust crates, from the hidden workspace's lock; licences from `cargo metadata`.
    let rust_dir = root.join(".antweft").join("rust");
    let licenses = cargo_licenses(&rust_dir);
    if let Ok(text) = std::fs::read_to_string(rust_dir.join("Cargo.lock"))
        && let Ok(lock) = text.parse::<toml::Table>()
        && let Some(toml::Value::Array(packages)) = lock.get("package")
    {
        for p in packages {
            let (Some(name), Some(version)) = (
                p.get("name").and_then(toml::Value::as_str),
                p.get("version").and_then(toml::Value::as_str),
            ) else {
                continue;
            };
            // Only what came from a registry or git: the workspace's own crates have no source.
            let Some(source) = p.get("source").and_then(toml::Value::as_str) else {
                continue;
            };
            let purl = format!("pkg:cargo/{name}@{version}");
            let mut c = json!({
                "type": "library",
                "bom-ref": purl,
                "name": name,
                "version": version,
                "purl": purl,
                "properties": [{"name": "antweft:source", "value": source}],
            });
            if let Some(sum) = p.get("checksum").and_then(toml::Value::as_str) {
                c["hashes"] = json!([{"alg": "SHA-256", "content": sum}]);
            }
            if let Some(l) = licenses.iter().find(|(n, v, _)| n == name && v == version) {
                c["licenses"] = json!([{"expression": l.2}]);
            }
            depends.push(purl.clone());
            components.push(c);
        }
    }

    // Go modules, from go.mod as Go left it (direct and indirect), with go.sum's hash.
    let go_dir = root.join(".antweft").join("go");
    let go_sum = std::fs::read_to_string(go_dir.join("go.sum")).unwrap_or_default();
    if let Ok(go_mod) = std::fs::read_to_string(go_dir.join("go.mod")) {
        // The project's own module folders are replaced by local paths: they're the project.
        let local: Vec<&str> = go_mod
            .lines()
            .filter_map(|l| l.trim().strip_prefix("replace "))
            .filter_map(|r| r.split("=>").next())
            .map(str::trim)
            .collect();
        for (module, version, indirect) in go_requires(&go_mod) {
            if local.contains(&module.as_str()) {
                continue;
            }
            let purl = format!("pkg:golang/{module}@{version}");
            let mut props = vec![json!({"name": "antweft:go-indirect", "value": indirect.to_string()})];
            if let Some(h) = go_sum
                .lines()
                .find(|l| l.starts_with(&format!("{module} {version} ")))
                .and_then(|l| l.split_whitespace().nth(2))
            {
                props.push(json!({"name": "antweft:go-sum", "value": h}));
            }
            depends.push(purl.clone());
            components.push(json!({
                "type": "library",
                "bom-ref": purl,
                "name": module,
                "version": version,
                "purl": purl,
                "properties": props,
            }));
        }
    }

    // Python packages, as installed and recorded in antweft.lock.
    if let Ok(Some(lock)) = antweft_build::lock::read(root)
        && let Some(py) = &lock.python
    {
        for line in py
            .resolved
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (name, version, url) = if let Some((n, v)) = line.split_once("==") {
                (n.trim(), Some(v.trim()), None)
            } else if let Some((n, u)) = line.split_once(" @ ") {
                (n.trim(), None, Some(u.trim()))
            } else {
                continue;
            };
            // PEP 503 names: lower case, runs of `-_.` as one `-`.
            let mut norm = String::new();
            for c in name.chars() {
                if matches!(c, '-' | '_' | '.') {
                    if !norm.ends_with('-') {
                        norm.push('-');
                    }
                } else {
                    norm.extend(c.to_lowercase());
                }
            }
            let purl = match version {
                Some(v) => format!("pkg:pypi/{norm}@{v}"),
                None => format!("pkg:pypi/{norm}"),
            };
            let mut c = json!({"type": "library", "bom-ref": purl, "name": name, "purl": purl});
            if let Some(v) = version {
                c["version"] = json!(v);
            }
            if let Some(u) = url {
                c["externalReferences"] = json!([{"type": "distribution", "url": u}]);
            }
            depends.push(purl.clone());
            components.push(c);
        }
    }

    // The built modules and libraries.
    let py_dir = root.join(".antweft").join("py");
    let mut built: Vec<PathBuf> = std::fs::read_dir(&py_dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    built.sort();
    for p in built {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !(name.ends_with(".so")
            || name.ends_with(".pyd")
            || name.ends_with(".dylib")
            || name.ends_with(".dll"))
        {
            continue;
        }
        let mut c = json!({
            "type": "file",
            "bom-ref": format!("built:{name}"),
            "name": name,
            "properties": [{"name": "antweft:role", "value": "built"}],
        });
        if let Some(h) = sha256_file(&p) {
            c["hashes"] = json!([{"alg": "SHA-256", "content": h}]);
        }
        components.push(c);
    }

    // The toolchains: used to build, not shipped.
    for (name, version) in toolchains(root, python) {
        components.push(json!({
            "type": "application",
            "bom-ref": format!("tool:{name}"),
            "name": name,
            "version": version,
            "scope": "excluded",
            "properties": [{"name": "antweft:role", "value": "toolchain"}],
        }));
    }

    let project_name = root
        .file_name()
        .map_or_else(|| "project".to_string(), |n| n.to_string_lossy().into_owned());
    let (y, m, d, h, mi, s) = crate::bug::utc_parts();
    json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": serial(root),
        "version": 1,
        "metadata": {
            "timestamp": format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z"),
            "tools": {"components": [{
                "type": "application",
                "name": "antweft",
                "version": crate::VERSION,
            }]},
            "component": {"type": "application", "bom-ref": "project", "name": project_name},
        },
        "components": components,
        "dependencies": [{"ref": "project", "dependsOn": depends}],
    })
}

/// `require` entries of a go.mod: (module, version, indirect).
fn go_requires(go_mod: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in go_mod.lines() {
        let t = line.trim();
        let entry = if t == "require (" {
            in_block = true;
            continue;
        } else if in_block && t == ")" {
            in_block = false;
            continue;
        } else if in_block {
            t
        } else if let Some(rest) = t.strip_prefix("require ") {
            rest.trim()
        } else {
            continue;
        };
        let indirect = entry.contains("// indirect");
        let mut words = entry.split_whitespace();
        if let (Some(m), Some(v)) = (words.next(), words.next()) {
            out.push((m.to_string(), v.to_string(), indirect));
        }
    }
    out
}

/// (name, version, licence) for each package `cargo metadata` knows, offline.
fn cargo_licenses(rust_dir: &Path) -> Vec<(String, String, String)> {
    let Ok(out) = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--manifest-path",
        ])
        .arg(rust_dir.join("Cargo.toml"))
        .output()
    else {
        return Vec::new();
    };
    let Ok(meta) = serde_json::from_slice::<Value>(&out.stdout) else {
        return Vec::new();
    };
    meta["packages"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .filter_map(|p| {
                    Some((
                        p["name"].as_str()?.to_string(),
                        p["version"].as_str()?.to_string(),
                        p["license"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The toolchains' versions: from `antweft.lock` when it records them, else asked directly.
fn toolchains(root: &Path, python: &Path) -> Vec<(String, String)> {
    if let Ok(Some(lock)) = antweft_build::lock::read(root)
        && !lock.toolchains.is_empty()
    {
        return lock.toolchains.into_iter().collect();
    }
    let ask = |cmd: &Path, args: &[&str]| {
        Command::new(cmd)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let mut v = Vec::new();
    if let Some(r) = ask(Path::new("rustc"), &["--version"]) {
        v.push(("rust".into(), r.trim_start_matches("rustc ").to_string()));
    }
    if let Some(p) = ask(
        python,
        &["-c", "import sys; print('%d.%d.%d' % sys.version_info[:3])"],
    ) {
        v.push(("python".into(), p));
    }
    if root.join(".antweft").join("go").is_dir()
        && let Some(g) = ask(Path::new("go"), &["version"])
    {
        v.push((
            "go".into(),
            g.split_whitespace()
                .nth(2)
                .unwrap_or("")
                .trim_start_matches("go")
                .to_string(),
        ));
    }
    v
}

fn sha256_file(p: &Path) -> Option<String> {
    let bytes = std::fs::read(p).ok()?;
    Some(hex(&Sha256::digest(&bytes)))
}

/// SHA-256 of `bytes`, in hex.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A version-4-shaped UUID from the time, the process and the folder: unique per run.
fn serial(root: &Path) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!("{nanos}{}{}", std::process::id(), root.display());
    let mut b: [u8; 16] = Sha256::digest(seed.as_bytes())[..16]
        .try_into()
        .expect("16 bytes");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_mod_requires_are_read() {
        let m = "module x\n\ngo 1.22\n\nrequire (\n\tgithub.com/a/b v1.2.3\n\tgolang.org/x/y v0.1.0 // indirect\n)\nrequire c.d/e v2.0.0\n";
        assert_eq!(
            go_requires(m),
            vec![
                ("github.com/a/b".into(), "v1.2.3".into(), false),
                ("golang.org/x/y".into(), "v0.1.0".into(), true),
                ("c.d/e".into(), "v2.0.0".into(), false),
            ]
        );
    }

    #[test]
    fn serials_are_uuid_v4_shaped() {
        let s = serial(Path::new("/x"));
        let u = s.strip_prefix("urn:uuid:").unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
    }
}
