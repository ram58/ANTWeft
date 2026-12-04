//! The error mapper: every compiler message ends up pointing at the user's own file, or is
//! labelled as Antweft's bug.
//!
//! cargo runs with `--message-format=json`, so each diagnostic says which crate it came from:
//! - from the user's crate: shown exactly as rustc rendered it (paths are already relative,
//!   thanks to `--remap-path-prefix`);
//! - from a generated shim crate: mapped back to the user's function through the marker comment
//!   above each shim function. Causes the user can fix (an error type without `Display`) get a
//!   plain explanation at the user's line; anything else is Antweft's bug, and the generated
//!   code is kept out of sight, in the bug report.

use crate::BuildError;
use antweft_core::Module;
use antweft_core::project::display;
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
struct Line {
    reason: String,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    message: Option<Diagnostic>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
}

#[derive(Deserialize)]
struct Diagnostic {
    rendered: Option<String>,
    message: String,
    level: String,
    #[serde(default)]
    spans: Vec<Span>,
}

#[derive(Deserialize)]
struct Span {
    line_start: usize,
    is_primary: bool,
}

/// One compiler message, sorted by where it came from.
#[derive(Debug)]
pub(crate) struct Message {
    /// The crate's target name, e.g. `fast` or `antweft_shim_fast`.
    pub crate_name: String,
    pub level: String,
    pub message: String,
    pub rendered: String,
    pub line: Option<usize>,
}

/// cargo's output, split into compiler messages and anything else it printed.
#[derive(Debug, Default)]
pub(crate) struct CargoOutput {
    pub messages: Vec<Message>,
    /// cargo's own stderr, minus its routine summary lines.
    pub other: String,
}

pub(crate) fn parse_cargo(stdout: &str, stderr: &str) -> CargoOutput {
    let mut out = CargoOutput::default();
    for line in stdout.lines() {
        let Ok(l) = serde_json::from_str::<Line>(line) else {
            continue;
        };
        if l.reason != "compiler-message" {
            continue;
        }
        let (Some(t), Some(m)) = (l.target, l.message) else {
            continue;
        };
        out.messages.push(Message {
            crate_name: t.name,
            line: m
                .spans
                .iter()
                .find(|s| s.is_primary)
                .or(m.spans.first())
                .map(|s| s.line_start),
            level: m.level,
            rendered: m.rendered.unwrap_or_else(|| m.message.clone()),
            message: m.message,
        });
    }
    let plain = crate::strip_ansi(stderr);
    out.other = stderr
        .lines()
        .zip(plain.lines())
        .filter(|(_, p)| {
            !(p.starts_with("error: could not compile")
                || (p.starts_with("warning: ") && p.contains(" generated ") && p.contains("warning")))
        })
        .map(|(l, _)| l)
        .collect::<Vec<_>>()
        .join("\n");
    out
}

/// The rendered warnings about the user's own code.
pub(crate) fn user_warnings(out: &CargoOutput, shim_prefix: &str) -> String {
    out.messages
        .iter()
        .filter(|m| !m.crate_name.starts_with(shim_prefix) && m.level == "warning")
        .map(|m| m.rendered.trim_end())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The user's function a line in a generated shim belongs to: `(name, "fast.rs:3")`.
fn shim_function(shim_lib: &Path, line: usize) -> Option<(String, String)> {
    let text = std::fs::read_to_string(shim_lib).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let upto = line.min(lines.len());
    lines[..upto].iter().rev().find_map(|l| {
        let rest = l.strip_prefix(antweft_gen::MARKER)?;
        let (name, at) = rest.split_once(' ')?;
        Some((name.to_string(), at.to_string()))
    })
}

/// Turn a failed cargo build into the error the user sees.
pub(crate) fn cargo_failure(
    out: &CargoOutput,
    modules: &[Module],
    rust_dir: &Path,
    shim_prefix: &str,
) -> BuildError {
    let errors: Vec<&Message> = out.messages.iter().filter(|m| m.level == "error").collect();
    let (shim, user): (Vec<&Message>, Vec<&Message>) =
        errors.iter().partition(|m| m.crate_name.starts_with(shim_prefix));

    // The user's own code doesn't compile: rustc's messages, as rendered.
    if !user.is_empty() {
        let crate_name = &user[0].crate_name;
        let file = modules
            .iter()
            .find(|m| crate::user_crate_name(m).as_deref() == Some(crate_name.as_str()))
            .map(|m| display(&m.path))
            .unwrap_or_else(|| crate_name.clone());
        // Errors only Rust 2024 raises: the file was written for an older edition.
        // Say how to keep it as it is.
        const EDITION_2024: &[&str] = &[
            "extern blocks must be unsafe",
            "unsafe attribute used without unsafe",
            "is a reserved keyword",
            "never type fallback",
        ];
        let older = user
            .iter()
            .any(|m| EDITION_2024.iter().any(|e| m.message.contains(e)));
        let next = if older {
            format!(
                "this looks like code for an older Rust edition: make the changes shown, or keep the \
                 code as it is by adding `// antweft: edition = \"2021\"` as the first line of `{file}`"
            )
        } else {
            "fix the errors shown above, then run this again".to_string()
        };
        let mut err = BuildError::new(format!("`{file}` doesn't compile"), file, next);
        let shown: Vec<&str> = out
            .messages
            .iter()
            .filter(|m| !m.crate_name.starts_with(shim_prefix))
            .map(|m| m.rendered.trim_end())
            .collect();
        err.details = Some(shown.join("\n\n"));
        return err;
    }

    // The generated shim doesn't compile.
    if let Some(first) = shim.first() {
        let module = first.crate_name.trim_start_matches(shim_prefix);
        let lib = rust_dir.join(format!("shim-{module}")).join("lib.rs");
        let owner = first.line.and_then(|l| shim_function(&lib, l));
        if let Some((name, at)) = &owner
            && first.message.contains("Display")
        {
            let returns = modules
                .iter()
                .find(|m| m.name == module)
                .and_then(|m| m.functions.iter().find(|f| &f.name == name))
                .and_then(|f| f.native_result.clone())
                .unwrap_or_else(|| "Result<T, E>".into());
            return BuildError::new(
                format!(
                    "`{module}.{name}` returns `{returns}`, and its error type must implement \
                     `std::fmt::Display`"
                ),
                at.clone(),
                "implement `std::fmt::Display` for the error type (or return `Result<T, String>`); \
                 Antweft raises `antweft.NativeError` with that text",
            );
        }
        let location = match &owner {
            Some((name, at)) => format!("the generated code for `{module}.{name}` ({at})"),
            None => format!("the generated code for `{module}`"),
        };
        let details: Vec<&str> = shim.iter().map(|m| m.rendered.trim_end()).collect();
        let mut details = details.join("\n\n");
        if !out.other.trim().is_empty() {
            details = format!("{details}\n\n{}", out.other);
        }
        return BuildError::bug(
            "Antweft generated Rust code that doesn't compile",
            location,
            details,
        );
    }

    // cargo itself failed (a manifest problem, a missing toolchain component, ...).
    let other = out.other.trim().to_string();
    if other.contains(".antweft") || other.is_empty() {
        return BuildError::bug(
            "cargo couldn't build Antweft's generated workspace",
            "building the Rust code",
            other,
        );
    }
    let mut err = BuildError::new(
        "the Rust build failed",
        "building the Rust code",
        "fix the problem shown above, then run this again",
    );
    err.details = Some(other);
    err
}

/// A cargo failure caused by the dependencies a file names: a
/// crate that can't be found or fetched, versions that can't be resolved, or a dependency that
/// doesn't compile. `None` when the failure is something else.
pub(crate) fn dependency_failure(
    out: &CargoOutput,
    modules: &[Module],
    with_deps: &[&Module],
    rust_dir: &Path,
) -> Option<BuildError> {
    let location = with_deps
        .iter()
        .map(|m| display(&m.path))
        .collect::<Vec<_>>()
        .join(", ");
    let ours = |c: &str| {
        c.starts_with(crate::SHIM_PREFIX)
            || modules
                .iter()
                .any(|m| crate::user_crate_name(m).as_deref() == Some(c))
    };
    let errors: Vec<&Message> = out.messages.iter().filter(|m| m.level == "error").collect();
    if let Some(first) = errors.first() {
        if errors.iter().any(|m| ours(&m.crate_name)) {
            return None;
        }
        // Only a dependency's own code fails (e.g. it needs a newer Rust).
        let mut err = BuildError::new(
            format!("the dependency `{}` doesn't compile", first.crate_name),
            location,
            "check that the version in the ```cargo block supports your Rust (`rustc --version`), \
             or try another version",
        );
        err.details = Some(
            errors
                .iter()
                .map(|m| m.rendered.trim_end())
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
        return Some(err);
    }
    // cargo itself stopped: resolving or fetching.
    let mut text = out.other.trim().to_string();
    if text.is_empty() {
        return None;
    }
    for m in with_deps {
        let dir = rust_dir.join(format!("user-{}", m.name));
        text = text.replace(&*dir.to_string_lossy(), &display(&m.path));
    }
    let text: String = text
        .lines()
        .filter(|l| !l.contains(".antweft"))
        .collect::<Vec<_>>()
        .join("\n");
    const NETWORK: &[&str] = &[
        "failed to download",
        "spurious network error",
        "Couldn't resolve host",
        "Could not resolve host",
        "failed to fetch",
        "Unable to update registry",
        "network failure",
        "SSL",
        "timed out",
        "failed to query replaced source",
        "nable to update registry",
        "Couldn't connect",
        "Failed to connect",
        "download of ",
        "Could not resolve proxy",
    ];
    const RESOLVE: &[&str] = &[
        "no matching package",
        "failed to select a version",
        "failed to get `",
        "failed to load source for dependency",
        "failed to parse manifest",
        "candidate versions found which didn't match",
        "does not have these features",
        "does not have that feature",
        "feature `",
    ];
    // Network first: a failed download also says "failed to get `x` as a dependency".
    let (what, next) = if NETWORK.iter().any(|p| text.contains(p)) {
        (
            "the Rust dependencies couldn't be downloaded",
            "check your internet connection (or proxy), then run this again; once downloaded, \
             they're reused offline",
        )
    } else if RESOLVE.iter().any(|p| text.contains(p)) {
        (
            "a dependency named in the ```cargo block couldn't be resolved",
            "check the crate names, versions and features in the block (cargo's message is above)",
        )
    } else {
        return None;
    };
    let mut err = BuildError::new(what, location, next);
    err.details = Some(text);
    Some(err)
}

/// A C compiler failure on the generated extension: a user function whose name clashes with a
/// C library function is the user's to fix; anything else is Antweft's bug.
pub(crate) fn extension_failure(output: &str, module: &Module, what: &str) -> BuildError {
    let plain = crate::strip_ansi(output);
    for f in &module.functions {
        let clash = [
            format!("conflicting types for '{}'", f.name),
            format!("conflicting types for `{}`", f.name),
        ];
        if clash.iter().any(|c| plain.contains(c.as_str())) {
            return BuildError::new(
                format!(
                    "`{}.{}` has the same name as a C library function with a different signature",
                    module.name, f.name
                ),
                format!("{}:{}", module.where_is(f.file.as_ref()), f.line),
                "rename the function, e.g. with a prefix such as `my_`",
            );
        }
    }
    BuildError::bug(
        what,
        format!("the generated module for `{}`", display(&module.path)),
        output,
    )
}

/// A module that was built but won't load: a symbol the user's code uses but nothing defines
/// is theirs to fix; anything else is Antweft's bug.
pub(crate) fn import_failure(output: &str, module: &Module, all: &[Module]) -> BuildError {
    if let Some(e) = undefined_symbol_error(output, module, all) {
        return e;
    }
    BuildError::bug(
        format!("the built module `{}` doesn't load", module.name),
        format!("importing `{}`", module.name),
        output,
    )
}

/// The first symbol a linker or loader couldn't find, in the forms lld (`undefined symbol: x`),
/// Apple's ld (`"_x", referenced from`), GNU ld (``undefined reference to `x'``) and the macOS
/// loader (`symbol not found in flat namespace '_x'`) print it.
pub(crate) fn undefined_symbol(output: &str) -> Option<String> {
    let plain = crate::strip_ansi(output);
    let after = plain
        .split("undefined symbol: ")
        .nth(1)
        .or_else(|| plain.split("symbol not found in flat namespace '").nth(1))
        .or_else(|| plain.split("undefined reference to `").nth(1))
        .or_else(|| {
            plain
                .lines()
                .find(|l| l.contains("\", referenced from"))
                .and_then(|l| l.split('"').nth(1))
        })?;
    let sym = after
        .split(|c: char| c == '\'' || c == '"' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .trim_start_matches('_')
        .to_string();
    (!sym.is_empty()).then_some(sym)
}

/// A symbol `module` uses that nothing defines, as the user's error to fix; `None` when the
/// output names no such symbol.
pub(crate) fn undefined_symbol_error(output: &str, module: &Module, all: &[Module]) -> Option<BuildError> {
    let sym = undefined_symbol(output)?;
    {
        // Defined in another of the project's files? Each file is its own module for now.
        if let Some(other) = all
            .iter()
            .find(|o| o.name != module.name && o.functions.iter().any(|f| f.name == sym))
        {
            return Some(BuildError::new(
                format!(
                    "`{}` uses `{sym}`, which is in `{}`, but Antweft didn't see the call (a call \
                     behind a macro or a function pointer isn't seen)",
                    display(&module.path),
                    display(&other.path)
                ),
                display(&module.path),
                format!(
                    "call `{sym}` by name somewhere in `{}` (C files calling each other share one \
                     library each), or `#include \"{}\"` there",
                    display(&module.path),
                    display(&other.path)
                ),
            ));
        }
        Some(BuildError::new(
            format!("`{}` uses `{sym}`, but nothing defines it", display(&module.path)),
            display(&module.path),
            format!(
                "define it; if it's a Python function, mark it `@antweft.export` (`def {sym}(...)` with \
                 typed parameters); if it comes from a library, link it into the module yourself for now"
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_messages_by_crate_and_drops_cargo_summaries() {
        let stdout = r#"{"reason":"compiler-artifact","target":{"name":"fast"}}
{"reason":"compiler-message","target":{"name":"fast"},"message":{"rendered":"warning: unused\n --> fast.rs:2:9\n","message":"unused","level":"warning","spans":[{"line_start":2,"is_primary":true}]}}
{"reason":"compiler-message","target":{"name":"antweft_shim_fast"},"message":{"rendered":"error[E0599]: ...","message":"`MyErr` doesn't implement `std::fmt::Display`","level":"error","spans":[{"line_start":9,"is_primary":true}]}}"#;
        let stderr = "error: could not compile `antweft_shim_fast` (lib) due to 1 previous error\nwarning: `fast` (lib) generated 1 warning\n";
        let out = parse_cargo(stdout, stderr);
        assert_eq!(out.messages.len(), 2);
        assert_eq!(out.messages[1].line, Some(9));
        assert_eq!(out.other.trim(), "");
        assert!(user_warnings(&out, "antweft_shim_").starts_with("warning: unused"));
    }

    #[test]
    fn finds_the_users_function_from_a_shim_line() {
        let dir = std::env::temp_dir().join(format!("antweft-errors-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lib = dir.join("lib.rs");
        std::fs::write(&lib, "use x;\n// antweft:fn add fast.rs:3\nfn a() {}\n// antweft:fn parse fast.rs:9\nfn b() {\n  bad\n}\n").unwrap();
        assert_eq!(shim_function(&lib, 6), Some(("parse".into(), "fast.rs:9".into())));
        assert_eq!(shim_function(&lib, 3), Some(("add".into(), "fast.rs:3".into())));
        assert_eq!(shim_function(&lib, 1), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn undefined_symbols_are_the_users_to_fix() {
        let m = Module {
            go_package: None,
            classes: Vec::new(),
            name: "mathx".into(),
            lang: antweft_core::Lang::C,
            path: "mathx.c".into(),
            functions: vec![],
            skipped: vec![],
            cargo: None,
            go_mod: None,
            c_lib: None,
        };
        let e = import_failure("ImportError: /x/mathx.so: undefined symbol: helper_fn\n", &m, &[]);
        assert!(!e.bug);
        assert_eq!(e.what, "`mathx.c` uses `helper_fn`, but nothing defines it");
        let e = import_failure(
            "ImportError: dlopen(...): symbol not found in flat namespace '_helper_fn'",
            &m,
            &[],
        );
        assert_eq!(e.what, "`mathx.c` uses `helper_fn`, but nothing defines it");
        assert!(import_failure("ImportError: something else", &m, &[]).bug);
        let mut util = m.clone();
        util.name = "util".into();
        util.path = "util.c".into();
        util.functions = vec![antweft_core::Function::new(
            "helper_fn".into(),
            vec![],
            None,
            None,
            3,
        )];
        let e = import_failure("undefined symbol: helper_fn", &m, &[m.clone(), util]);
        assert!(e.what.contains("which is in `util.c`"), "{}", e.what);
        assert!(e.what.contains("didn't see the call"), "{}", e.what);
        assert!(
            e.next
                .starts_with("call `helper_fn` by name somewhere in `mathx.c`"),
            "{}",
            e.next
        );
    }
}
