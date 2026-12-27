//! Fetches one file with Windows' own HTTP. So Windows checks the certificate, with its own list of
//! trusted ones, and uses the PC's proxy settings.
//!
//! Sends the name and version of the program, and nothing else.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use shackpatch::release::{Address, Feed};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

const MAX_REDIRECTS: usize = 5;
const WAIT_MS: i32 = 15_000;

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Handle> {
        ensure!(!h.is_null(), windows::core::Error::from_thread());
        Ok(Handle(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Gives what is at `url` to `take`, piece by piece, and returns the status code. Follows
/// redirects only to where `feed` allows. More than `max` bytes, or longer than `limit`, is an
/// error.
pub fn get(feed: &Feed, url: &str, max: u64, limit: Duration, mut take: impl FnMut(&[u8]) -> Result<()>) -> Result<u32> {
    let end = Instant::now() + limit;
    let agent = HSTRING::from(concat!("ShackPatch/", env!("CARGO_PKG_VERSION")));
    let proxy = if *feed == Feed::GitHub { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY } else { WINHTTP_ACCESS_TYPE_NO_PROXY };
    let session = Handle::new(unsafe { WinHttpOpen(&agent, proxy, PCWSTR::null(), PCWSTR::null(), 0) })?;
    unsafe { WinHttpSetTimeouts(session.0, WAIT_MS, WAIT_MS, WAIT_MS, WAIT_MS)? };
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let to = feed.allowed(&url).context("an address that is not GitHub's")?;
        let connection = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(&to.host), to.port, 0) })?;
        let request = ask(&connection, &to)?;
        let status = status(&request)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            url = location(&request)?;
            continue;
        }
        let (mut buf, mut sum) = (vec![0u8; 64 * 1024], 0);
        loop {
            ensure!(Instant::now() < end, "it took too long");
            let mut n = 0;
            unsafe { WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n)? };
            if n == 0 {
                return Ok(status);
            }
            sum += u64::from(n);
            ensure!(sum <= max, "too much data");
            take(&buf[..n as usize])?;
        }
    }
    bail!("too many redirects")
}

fn ask(connection: &Handle, to: &Address) -> Result<Handle> {
    let flags = if to.https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
    let path = HSTRING::from(&to.path);
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(connection.0, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags)
    })?;
    let set = |option, value: u32| unsafe { WinHttpSetOption(Some(request.0), option, Some(&value.to_ne_bytes())) };
    // We follow redirects ourselves, to check each address first.
    set(WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER)?;
    // Without this Windows might offer the user's sign-in, or keep a cookie.
    set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION)?;
    unsafe {
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
    }
    Ok(request)
}

fn status(request: &Handle) -> Result<u32> {
    let (mut code, mut size) = (0u32, 4);
    let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    let to = Some((&raw mut code).cast());
    unsafe { WinHttpQueryHeaders(request.0, what, PCWSTR::null(), to, &mut size, std::ptr::null_mut())? };
    Ok(code)
}

fn location(request: &Handle) -> Result<String> {
    let mut text = vec![0u16; 8192];
    let mut size = size_of_val(&text[..]) as u32;
    let to = Some(text.as_mut_ptr().cast());
    unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_LOCATION, PCWSTR::null(), to, &mut size, std::ptr::null_mut())? };
    Ok(String::from_utf16_lossy(&text[..size as usize / 2]))
}

#[cfg(test)]
mod tests {
    use shackpatch::release::{MAX_ANSWER, PROJECT};

    use super::*;

    /// Asks the real GitHub, so only by hand: cargo test real_github -- --ignored
    #[test]
    #[ignore]
    fn real_github() {
        let g = Feed::GitHub;
        let minute = Duration::from_secs(60);
        let code = get(&g, &g.newest(), MAX_ANSWER, minute, |_| Ok(())).unwrap();
        assert!(matches!(code, 200 | 404), "{code}");
        // The program of a release sits behind a redirect to another host.
        let url = format!("{PROJECT}/releases/download/v0.1.0/shackpatch.exe");
        let mut sum = 0;
        let code = get(&g, &url, 200 << 20, minute, |b| {
            sum += b.len();
            Ok(())
        });
        assert_eq!((code.unwrap(), sum), (200, 17_875_456));
        assert!(get(&g, &url, 1000, minute, |_| Ok(())).is_err());
    }
}
