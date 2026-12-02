//! Dependencies named in the user's files.
//!
//! - Rust: a ```` ```cargo ```` block in the file's opening doc comment, whose `[dependencies]`
//!   become the dependencies of the crate whose root is that file.
//! - Go: `// antweft: require <module> <version>` lines before the `package` clause, which go
//!   into the generated `go.mod`.

use crate::BuildError;
use antweft_core::Module;
use antweft_core::project::display;
use std::collections::BTreeMap;
use std::path::Path;

const RUST_HINT: &str = "write it as\n  //! ```cargo\n  //! [dependencies]\n  //! serde = \"1\"\n  //! ```";

/// The `[dependencies]` table to put in the user crate's manifest, or `None` when the file
/// names none. `path` dependencies are made absolute, relative to the file's folder.
pub(crate) fn rust_dependencies(root: &Path, m: &Module) -> Result<Option<String>, BuildError> {
    let file = root.join(&m.path);
    let text = std::fs::read_to_string(&file).map_err(|e| BuildError::io(e, &file))?;
    let at = |line: usize| format!("{}:{line}", display(&m.path));
    let (start, block) = match antweft_core::cargo_block(&text) {
        Ok(Some(b)) => b,
        Ok(None) => return Ok(None),
        Err((line, msg)) => return Err(BuildError::new(msg, at(line), RUST_HINT)),
    };
    let mut table: toml::Table = block.parse().map_err(|e: toml::de::Error| {
        let line = e
            .span()
            .map(|s| start + block[..s.start.min(block.len())].matches('\n').count())
            .unwrap_or(start);
        BuildError::new(
            format!("the ```cargo block isn't valid TOML: {}", e.message().trim_end()),
            at(line),
            "fix the TOML in the block, then run this again",
        )
    })?;
    // The line a table starts on, for messages.
    let line_of = |key: &str| {
        block
            .lines()
            .position(|l| {
                let l = l.trim_start();
                l.starts_with('[') && l.trim_start_matches('[').trim_start().starts_with(key)
            })
            .map_or(start, |i| start + i)
    };
    if let Some(other) = table.keys().find(|k| k.as_str() != "dependencies") {
        return Err(BuildError::new(
            format!("the ```cargo block can only have [dependencies], not [{other}]"),
            at(line_of(other)),
            "move other settings out of the block; features of a dependency go on its line, \
             e.g. `serde = { version = \"1\", features = [\"derive\"] }`",
        ));
    }
    let Some(deps) = table.remove("dependencies") else {
        return Ok(None);
    };
    let toml::Value::Table(mut deps) = deps else {
        return Err(BuildError::new(
            "`dependencies` in the ```cargo block must be a table",
            at(start),
            RUST_HINT,
        ));
    };
    let folder = file.parent().unwrap_or(root);
    for (name, spec) in deps.iter_mut() {
        let toml::Value::Table(spec) = spec else { continue };
        if spec.contains_key("workspace") {
            return Err(BuildError::new(
                format!("`{name}` uses `workspace = true`, but a single file has no workspace"),
                at(line_of("dependencies")),
                format!("give `{name}` its own version, e.g. `{name} = \"1\"`"),
            ));
        }
        if let Some(toml::Value::String(p)) = spec.get("path") {
            let abs = folder.join(p);
            spec.insert(
                "path".into(),
                toml::Value::String(abs.to_string_lossy().into_owned()),
            );
        }
    }
    if deps.is_empty() {
        return Ok(None);
    }
    let mut out = toml::Table::new();
    out.insert("dependencies".into(), toml::Value::Table(deps));
    Ok(Some(toml::to_string(&out).expect("a TOML table serializes")))
}

/// Every Go file's `require` lines, merged: `(module, version)`, sorted. The same module at two
/// versions is an error naming both files.
pub(crate) fn go_requires(root: &Path, modules: &[Module]) -> Result<Vec<(String, String)>, BuildError> {
    let mut seen: BTreeMap<String, (String, String)> = BTreeMap::new(); // module -> (version, where)
    for m in modules {
        let file = root.join(&m.path);
        let text = std::fs::read_to_string(&file).map_err(|e| BuildError::io(e, &file))?;
        let at = |line: usize| format!("{}:{line}", display(&m.path));
        let requires = antweft_core::go_requires(&text)
            .map_err(|(line, msg)| BuildError::new(msg, at(line), "fix the line, then run this again"))?;
        for r in requires {
            let here = at(r.line);
            if let Some((version, there)) = seen.get(&r.module) {
                if *version != r.version {
                    return Err(BuildError::new(
                        format!(
                            "`{}` is required at two versions: {version} ({there}) and {} ({here})",
                            r.module, r.version
                        ),
                        here,
                        "the Go files share one module, so require the same version in both",
                    ));
                }
                continue;
            }
            seen.insert(r.module, (r.version, here));
        }
    }
    Ok(seen.into_iter().map(|(m, (v, _))| (m, v)).collect())
}
