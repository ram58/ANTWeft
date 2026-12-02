//! Antweft's own bugs: what's kept when one happens, and `antweft bug-report`.
//!
//! An error in generated code is Antweft's bug, not the user's. The user sees a
//! short message and a one-line command; the compiler output and the generated code go into a
//! report file the user can read before sharing. Nothing is sent anywhere.

use crate::VERSION;
use crate::report::Report;
use antweft_build::{BuildError, ISSUES, python, toolchain};
use antweft_core::project;
use std::path::Path;
use std::process::{Command, ExitCode};

const LAST_BUG: &str = "last-bug.txt";
const REPORT: &str = "antweft-bug-report.md";
/// Generated files larger than this are cut in the report.
const MAX_FILE: usize = 200 * 1024;

/// Keep the details of an Antweft bug for `antweft bug-report`.
pub fn record(root: &Path, e: &BuildError) {
    let text = format!(
        "antweft {VERSION}\nrecorded: {}\nwhat: {}\nwhere: {}\n\n{}\n",
        utc_now(),
        e.what,
        e.location,
        e.details.as_deref().unwrap_or("").trim_end()
    );
    let dir = root.join(".antweft");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(LAST_BUG), text);
}

/// `antweft bug-report [folder]`: write a report the user can attach to an issue.
pub fn run(path: &Path) -> ExitCode {
    let root = if path.is_file() {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if !root.is_dir() {
        eprintln!(
            "{}",
            Report {
                what: format!("there's no folder at `{}`", project::display(path)),
                location: "antweft bug-report".into(),
                next: "run it from your project folder, or pass that folder".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    let mut md = String::from("# Antweft bug report\n\n");
    md.push_str(&format!(
        "Written by `antweft bug-report` on {}. **Read it before sharing.** It holds your \
         functions' names and signatures, the compiler's output and Antweft's generated code, \
         but not the bodies of your functions.\n\n",
        utc_now()
    ));

    md.push_str("## Environment\n\n");
    md.push_str(&format!("- antweft {VERSION}\n"));
    md.push_str(&format!(
        "- OS: {} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    let abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let py = python::find(&abs);
    md.push_str(&format!(
        "- {}\n",
        match &py {
            Ok(p) => format!(
                "Python {}.{}, extension suffix `{}`",
                p.version.0, p.version.1, p.ext_suffix
            ),
            Err(e) => format!("Python: not found ({})", e.what),
        }
    ));
    md.push_str(&format!(
        "- {}\n",
        first_line(&["rustc", "--version"]).unwrap_or("rustc: not found".into())
    ));
    md.push_str(&format!(
        "- {}\n",
        first_line(&["cargo", "--version"]).unwrap_or("cargo: not found".into())
    ));
    match toolchain::c_compiler(py.as_ref().ok()) {
        Ok((cc, windows)) => {
            // `zig version`, or `cc --version`.
            let version: Vec<String> = match &cc {
                toolchain::CCompiler::Zig { command, .. } => {
                    command.iter().cloned().chain(["version".to_string()]).collect()
                }
                toolchain::CCompiler::System { command, .. } => vec![command.clone(), "--version".into()],
            };
            let version: Vec<&str> = version.iter().map(String::as_str).collect();
            md.push_str(&format!(
                "- C compiler: {}, {}\n",
                cc.describe(),
                first_line(&version).unwrap_or_else(|| "version unknown".into())
            ));
            if let Some(w) = windows {
                md.push_str(&format!("- Windows toolchain: {w:?}\n"));
            }
        }
        Err(e) => md.push_str(&format!("- C compiler: not found ({})\n", e.what)),
    }

    md.push_str("\n## Last failure\n\n");
    let hidden = root.join(".antweft");
    match std::fs::read_to_string(hidden.join(LAST_BUG)) {
        Ok(t) => md.push_str(&format!("```text\n{}\n```\n", t.trim_end())),
        Err(_) => md.push_str("No Antweft failure is recorded for this folder.\n"),
    }

    md.push_str("\n## Generated code\n\n");
    let mut files = Vec::new();
    collect(&hidden.join("rust"), &mut files, &|p| {
        p.file_name().is_some_and(|n| n == "lib.rs")
    });
    collect(&hidden.join("build"), &mut files, &|p| {
        p.extension().is_some_and(|e| e == "c") && p.parent().is_some_and(|d| d.ends_with("build"))
    });
    files.sort();
    if files.is_empty() {
        md.push_str("None yet: run `antweft run` first.\n");
    }
    for f in files {
        let rel = f.strip_prefix(root).unwrap_or(&f);
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        let cut = if text.len() > MAX_FILE {
            &text[..text.floor_char_boundary(MAX_FILE)]
        } else {
            &text
        };
        let lang = if f.extension().is_some_and(|e| e == "rs") {
            "rust"
        } else {
            "c"
        };
        md.push_str(&format!(
            "### `{}`\n\n```{lang}\n{}\n```\n\n",
            project::display(rel),
            cut.trim_end()
        ));
    }

    let out = root.join(REPORT);
    if let Err(e) = std::fs::write(&out, md) {
        eprintln!(
            "{}",
            Report {
                what: format!("couldn't write {REPORT}: {e}"),
                location: project::display(root),
                next: "check that the folder is writable".into(),
            }
        );
        return ExitCode::FAILURE;
    }
    println!("Wrote {}.", project::display(&out));
    println!(
        "Read it first: it holds your function signatures and compiler output, not your function bodies."
    );
    println!("Then attach it to a new issue at {ISSUES}");
    ExitCode::SUCCESS
}

fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>, keep: &dyn Fn(&Path) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                collect(&p, out, keep);
            }
        } else if keep(&p) {
            out.push(p);
        }
    }
}

fn first_line(cmd: &[&str]) -> Option<String> {
    let out = Command::new(cmd[0]).args(&cmd[1..]).output().ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .into_owned();
    text.lines().next().map(|l| l.trim().to_string())
}

/// The current UTC time as `2026-11-30 10:01 UTC`, without a date library.
fn utc_now() -> String {
    let (y, m, d, h, mi, _) = utc_parts();
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02} UTC")
}

/// The current UTC time as (year, month, day, hour, minute, second).
pub(crate) fn utc_parts() -> (i64, i64, i64, u64, u64, u64) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}
