//! `antweft.toml`: optional project settings, next to the program.
//!
//! ```toml
//! python = ".venv/bin/python"     # the Python to run with
//! cc = "system"                   # "zig" or "system" (macOS and Linux)
//! zig = "/opt/zig/zig"            # a zig to use
//! go = "/usr/local/go/bin/go"     # a go to use
//! windows-toolchain = "gnullvm"   # "msvc" or "gnullvm"
//! cpp-std = "c++17"               # the C++ standard for every C++ file
//! exclude = ["vendor", "tools/gen.rs"]   # files and folders to leave out
//!
//! [c]                             # system libraries for every C and C++ file
//! pkg-config = ["zlib", "openssl"]
//! include-dirs = ["third_party/include"]
//! library-dirs = ["/opt/foo/lib"]
//! libraries = ["foo"]
//! defines = ["USE_FOO", "LEVEL=2"]
//! cflags = ["-Wno-deprecated"]
//! ldflags = []
//!
//! [functions]
//! "mathx.checksum" = { gil = "release" }
//! "fast.debug_dump" = { skip = true }
//! ```
//!
//! An environment variable (`ANTWEFT_PYTHON`, …) wins over the file; the file wins over the
//! defaults. An unknown key is an error naming its line.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::GilMark;

/// The file's name.
pub const FILE: &str = "antweft.toml";

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub python: Option<String>,
    pub cc: Option<Cc>,
    pub zig: Option<String>,
    pub go: Option<String>,
    pub windows_toolchain: Option<WindowsToolchain>,
    pub cpp_std: Option<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// `"module.function"` → its settings.
    #[serde(default)]
    pub functions: BTreeMap<String, FunctionConfig>,
    /// System libraries and flags for C and C++.
    #[serde(default)]
    pub c: NativeLibs,
    /// The folder the file was read from; relative paths in it are relative to that.
    #[serde(skip)]
    pub root: PathBuf,
}

/// The `[c]` table: what C and C++ files need from the system. Folders are relative to the project.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct NativeLibs {
    #[serde(default)]
    pub pkg_config: Vec<String>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub library_dirs: Vec<String>,
    #[serde(default)]
    pub libraries: Vec<String>,
    #[serde(default)]
    pub defines: Vec<String>,
    #[serde(default)]
    pub cflags: Vec<String>,
    #[serde(default)]
    pub ldflags: Vec<String>,
}

impl NativeLibs {
    pub fn is_empty(&self) -> bool {
        *self == NativeLibs::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cc {
    Zig,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowsToolchain {
    Msvc,
    Gnullvm,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionConfig {
    pub gil: Option<GilSetting>,
    #[serde(default)]
    pub skip: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GilSetting {
    Keep,
    Release,
}

impl GilSetting {
    pub fn mark(self) -> GilMark {
        match self {
            GilSetting::Keep => GilMark::KeepGil,
            GilSetting::Release => GilMark::ReleaseGil,
        }
    }
}

/// A problem in `antweft.toml`, with the line it's on (1-based; 0 when unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub path: PathBuf,
    pub line: usize,
    pub message: String,
}

/// Read `root/antweft.toml`; no file is the default settings.
pub fn read(root: &Path) -> Result<Config, ConfigError> {
    let path = root.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Config {
                root: root.to_path_buf(),
                ..Config::default()
            });
        }
        Err(e) => {
            return Err(ConfigError {
                path,
                line: 0,
                message: format!("couldn't read it: {e}"),
            });
        }
    };
    parse(&text, root).map_err(|(line, message)| ConfigError { path, line, message })
}

fn parse(text: &str, root: &Path) -> Result<Config, (usize, String)> {
    let mut c: Config = toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .map_or(0, |s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        (line, e.message().trim().to_string())
    })?;
    c.root = root.to_path_buf();
    if let Some(s) = &c.cpp_std
        && !s.starts_with("c++")
        && !s.starts_with("gnu++")
    {
        let line = line_of(text, "cpp-std");
        return Err((
            line,
            format!("`cpp-std = \"{s}\"` isn't a C++ standard; use e.g. \"c++20\""),
        ));
    }
    for (key, names) in [("pkg-config", &c.c.pkg_config), ("libraries", &c.c.libraries)] {
        if let Some(bad) = names
            .iter()
            .find(|n| n.is_empty() || n.starts_with('-') || n.contains(char::is_whitespace))
        {
            return Err((
                line_of(text, key),
                format!(
                    "`{bad}` in [c] {key} isn't a name; write e.g. \"zlib\" (flags go in cflags/ldflags)"
                ),
            ));
        }
    }
    for key in c.functions.keys() {
        if key.split('.').count() != 2 || key.split('.').any(str::is_empty) {
            let line = line_of(text, key);
            return Err((
                line,
                format!("`{key}` under [functions] should be \"module.function\", e.g. \"fast.add\""),
            ));
        }
    }
    Ok(c)
}

/// The first line mentioning `needle`, for errors found after parsing.
fn line_of(text: &str, needle: &str) -> usize {
    text.lines().position(|l| l.contains(needle)).map_or(0, |i| i + 1)
}

static CURRENT: OnceLock<Config> = OnceLock::new();

/// Make `c` the settings for this process (once, at start-up).
pub fn set(c: Config) {
    let _ = CURRENT.set(c);
}

/// This process's settings (the defaults when none were set).
pub fn current() -> &'static Config {
    CURRENT.get_or_init(Config::default)
}

/// A setting that also has an environment variable: the variable wins, then the file.
/// `env` is one of `ANTWEFT_PYTHON`, `ANTWEFT_CC`, `ANTWEFT_ZIG`, `ANTWEFT_GO`,
/// `ANTWEFT_WINDOWS_TOOLCHAIN`.
pub fn setting(env: &str) -> Option<String> {
    if let Ok(v) = std::env::var(env)
        && !v.is_empty()
    {
        return Some(v);
    }
    let c = current();
    let path = |p: &String| {
        let p = Path::new(p);
        // A path with a folder in it is relative to the project; a bare name is looked up on PATH.
        if p.is_relative() && p.components().count() > 1 {
            c.root.join(p).to_string_lossy().into_owned()
        } else {
            p.to_string_lossy().into_owned()
        }
    };
    match env {
        "ANTWEFT_PYTHON" => c.python.as_ref().map(path),
        "ANTWEFT_ZIG" => c.zig.as_ref().map(path),
        "ANTWEFT_GO" => c.go.as_ref().map(path),
        "ANTWEFT_CC" => c.cc.map(|v| match v {
            Cc::Zig => "zig".into(),
            Cc::System => "system".into(),
        }),
        "ANTWEFT_WINDOWS_TOOLCHAIN" => c.windows_toolchain.map(|v| match v {
            WindowsToolchain::Msvc => "msvc".into(),
            WindowsToolchain::Gnullvm => "gnullvm".into(),
        }),
        _ => None,
    }
}

impl Config {
    /// Whether `rel` (a path relative to the project) is left out by `exclude`.
    pub fn excludes(&self, rel: &Path) -> bool {
        self.exclude.iter().any(|e| {
            let e = Path::new(e.trim_end_matches('/'));
            rel.starts_with(e)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Result<Config, (usize, String)> {
        parse(text, Path::new("/proj"))
    }

    #[test]
    fn reads_every_setting() {
        let c = p(
            "python = \".venv/bin/python\"\ncc = \"system\"\nwindows-toolchain = \"gnullvm\"\n\
                   cpp-std = \"c++17\"\nexclude = [\"vendor/\"]\n\n[functions]\n\
                   \"m.f\" = { gil = \"release\" }\n\"m.g\" = { skip = true }\n",
        )
        .unwrap();
        assert_eq!(c.cc, Some(Cc::System));
        assert_eq!(c.windows_toolchain, Some(WindowsToolchain::Gnullvm));
        assert_eq!(c.cpp_std.as_deref(), Some("c++17"));
        assert_eq!(c.functions["m.f"].gil, Some(GilSetting::Release));
        assert!(c.functions["m.g"].skip);
        assert!(c.excludes(Path::new("vendor/x/y.c")));
        assert!(!c.excludes(Path::new("vendored.c")));
    }

    #[test]
    fn unknown_keys_and_values_name_their_line() {
        let (line, msg) = p("python = \"py\"\n\npyhton = \"x\"\n").unwrap_err();
        assert_eq!(line, 3);
        assert!(msg.contains("pyhton"), "{msg}");
        let (line, msg) = p("cc = \"gcc\"\n").unwrap_err();
        assert_eq!(line, 1);
        assert!(msg.contains("gcc"), "{msg}");
        let (line, msg) = p("[functions]\n\"m.f\" = { gill = \"keep\" }\n").unwrap_err();
        assert_eq!(line, 2);
        assert!(msg.contains("gill"), "{msg}");
        let (line, _) = p("x = 1\n[functions]\nadd = { skip = true }\n").unwrap_err();
        assert_eq!(line, 1);
        let (line, msg) = p("[functions]\nadd = { skip = true }\n").unwrap_err();
        assert_eq!(line, 2);
        assert!(msg.contains("module.function"), "{msg}");
        let (_, msg) = p("cpp-std = \"20\"\n").unwrap_err();
        assert!(msg.contains("c++20"), "{msg}");
    }
}
