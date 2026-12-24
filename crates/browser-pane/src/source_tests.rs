//! A GitHub release as the engine's source, end to end against a loopback server that answers
//! the way GitHub does: the release's asset URLs redirect (302) to signed object URLs on another
//! path, and the object server honours `Range`. No test here reaches the internet.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::*;
use crate::download::{Body, Pace};

const TAG: &str = "browser-engine-156.0.26.1";

/// What the server saw: each request's path and its `Range` header.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// A release on a loopback server: `index.json` and the zip beside it, each behind a redirect.
struct Release {
    base: String,
    zip: Vec<u8>,
    sha256: String,
    seen: Seen,
}

impl Release {
    fn index_url(&self) -> String {
        format!("{}/ChloeVPin/Molly-releases/releases/download/{TAG}/index.json", self.base)
    }
}

fn zip_name() -> String {
    format!("Molly-Browser-Engine-156.0.26.{}-{TARGET}.zip", crate::installer::ENGINE_REVISION)
}

fn serve() -> Release {
    let zip: Vec<u8> = (0..700_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let sha256 = format!("{:x}", Sha256::digest(&zip));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let index = format!(
        r#"{{"release":{{"version":"156.0.26-{rev}","targets":{{"{TARGET}":{{"url":"{name}","size":{size},"sha256":"{sha256}"}}}}}}}}"#,
        rev = crate::installer::ENGINE_REVISION,
        name = zip_name(),
        size = zip.len(),
    );
    let seen: Seen = Arc::default();
    let (body, log, origin) = (zip.clone(), seen.clone(), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (body, index, log, origin) = (body.clone(), index.clone(), log.clone(), origin.clone());
            std::thread::spawn(move || answer(stream, &origin, &index, &body, &log));
        }
    });
    Release { base, zip, sha256, seen }
}

fn answer(mut stream: TcpStream, origin: &str, index: &str, zip: &[u8], seen: &Seen) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_owned());
        }
    }
    seen.lock().unwrap().push((path.clone(), range.clone()));
    let release = format!("/ChloeVPin/Molly-releases/releases/download/{TAG}/");
    let reply = |stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]| {
        let head = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(head.as_bytes()).ok();
        stream.write_all(body).ok();
    };
    match path.strip_prefix(&release) {
        // GitHub's asset URLs answer with a redirect to a signed, short-lived object URL.
        Some("index.json") => {
            reply(&mut stream, "302 Found", &format!("Location: {origin}/objects/index?sig=a%2Fb&expires=1\r\n"), b"");
            return;
        }
        Some(name) if name == zip_name() => {
            reply(&mut stream, "302 Found", &format!("Location: {origin}/objects/zip?sig=c%2Fd&expires=1\r\n"), b"");
            return;
        }
        _ => {}
    }
    match path.split('?').next() {
        Some("/objects/index") => reply(&mut stream, "200 OK", "Content-Type: application/octet-stream\r\n", index.as_bytes()),
        Some("/objects/zip") => {
            let from = range.as_deref().and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
            match from {
                Some(from) if from < zip.len() => {
                    let headers = format!("Content-Range: bytes {from}-{}/{}\r\n", zip.len() - 1, zip.len());
                    reply(&mut stream, "206 Partial Content", &headers, &zip[from..]);
                }
                _ => reply(&mut stream, "200 OK", "", zip),
            }
        }
        _ => reply(&mut stream, "404 Not Found", "", b""),
    }
}

fn combined(release: &super::Release) -> &Artifact {
    match &release.payload {
        Payload::Combined(a) => a,
        Payload::Split { .. } => panic!("a release with one zip is a combined payload"),
    }
}

/// Downloads `artifact` into `partial` the way the installer does: the archive's SHA-256.
fn download(artifact: &Artifact, partial: &std::path::Path) -> (String, u64) {
    let mut progress = |_: u64, _: u64| {};
    let mut pace = || Pace::Full;
    let low = Arc::new(AtomicBool::new(false));
    let mut body = Body::open(&artifact.url, partial, artifact.size, &mut progress, &mut pace, &low).unwrap();
    let resumed = body.resumed_at();
    std::io::copy(&mut body, &mut std::io::sink()).unwrap();
    (body.finish().unwrap(), resumed)
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("molly-engine-source-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_github_release_index_follows_its_redirect_and_names_the_zip_beside_it() {
    let r = serve();
    let release = latest_from(&r.index_url(), &format!("sha256:{}", r.sha256)).unwrap();
    assert!(release.version.accepted());
    let zip = combined(&release);
    // The zip resolves against the release URL, not the signed object URL the index came from.
    assert_eq!(zip.url, format!("{}/ChloeVPin/Molly-releases/releases/download/{TAG}/{}", r.base, zip_name()));
    assert_eq!((zip.size, zip.sha256.as_str()), (r.zip.len() as u64, r.sha256.as_str()));
    assert_eq!(zip.trust, Trust::Sha256(vec![r.sha256.clone()]));
}

#[test]
fn the_zip_downloads_through_its_redirect_and_matches_its_hash() {
    let r = serve();
    let release = latest_from(&r.index_url(), &format!("sha256:{}", r.sha256)).unwrap();
    let dir = scratch("whole");
    let (sha256, resumed) = download(combined(&release), &dir.join("engine.part"));
    assert_eq!((sha256, resumed), (r.sha256.clone(), 0));
    assert_eq!(std::fs::read(dir.join("engine.part")).unwrap(), r.zip);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cut_short_download_resumes_with_range_across_the_redirect() {
    let r = serve();
    let release = latest_from(&r.index_url(), &format!("sha256:{}", r.sha256)).unwrap();
    let dir = scratch("resume");
    let partial = dir.join("engine.part");
    let half = r.zip.len() / 2;
    std::fs::write(&partial, &r.zip[..half]).unwrap();
    let (sha256, resumed) = download(combined(&release), &partial);
    assert_eq!((sha256, resumed), (r.sha256.clone(), half as u64));
    let want = format!("bytes={half}-");
    let seen = r.seen.lock().unwrap();
    assert!(seen.iter().any(|(p, range)| p.starts_with("/objects/zip") && range.as_deref() == Some(want.as_str())), "{seen:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_index_naming_another_zip_is_refused_by_the_pinned_hash() {
    let r = serve();
    let other = "0".repeat(64);
    assert_eq!(latest_from(&r.index_url(), &format!("sha256:{other}")).unwrap_err(), Fault::Untrusted(Distrust::Rule));
}

#[test]
fn a_pinned_hash_admits_an_https_source_and_local_trust_does_not() {
    // Nothing listens on port 1: an admitted source fails to connect, a refused one never tries.
    let https = "https://127.0.0.1:1/ChloeVPin/Molly-releases/releases/download/t/index.json";
    let pinned = format!("sha256:{}", "a".repeat(64));
    assert!(matches!(latest_from(https, &pinned), Err(Fault::Unreachable { .. })));
    assert_eq!(latest_from(https, "local").unwrap_err(), Fault::Untrusted(Distrust::Rule));
    assert_eq!(latest_from(https, "sha256:short").unwrap_err(), Fault::Untrusted(Distrust::Rule));
    assert_eq!(latest_from("", &pinned).unwrap_err(), Fault::NotPublished);
}

#[test]
fn release_asset_names_resolve_beside_the_index() {
    let index = "https://github.com/ChloeVPin/Molly-releases/releases/download/browser-engine-1.2.3.4/index.json";
    assert_eq!(
        resolve(index, "Molly-Browser-Engine.zip"),
        "https://github.com/ChloeVPin/Molly-releases/releases/download/browser-engine-1.2.3.4/Molly-Browser-Engine.zip"
    );
    assert_eq!(resolve(index, "/x/y.zip"), "https://github.com/x/y.zip");
    assert_eq!(resolve(index, "https://example.org/z.zip"), "https://example.org/z.zip");
}

#[test]
fn a_missing_release_answers_not_found_as_a_server_fault() {
    let r = serve();
    let gone = format!("{}/ChloeVPin/Molly-releases/releases/download/nope/index.json", r.base);
    assert!(matches!(latest_from(&gone, &format!("sha256:{}", r.sha256)), Err(Fault::Server { status: 404, .. })));
}

