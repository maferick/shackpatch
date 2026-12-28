//! Keeps the station key in the settings file in a form that only this Windows user on this PC can
//! open, with Windows' own data protection (DPAPI).

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::{Zeroize, Zeroizing};

/// Mixed in, so that a protected key cannot be mistaken for some other program's secret.
const PURPOSE: &[u8] = b"ShackPatch station key";

fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr().cast_mut() }
}

/// Copies what Windows allocated, wipes it and gives it back.
fn take(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    // SAFETY: Windows filled `out` with a buffer of that size, which is ours to free.
    unsafe {
        let there = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(there.to_vec());
        there.zeroize();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        copy
    }
}

/// The protected form, as hexadecimal text.
pub fn protect(secret: &[u8]) -> Result<String> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the blobs point to live buffers of the given sizes, which Windows only reads.
    unsafe {
        CryptProtectData(&blob(secret), None, Some(&blob(PURPOSE)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .context("Windows cannot protect the station key")?;
    }
    Ok(take(out).iter().map(|b| format!("{b:02x}")).collect())
}

pub fn unprotect(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(text.is_ascii() && text.len().is_multiple_of(2), "the station key is damaged");
    let bytes: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
        .collect::<Result<_, _>>()
        .context("the station key is damaged")?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    unsafe {
        CryptUnprotectData(&blob(&bytes), None, Some(&blob(PURPOSE)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .context("Windows cannot open the station key")?;
    }
    Ok(take(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_protected_form_opens_again() {
        let key = [0xA7; 32];
        let text = protect(&key).unwrap();
        assert!(!text.contains("a7a7a7a7"));
        assert_eq!(*unprotect(&text).unwrap(), key);
        assert!(unprotect(&text[2..]).is_err() && unprotect("").is_err() && unprotect("zz").is_err());
        let mut other = text.into_bytes();
        let last = other.len() - 1;
        other[last] = if other[last] == b'0' { b'1' } else { b'0' };
        assert!(unprotect(std::str::from_utf8(&other).unwrap()).is_err());
    }
}
