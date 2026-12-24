use std::io::{Error, Result};
use std::path::PathBuf;
use std::{env, fs};

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

pub fn place(name: &str) -> Result<PathBuf> {
    let folder = env::var_os("LOCALAPPDATA").ok_or_else(|| Error::other("no user folder"))?;
    let folder = PathBuf::from(folder).join("Inlet");
    fs::create_dir_all(&folder)?;
    Ok(folder.join(name))
}

fn path() -> Result<PathBuf> {
    place("gemini.key")
}

pub fn load() -> Option<String> {
    String::from_utf8(open(&fs::read(path().ok()?).ok()?).ok()?).ok()
}

pub fn save(key: &str) -> Result<()> {
    fs::write(path()?, seal(key.as_bytes())?)
}

pub fn remove() -> Result<()> {
    fs::remove_file(path()?)
}

fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    convert(plain, |input, output| unsafe {
        CryptProtectData(input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, output)
    })
}

fn open(sealed: &[u8]) -> Result<Vec<u8>> {
    convert(sealed, |input, output| unsafe {
        CryptUnprotectData(input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, output)
    })
}

fn convert(
    data: &[u8],
    action: impl Fn(&CRYPT_INTEGER_BLOB, &mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as _ };
    let mut output = CRYPT_INTEGER_BLOB::default();
    action(&input, &mut output).map_err(Error::other)?;
    unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData as _)));
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_text_opens_again() {
        let sealed = seal(b"example").unwrap();
        assert!(!sealed.windows(7).any(|part| part == b"example"));
        assert_eq!(open(&sealed).unwrap(), b"example");
    }

    #[test]
    fn damaged_data_is_an_error() {
        assert!(open(b"not sealed").is_err());
    }
}
