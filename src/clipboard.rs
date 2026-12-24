use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::Result;

struct Open;

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn read(hwnd: HWND) -> Result<String> {
    unsafe {
        OpenClipboard(Some(hwnd))?;
        let _open = Open;
        let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0 as u32)?.0);
        let start = GlobalLock(memory) as *const u16;
        if start.is_null() {
            return Ok(String::new());
        }
        let letters = std::slice::from_raw_parts(start, GlobalSize(memory) / 2);
        let end = letters.iter().position(|letter| *letter == 0).unwrap_or(letters.len());
        let text = String::from_utf16_lossy(&letters[..end]);
        let _ = GlobalUnlock(memory);
        Ok(text)
    }
}

pub fn write(hwnd: HWND, text: &str) -> Result<()> {
    let letters: Vec<u16> =
        text.replace('\n', "\r\n").encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        OpenClipboard(Some(hwnd))?;
        let _open = Open;
        EmptyClipboard()?;
        let memory = GlobalAlloc(GMEM_MOVEABLE, letters.len() * 2)?;
        let start = GlobalLock(memory) as *mut u16;
        if start.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(letters.as_ptr(), start, letters.len());
        let _ = GlobalUnlock(memory);
        if let Err(error) = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        Ok(())
    }
}
