//! Stamps the build (T19): `HIVED_GIT_COMMIT` (short commit, `-dirty` when hived's files differ
//! from it, `unknown` outside a git checkout) and `HIVED_BUILT` (Unix seconds). A newer build
//! takes the dashboard port over from an older one: src/upgrade.rs.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn main() {
    // Rerun when hived's own files change (a new build) or the checkout moves to another commit.
    for p in [
        "src",
        "assets",
        "migrations",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
    ] {
        println!("cargo:rerun-if-changed={p}");
    }
    for p in ["HEAD", "packed-refs"] {
        if let Some(path) = git(&["rev-parse", "--git-path", p]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    // Only a loose ref file that exists: watching a missing one (packed by `git gc`) would rerun
    // this on every build, and every build would count as newer.
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &r])
        && std::path::Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
    }

    let commit = match git(&["rev-parse", "--short=10", "HEAD"]) {
        Some(c) => {
            // Untracked files count: a new, unadded source file makes the build dirty.
            let clean = Command::new("git")
                .args(["status", "--porcelain", "--", "."])
                .output()
                .is_ok_and(|o| o.status.success() && o.stdout.is_empty());
            if clean { c } else { format!("{c}-dirty") }
        }
        None => "unknown".to_string(),
    };
    let built = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=HIVED_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=HIVED_BUILT={built}");
}
