use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("Inlet");

pub fn is_on() -> bool {
    read(NAME).is_some()
}

pub fn set(on: bool) -> Result<()> {
    if on { write(NAME, &command()?) } else { remove(NAME) }
}

#[cfg_attr(debug_assertions, allow(dead_code))]
pub fn follow_moved_program() {
    if let (Some(known), Ok(command)) = (read(NAME), command())
        && known != command
    {
        let _ = write(NAME, &command);
    }
}

fn command() -> Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

fn read(name: PCWSTR) -> Option<String> {
    let mut letters = [0u16; 1024];
    let mut size = size_of_val(&letters) as u32;
    let (data, count) = (letters.as_mut_ptr() as _, &mut size as *mut _);
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN, name, RRF_RT_REG_SZ, None, Some(data), Some(count))
    }
    .ok()
    .ok()?;
    Some(String::from_utf16_lossy(&letters[..(size as usize / 2).saturating_sub(1)]))
}

fn write(name: PCWSTR, command: &str) -> Result<()> {
    let text = HSTRING::from(command);
    let size = (text.len() as u32 + 1) * 2;
    let data = Some(text.as_ptr() as _);
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, name, REG_SZ.0, data, size) }.ok()
}

fn remove(name: PCWSTR) -> Result<()> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, name) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => result.ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_is_written_and_removed() {
        let name = w!("InletSelfTest");
        write(name, "\"C:\\a b\\ж.exe\"").unwrap();
        assert_eq!(read(name).as_deref(), Some("\"C:\\a b\\ж.exe\""));
        remove(name).unwrap();
        assert_eq!(read(name), None);
        remove(name).unwrap();
    }
}
