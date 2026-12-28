use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

/// The commit this is built from, with a "+" if files were changed since.
fn commit() -> String {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    let hash = |s: String| s.get(..7).filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit())).map(String::from);
    if let Some(sha) = std::env::var("GITHUB_SHA").ok().and_then(hash) {
        return sha;
    }
    // Only this project's own repository, not one that it happens to lie in.
    if !std::path::Path::new(".git").exists() {
        return "unknown".into();
    }
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs/heads");
    let changed = git(&["status", "--porcelain"]).is_none_or(|s| !s.is_empty());
    match git(&["rev-parse", "HEAD"]).and_then(hash) {
        Some(sha) => sha + if changed { "+" } else { "" },
        None => "unknown".into(),
    }
}

/// Today in UTC, or the day that SOURCE_DATE_EPOCH says, as 2026-12-31.
fn date() -> String {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let given = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.parse::<u64>().ok());
    let seconds = given.unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
    let (mut days, mut year) = (seconds / 86_400, 1970);
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let mut month = 1;
    for length in [31, 28 + u64::from(leap(year)), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    format!("{year}-{month:02}-{:02}", days + 1)
}

fn main() {
    // These also decide when the date is looked at again.
    for f in ["shackpatch.manifest", "src", "assets", "Cargo.toml", "Cargo.lock", "THIRD-PARTY-NOTICES.md"] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rustc-env=SHACKPATCH_COMMIT={}", commit());
    println!("cargo:rustc-env=SHACKPATCH_DATE={}", date());
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // Otherwise the program names the folder its debug file was made in.
    println!("cargo:rustc-link-arg-bins=/PDBALTPATH:shackpatch.pdb");
    // The libraries it needs come from Windows' own folder. Otherwise one with the same name next to
    // the program, in Downloads for example, would go first.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\shackpatch.manifest");
}
