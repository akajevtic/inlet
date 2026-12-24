use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::core::{Error, PCWSTR, Result, w};

use crate::picture;

const TEXT: u32 = CF_UNICODETEXT.0 as u32;
const DIB: u32 = CF_DIB.0 as u32;
const PNG: PCWSTR = w!("PNG");
const FORBIDDEN: [PCWSTR; 2] =
    [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")];
const HISTORY_ALLOWED: PCWSTR = w!("CanIncludeInClipboardHistory");
const TRIES: usize = 20;
const TRY_AGAIN: Duration = Duration::from_millis(15);

pub enum Copied {
    Text(String),
    Image(Vec<u8>),
}

struct Open;

impl Open {
    fn new(hwnd: HWND, tries: usize) -> Result<Self> {
        for _ in 1..tries {
            if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
                return Ok(Self);
            }
            sleep(TRY_AGAIN);
        }
        unsafe { OpenClipboard(Some(hwnd))? };
        Ok(Self)
    }

    fn with<T>(&self, format: u32, action: impl FnOnce(&[u8]) -> T) -> Result<T> {
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format)?.0);
            let start = GlobalLock(memory) as *const u8;
            if start.is_null() {
                return Err(Error::from_thread());
            }
            let result = action(std::slice::from_raw_parts(start, GlobalSize(memory)));
            let _ = GlobalUnlock(memory);
            Ok(result)
        }
    }

    fn text(&self) -> Result<String> {
        self.with(TEXT, |bytes| {
            let letters = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair));
            let letters: Vec<u16> = letters.take_while(|letter| *letter != 0).collect();
            String::from_utf16_lossy(&letters)
        })
    }

    fn is_private(&self) -> bool {
        let forbidden = FORBIDDEN
            .iter()
            .any(|name| unsafe { IsClipboardFormatAvailable(named(*name)) }.is_ok());
        let refused = |value: &[u8]| value.iter().take(4).all(|byte| *byte == 0);
        forbidden || self.with(named(HISTORY_ALLOWED), refused).unwrap_or(false)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn named(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

pub fn read(hwnd: HWND) -> Result<String> {
    Open::new(hwnd, 1)?.text()
}

pub fn write(hwnd: HWND, text: &str) -> Result<()> {
    write_exactly(hwnd, &text.replace('\n', "\r\n"))
}

pub fn write_exactly(hwnd: HWND, text: &str) -> Result<()> {
    let letters: Vec<u8> =
        text.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
    put(hwnd, 1, &[(TEXT, &letters)])
}

pub fn write_image(hwnd: HWND, file: &[u8]) -> Result<()> {
    let picture = picture::with_image(file, |factory, image| {
        picture::scaled(factory, image, picture::size(image)?)
    })?;
    put(hwnd, TRIES, &[(named(PNG), file), (DIB, &picture::dib(&picture))])
}

pub fn capture(hwnd: HWND) -> Option<Copied> {
    let open = Open::new(hwnd, TRIES).ok()?;
    if open.is_private() {
        return None;
    }
    if let Some(text) = open.text().ok().filter(|text| !text.trim().is_empty()) {
        return Some(Copied::Text(text));
    }
    if unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == hwnd) {
        return None;
    }
    open.with(named(PNG), <[u8]>::to_vec)
        .ok()
        .or_else(|| open.with(DIB, picture::bmp_from_dib).ok().flatten())
        .map(Copied::Image)
}

fn put(hwnd: HWND, tries: usize, parts: &[(u32, &[u8])]) -> Result<()> {
    let _open = Open::new(hwnd, tries)?;
    unsafe {
        EmptyClipboard()?;
        for (format, bytes) in parts {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let start = GlobalLock(memory) as *mut u8;
            if start.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err(Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len());
            let _ = GlobalUnlock(memory);
            if let Err(error) = SetClipboardData(*format, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::Win32::System::StationsAndDesktops::{
        CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, GetUserObjectInformationW,
        SetProcessWindowStation, SetThreadDesktop, UOI_NAME,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, HWND_MESSAGE};

    use super::*;

    const EVERYTHING: u32 = 0x1000_0000;

    fn window() -> HWND {
        let (kind, parent) = (w!("Static"), Some(HWND_MESSAGE));
        let (extra, style) = Default::default();
        unsafe { CreateWindowExW(extra, kind, None, style, 0, 0, 0, 0, parent, None, None, None) }
            .unwrap()
    }

    fn station_name() -> String {
        let mut name = [0u16; 64];
        unsafe {
            let station = HANDLE(GetProcessWindowStation().unwrap().0);
            let (room, size) = (Some(name.as_mut_ptr() as _), size_of_val(&name) as u32);
            GetUserObjectInformationW(station, UOI_NAME, room, size, None).unwrap();
        }
        String::from_utf16_lossy(&name).trim_end_matches('\0').into()
    }

    #[test]
    #[ignore = "moves the whole test process to a separate window station, run it alone"]
    fn private_clipboard_round_trip() {
        unsafe {
            let station = CreateWindowStationW(None, 0, EVERYTHING, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let desktop =
                CreateDesktopW(w!("test"), None, None, Default::default(), EVERYTHING, None);
            SetThreadDesktop(desktop.unwrap()).unwrap();
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        assert!(!station_name().to_lowercase().contains("winsta0"), "this is the real clipboard");
        let (own, other) = (window(), window());
        put(other, 1, &[]).unwrap();
        assert!(capture(own).is_none());

        write_exactly(other, "one\ntwo\r\nthree").unwrap();
        assert!(matches!(capture(own), Some(Copied::Text(text)) if text == "one\ntwo\r\nthree"));
        write(own, "one\ntwo").unwrap();
        assert_eq!(read(own).unwrap(), "one\r\ntwo");

        let text: Vec<u8> = "secret\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for name in FORBIDDEN {
            put(other, 1, &[(TEXT, &text), (named(name), &[0])]).unwrap();
            assert!(capture(own).is_none());
        }
        put(other, 1, &[(TEXT, &text), (named(HISTORY_ALLOWED), &[0; 4])]).unwrap();
        assert!(capture(own).is_none());
        put(other, 1, &[(TEXT, &text), (named(HISTORY_ALLOWED), &[1, 0, 0, 0])]).unwrap();
        assert!(matches!(capture(own), Some(Copied::Text(text)) if text == "secret"));

        let red = picture::Picture { width: 3, height: 1, pixels: [0, 0, 255, 255].repeat(3) };
        put(other, 1, &[(DIB, &picture::dib(&red))]).unwrap();
        let Some(Copied::Image(bmp)) = capture(own) else { panic!("the image was not read") };
        let png = picture::with_image(&bmp, picture::png).unwrap();
        write_image(own, &png).unwrap();
        assert!(capture(own).is_none(), "an image written by the notch is not a new copy");
        let Some(Copied::Image(back)) = capture(other) else { panic!("the image was not kept") };
        assert_eq!(back[..png.len()], png);
        let dib = Open::new(other, 1).unwrap().with(DIB, <[u8]>::to_vec).unwrap();
        assert_eq!(dib[40..44], [0, 0, 255, 255]);
    }
}
