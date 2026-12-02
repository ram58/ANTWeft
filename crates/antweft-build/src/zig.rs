//! Getting zig, with consent, and warming its Windows C runtime.
//!
//! zig is downloaded only when it's needed (on Windows always, elsewhere only when there's no
//! system C compiler) and only after the user agrees (`--yes` skips the question). It comes from
//! PyPI's `ziglang` package, the official zig binaries packaged as wheels, installed with the
//! user's own pip into Antweft's cache folder, not into their environment.

use crate::python::Python;
use crate::{BuildError, Log};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The zig Antweft downloads (and tests with in CI).
pub const ZIG_VERSION: &str = "0.17.1";

/// About how much the download weighs, for the consent question (the wheels are 97-107 MB).
pub const ZIG_DOWNLOAD: &str = "about 100 MB";

/// SHA-256 of every `ziglang` wheel of [`ZIG_VERSION`] on PyPI (taken from PyPI's JSON API).
/// pip runs in hash-checking mode with these, so it refuses any other file, from
/// PyPI, a mirror or a proxy alike. Update them together with `ZIG_VERSION`.
const ZIG_WHEELS: [(&str, &str); 12] = [
    (
        "ziglang-0.17.1-py3-none-macosx_13_0_arm64.whl",
        "09953b6af7f64168b915180a42774f520f92d86ef6331b28e33915c7e1f0bb23",
    ),
    (
        "ziglang-0.17.1-py3-none-macosx_13_0_x86_64.whl",
        "4e0b4b9c02b8d0d220e9948010f860b62ff11d96abb39762eca5fa2ef3f7bc97",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_12_i686.manylinux2010_i686.musllinux_1_1_i686.whl",
        "d0549d5db63961ad9ed83ef628a45e3309542410dbcb6010116f4f2a3274d966",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_12_x86_64.manylinux2010_x86_64.musllinux_1_1_x86_64.whl",
        "ea6cc5d87b033cf0aedfbc8f9549a908cae6c50ac31f1698188fa48a74524b54",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_17_aarch64.manylinux2014_aarch64.musllinux_1_1_aarch64.whl",
        "b7c5f02fccd40f89b999ee16a1f5ddced56e6182370f8affe494bcf8a28cf07e",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_17_armv7l.manylinux2014_armv7l.musllinux_1_1_armv7l.whl",
        "7ec229ead4a08f3bc537ed33fa8c0f811739b81a0d05afbea89db30afb4df1cc",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_17_ppc64le.manylinux2014_ppc64le.musllinux_1_1_ppc64le.whl",
        "d3bf27478d4593f2df7daf5c59b616a543b8f9e2cc9235bef84d8e54862a4334",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_17_s390x.manylinux2014_s390x.musllinux_1_1_s390x.whl",
        "87f24e5cdca55f5d47c1e20570eebb61a53957fafe4c35c69740e13affe407ba",
    ),
    (
        "ziglang-0.17.1-py3-none-manylinux_2_31_riscv64.musllinux_1_1_riscv64.whl",
        "d65ae4223b0c351cb3b4596262b8d9773acc9ca94ef8ea9b5fe3ddfa07dd204f",
    ),
    (
        "ziglang-0.17.1-py3-none-win32.whl",
        "ae28f1f1150b95c8b1bb5e185d18e6c542877dc480e2476ccc81dac41f191b71",
    ),
    (
        "ziglang-0.17.1-py3-none-win_amd64.whl",
        "69c3dfc3aff6a297ec4017aa904782c0e450eb988982d7f675d83edce27526fb",
    ),
    (
        "ziglang-0.17.1-py3-none-win_arm64.whl",
        "27a8da5f8eaa0e76ebbc7c2594130ed4646c1101ada2ce0aa86fe580c74154b9",
    ),
];

/// A pip requirements file that pins `ziglang` to [`ZIG_VERSION`] and its wheels' hashes.
fn requirements() -> String {
    let mut r = format!("ziglang=={ZIG_VERSION}");
    for (_, hash) in ZIG_WHEELS {
        r.push_str(&format!(" \\\n    --hash=sha256:{hash}"));
    }
    r.push('\n');
    r
}

/// Antweft's cache folder: `ANTWEFT_CACHE_DIR`, else the platform's user cache folder.
pub fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ANTWEFT_CACHE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    };
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("antweft")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Caches/antweft")
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".cache"))
            .join("antweft")
    }
}

/// Where a downloaded zig lives.
fn install_dir() -> PathBuf {
    cache_dir().join("zig").join(ZIG_VERSION)
}

/// The zig binary Antweft downloaded earlier, if it's there.
pub fn downloaded() -> Option<PathBuf> {
    let exe = install_dir()
        .join("ziglang")
        .join(if cfg!(windows) { "zig.exe" } else { "zig" });
    exe.is_file().then_some(exe)
}

/// Download zig with the target Python's pip. The caller has asked the user first.
pub fn download(py: &Python, log: Log) -> Result<PathBuf, BuildError> {
    let dir = install_dir();
    log(&format!(
        "Downloading zig {ZIG_VERSION} ({ZIG_DOWNLOAD}) into Antweft's cache..."
    ));
    let reqs = cache_dir()
        .join("zig")
        .join(format!("ziglang-{ZIG_VERSION}-hashes.txt"));
    std::fs::create_dir_all(reqs.parent().expect("has a parent"))
        .and_then(|()| std::fs::write(&reqs, requirements()))
        .map_err(|e| {
            BuildError::new(
                format!("couldn't write to Antweft's cache folder: {e}"),
                "installing zig",
                "check that your user cache folder is writable, or set ANTWEFT_CACHE_DIR",
            )
        })?;
    let out = Command::new(&py.executable)
        .args([
            "-m",
            "pip",
            "install",
            "--quiet",
            "--disable-pip-version-check",
            "--no-deps",
        ])
        .args([
            "--only-binary",
            ":all:",
            "--require-hashes",
            "--upgrade",
            "--target",
        ])
        .arg(&dir)
        .arg("-r")
        .arg(&reqs)
        .output()
        .map_err(|e| pip_missing(py, &e.to_string()))?;
    let _ = std::fs::remove_file(&reqs);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        if err.contains("No module named pip") {
            return Err(pip_missing(py, "pip isn't installed"));
        }
        if err.contains("DO NOT MATCH THE HASHES") {
            let mut e = BuildError::new(
                format!(
                    "the zig {ZIG_VERSION} download didn't match its published checksum, so nothing was installed"
                ),
                "installing zig",
                format!(
                    "run this again; if it fails the same way, the file is being changed on the way \
                     (a proxy or a package mirror), so install zig {ZIG_VERSION} from \
                     https://ziglang.org/download/ and set ANTWEFT_ZIG to its path"
                ),
            );
            e.details = Some(err);
            return Err(e);
        }
        let mut e = BuildError::new(
            format!("downloading zig {ZIG_VERSION} failed"),
            "installing zig",
            format!(
                "check the network connection and run this again, or install zig {ZIG_VERSION} yourself \
                 from https://ziglang.org/download/ and put it on PATH"
            ),
        );
        e.details = Some(err);
        return Err(e);
    }
    let exe = downloaded().ok_or_else(|| {
        BuildError::bug(
            "pip installed ziglang, but its zig binary isn't where expected",
            "installing zig",
            "",
        )
    })?;
    log(&format!("Installed zig {ZIG_VERSION}."));
    Ok(exe)
}

fn pip_missing(py: &Python, why: &str) -> BuildError {
    BuildError::new(
        format!("couldn't download zig: {why} for {}", py.describe()),
        "installing zig",
        format!(
            "install zig {ZIG_VERSION} yourself from https://ziglang.org/download/ and put it on PATH, \
             or set ANTWEFT_ZIG to its path"
        ),
    )
}

/// Marker for a zig whose Windows (mingw) C runtime is built and cached.
fn warm_marker(zig: &[String]) -> PathBuf {
    let tag: String = zig
        .join(" ")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let tag = &tag[tag.len().saturating_sub(60)..];
    cache_dir().join(format!("zig-mingw-ready-{tag}"))
}

/// Is zig's mingw C runtime already built (gnullvm path, R1b)?
pub fn mingw_ready(zig: &[String]) -> bool {
    warm_marker(zig).is_file()
}

/// Build zig's mingw C runtime once (about 70 s on a CI runner; R1b), by linking a tiny program
/// for the target. Later builds reuse zig's global cache.
pub fn warm_mingw(zig: &[String]) -> Result<(), BuildError> {
    let dir = cache_dir().join("warm");
    std::fs::create_dir_all(&dir).map_err(|e| {
        BuildError::new(
            format!("couldn't create Antweft's cache folder: {e}"),
            "warming zig",
            "check that your user cache folder is writable",
        )
    })?;
    let src = dir.join("warm.c");
    let _ = std::fs::write(&src, "int main(void) { return 0; }\n");
    let ok = Command::new(&zig[0])
        .args(&zig[1..])
        .args(["cc", "-target", "x86_64-windows-gnu", "-O2"])
        .arg(&src)
        .arg("-o")
        .arg(dir.join("warm.exe"))
        .output()
        .is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_dir_all(&dir);
    if !ok {
        return Err(BuildError::new(
            "zig couldn't build its Windows C runtime",
            "warming zig",
            "run `antweft doctor` again; if it keeps failing, run `antweft bug-report`",
        ));
    }
    let marker = warm_marker(zig);
    if let Some(d) = marker.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(marker, ZIG_VERSION);
    Ok(())
}

/// The size of a folder, in bytes (for `antweft clean`).
pub fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_hashes_match_the_zig_version() {
        for (file, hash) in ZIG_WHEELS {
            assert!(
                file.starts_with(&format!("ziglang-{ZIG_VERSION}-")),
                "{file} is for another version"
            );
            assert!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "{file}"
            );
        }
        let r = requirements();
        assert!(r.starts_with(&format!("ziglang=={ZIG_VERSION} \\\n")));
        assert_eq!(r.matches("--hash=sha256:").count(), ZIG_WHEELS.len());
    }
}
