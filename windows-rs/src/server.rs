//! Explicit opt-in local OpenAI-compatible WAV endpoint. No keys, proxies or CORS.
use crate::{disk_audio::WavChunks, engine::Engine};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    time::Duration,
};
const LIMIT: usize = 8 * 1024 * 1024;
const HEAD_LIMIT: usize = 16 * 1024;

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        Some(0)
    } else {
        data.windows(needle.len()).position(|v| v == needle)
    }
}
fn parse_multipart(body: &[u8], boundary: &str, default_lang: &str) -> Result<(Vec<u8>, String)> {
    ensure!(
        (1..=70).contains(&boundary.len())
            && boundary
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"'()+_,-./:=?".contains(&c)),
        "invalid multipart boundary"
    );
    let mark = format!("--{boundary}").into_bytes();
    let next = format!("\r\n--{boundary}").into_bytes();
    ensure!(body.starts_with(&mark), "missing first boundary");
    let mut pos = mark.len();
    let mut wav = None;
    let mut lang = default_lang.to_owned();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..10 {
        if body.get(pos..pos + 2) == Some(b"--") {
            ensure!(
                body.len() == pos + 2 || body.get(pos + 2..) == Some(b"\r\n"),
                "multipart epilogue not allowed"
            );
            return Ok((wav.context("missing file part")?, lang));
        }
        ensure!(body.get(pos..pos + 2) == Some(b"\r\n"), "bad delimiter");
        pos += 2;
        let h = find(&body[pos..], b"\r\n\r\n").context("missing part headers")?;
        ensure!(h <= 4096, "part header too large");
        let heads = std::str::from_utf8(&body[pos..pos + h])?;
        let disp = heads
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-disposition"))
            .context("missing disposition")?
            .1;
        let mut attrs = disp.split(';').map(str::trim);
        ensure!(attrs.next() == Some("form-data"), "invalid disposition");
        let name = attrs
            .find_map(|x| x.strip_prefix("name=\"").and_then(|x| x.strip_suffix('"')))
            .context("missing name")?;
        ensure!(seen.insert(name.to_owned()), "duplicate field");
        pos += h + 4;
        let n = find(&body[pos..], &next).context("missing next boundary")?;
        let span = &body[pos..pos + n];
        match name {
            "file" => {
                ensure!(
                    span.len() >= 44 && span.starts_with(b"RIFF"),
                    "expected WAV"
                );
                wav = Some(span.to_vec());
            }
            "language" => {
                let l = std::str::from_utf8(span)?;
                ensure!(["ru", "en", "uk"].contains(&l), "unsupported language");
                lang = l.to_owned();
            }
            "model" => {
                ensure!(!span.is_empty() && span.len() <= 128, "invalid model");
            }
            "response_format" => {
                ensure!(span == b"json", "only json supported");
            }
            _ => bail!("unsupported field"),
        }
        pos += n + next.len();
    }
    bail!("too many multipart fields")
}

fn line(r: &mut impl BufRead, remain: &mut usize) -> Result<String> {
    ensure!(*remain > 0, "header limit");
    let mut b = Vec::new();
    let n = (&mut *r).take(*remain as u64).read_until(b'\n', &mut b)?;
    *remain -= n;
    ensure!(n > 0 && b.ends_with(b"\r\n"), "invalid HTTP header");
    b.truncate(n - 2);
    Ok(String::from_utf8(b)?)
}
enum Request {
    Health,
    Post(Vec<u8>, String),
}
fn request(r: &mut impl BufRead) -> Result<Request> {
    let mut left = HEAD_LIMIT;
    let req = line(r, &mut left)?;
    let mut map = std::collections::HashMap::new();
    loop {
        let l = line(r, &mut left)?;
        if l.is_empty() {
            break;
        }
        let (k, v) = l.split_once(':').context("invalid header")?;
        ensure!(
            !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "bad header name"
        );
        ensure!(
            map.insert(k.to_ascii_lowercase(), v.trim().to_owned())
                .is_none(),
            "repeated header"
        );
    }
    ensure!(
        !map.contains_key("origin")
            && !map.contains_key("sec-fetch-site")
            && !map.contains_key("transfer-encoding")
            && !map.contains_key("expect"),
        "unsupported browser/HTTP request"
    );
    ensure!(
        matches!(
            map.get("host").map(String::as_str),
            Some("127.0.0.1:19002" | "127.0.0.1" | "localhost:19002" | "localhost")
        ),
        "invalid host"
    );
    if req == "GET /health HTTP/1.1" {
        return Ok(Request::Health);
    }
    ensure!(
        req == "POST /v1/audio/transcriptions HTTP/1.1",
        "unknown path/method"
    );
    let n = map
        .get("content-length")
        .context("Content-Length required")?
        .parse::<usize>()?;
    ensure!((1..=LIMIT).contains(&n), "request too large");
    let ct = map.get("content-type").context("Content-Type required")?;
    let mut fields = ct.split(';').map(str::trim);
    ensure!(
        fields.next() == Some("multipart/form-data"),
        "expected multipart/form-data"
    );
    let boundary = fields
        .find_map(|x| x.strip_prefix("boundary="))
        .context("boundary required")?
        .trim_matches('"')
        .to_owned();
    let mut body = vec![0; n];
    r.read_exact(&mut body)?;
    Ok(Request::Post(body, boundary))
}
fn reply(s: &mut TcpStream, code: &str, value: serde_json::Value) -> Result<()> {
    let body = serde_json::to_vec(&value)?;
    write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    )?;
    s.write_all(&body)?;
    Ok(())
}
pub fn serve(models: &Path, threads: usize, default_lang: &str) -> Result<()> {
    let l = TcpListener::bind("127.0.0.1:19002")?;
    let engine = Engine::load(models, threads)?;
    eprintln!("TinyASR: http://127.0.0.1:19002");
    for incoming in l.incoming() {
        let mut s = incoming?;
        if !s.peer_addr()?.ip().is_loopback() {
            continue;
        }
        s.set_read_timeout(Some(Duration::from_secs(8)))?;
        s.set_write_timeout(Some(Duration::from_secs(8)))?;
        let req = request(&mut BufReader::new(&mut s));
        let result = match req {
            Ok(Request::Health) => {
                reply(&mut s, "200 OK", json!({"status":"ok","model":"tinyasr"}))
            }
            Ok(Request::Post(body, boundary)) => {
                let text = (|| -> Result<String> {
                    let (wav, lang) = parse_multipart(&body, &boundary, default_lang)?;
                    let mut temp = tempfile::NamedTempFile::new()?;
                    temp.write_all(&wav)?;
                    temp.flush()?;
                    let mut text = Vec::new();
                    for c in WavChunks::open(temp.path(), 15)? {
                        let s = engine.recognize(&c?, &lang)?;
                        if !s.is_empty() {
                            text.push(s)
                        }
                    }
                    Ok(text.join(" "))
                })();
                match text {
                    Ok(t) => reply(&mut s, "200 OK", json!({"text":t})),
                    Err(_) => reply(
                        &mut s,
                        "400 Bad Request",
                        json!({"error":{"message":"Invalid WAV/multipart or recognition failed"}}),
                    ),
                }
            }
            Err(_) => reply(
                &mut s,
                "400 Bad Request",
                json!({"error":{"message":"Invalid HTTP request"}}),
            ),
        };
        let _ = result; // client disconnects never kill listener; no request logs.
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn multipart() {
        let mut b=b"--x\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nru\r\n--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n".to_vec();
        let wav = crate::core::wav(&[0.0; 160]);
        b.extend_from_slice(&wav);
        b.extend_from_slice(b"\r\n--x--\r\n");
        assert_eq!(parse_multipart(&b, "x", "en").unwrap(), (wav, "ru".into()));
        assert!(parse_multipart(&b[..b.len() - 4], "x", "ru").is_err());
    }
    #[test]
    fn rejects_browser_and_limits() {
        for req in [
            "GET /health HTTP/1.1\r\nHost: evil.test\r\n\r\n",
            "GET /health HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.test\r\n\r\n",
            "POST /v1/audio/transcriptions HTTP/1.1\r\nHost: localhost\r\nContent-Length: 8388609\r\n\r\n",
        ] {
            assert!(request(&mut Cursor::new(req)).is_err());
        }
        assert!(matches!(
            request(&mut Cursor::new(
                "GET /health HTTP/1.1\r\nHost: 127.0.0.1:19002\r\n\r\n"
            ))
            .unwrap(),
            Request::Health
        ));
    }
}
