//! What a newer release is, where it may come from, and when to look. No network here: see
//! `app::update` for that.
//!
//! Nothing that GitHub sends is ever shown or opened. Of the answer only the version number, the
//! size and the checksum are used, and the addresses are made here from the version number.

use std::fmt;

use serde::Deserialize;

/// The page and the releases of the project.
pub const PROJECT: &str = "https://github.com/maferick/shackpatch";
const NEWEST: &str = "https://api.github.com/repos/maferick/shackpatch/releases/latest";
const PROGRAM: &str = "shackpatch.exe";

/// How much of an answer about releases to read at most.
pub const MAX_ANSWER: u64 = 1 << 20;
/// The program is about 18 MB. Anything far from that is something else.
const SIZES: std::ops::RangeInclusive<u64> = 1 << 20..=200 << 20;
const DAY_S: u64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// "0.10.0". Nothing else will do, so also no "0.3.0-beta".
    pub fn parse(s: &str) -> Option<Version> {
        let mut parts = s.split('.').map(|p| {
            let plain = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'));
            p.parse().ok().filter(|_| plain)
        });
        let v = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Version(v))
    }

    pub fn own() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("the version of this program")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// The newest release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// Why it cannot be installed by itself, if it cannot.
    pub program: Result<Program, Unfit>,
}

/// The file to download.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Program {
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unfit {
    NoProgram,
    NoChecksum,
    OddSize,
}

/// Reads GitHub's answer about the latest release. None if there is nothing to use in it.
pub fn read_answer(json: &[u8]) -> Option<Release> {
    #[derive(Deserialize)]
    struct Answer {
        tag_name: String,
        // Both must be there: without them this is not the answer we know.
        draft: bool,
        prerelease: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        digest: Option<String>,
    }
    let a: Answer = serde_json::from_slice(json).ok()?;
    if a.draft || a.prerelease {
        return None;
    }
    let version = Version::parse(a.tag_name.strip_prefix('v')?)?;
    let program = match a.assets.iter().find(|x| x.name == PROGRAM) {
        None => Err(Unfit::NoProgram),
        Some(x) if !SIZES.contains(&x.size) => Err(Unfit::OddSize),
        Some(x) => match x.digest.as_deref().and_then(|d| from_hex(d.strip_prefix("sha256:")?)) {
            Some(sha256) => Ok(Program { size: x.size, sha256 }),
            None => Err(Unfit::NoChecksum),
        },
    };
    Some(Release { version, program })
}

fn from_hex(s: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Where releases come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Feed {
    GitHub,
    /// A test run asks a pretend GitHub on this PC, at this port.
    Pretend(u16),
}

/// An address that may be asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Feed {
    /// From the test section: only this PC itself will do.
    pub fn pretend(url: &str) -> Option<Feed> {
        let port = url.strip_prefix("http://127.0.0.1:")?;
        port.bytes().all(|b| b.is_ascii_digit()).then(|| port.parse().ok().map(Feed::Pretend))?
    }

    pub fn newest(&self) -> String {
        match self {
            Feed::GitHub => NEWEST.into(),
            Feed::Pretend(port) => format!("http://127.0.0.1:{port}/releases/latest"),
        }
    }

    pub fn program(&self, v: Version) -> String {
        match self {
            Feed::GitHub => format!("{PROJECT}/releases/download/v{v}/{PROGRAM}"),
            Feed::Pretend(port) => format!("http://127.0.0.1:{port}/releases/download/v{v}/{PROGRAM}"),
        }
    }

    /// Takes an address apart if it is one we may go to, also after a redirect: HTTPS, and a host
    /// of GitHub. A pretend feed may only point to itself.
    pub fn allowed(&self, url: &str) -> Option<Address> {
        if url.len() > 8000 || !url.bytes().all(|b| b.is_ascii_graphic()) || url.contains('\\') {
            return None;
        }
        let (scheme, rest) = url.split_once("://")?;
        let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(cut);
        let path = path.split('#').next().filter(|p| p.starts_with('/'))?.to_string();
        let place = place.to_ascii_lowercase();
        if let Feed::Pretend(port) = self {
            let same = scheme.eq_ignore_ascii_case("http") && place == format!("127.0.0.1:{port}");
            return same.then(|| Address { https: false, host: "127.0.0.1".into(), port: *port, path });
        }
        let host = place.strip_suffix(":443").unwrap_or(&place);
        let plain = host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        let theirs = ["github.com", "githubusercontent.com"]
            .iter()
            .any(|d| host == *d || host.strip_suffix(d).is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')));
        let good = scheme.eq_ignore_ascii_case("https") && plain && theirs;
        good.then(|| Address { https: true, host: host.into(), port: 443, path })
    }
}

/// The page that tells what is new.
pub fn page(v: Version) -> String {
    format!("{PROJECT}/releases/tag/v{v}")
}

/// Whether it is time to look again. Both in seconds since 1970. A last time in the future comes
/// from a clock that was wrong.
pub fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|t| t > now || now - t >= DAY_S)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real answer of api.github.com about this project, shortened and with other numbers.
    const REAL: &str = r#"{
      "url": "https://api.github.com/repos/maferick/shackpatch/releases/498901376",
      "html_url": "https://github.com/maferick/shackpatch/releases/tag/v0.10.0",
      "id": 498901376, "author": {"login": "maferick", "type": "User", "site_admin": false},
      "tag_name": "v0.10.0", "target_commitish": "main", "name": "ShackPatch 0.10.0",
      "draft": false, "immutable": false, "prerelease": false,
      "created_at": "2026-12-26T21:57:05Z", "published_at": "2026-12-26T21:57:31Z",
      "assets": [
        {"id": 1, "name": "SHA256SUMS.txt", "label": "", "content_type": "text/plain", "state": "uploaded",
         "size": 81, "digest": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
         "browser_download_url": "https://github.com/maferick/shackpatch/releases/download/v0.10.0/SHA256SUMS.txt"},
        {"id": 948835252, "name": "shackpatch.exe", "label": "", "content_type": "application/x-msdownload",
         "state": "uploaded", "size": 17875456,
         "digest": "sha256:0cbaa6ed00cd3c30b32ab567a57ee6f3373befd659db9149a76c1d7758494b11",
         "download_count": 3,
         "browser_download_url": "https://github.com/maferick/shackpatch/releases/download/v0.10.0/shackpatch.exe"}],
      "body": "An early test version.\n\n**What it does**"}"#;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_are_numbers() {
        assert!(v("0.10.0") > v("0.9.0") && v("1.0.0") > v("0.99.99") && v("0.2.1") > v("0.2.0"));
        assert!(v("0.2.0") <= v("0.2.0"));
        assert_eq!(v("0.10.0").to_string(), "0.10.0");
        for junk in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-beta", "1.2.x", "1..3", "+1.2.3", " 1.2.3", "01.2.3", "1.2.99999999999"] {
            assert_eq!(Version::parse(junk), None, "{junk}");
        }
        Version::own();
    }

    #[test]
    fn a_real_answer() {
        let r = read_answer(REAL.as_bytes()).unwrap();
        assert_eq!(r.version, v("0.10.0"));
        let p = r.program.unwrap();
        assert_eq!((p.size, p.sha256[0], p.sha256[31]), (17_875_456, 0x0c, 0x11));
    }

    #[test]
    fn answers_that_do_not_count() {
        let changed = |from: &str, to: &str| {
            assert!(REAL.contains(from));
            read_answer(REAL.replace(from, to).as_bytes())
        };
        assert_eq!(changed(r#""draft": false"#, r#""draft": true"#), None);
        assert_eq!(changed(r#""prerelease": false"#, r#""prerelease": true"#), None);
        assert_eq!(changed(r#""prerelease": false,"#, ""), None);
        assert_eq!(changed(r#""tag_name": "v0.10.0""#, r#""tag_name": "nightly""#), None);
        let not_found = r#"{"message":"Not Found","documentation_url":"https://docs.github.com","status":"404"}"#;
        for junk in [&b""[..], b"[]", b"null", b"<html>", b"\xff\xfe", not_found.as_bytes(), &REAL.as_bytes()[..900]] {
            assert_eq!(read_answer(junk), None);
        }
    }

    #[test]
    fn programs_that_cannot_be_checked() {
        let digest = r#""digest": "sha256:0cbaa6ed00cd3c30b32ab567a57ee6f3373befd659db9149a76c1d7758494b11""#;
        let program = |from: &str, to: &str| {
            assert!(REAL.contains(from));
            read_answer(REAL.replace(from, to).as_bytes()).unwrap().program.unwrap_err()
        };
        for bad in ["\"digest\": null", "\"other\": 1", "\"digest\": \"sha256:0cba\"", "\"digest\": \"md5:0cbaa6ed00cd3c30b32ab567a57ee6f3\""] {
            assert_eq!(program(digest, bad), Unfit::NoChecksum);
        }
        assert_eq!(program("\"size\": 17875456", "\"size\": 12"), Unfit::OddSize);
        assert_eq!(program("\"size\": 17875456", "\"size\": 99999999999"), Unfit::OddSize);
        assert_eq!(program("\"name\": \"shackpatch.exe\"", "\"name\": \"other.exe\""), Unfit::NoProgram);
    }

    #[test]
    fn only_github_over_https() {
        let g = Feed::GitHub;
        for good in [
            g.newest(),
            g.program(v("0.3.0")),
            "https://release-assets.githubusercontent.com/github-production-release-asset/1?sp=r&sig=a%2Bb".into(),
            "HTTPS://GitHub.com:443/a".into(),
        ] {
            assert!(g.allowed(&good).is_some_and(|a| a.https && a.port == 443), "{good}");
        }
        let a = g.allowed("https://github.com/a/b?c=d#e").unwrap();
        assert_eq!((a.host.as_str(), a.path.as_str()), ("github.com", "/a/b?c=d"));
        for bad in [
            "http://github.com/a",
            "https://github.com:8443/a",
            "https://github.com.evil.org/a",
            "https://evilgithub.com/a",
            "https://.github.com/a",
            "https://github.io/a",
            "https://github.com@evil.org/a",
            "https://evil.org/github.com/",
            "https://evil.org?github.com/",
            "https://evil.org\\.github.com/a",
            "https://github.com",
            "//github.com/a",
            "/a/b",
            "ftp://github.com/a",
            "https://github.com/a b",
            "http://127.0.0.1:8000/a",
            "",
        ] {
            assert_eq!(g.allowed(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_pretend_feed_is_only_this_pc() {
        let p = Feed::pretend("http://127.0.0.1:8123").unwrap();
        assert!(p.allowed(&p.newest()).is_some_and(|a| !a.https && a.port == 8123));
        assert!(p.allowed(&p.program(v("0.3.0"))).is_some());
        for bad in ["http://127.0.0.1:8124/a", "http://10.0.0.1:8123/a", "https://github.com/a", "http://127.0.0.1:8123@evil.org/a"] {
            assert_eq!(p.allowed(bad), None);
        }
        for bad in ["http://10.0.0.1:8123", "http://127.0.0.1", "http://127.0.0.1:8123@evil.org", "https://github.com", "http://127.0.0.1:99999", "http://127.0.0.1:"] {
            assert_eq!(Feed::pretend(bad), None);
        }
    }

    #[test]
    fn once_a_day() {
        let now = 1_800_000_000;
        assert!(due(None, now));
        assert!(!due(Some(now), now) && !due(Some(now - DAY_S + 1), now));
        assert!(due(Some(now - DAY_S), now) && due(Some(0), now));
        // The clock was wrong when it was written down.
        assert!(due(Some(now + 10), now));
    }
}
