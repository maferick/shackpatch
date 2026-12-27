//! "Start with Windows": one value under the current user's Run key.

use anyhow::Result;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("ShackPatch");

/// Start as an icon by the clock, without the window. An argument of the program.
pub const IN_TRAY: &str = "--in-tray";

fn command() -> Result<String> {
    Ok(format!("{} {IN_TRAY}", command_before_0_6()?))
}

/// Older versions had no icon by the clock.
fn command_before_0_6() -> Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

/// True if Windows will start this very program. A copy elsewhere does not count.
pub fn is_on() -> bool {
    current().is_some_and(|text| ours(&text))
}

fn ours(text: &str) -> bool {
    is_old(text) || command().is_ok_and(|c| c.eq_ignore_ascii_case(text))
}

fn is_old(text: &str) -> bool {
    command_before_0_6().is_ok_and(|c| c.eq_ignore_ascii_case(text))
}

/// If an older version of this program was told to start with Windows, that now goes to the clock.
pub fn renew() {
    if current().is_some_and(|text| is_old(&text)) {
        let _ = set(true);
    }
}

fn current() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    read.is_ok().then(|| String::from_utf16_lossy(&buf[..(bytes as usize / 2).saturating_sub(1)]))
}

pub fn set(on: bool) -> Result<()> {
    unsafe {
        if on {
            let text = HSTRING::from(command()?);
            let bytes = (text.len() as u32 + 1) * 2;
            RegSetKeyValueW(HKEY_CURRENT_USER, KEY, VALUE, REG_SZ.0, Some(text.as_ptr().cast()), bytes)
                .ok()?;
        } else {
            let gone = RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, VALUE);
            if gone != ERROR_FILE_NOT_FOUND {
                gone.ok()?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_form_of_older_versions_is_renewed() {
        let (old, new) = (command_before_0_6().unwrap(), command().unwrap());
        assert!(new.ends_with("\" --in-tray"));
        assert!(ours(&old) && ours(&new) && ours(&old.to_uppercase()));
        assert!(is_old(&old) && !is_old(&new));
        // Somebody else's, or changed by hand.
        assert!(!ours(r#""C:\elsewhere\shackpatch.exe""#) && !ours(&format!("{old} --opengl")));
    }
}
