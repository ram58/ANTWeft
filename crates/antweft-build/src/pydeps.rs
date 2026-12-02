//! Python packages the program needs, installed into `.antweft/venv`, which then runs it.
//!
//! The packages come from the script's inline metadata (PEP 723):
//!
//! ```python
//! # /// script
//! # dependencies = ["requests>=2.31", "numpy"]
//! # ///
//! ```
//!
//! or, without that, from `[project] dependencies` in the project's `pyproject.toml`. uv
//! installs them when it's on PATH, pip otherwise. The versions installed are recorded in
//! `antweft.lock` (`[python]`), and a later install, on this machine or another, takes exactly
//! those. A run whose packages are already installed installs nothing.

use crate::BuildError;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// What the program asked for, and where it said so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirements {
    pub source: PathBuf,
    pub list: Vec<String>,
}

/// The packages `script` (inline metadata) or the project's `pyproject.toml` names; `None` when
/// neither names any.
pub fn requirements(root: &Path, script: Option<&Path>) -> Result<Option<Requirements>, BuildError> {
    if let Some(script) = script
        && let Ok(text) = std::fs::read_to_string(script)
        && let Some(list) = inline_metadata(&text).map_err(|why| {
            BuildError::new(
                format!("the `# /// script` block isn't valid: {why}"),
                antweft_core::project::display(script),
                "write it as in PEP 723: `# dependencies = [\"requests\"]` between `# /// script` and `# ///`",
            )
        })?
    {
        return Ok((!list.is_empty()).then(|| Requirements {
            source: script.to_path_buf(),
            list,
        }));
    }
    let pyproject = root.join("pyproject.toml");
    let Ok(text) = std::fs::read_to_string(&pyproject) else {
        return Ok(None);
    };
    let doc: toml::Table = toml::from_str(&text).map_err(|e| {
        BuildError::new(
            format!("pyproject.toml isn't valid TOML: {}", e.message()),
            antweft_core::project::display(&pyproject),
            "fix the file, then run this again",
        )
    })?;
    let list = doc
        .get("project")
        .and_then(|p| p.get("dependencies"))
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok((!list.is_empty()).then_some(Requirements {
        source: pyproject,
        list,
    }))
}

/// The `dependencies` of a PEP 723 `script` block; `None` when there's no block.
fn inline_metadata(text: &str) -> Result<Option<Vec<String>>, String> {
    let mut lines = text.lines();
    if !lines.any(|l| l.trim_end() == "# /// script") {
        return Ok(None);
    }
    let mut body = String::new();
    let mut closed = false;
    for l in lines {
        if l.trim_end() == "# ///" {
            closed = true;
            break;
        }
        if !l.starts_with('#') {
            return Err(format!("there's no closing `# ///` line before `{}`", l.trim()));
        }
        let content = l
            .strip_prefix("# ")
            .or_else(|| (l.trim_end() == "#").then_some(""))
            .ok_or_else(|| format!("the line `{l}` doesn't start with `# `"))?;
        body.push_str(content);
        body.push('\n');
    }
    if !closed {
        return Err("there's no closing `# ///` line".into());
    }
    let doc: toml::Table = toml::from_str(&body).map_err(|e| e.message().trim().to_string())?;
    let Some(deps) = doc.get("dependencies") else {
        return Ok(Some(Vec::new()));
    };
    let deps = deps
        .as_array()
        .ok_or("`dependencies` should be a list of strings")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(String::from)
                .ok_or("`dependencies` should be a list of strings")
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(deps))
}

static PROJECT_PYTHON: OnceLock<PathBuf> = OnceLock::new();

/// The project environment's Python, once it's ready: it runs the program and is what the
/// extensions are built for.
pub fn project_python() -> Option<&'static Path> {
    PROJECT_PYTHON.get().map(PathBuf::as_path)
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

fn uv() -> Option<String> {
    let ok = Command::new("uv")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    ok.then(|| "uv".to_string())
}

fn run(cmd: &mut Command, what: &str, source: &Path) -> Result<String, BuildError> {
    let out = cmd.output().map_err(|e| {
        BuildError::new(
            format!("couldn't start {what}: {e}"),
            antweft_core::project::display(source),
            "install uv (https://docs.astral.sh/uv/) or make sure pip works",
        )
    })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let mut e = BuildError::new(
        format!("{what} failed"),
        antweft_core::project::display(source),
        "check the package names and versions, and that you're online (the output is above)",
    );
    e.details = Some(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ));
    Err(e)
}

/// Make `.antweft/venv` hold exactly what `reqs` asks for (the locked versions when
/// `antweft.lock` has them), then use it for this run. `base` is the Python it's made from.
pub fn prepare(
    root: &Path,
    base: &Path,
    reqs: &Requirements,
    log: crate::Log,
) -> Result<PathBuf, BuildError> {
    let venv = root.join(".antweft").join("venv");
    let py = venv_python(&venv);
    let lock = crate::lock::read(root)?;
    let locked = lock
        .as_ref()
        .and_then(|l| l.python.as_ref())
        .filter(|p| p.requirements == reqs.list);
    if crate::lock::locked() && locked.is_none() {
        return Err(BuildError::new(
            "--locked, but antweft.lock doesn't record these Python packages",
            antweft_core::project::display(&reqs.source),
            "run once without --locked to record them, and commit antweft.lock",
        ));
    }
    // What gets installed: the exact versions from the lock, or the requirements as written.
    let install: Vec<String> = match locked {
        Some(l) => l
            .resolved
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
        None => reqs.list.clone(),
    };
    // What's installed, as the base Python, the requirements and the exact versions: after
    // the first install these are what the lock says, so a warm run matches without reinstalling.
    let marker = venv.join("antweft-installed.txt");
    let stamp = |resolved: &str| {
        format!(
            "{}\n{}\n{}",
            base.display(),
            reqs.list.join("\n"),
            resolved.trim()
        )
    };
    if let Some(l) = locked
        && py.is_file()
        && std::fs::read_to_string(&marker).is_ok_and(|t| t == stamp(&l.resolved))
    {
        let _ = PROJECT_PYTHON.set(py.clone());
        return Ok(py);
    }

    // Start from an empty environment, so packages dropped from the list go too.
    let _ = std::fs::remove_dir_all(&venv);
    let uv = uv();
    log(&format!(
        "Installing Python packages ({}) with {}…",
        reqs.list.join(", "),
        if uv.is_some() { "uv" } else { "pip" }
    ));
    let list = venv.join("antweft-requirements.txt");
    match &uv {
        Some(uv) => {
            run(
                Command::new(uv)
                    .args(["venv", "--quiet", "--python"])
                    .arg(base)
                    .arg(&venv),
                "`uv venv`",
                &reqs.source,
            )?;
        }
        None => {
            run(
                Command::new(base).args(["-m", "venv"]).arg(&venv),
                "`python -m venv`",
                &reqs.source,
            )?;
        }
    }
    std::fs::write(&list, install.join("\n") + "\n").map_err(|e| BuildError::io(e, &list))?;
    let freeze = match &uv {
        Some(uv) => {
            run(
                Command::new(uv)
                    .args(["pip", "install", "--quiet", "--python"])
                    .arg(&py)
                    .arg("-r")
                    .arg(&list),
                "`uv pip install`",
                &reqs.source,
            )?;
            run(
                Command::new(uv).args(["pip", "freeze", "--python"]).arg(&py),
                "`uv pip freeze`",
                &reqs.source,
            )?
        }
        None => {
            run(
                Command::new(&py)
                    .args([
                        "-m",
                        "pip",
                        "install",
                        "--quiet",
                        "--disable-pip-version-check",
                        "-r",
                    ])
                    .arg(&list),
                "`pip install`",
                &reqs.source,
            )?;
            run(
                Command::new(&py).args(["-m", "pip", "freeze", "--disable-pip-version-check"]),
                "`pip freeze`",
                &reqs.source,
            )?
        }
    };
    let resolved = match locked {
        Some(l) => l.resolved.clone(),
        None => {
            crate::lock::set_python(
                root,
                crate::lock::PythonLock {
                    requirements: reqs.list.clone(),
                    resolved: freeze.clone(),
                },
            )?;
            freeze
        }
    };
    std::fs::write(&marker, stamp(&resolved)).map_err(|e| BuildError::io(e, &marker))?;
    let _ = PROJECT_PYTHON.set(py.clone());
    Ok(py)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_inline_metadata() {
        let text = "#!/usr/bin/env python\n# /// script\n# requires-python = \">=3.11\"\n\
                    # dependencies = [\n#   \"requests<3\",\n#   \"rich\",\n# ]\n# ///\nimport fast\n";
        assert_eq!(
            inline_metadata(text).unwrap(),
            Some(vec!["requests<3".to_string(), "rich".to_string()])
        );
        assert_eq!(inline_metadata("import fast\n").unwrap(), None);
        assert_eq!(inline_metadata("# /// script\n# ///\n").unwrap(), Some(vec![]));
        assert!(inline_metadata("# /// script\n# dependencies = [\"x\"]\n").is_err());
        assert!(inline_metadata("# /// script\ndependencies = []\n# ///\n").is_err());
        assert!(inline_metadata("# /// script\n# dependencies = \"x\"\n# ///\n").is_err());
    }
}
