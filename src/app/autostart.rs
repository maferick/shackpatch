//! "Start with Windows": one value under the current user's Run key.

use anyhow::Result;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("ShackPatch");

fn command() -> Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

/// True if Windows will start this very program. A copy elsewhere does not count.
pub fn is_on() -> bool {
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
    if read.is_err() {
        return false;
    }
    let text = String::from_utf16_lossy(&buf[..(bytes as usize / 2).saturating_sub(1)]);
    command().is_ok_and(|c| c.eq_ignore_ascii_case(&text))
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
