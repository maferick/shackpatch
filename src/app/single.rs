//! One settings file, one running program. A second start shows the window of the first.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::HSTRING;

use super::tray;

/// How long the running program may take to answer, or to finish closing.
const PATIENCE: Duration = Duration::from_secs(15);

/// Held as long as this program uses the settings file. Windows lets go of it when a program ends
/// in any other way.
pub struct Claim(HANDLE);

impl Drop for Claim {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Stands for a settings file, however its path is written.
pub fn key(settings: &Path) -> String {
    let folder = settings.parent().and_then(|p| p.canonicalize().ok());
    let full = match (folder, settings.file_name()) {
        (Some(p), Some(f)) => p.join(f),
        _ => settings.into(),
    };
    let sum = Sha256::digest(full.to_string_lossy().to_lowercase());
    sum[..12].iter().map(|b| format!("{b:02x}")).collect()
}

fn try_claim(key: &str) -> Option<Claim> {
    unsafe {
        // Refused if the other one runs as administrator.
        let mutex = CreateMutexW(None, false, &HSTRING::from(format!("Local\\ShackPatch-{key}"))).ok()?;
        match WaitForSingleObject(mutex, 0) {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Claim(mutex)),
            _ => {
                let _ = CloseHandle(mutex);
                None
            }
        }
    }
}

/// None if another program uses these settings. That one has then shown its window, if `show`.
pub fn claim(key: &str, show: bool) -> Result<Option<Claim>> {
    let start = Instant::now();
    loop {
        if let Some(c) = try_claim(key) {
            return Ok(Some(c));
        }
        if !show || tray::knock(key) {
            return Ok(None);
        }
        // It is still starting, or about to end.
        if start.elapsed() > PATIENCE {
            bail!("ShackPatch is already running, but it does not answer. Restarting the PC helps.");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// For a program that takes the place of one that is ending. That one shows no window any more.
pub fn claim_next(key: &str) -> Result<Option<Claim>> {
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        if let Some(c) = try_claim(key) {
            return Ok(Some(c));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    claim(key, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_one_claim() {
        let dir = std::env::temp_dir();
        let name = format!("shackpatch-{:x}.json", super::super::config::random());
        let (a, b) = (key(&dir.join(&name)), key(&dir.join("other").join("..").join(name.to_uppercase())));
        assert_ne!(a, key(&dir.join("another.json")));
        assert_eq!(a, key(&dir.join(name.to_uppercase())));
        // A folder that does not exist cannot be looked up. That is no reason to stop.
        assert!(!b.is_empty());
        let first = claim(&a, false).unwrap();
        assert!(first.is_some());
        let elsewhere = |k: String| std::thread::spawn(move || claim(&k, false).unwrap().is_some()).join().unwrap();
        assert!(!elsewhere(a.clone()));
        assert!(elsewhere(key(&dir.join("another.json"))));
        drop(first);
        assert!(elsewhere(a));
    }
}
