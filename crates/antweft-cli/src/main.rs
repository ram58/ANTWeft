//! The `antweft` command.
//!
//! `run`, `check`, `doctor`, `clean` and `bug-report` ; `build`.

// `check::ParseError` is bigger than clippy likes on Windows (longer paths); it's only made on
// the error path, where its size doesn't matter.
#![allow(clippy::result_large_err)]

mod bug;
mod check;
mod doctor;
mod eject;
mod package;
mod report;
mod run;
mod sbom;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

const AFTER_HELP: &str = "\
Example:
  antweft run main.py          build every .rs and .c file next to main.py, then run it
  antweft check                list what Python will see, and anything skipped and why
  antweft build                build without running, and write type stubs to typings/
  antweft package              make a wheel others can pip install, with no compilers needed

Settings: antweft.toml next to your program (python, cc, zig, go, windows-toolchain, cpp-std,
exclude, [functions]), or these environment variables, which win over the file:
  ANTWEFT_PYTHON              the Python to use (default: active venv, ./.venv, antweft's own venv, python3)
  ANTWEFT_CC                  `zig` or `system`: which C compiler on macOS and Linux
  ANTWEFT_ZIG                 path to a zig to use
  ANTWEFT_WINDOWS_TOOLCHAIN   `msvc` or `gnullvm` (default: msvc if Visual Studio is found)
  ANTWEFT_CACHE_DIR           where Antweft keeps downloads (default: your user cache folder)

Docs and issues: https://github.com/ram58/ANTWeft";

pub(crate) const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ANTWEFT_GIT_HASH"),
    ", ",
    env!("ANTWEFT_TARGET"),
    ")"
);

/// Put Python, Rust and C files in one folder and run them as one program.
#[derive(Parser)]
#[command(name = "antweft", version = VERSION, after_help = AFTER_HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Build exactly what antweft.lock records, with the toolchains it records, or fail
    /// (for CI; also ANTWEFT_LOCKED=1)
    #[arg(long, global = true)]
    locked: bool,
    /// Build C files and the generated C glue with a sanitizer and run with its runtime
    /// (Linux and macOS; finds memory errors at the cost of speed)
    #[arg(long, global = true, value_name = "KIND", value_delimiter = ',')]
    sanitize: Vec<Sanitizer>,
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Sanitizer {
    /// AddressSanitizer: out-of-bounds access, use after free, double free
    Address,
    /// UndefinedBehaviorSanitizer: signed overflow, misaligned access, bad shifts, ...
    Undefined,
}

#[derive(Subcommand)]
enum Command {
    /// Build what changed, then run a Python file
    #[command(after_help = "\
Options go before the file: `antweft run --yes main.py`. Everything after the file is passed to
your program, e.g. `antweft run main.py --input data.csv`.")]
    Run {
        /// Download zig (or wasmtime, with --wasm) if it's needed, without asking
        #[arg(long)]
        yes: bool,
        /// Build every .rs file as a Wasm component and run the program against those
        #[arg(long)]
        wasm: bool,
        /// The Python file to run, e.g. main.py
        file: PathBuf,
        /// Arguments passed on to the Python program
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Build what changed and write the type stubs, without running anything
    #[command(after_help = "\
Builds every .rs and .c file in the folder, as `antweft run` does, and writes typings/<module>.pyi
so editors and type checkers see the real signatures.")]
    Build {
        /// The project folder (or a file in it, e.g. main.py)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Download zig (or wasmtime, with --wasm) if it's needed, without asking
        #[arg(long)]
        yes: bool,
        /// Build every .rs file as a Wasm component
        #[arg(long)]
        wasm: bool,
    },
    /// Make a wheel others can `pip install`, with no Antweft or compilers needed
    #[command(after_help = "\
Builds for a baseline CPU and writes dist/<name>-<version>-<tags>.whl with the built modules,
Antweft's small runtime package, the type stubs and the folder's .py files. Name and version
come from pyproject.toml's [project] table, or default to the folder name and 0.0.0. The wheel
fits this Python version and platform; with --abi3 it fits every CPython from 3.11. On Linux
the platform tag is the manylinux (or musllinux) tag the built files actually need.")]
    Package {
        /// The project folder (or a file in it, e.g. main.py)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Where to write the wheel (default: dist/ in the project folder)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Download zig if it's needed, without asking
        #[arg(long)]
        yes: bool,
        /// One wheel for every CPython from 3.11 (the stable ABI), instead of one per version
        #[arg(long)]
        abi3: bool,
        /// Write a GitHub Actions workflow that builds the wheels on Linux, macOS and Windows,
        /// instead of building here
        #[arg(long)]
        ci: bool,
    },
    /// Write a standard Python package (setup.py, Cargo workspace, Go module) that builds the
    /// same modules without Antweft
    Eject {
        /// The project folder (or a file in it, e.g. main.py)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Where to write it (default: ejected/ in the project folder); must be new or empty
        #[arg(long)]
        out: Option<PathBuf>,
        /// Download zig if it's needed, without asking
        #[arg(long)]
        yes: bool,
        /// Also write CMakeLists.txt, which builds the C and C++ libraries and modules on its own
        #[arg(long)]
        cmake: bool,
        /// Also write MODULE.bazel and BUILD.bazel for the C and C++ libraries
        #[arg(long)]
        bazel: bool,
    },
    /// Build, then write a CycloneDX software bill of materials (sbom.cdx.json)
    Sbom {
        /// The project folder (or a file in it, e.g. main.py)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Where to write it (default: sbom.cdx.json in the project folder)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Download zig if it's needed, without asking
        #[arg(long)]
        yes: bool,
    },
    /// Show every export Antweft finds, its types, and anything skipped and why
    Check {
        /// The folder to scan (or a file in it, e.g. main.py)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Print the result as JSON, for tools and tests
        #[arg(long)]
        json: bool,
    },
    /// Check the toolchains and explain how to fix anything missing
    #[command(after_help = "\
With --yes it also downloads zig if needed, and on Windows without Visual Studio builds zig's C
runtime once, so your first `antweft run` is fast.")]
    Doctor {
        /// The project folder
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Download zig if it's needed, without asking
        #[arg(long)]
        yes: bool,
    },
    /// Write a bug report about Antweft itself, to read and attach to an issue
    BugReport {
        /// The project folder
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Delete the hidden .antweft/ folder
    Clean {
        /// The folder whose .antweft/ to delete
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    antweft_build::lock::set_locked(cli.locked);
    antweft_build::toolchain::set_sanitize(
        cli.sanitize.contains(&Sanitizer::Address),
        cli.sanitize.contains(&Sanitizer::Undefined),
    );
    // antweft.toml, from the project's folder: the script's for `run`, else the path given.
    let project = match &cli.command {
        Command::Run { file, .. } => file
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default(),
        Command::Build { path, .. }
        | Command::Package { path, .. }
        | Command::Eject { path, .. }
        | Command::Sbom { path, .. }
        | Command::Check { path, .. }
        | Command::Doctor { path, .. }
        | Command::BugReport { path }
        | Command::Clean { path } => path.clone(),
    };
    let project = if project.as_os_str().is_empty() {
        PathBuf::from(".")
    } else if project.is_file() {
        project
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default()
    } else {
        project
    };
    match antweft_core::config::read(&project) {
        Ok(c) => antweft_core::config::set(c),
        Err(e) => {
            let at = antweft_core::project::display(&e.path);
            eprintln!(
                "{}",
                report::Report {
                    what: format!("antweft.toml: {}", e.message),
                    location: if e.line > 0 {
                        format!("{at}:{}", e.line)
                    } else {
                        at
                    },
                    next: "fix the setting (the README's Settings section lists them), then run this again"
                        .into(),
                }
            );
            return ExitCode::FAILURE;
        }
    }
    match &cli.command {
        Command::Run {
            yes,
            wasm,
            file,
            args,
        } => run::run(file, args, *yes, *wasm),
        Command::Build { path, yes, wasm } => run::build(path, *yes, *wasm),
        Command::Package {
            path,
            out,
            yes,
            abi3,
            ci,
        } => {
            if *ci {
                package::write_ci(path, *abi3)
            } else {
                package::run(path, out.as_deref(), *yes, *abi3)
            }
        }
        Command::Eject {
            path,
            out,
            yes,
            cmake,
            bazel,
        } => eject::run(path, out.as_deref(), *yes, *cmake, *bazel),
        Command::Sbom { path, out, yes } => sbom::run(path, out.as_deref(), *yes),
        Command::Check { path, json } => check::run(path, *json),
        Command::Doctor { path, yes } => doctor::run(path, *yes),
        Command::BugReport { path } => bug::run(path),
        Command::Clean { path } => doctor::clean(path),
    }
}
