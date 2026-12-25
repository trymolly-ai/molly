//! Which servers a request believes, against a server on this computer.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, PrivateKeyDer};

const AUTHORITY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/certificates/authority.crt");
const GOOD: &[u8] = include_bytes!("certificates/good.der");
const OTHER_NAME: &[u8] = include_bytes!("certificates/other-name.der");
const EXPIRED: &[u8] = include_bytes!("certificates/expired.der");
const STRANGER: &[u8] = include_bytes!("certificates/stranger.der");
const KEY: &[u8] = include_bytes!("certificates/key.der");

/// The address of a server with this certificate, which answers one request with "hello".
fn server(certificate: &'static [u8]) -> String {
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(certificate)], PrivateKeyDer::Pkcs8(KEY.into()))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut tls = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        // A client that hangs up on the certificate ends this.
        answer(&mut rustls::Stream::new(&mut tls, &mut socket));
    });
    format!("https://localhost:{port}/")
}

fn answer(stream: &mut (impl Read + Write)) {
    let mut asked = [0; 4096];
    if stream.read(&mut asked).is_ok_and(|n| n > 0) {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").ok();
        stream.flush().ok();
    }
}

fn get(url: &str) -> Result<String, ureq::Error> {
    let agent =
        safe_download::client(url).timeout_global(Some(Duration::from_secs(20))).proxy(None).build().new_agent();
    agent.get(url).call()?.into_body().read_to_string()
}

fn is_refused(url: &str) {
    let answer = get(url);
    assert!(matches!(answer, Err(ureq::Error::Rustls(_) | ureq::Error::Tls(_) | ureq::Error::Io(_))), "{answer:?}");
    assert!(format!("{answer:?}").to_lowercase().contains("certificate"), "{answer:?}");
}

#[test]
fn a_certificate_from_nobody_known_is_refused() {
    is_refused(&server(GOOD));
    is_refused(&server(STRANGER));
}

/// The computer's store is read once, so what it holds has to be settled before the test starts:
/// this runs the next one in a process of its own, where the store holds only the test's authority.
#[test]
fn a_company_can_add_its_own_authority() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "its_servers_are_believed_and_only_those", "--ignored"])
        .env("SSL_CERT_FILE", AUTHORITY)
        .env_remove("SSL_CERT_DIR")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
#[ignore = "run by the test above"]
fn its_servers_are_believed_and_only_those() {
    assert_eq!(get(&server(GOOD)).unwrap(), "hello");
    for certificate in [OTHER_NAME, EXPIRED, STRANGER] {
        is_refused(&server(certificate));
    }
}

#[test]
fn a_plain_address_on_this_computer_works() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || answer(&mut listener.accept().unwrap().0));
    assert_eq!(get(&format!("http://127.0.0.1:{port}/")).unwrap(), "hello");
}

#[test]
fn a_caller_that_wants_https_only_never_sends_in_the_clear() {
    let agent = safe_download::client("https://example.com").https_only(true).proxy(None).build().new_agent();
    assert!(matches!(agent.get("http://127.0.0.1:9/").call(), Err(ureq::Error::RequireHttpsOnly(_))));
}
