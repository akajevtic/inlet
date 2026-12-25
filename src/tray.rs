use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

const WM_TRAY: u32 = WM_APP + 2;
const HIDE: usize = 1;
const FORGET: usize = 2;
const EXIT: usize = 3;
const START: usize = 4;
const ICON_SIZE: i32 = 32;

thread_local! {
    static RESTARTED: Cell<u32> = const { Cell::new(0) };
}

pub struct Tray {
    hwnd: HWND,
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &entry(self.hwnd));
        }
    }
}

impl Tray {
    pub fn new() -> Result<Self> {
        unsafe {
            RESTARTED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(handle),
                hInstance: instance,
                lpszClassName: w!("InletTray"),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("InletTray"),
                w!("Inlet"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            add(hwnd);
            Ok(Self { hwnd })
        }
    }
}

fn entry(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

unsafe fn add(hwnd: HWND) {
    unsafe {
        let mut data = entry(hwnd);
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon().unwrap_or_default();
        for (to, from) in data.szTip.iter_mut().zip("Inlet".encode_utf16()) {
            *to = from;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
        let _ = DestroyIcon(data.hIcon);
    }
}

unsafe fn icon() -> Result<HICON> {
    let mut pixels = vec![0u32; (ICON_SIZE * ICON_SIZE) as usize];
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (index as i32 % ICON_SIZE, index as i32 / ICON_SIZE);
        let screen = (2..30).contains(&x) && (5..27).contains(&y);
        let notch = (9..23).contains(&x) && y < 14;
        if screen {
            *pixel = if notch { 0xFF101010 } else { 0xFFF2F2F2 };
        }
    }
    unsafe {
        let shape = CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 32, Some(pixels.as_ptr() as _));
        let mask = CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: shape,
            ..Default::default()
        });
        let _ = DeleteObject(shape.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

unsafe fn menu(hwnd: HWND) -> Result<()> {
    unsafe {
        let menu = CreatePopupMenu()?;
        let checked = if crate::is_hidden() { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_STRING | checked, HIDE, w!("Hide notch"))?;
        let starts = crate::startup::is_on();
        let checked = if starts { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_STRING | checked, START, w!("Start with Windows"))?;
        if crate::has_key() {
            AppendMenuW(menu, MF_STRING, FORGET, w!("Remove Gemini key"))?;
        }
        AppendMenuW(menu, MF_STRING, EXIT, w!("Exit"))?;
        let mut at = POINT::default();
        GetCursorPos(&mut at)?;
        let _ = SetForegroundWindow(hwnd);
        let chosen =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, hwnd, None);
        DestroyMenu(menu)?;
        match chosen.0 as usize {
            HIDE => crate::toggle_hidden(),
            START => {
                let _ = crate::startup::set(!starts);
            }
            FORGET => crate::forget_key(),
            EXIT => PostQuitMessage(0),
            _ => {}
        }
        Ok(())
    }
}

extern "system" fn handle(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_TRAY {
            if lparam.0 as u32 == WM_RBUTTONUP {
                let _ = menu(hwnd);
            }
            return LRESULT(0);
        }
        if message == RESTARTED.get() && message != 0 {
            add(hwnd);
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}
