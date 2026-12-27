//! A pretend GitHub on this PC, to test updating. For a settings file with
//! `"test": { "update_feed": "http://127.0.0.1:8123" }` and the flag `--test`.
//!
//! ```text
//! cargo run --example feed -- 8123 0.3.0 path\to\shackpatch.exe [wrong | none] [slow]
//! ```
//!
//! It offers that program as version 0.3.0: with the right checksum, a wrong one, or none. `slow`
//! takes about six seconds. Instead of a file it can offer a program that does not work:
//!
//! * `junk`: not a program at all
//! * `broken`: tells its version, but then stops instead of opening a window
//! * `hangs`: the same, but it never does anything
//!
//! It prints every request it gets, with all that was sent along.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::Duration;

use sha2::{Digest, Sha256};

const BROKEN_SIZE: usize = 3 << 20;

fn main() -> anyhow::Result<()> {
    let me = std::env::current_exe()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if me.file_name().is_some_and(|n| n.to_string_lossy().starts_with("shackpatch")) {
        // This is the copy that somebody downloaded.
        let bytes = std::fs::read(&me)?;
        if args.first().is_some_and(|a| a == "--version") {
            let end = &bytes[bytes.len() - 32..];
            println!("shackpatch {}", String::from_utf8_lossy(&end[1..]).trim_end_matches('\0'));
            return Ok(());
        }
        if bytes[bytes.len() - 32] == b'h' {
            std::thread::sleep(Duration::from_secs(600));
        }
        std::process::exit(1);
    }

    let [port, version, program, how @ ..] = &args[..] else { anyhow::bail!("see the top of tools/feed.rs") };
    let bytes = match program.as_str() {
        "junk" => vec![7; BROKEN_SIZE],
        "broken" | "hangs" => {
            let mut b = std::fs::read(&me)?;
            b.resize(b.len().max(BROKEN_SIZE), 0);
            let mut end = [0; 32];
            end[0] = program.as_bytes()[0];
            end[1..=version.len()].copy_from_slice(version.as_bytes());
            b.extend(end);
            b
        }
        file => std::fs::read(file)?,
    };
    let has = |word: &str| how.iter().any(|h| h == word);
    let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let digest = match () {
        _ if has("none") => serde_json::Value::Null,
        _ if has("wrong") => format!("sha256:{}", "0".repeat(64)).into(),
        _ => format!("sha256:{sum}").into(),
    };
    let answer = serde_json::json!({
        "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "name": "Pretend",
        "assets": [{ "name": "shackpatch.exe", "state": "uploaded", "size": bytes.len(), "digest": digest }],
        "body": "A pretend release.",
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port.parse()?))?;
    println!("offers {version}, {} bytes", bytes.len());
    for (n, s) in listener.incoming().enumerate() {
        if let Err(e) = serve(s?, n + 1, &answer.to_string(), &bytes, port, has("slow")) {
            println!("  {e}");
        }
    }
    Ok(())
}

fn serve(mut s: TcpStream, n: usize, answer: &str, program: &[u8], port: &str, slow: bool) -> anyhow::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let asked: Vec<String> = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
    println!("request {n}: {}", asked.join(" | "));
    let path = asked.first().and_then(|l| l.split(' ').nth(1)).unwrap_or_default();
    let head = |status: &str, more: &str, size: usize| {
        format!("HTTP/1.1 {status}\r\n{more}Content-Length: {size}\r\nConnection: close\r\n\r\n")
    };
    if path == "/releases/latest" {
        s.write_all((head("200 OK", "", answer.len()) + answer).as_bytes())?;
    } else if path.starts_with("/releases/download/") {
        // Like the real one, this sends you on to another address.
        let to = format!("Location: http://127.0.0.1:{port}/storage/program?sig=a%2Bb\r\n");
        s.write_all(head("302 Found", &to, 0).as_bytes())?;
    } else if path.starts_with("/storage/") {
        s.write_all(head("200 OK", "", program.len()).as_bytes())?;
        for part in program.chunks(program.len() / 60 + 1) {
            s.write_all(part)?;
            if slow {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    } else {
        s.write_all(head("404 Not Found", "", 0).as_bytes())?;
    }
    Ok(())
}
