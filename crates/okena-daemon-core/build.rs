//! Embeds the commit this build is made from as `OKENA_SOURCE_COMMIT`, so a
//! join over SSH can build the same commit on the box, or keep an install of
//! it (`src/machines/`). CI's `OKENA_BUILD_SHA` wins; otherwise `git
//! rev-parse HEAD`; outside a checkout it is empty and a join builds the
//! repository's default branch.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn main() {
    println!("cargo:rerun-if-env-changed=OKENA_BUILD_SHA");
    let commit = std::env::var("OKENA_BUILD_SHA")
        .ok()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_default();
    println!("cargo:rustc-env=OKENA_SOURCE_COMMIT={commit}");

    // Rebuild when HEAD moves: the worktree's own HEAD, and the ref it
    // points at, which lives in the common directory.
    if let Some(git_dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        let git_dir = PathBuf::from(git_dir);
        println!("cargo:rerun-if-changed={}", git_dir.join("HEAD").display());
        let common = git(&["rev-parse", "--git-common-dir"])
            .map(PathBuf::from)
            .map(|p| {
                if p.is_absolute() {
                    p
                } else {
                    Path::new(".").join(p)
                }
            })
            .unwrap_or_else(|| git_dir.clone());
        println!(
            "cargo:rerun-if-changed={}",
            common.join("packed-refs").display()
        );
        if let Some(head_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={}", common.join(head_ref).display());
        }
    }
}
