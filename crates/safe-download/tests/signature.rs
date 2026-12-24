//! Whose signature Windows believes.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use safe_download::signature::signer;

/// A copy of `from` that's the test's own.
struct Copy(PathBuf);

impl Copy {
    fn of(from: &Path, name: &str) -> Self {
        let to = std::env::temp_dir().join(format!("molly-signed-{}-{name}.exe", std::process::id()));
        fs::copy(from, &to).unwrap();
        Self(to)
    }
}

impl Drop for Copy {
    fn drop(&mut self) { fs::remove_file(&self.0).ok(); }
}

/// A program with Microsoft's signature in the file itself: its installer service, or its browser.
fn microsofts() -> PathBuf {
    let places = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\Program Files\dotnet\dotnet.exe",
    ];
    places.iter().map(PathBuf::from).find(|p| p.is_file()).expect("a program Microsoft signed")
}

#[test]
fn a_signed_program_names_its_signer() {
    assert_eq!(signer(&microsofts()).as_deref(), Ok("Microsoft Corporation"));
    let copy = Copy::of(&microsofts(), "copy with spaces é");
    assert_eq!(signer(&copy.0).as_deref(), Ok("Microsoft Corporation"));
}

#[test]
fn a_program_changed_after_signing_is_refused() {
    let copy = Copy::of(&microsofts(), "changed");
    let mut bytes = fs::read(&copy.0).unwrap();
    // Well inside the program's code, away from the signature at its end.
    let at = 0x2000;
    bytes[at] ^= 1;
    fs::write(&copy.0, bytes).unwrap();
    assert!(signer(&copy.0).is_err(), "{:?}", signer(&copy.0));
}

#[test]
fn a_program_nobody_signed_is_refused() {
    let copy = Copy::of(&std::env::current_exe().unwrap(), "unsigned");
    assert!(signer(&copy.0).is_err());
    assert!(signer(Path::new(r"C:\nothing here.exe")).is_err());
    let words = Copy(std::env::temp_dir().join(format!("molly-words-{}.exe", std::process::id())));
    fs::write(&words.0, "not a program").unwrap();
    assert!(signer(&words.0).is_err());
}

#[test]
fn a_signature_anyone_could_make_is_refused() {
    let copy = Copy::of(&std::env::current_exe().unwrap(), "self-signed");
    // Says it's Microsoft, and is in nobody's list of authorities.
    let script = "$ErrorActionPreference = 'Stop'
        $c = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Microsoft Corporation' -CertStoreLocation Cert:\\CurrentUser\\My
        try { $s = Set-AuthenticodeSignature -FilePath $env:MOLLY_PROGRAM -Certificate $c } finally { Remove-Item $c.PSPath }
        if (-not $s.SignerCertificate) { throw $s.StatusMessage }";
    let out = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("MOLLY_PROGRAM", &copy.0).env_remove("PSModulePath").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(signer(&copy.0).is_err(), "{:?}", signer(&copy.0));
}
