//! Who signed a Windows program.
#![allow(unsafe_code)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Security::Cryptography::{CERT_CONTEXT, CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};

/// One question to Windows about a file. Windows keeps its working until told to let go, which
/// dropping this does.
struct Question<'a> {
    data: WINTRUST_DATA,
    /// `data` points at it, and it points at the path.
    _file: Box<WINTRUST_FILE_INFO>,
    _path: &'a [u16],
}

impl<'a> Question<'a> {
    /// `path` ends in a zero.
    fn about(path: &'a [u16]) -> Self {
        let mut file = Box::new(WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: path.as_ptr(),
            ..Default::default()
        });
        let data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            // An install shouldn't hang on, or fail for, a revocation server that doesn't answer.
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &raw mut *file },
            ..Default::default()
        };
        Self { data, _file: file, _path: path }
    }

    fn ask(&mut self, action: u32) -> i32 {
        self.data.dwStateAction = action;
        let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: `data` says its own size, and the file it points at and that file's path live as long as `self`.
        unsafe { WinVerifyTrust(null_mut(), &mut policy, (&raw mut self.data).cast()) }
    }

    /// The certificate that signed the file, once Windows has said yes. It's Windows' until `self` drops.
    fn certificate(&self) -> Option<*const CERT_CONTEXT> {
        // SAFETY: `hWVTStateData` is what the verify call left and hasn't been closed; each step is
        // checked for null before the next reads it.
        unsafe {
            let provider = WTHelperProvDataFromStateData(self.data.hWVTStateData);
            if provider.is_null() { return None; }
            let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
            if signer.is_null() { return None; }
            let certificate = WTHelperGetProvCertFromChain(signer, 0);
            (!certificate.is_null() && !(*certificate).pCert.is_null()).then(|| (*certificate).pCert)
        }
    }
}

impl Drop for Question<'_> {
    fn drop(&mut self) {
        self.ask(WTD_STATEACTION_CLOSE);
    }
}

/// The name on the certificate that signed `program`, when Windows trusts the signature and the
/// file hasn't changed since. Otherwise why not, for a log.
pub fn signer(program: &Path) -> Result<String, String> {
    let mut path: Vec<u16> = program.as_os_str().encode_wide().collect();
    if path.contains(&0) { return Err("not a file's name".into()); }
    path.push(0);
    let mut question = Question::about(&path);
    match question.ask(WTD_STATEACTION_VERIFY) {
        0 => question.certificate().and_then(name).ok_or_else(|| "signed by nobody named".into()),
        code => Err(format!("refused by Windows with {code:#010x}")),
    }
}

fn name(certificate: *const CERT_CONTEXT) -> Option<String> {
    // SAFETY: the caller's certificate is live, and Windows writes at most as many characters as it's told fit.
    let read = |into: *mut u16, fits: u32| unsafe {
        CertGetNameStringW(certificate, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), into, fits)
    };
    // Both lengths count the closing zero.
    let mut name = vec![0; read(null_mut(), 0) as usize];
    let written = read(name.as_mut_ptr(), name.len() as u32) as usize;
    let name = String::from_utf16(name.get(..written.checked_sub(1)?)?).ok()?;
    (!name.is_empty()).then_some(name)
}
