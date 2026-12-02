//! Embeds the git commit and the target platform in `antweft --version`, so every bug report
//! says exactly which build it came from.

use std::process::Command;

fn main() {
    let hash = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown commit".to_string());
    println!("cargo:rustc-env=ANTWEFT_GIT_HASH={hash}");
    println!(
        "cargo:rustc-env=ANTWEFT_TARGET={}",
        std::env::var("TARGET").unwrap_or_default()
    );
    // Rebuild when the commit changes.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
}
