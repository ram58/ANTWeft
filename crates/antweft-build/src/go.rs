//! The Go path): every Go file in the project goes into one `c-shared`
//! library, so the process has one Go runtime. Each Go module's extension loads it at import.
//!
//! ```text
//! .antweft/go/go.mod              module antweft.local
//! .antweft/go/main/wrap.go        the generated //export wrappers
//! .antweft/go/overlay.json        maps .antweft/go/<module>/<file>.go to the user's own file
//! .antweft/py/libantweft_go_<tag>.so    the project's library (.dylib on macOS, .dll on Windows)
//! ```
//!
//! The user's files are used in place through `-overlay`, so Go reports errors against them
//! . A file that says `package main` can't be imported, so it gets a renamed copy, and
//! errors on the copy are mapped back.

use crate::python::Python;
use crate::toolchain::Toolchain;
use crate::{BuildError, Built, Log, link_command, newer_than, write_if_changed};
use antweft_core::{Lang, Module};
use antweft_gen::Names;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The oldest Go that builds the wrappers (`unsafe.Slice`, generics-era cgo, `go 1.22` in go.mod).
pub const MIN_GO: (u32, u32) = (1, 22);

/// The `go` command to use: `ANTWEFT_GO` if set, else `go` on PATH. Checks its version.
pub fn find_go() -> Result<(PathBuf, String), BuildError> {
    let go = std::env::var_os("ANTWEFT_GO").map_or_else(|| PathBuf::from("go"), PathBuf::from);
    let out = Command::new(&go).arg("version").output();
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => {
            return Err(BuildError::new(
                "Go isn't installed, or `go` isn't on PATH",
                "finding the Go toolchain",
                "install Go from https://go.dev/dl, open a new terminal, then run this again",
            ));
        }
    };
    // "go version go1.27.4 darwin/arm64"
    let version = text
        .split_whitespace()
        .nth(2)
        .unwrap_or("")
        .trim_start_matches("go")
        .to_string();
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if (major, minor) < MIN_GO {
        return Err(BuildError::new(
            format!(
                "Go {version} is too old; Antweft needs Go {}.{} or newer",
                MIN_GO.0, MIN_GO.1
            ),
            "finding the Go toolchain",
            "install a newer Go from https://go.dev/dl",
        ));
    }
    Ok((go, version))
}

/// The stem of this project's Go library: `antweft_go_<folder>_<hash of its Go modules>`, so
/// two projects' libraries never share a name in one environment (packaging follow-up).
pub fn library_stem(root: &Path, modules: &[Module]) -> String {
    let folder: String = root
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(24)
        .collect();
    let mut names: Vec<&str> = modules
        .iter()
        .filter(|m| m.lang == Lang::Go)
        .map(|m| m.name.as_str())
        .collect();
    names.sort_unstable();
    // FNV-1a: stable across Antweft builds and platforms, unlike std's hasher.
    let mut h: u32 = 0x811c_9dc5;
    for b in names.join("\n").bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    format!("antweft_go_{}_{:06x}", folder.trim_matches('_'), h & 0xff_ffff)
}

/// The library file's name on this platform.
pub fn library_name(stem: &str) -> String {
    antweft_gen::go_library_name(
        if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        },
        stem,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_go(
    root: &Path,
    modules: &[Module],
    py: &Python,
    tc: &Toolchain,
    log: Log,
    built: &mut Built,
    warm: &crate::WarmUp,
    native: Option<&crate::core::NativeCore>,
) -> Result<(), BuildError> {
    let go_dir = root.join(".antweft").join("go");
    let stem = library_stem(root, modules);
    let lib = built.py_dir.join(library_name(&stem));
    if modules.is_empty() {
        let _ = std::fs::remove_dir_all(&go_dir);
        let _ = std::fs::remove_file(&lib);
        return Ok(());
    }
    let (go, version) = find_go()?;

    // 1. The generated module, the wrappers and the overlay.
    // `go` adds indirect requirements to go.mod as it builds, so what Antweft generated is kept
    // in go.mod.antweft, and go.mod is rewritten only when that changes.
    let requires = crate::deps::go_requires(root, modules)?;
    let folders: Vec<(String, String)> = modules
        .iter()
        .filter_map(|m| m.go_mod.as_ref())
        .map(|g| {
            (
                g.path.clone(),
                root.join(&g.dir).to_string_lossy().replace('\\', "/"),
            )
        })
        .collect();
    let go_mod = antweft_gen::go_mod_with(&requires, &folders);
    let intent = go_dir.join("go.mod.antweft");
    if std::fs::read_to_string(&intent).ok().as_deref() != Some(go_mod.as_str())
        || !go_dir.join("go.mod").is_file()
    {
        write_if_changed(&go_dir.join("go.mod"), &go_mod)?;
        write_if_changed(&intent, &go_mod)?;
    }
    let refs: Vec<&Module> = modules.iter().collect();
    let wrap = go_dir.join("main").join("wrap.go");
    write_if_changed(
        &wrap,
        &crate::break_for_tests("go", antweft_gen::go_wrappers(&refs)),
    )?;
    let mut replace = serde_json::Map::new();
    let mut copies: Vec<(PathBuf, PathBuf)> = Vec::new(); // (copy, user file) for error messages
    let mut inputs: Vec<PathBuf> = vec![intent.clone(), wrap.clone()];
    let mut cgo_dirs: Vec<PathBuf> = Vec::new();
    let mut headers: Vec<PathBuf> = Vec::new(); // a change to one must rerun the build
    let mut folder_inputs: Vec<PathBuf> = Vec::new(); // module folders' files
    for m in modules {
        // A module folder: Go builds it in place through the `replace` line; its
        // files and go.mod/go.sum are what a change shows up in.
        if let Some(g) = &m.go_mod {
            let dir = root.join(&g.dir);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.ends_with(".go")
                        || n == "go.mod"
                        || n == "go.sum"
                        || n.ends_with(".h")
                        || n.ends_with(".c")
                    {
                        inputs.push(p.clone());
                        folder_inputs.push(p);
                    }
                }
            }
            continue;
        }
        let user = root.join(&m.path);
        let file_name = m.path.file_name().expect("a file").to_owned();
        let target = go_dir.join(&m.name).join(&file_name);
        let text = std::fs::read_to_string(&user).map_err(|e| BuildError::io(e, &user))?;
        if uses_cgo(&text) {
            // cgo runs in the package's folder, which an overlay doesn't create
            // gap 1): a real copy, renamed if it's `package main`, with the `.h` files next to
            // the user's file, so `#include "x.h"` and `#cgo CFLAGS: -I.` find them.
            let text = if m.go_package.as_deref() == Some("main") {
                rename_main(&text, &format!("m_{}", m.name))
            } else {
                text
            };
            write_if_changed(&target, &text)?;
            copies.push((target.clone(), m.path.clone()));
            let user_dir = user.parent().unwrap_or(root).to_path_buf();
            if let Ok(entries) = std::fs::read_dir(&user_dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x == "h") {
                        let h = std::fs::read_to_string(&p).map_err(|e| BuildError::io(e, &p))?;
                        write_if_changed(&target.with_file_name(e.file_name()), &h)?;
                        headers.push(p.clone());
                        inputs.push(p);
                    }
                }
            }
            cgo_dirs.push(user_dir);
            inputs.push(user);
            continue;
        }
        let source = if m.go_package.as_deref() == Some("main") {
            // `package main` can't be imported: build a copy with the package renamed (same lines).
            let text = std::fs::read_to_string(&user).map_err(|e| BuildError::io(e, &user))?;
            let renamed = rename_main(&text, &format!("m_{}", m.name));
            let copy = go_dir.join("copies").join(&file_name);
            write_if_changed(&copy, &renamed)?;
            copies.push((copy.clone(), m.path.clone()));
            copy
        } else {
            user.clone()
        };
        // Go names the overlaid path in its messages; they should name the user's file.
        copies.push((target.clone(), m.path.clone()));
        replace.insert(
            target.to_string_lossy().into_owned(),
            serde_json::Value::String(source.to_string_lossy().into_owned()),
        );
        inputs.push(user);
    }
    let overlay = go_dir.join("overlay.json");
    write_if_changed(
        &overlay,
        &serde_json::to_string_pretty(&serde_json::json!({ "Replace": replace })).expect("serializes"),
    )?;
    inputs.push(overlay.clone());
    // The shared native core: cgo links the project's C libraries and
    // Rust's C-ABI libraries, so `-lcore_ring` and `-lanalyzer` resolve.
    // C++ headers read as C by cgo (`#include <cstdint>` outside `__cplusplus`, v5).
    if !cgo_dirs.is_empty() || modules.iter().any(|m| m.go_mod.is_some()) {
        cgo_dirs.push(crate::c::c_shims(root)?);
    }
    let ldflags = cgo_ldflags(native);
    if let Some(n) = native {
        inputs.extend(n.c_names().chain(n.rust_names()).map(|l| n.path(l)));
    }

    // 2. One library for all of it. cgo compiles with Antweft's C compiler (zig on Windows).
    let cmd: Vec<String> = vec![
        go.to_string_lossy().into_owned(),
        "build".into(),
        "-buildmode=c-shared".into(),
        "-trimpath".into(),
        // No version-control stamp: the generated module sits inside the user's repository,
        // and when git can't read it (another owner, in a container or CI) Go stops with
        // "error obtaining VCS status".
        "-buildvcs=false".into(),
        format!("-overlay={}", overlay.display()),
        "-o".into(),
        lib.to_string_lossy().into_owned(),
        "./main".into(),
    ];
    // cgo on Windows uses zig's MinGW target even when the extensions use msvc: with a
    // `-msvc` clang, Go passes lld-link flags (`-Wl,-tsaware`) that `zig cc` rejects (CI,
    // ). The Go library is a DLL of its own, so its C runtime stays inside it.
    let cc = cgo_cc(&tc.cc)
        .iter()
        .map(|a| go_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let cmd_file = go_dir.join("build.cmd");
    let cmd_text = format!(
        "{}\nCC={cc}\n{version}\n{:?}\nCGO_CFLAGS={}\nCGO_LDFLAGS={ldflags}",
        cmd.join("\n"),
        tc.macos_min,
        cgo_cflags(&cgo_dirs)
    );
    let same = std::fs::read_to_string(&cmd_file).is_ok_and(|t| t == cmd_text);
    let input_refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
    if !(same && newer_than(&lib, &input_refs)) {
        log(&format!("Building the Go code with Go {version}…"));
        let out = Command::new(&cmd[0])
            .args(&cmd[1..])
            .current_dir(&go_dir)
            .env("CGO_ENABLED", "1")
            .env("CC", &cc)
            // Never download another toolchain because of go.mod's `go` line.
            .env("GOTOOLCHAIN", "local")
            .env("CGO_CFLAGS", cgo_cflags(&cgo_dirs))
            .env("CGO_LDFLAGS", &ldflags)
            .envs(tc.macos_min.iter().map(|v| ("MACOSX_DEPLOYMENT_TARGET", v)))
            // `--locked`: go.sum and go.mod must already say everything.
            .env(
                "GOFLAGS",
                if crate::lock::locked() {
                    "-mod=readonly"
                } else {
                    "-mod=mod"
                },
            )
            .output()
            .map_err(|e| {
                BuildError::new(
                    format!("couldn't start `{}`: {e}", cmd[0]),
                    "building the Go code",
                    "run `antweft doctor` to check the toolchains",
                )
            })?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr).into_owned();
            let cgo = !cgo_dirs.is_empty();
            return Err(go_error(&text, root, &go_dir, modules, &copies, cgo));
        }
        write_if_changed(&cmd_file, &cmd_text)?;
        {
            // Module folders are required on purpose (at v0.0.0, replaced by the folder).
            let mut named = requires.clone();
            named.extend(folders.iter().map(|(p, _)| (p.clone(), "v0.0.0".to_string())));
            unpinned_warning(root, &go_dir, modules, &named, log);
        }
    }
    built.outputs.push(lib.clone());
    built.inputs.extend(modules.iter().map(|m| root.join(&m.path)));
    built.inputs.extend(headers);
    built.inputs.extend(folder_inputs);

    // 3. One small extension per module, loading the library at import.
    let build_dir = root.join(".antweft").join("build");
    for m in modules {
        let names = Names::new(&m.name).expect("checked in build()");
        let ext_c = build_dir.join(format!("{}.c", m.name));
        write_if_changed(
            &ext_c,
            &crate::break_for_tests("c", antweft_gen::python_extension_with(&names, m, &stem)),
        )?;
        warm.wait()?;
        let ext = built.py_dir.join(format!("{}{}", m.name, py.ext_suffix));
        let fresh = build_dir.join(format!("{}.new{}", m.name, py.ext_suffix));
        // dlopen lives in libdl on older glibc.
        let extra: &[String] = if cfg!(target_os = "linux") {
            &[String::from("-ldl")]
        } else {
            &[]
        };
        let link = link_command(tc, py, &ext_c, &[], &fresh, extra, &build_dir)?;
        let link_file = build_dir.join(format!("{}.link", m.name));
        let link_text = link.join("\n");
        let same_link = std::fs::read_to_string(&link_file).is_ok_and(|t| t == link_text);
        if same_link && newer_than(&ext, &[&ext_c]) {
            continue;
        }
        let out = Command::new(&link[0])
            .args(&link[1..])
            .current_dir(&build_dir)
            .output()
            .map_err(|e| {
                BuildError::new(
                    format!("couldn't start `{}`: {e}", link[0]),
                    "linking the Python extension",
                    "run `antweft doctor` to check the toolchains",
                )
            })?;
        if !out.status.success() {
            let output = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Err(crate::errors::extension_failure(
                &output,
                m,
                &format!("Antweft's generated module for `{}` doesn't compile", m.name),
            ));
        }
        crate::install_module(&fresh, &ext, &build_dir, &m.name)?;
        write_if_changed(&link_file, &link_text)?;
        built.linked.push(m.name.clone());
    }
    Ok(())
}

/// `package main` → `package <name>` on the package line only, so every line keeps its number.
fn rename_main(text: &str, name: &str) -> String {
    let mut done = false;
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            if !done
                && t.starts_with("package main")
                && t["package main".len()..].trim().is_empty_or_comment()
            {
                done = true;
                l.replacen("package main", &format!("package {name}"), 1)
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

trait EmptyOrComment {
    fn is_empty_or_comment(&self) -> bool;
}
impl EmptyOrComment for str {
    fn is_empty_or_comment(&self) -> bool {
        self.is_empty() || self.starts_with("//") || self.starts_with("/*")
    }
}

/// Go parses CC with shell-like quoting.
fn go_quote(arg: &str) -> String {
    if arg.contains([' ', '"', '\'', '\\']) {
        format!("'{}'", arg.replace('\'', "'\\''"))
    } else {
        arg.to_string()
    }
}

/// A failed `go build`, shown against the user's files: paths relative to the project, no
/// `# antweft.local/<pkg>` headers. An error only in the generated wrappers is Antweft's bug.
/// Go resolves an import that no `antweft: require` line names by picking the newest version
/// itself (`-mod=mod`). That works, but isn't pinned: say which version it picked and the line
/// that pins it.
fn unpinned_warning(root: &Path, go_dir: &Path, modules: &[Module], requires: &[(String, String)], log: Log) {
    let Ok(go_mod) = std::fs::read_to_string(go_dir.join("go.mod")) else {
        return;
    };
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
        if entry.contains("// indirect") {
            continue;
        }
        let mut words = entry.split_whitespace();
        let (Some(module), Some(version)) = (words.next(), words.next()) else {
            continue;
        };
        if requires.iter().any(|(m, _)| m == module) {
            continue;
        }
        let file = modules
            .iter()
            .find(|m| {
                std::fs::read_to_string(root.join(&m.path)).is_ok_and(|t| t.contains(&format!("\"{module}")))
            })
            .map(|m| antweft_core::project::display(&m.path))
            .unwrap_or_else(|| "a Go file".into());
        log(&format!(
            "antweft: warning: {file} imports `{module}`, which no `antweft: require` line names, so \
             Go picked the newest version, {version}. To pin it, add this line above `package`:\n  \
             // antweft: require {module} {version}"
        ));
    }
}

fn go_error(
    text: &str,
    root: &Path,
    go_dir: &Path,
    modules: &[Module],
    copies: &[(PathBuf, PathBuf)],
    cgo: bool,
) -> BuildError {
    let mut mapped = Vec::new();
    let mut user_file: Option<String> = None;
    for line in text.lines() {
        if line.starts_with("# ") {
            continue;
        }
        let shown = map_line(line, root, go_dir, copies);
        if user_file.is_none()
            && let Some(m) = modules.iter().find(|m| {
                let p = antweft_core::project::display(&m.path);
                shown.starts_with(&format!("{p}:"))
            })
        {
            user_file = Some(antweft_core::project::display(&m.path));
        }
        // Any file of a module folder: Go names it relative to the project.
        if user_file.is_none()
            && modules.iter().filter_map(|m| m.go_mod.as_ref()).any(|g| {
                let d = antweft_core::project::display(&g.dir);
                shown.starts_with(&format!("{d}/")) && shown.contains(".go:")
            })
        {
            user_file = shown.split_once(".go:").map(|(f, _)| format!("{f}.go"));
        }
        mapped.push(shown);
    }
    let details = mapped.join("\n") + "\n";
    // An import from a module no file requires.
    if let Some(at) = text.find("no required module provides package ") {
        let rest = &text[at + "no required module provides package ".len()..];
        let package = rest.split([';', '\n', ' ']).next().unwrap_or("").trim();
        let file = user_file.clone().unwrap_or_else(|| "the Go code".into());
        let mut err = BuildError::new(
            format!("`{file}` imports `{package}`, but no Go file requires its module"),
            file,
            format!(
                "add `// antweft: require <module> <version>` above the `package` line, e.g. \
                 `// antweft: require {package} v1.0.0` with the module's real path and version"
            ),
        );
        err.details = Some(details);
        return err;
    }
    // A required module that can't be found or downloaded.
    const FETCH: &[&str] = &[
        "dial tcp",
        "proxy.golang.org",
        "unknown revision",
        "invalid version",
        "reading https://",
        "verifying module",
        "module lookup disabled",
        "missing go.sum entry",
        // The proxy doesn't have it, so Go tries the repository directly (needs git).
        "unable to resolve",
        "\"git\": executable file not found",
        "git ls-remote",
        "unrecognized import path",
        "404 Not Found",
        "410 Gone",
    ];
    if FETCH.iter().any(|p| text.contains(p)) {
        let files: Vec<String> = modules
            .iter()
            .filter(|m| {
                std::fs::read_to_string(root.join(&m.path))
                    .is_ok_and(|t| antweft_core::go_requires(&t).is_ok_and(|r| !r.is_empty()))
            })
            .map(|m| antweft_core::project::display(&m.path))
            .collect();
        let f = match (&user_file, files.is_empty()) {
            (Some(f), _) => f.clone(),
            (None, true) => "the Go code".to_string(),
            (None, false) => files.join(", "),
        };
        let mut err = BuildError::new(
            "a Go module named in an `antweft: require` line couldn't be found or downloaded",
            f,
            "check the module path and version (and your internet connection or GOPROXY), then \
             run this again; once downloaded, modules are reused offline",
        );
        err.details = Some(details);
        return err;
    }
    // With cgo, C compiler and linker errors name no `.go` line. They're Antweft's only when
    // they come from the generated wrappers a cgo error was blamed on
    // Antweft).
    if user_file.is_none() && cgo && !text.contains("main/wrap.go") {
        let files: Vec<String> = modules
            .iter()
            .filter(|m| std::fs::read_to_string(root.join(&m.path)).is_ok_and(|t| uses_cgo(&t)))
            .map(|m| antweft_core::project::display(&m.path))
            .collect();
        let f = files.join(", ");
        let mut err = BuildError::new(
            format!("`{f}` doesn't build: its C part (cgo) failed"),
            f,
            "fix the errors shown above, then run this again",
        );
        err.details = Some(details);
        return err;
    }
    match user_file {
        Some(f) => {
            let mut err = BuildError::new(
                format!("`{f}` doesn't compile"),
                f,
                "fix the errors shown above, then run this again",
            );
            err.details = Some(details);
            err
        }
        None => BuildError::bug(
            "Antweft generated Go code that doesn't compile",
            "the generated Go wrappers",
            &details,
        ),
    }
}

/// The C in a cgo file's preamble: the comment just before `import "C"`, without the `#cgo`
/// lines (which are cgo's, not C). Empty if there's none.
pub fn cgo_preamble(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let Some(at) = lines.iter().position(|l| l.trim() == "import \"C\"") else {
        return String::new();
    };
    let mut body: Vec<&str> = Vec::new();
    if at > 0 && lines[at - 1].trim_end().ends_with("*/") {
        let mut start = at - 1;
        while start > 0 && !lines[start].contains("/*") {
            start -= 1;
        }
        let block = lines[start..at].join("\n");
        let inner = block
            .split_once("/*")
            .map(|(_, r)| r)
            .and_then(|r| r.rsplit_once("*/").map(|(l, _)| l))
            .unwrap_or("");
        return inner
            .lines()
            .filter(|l| !l.trim_start().starts_with("#cgo"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut i = at;
    while i > 0 && lines[i - 1].trim_start().starts_with("//") {
        i -= 1;
        body.insert(0, lines[i].trim_start().trim_start_matches("//"));
    }
    body.into_iter()
        .filter(|l| !l.trim_start().starts_with("#cgo"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Does this Go source use cgo (`import "C"`, alone or in an import block)?
pub fn uses_cgo(text: &str) -> bool {
    let mut in_block = false;
    for line in text.lines() {
        let t = line.trim();
        if t == "import \"C\"" || (in_block && t == "\"C\"") {
            return true;
        }
        if t.starts_with("import (") {
            in_block = true;
        } else if in_block && t.starts_with(')') {
            in_block = false;
        }
    }
    false
}

/// `CGO_CFLAGS` for the build: Go's default (`-O2 -g`), plus each cgo file's own folder, so its
/// headers are found however it includes them.
fn cgo_cflags(dirs: &[PathBuf]) -> String {
    let mut flags = std::env::var("CGO_CFLAGS").unwrap_or_else(|_| "-O2 -g".into());
    for d in dirs {
        flags.push(' ');
        flags.push_str(&go_quote(&format!("-I{}", d.display())));
    }
    flags
}

/// `CGO_LDFLAGS`: Go's own default plus, with a shared native core, every C and Rust C-ABI
/// library and an rpath to find them beside the Go library.
fn cgo_ldflags(native: Option<&crate::core::NativeCore>) -> String {
    let mut flags = std::env::var("CGO_LDFLAGS").unwrap_or_else(|_| "-O2 -g".into());
    if let Some(n) = native {
        for f in n.link_flags(n.c_names().chain(n.rust_names())) {
            flags.push(' ');
            flags.push_str(&go_quote(&f));
        }
    }
    flags
}

/// `../../geo.go:11:45: …` (relative to `.antweft/go`) → `geo.go:11:45: …`.
fn map_line(line: &str, root: &Path, go_dir: &Path, copies: &[(PathBuf, PathBuf)]) -> String {
    // The C compiler's "In file included from x.go:5:" (cgo).
    const INCLUDED: &str = "In file included from ";
    if let Some(rest) = line.strip_prefix(INCLUDED) {
        return format!("{INCLUDED}{}", map_line(rest, root, go_dir, copies));
    }
    // `path.go:`, or a header or C file cgo compiled: `path.h:` / `path.c:`.
    let Some((path, ext, rest)) = [".go:", ".h:", ".c:"]
        .iter()
        .filter_map(|e| line.split_once(e).map(|(p, r)| (p, &e[..e.len() - 1], r)))
        .min_by_key(|(p, _, _)| p.len())
    else {
        return line.to_string();
    };
    if path.contains(' ') {
        return line.to_string(); // prose, not a path
    }
    let file = PathBuf::from(format!("{path}{ext}"));
    let abs = if file.is_absolute() {
        file.clone()
    } else {
        go_dir.join(&file)
    };
    let abs = normalize(&abs);
    if let Some((_, user)) = copies.iter().find(|(c, _)| normalize(c) == abs) {
        return format!("{}:{rest}", antweft_core::project::display(user));
    }
    match abs.strip_prefix(normalize(root)) {
        Ok(rel) if !rel.starts_with(".antweft") => format!("{}:{rest}", antweft_core::project::display(rel)),
        _ => line.to_string(),
    }
}

/// `a/b/../c` → `a/c`, without touching the disk.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The C compiler command for cgo: Antweft's, with a Windows `-msvc` zig target swapped for
/// the matching `-gnu` one.
fn cgo_cc(cc: &crate::toolchain::CCompiler) -> Vec<String> {
    cc.command()
        .into_iter()
        // Go's own `-asan` mode is needed to sanitize cgo; its C stays uninstrumented.
        .filter(|a| !crate::toolchain::is_sanitize_flag(a))
        .map(|a| match a.strip_suffix("-windows-msvc") {
            Some(arch) if matches!(cc, crate::toolchain::CCompiler::Zig { .. }) => {
                format!("{arch}-windows-gnu")
            }
            _ => a,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_users_file() {
        let root = Path::new("/p");
        let go_dir = root.join(".antweft/go");
        let copies = vec![(go_dir.join("copies/tool.go"), PathBuf::from("sub/tool.go"))];
        assert_eq!(
            map_line(
                "../../geo.go:11:45: syntax error: unexpected }",
                root,
                &go_dir,
                &copies
            ),
            "geo.go:11:45: syntax error: unexpected }"
        );
        assert_eq!(
            map_line("copies/tool.go:3:2: undefined: x", root, &go_dir, &copies),
            "sub/tool.go:3:2: undefined: x"
        );
        assert_eq!(
            map_line("main/wrap.go:9:1: oops", root, &go_dir, &copies),
            "main/wrap.go:9:1: oops"
        );
    }

    #[test]
    fn package_main_is_renamed_on_its_line_only() {
        let src = "// tools\npackage main // the tool\n\nfunc Add(a, b int) int { return a + b }\n";
        let out = rename_main(src, "m_tool");
        assert_eq!(out.lines().count(), src.lines().count());
        assert!(out.contains("package m_tool // the tool"), "{out}");
    }

    #[test]
    fn cgo_uses_the_mingw_target_on_windows() {
        use crate::toolchain::CCompiler;
        let zig = |t: &str| CCompiler::Zig {
            command: vec!["zig".into()],
            target: Some(t.into()),
            flags: vec![],
        };
        assert_eq!(
            cgo_cc(&zig("x86_64-windows-msvc")),
            ["zig", "cc", "-target", "x86_64-windows-gnu"]
        );
        assert_eq!(
            cgo_cc(&zig("aarch64-windows-gnu")),
            ["zig", "cc", "-target", "aarch64-windows-gnu"]
        );
    }
}
