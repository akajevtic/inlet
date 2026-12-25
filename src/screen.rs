use std::cell::Cell;
use std::thread;
use std::time::Duration;

use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, Result, w};

pub const WM_SCREEN: u32 = WM_APP + 8;
const VEIL: COLORREF = COLORREF(0);
const HOLE: COLORREF = COLORREF(0x00FF00FF);
const VEIL_OPACITY: u8 = 110;
const SMALLEST: i32 = 6;
const ENLARGED_UP_TO: i32 = 2600;
const VEIL_GONE: Duration = Duration::from_millis(40);

thread_local! {
    static AREA: Cell<Option<(POINT, POINT)>> = const { Cell::new(None) };
}

pub fn choose_area() -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: w!("InletArea"),
            ..Default::default()
        });
        AREA.set(None);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("InletArea"),
            w!("Inlet"),
            WS_POPUP,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            None,
            None,
            Some(instance),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, HOLE, VEIL_OPACITY, LWA_ALPHA | LWA_COLORKEY)?;
        let _ = RegisterHotKey(Some(hwnd), 1, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(())
    }
}

fn span((from, to): (POINT, POINT)) -> RECT {
    RECT {
        left: from.x.min(to.x),
        top: from.y.min(to.y),
        right: from.x.max(to.x),
        bottom: from.y.max(to.y),
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        let fill = |area: &RECT, tint| {
            let brush = CreateSolidBrush(tint);
            FillRect(dc, area, brush);
            let _ = DeleteObject(brush.into());
        };
        let chosen = AREA.get().map(span);
        if let Some(chosen) = chosen {
            let edge = RECT {
                left: chosen.left - 1,
                top: chosen.top - 1,
                right: chosen.right + 1,
                bottom: chosen.bottom + 1,
            };
            fill(&chosen, HOLE);
            ExcludeClipRect(dc, chosen.left, chosen.top, chosen.right, chosen.bottom);
            fill(&edge, COLORREF(0x00FFFFFF));
            ExcludeClipRect(dc, edge.left, edge.top, edge.right, edge.bottom);
        }
        fill(&paint.rcPaint, VEIL);
        let _ = EndPaint(hwnd, &paint);
    }
}

unsafe fn finish(hwnd: HWND, chosen: Option<RECT>) {
    unsafe {
        let mut corner = RECT::default();
        let _ = GetWindowRect(hwnd, &mut corner);
        let _ = ReleaseCapture();
        let _ = UnregisterHotKey(Some(hwnd), 1);
        let _ = DestroyWindow(hwnd);
        let large =
            |area: &RECT| area.right - area.left >= SMALLEST && area.bottom - area.top >= SMALLEST;
        crate::area_chosen(chosen.filter(large).map(|area| RECT {
            left: area.left + corner.left,
            top: area.top + corner.top,
            right: area.right + corner.left,
            bottom: area.bottom + corner.top,
        }));
    }
}

extern "system" fn handle(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let at = POINT { x: lparam.0 as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 };
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => paint(hwnd),
            WM_LBUTTONDOWN => {
                AREA.set(Some((at, at)));
                SetCapture(hwnd);
            }
            WM_MOUSEMOVE => {
                if let Some((from, last)) = AREA.get() {
                    AREA.set(Some((from, at)));
                    for area in [span((from, last)), span((from, at))] {
                        let edge = RECT {
                            left: area.left - 1,
                            top: area.top - 1,
                            right: area.right + 1,
                            bottom: area.bottom + 1,
                        };
                        let _ = InvalidateRect(Some(hwnd), Some(&edge), false);
                    }
                }
            }
            WM_LBUTTONUP => {
                let chosen = AREA.take().map(|(from, _)| span((from, at)));
                if chosen.is_some() {
                    finish(hwnd, chosen);
                }
            }
            WM_RBUTTONDOWN | WM_HOTKEY => finish(hwnd, None),
            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

pub fn read(hwnd: HWND, area: RECT, done: impl FnOnce(Result<String>) + Send + 'static) {
    let window = hwnd.0 as isize;
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = DwmFlush();
        thread::sleep(VEIL_GONE);
        done(copy(&area).and_then(|(pixels, width, height)| recognize(&pixels, width, height)));
        let _ = PostMessageW(Some(HWND(window as _)), WM_SCREEN, WPARAM(0), LPARAM(0));
    });
}

unsafe fn copy(area: &RECT) -> Result<(Vec<u8>, i32, i32)> {
    let (wide, tall) = (area.right - area.left, area.bottom - area.top);
    let zoom = if wide.max(tall) * 2 <= ENLARGED_UP_TO { 2 } else { 1 };
    unsafe {
        let screen = GetDC(None);
        let result = drawn(wide * zoom, tall * zoom, |dc| {
            SetStretchBltMode(dc, HALFTONE);
            let (width, height) = (wide * zoom, tall * zoom);
            let (left, top) = (area.left, area.top);
            StretchBlt(dc, 0, 0, width, height, Some(screen), left, top, wide, tall, SRCCOPY).ok()
        });
        ReleaseDC(None, screen);
        Ok((result?, wide * zoom, tall * zoom))
    }
}

unsafe fn drawn(width: i32, height: i32, draw: impl FnOnce(HDC) -> Result<()>) -> Result<Vec<u8>> {
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let result = bitmap.and_then(|bitmap| {
            let before = SelectObject(dc, bitmap.into());
            let result = draw(dc).map(|()| {
                let _ = GdiFlush();
                let size = width as usize * height as usize * 4;
                std::slice::from_raw_parts(bits as *const u8, size).to_vec()
            });
            SelectObject(dc, before);
            let _ = DeleteObject(bitmap.into());
            result
        });
        let _ = DeleteDC(dc);
        result
    }
}

fn recognize(pixels: &[u8], width: i32, height: i32) -> Result<String> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().or_else(|_| {
        let language = OcrEngine::AvailableRecognizerLanguages()?.into_iter().next();
        OcrEngine::TryCreateFromLanguage(&language.ok_or_else(Error::empty)?)
    })?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        width,
        height,
        BitmapAlphaMode::Ignore,
    )?;
    let lines = engine.RecognizeAsync(&bitmap)?.join()?.Lines()?;
    let lines: Vec<String> =
        lines.into_iter().map(|line| Ok(line.Text()?.to_string_lossy())).collect::<Result<_>>()?;
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_text_is_recognized() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (width, height) = (700, 200);
        let pixels = unsafe {
            drawn(width, height, |dc| {
                let area = RECT { left: 0, top: 0, right: width, bottom: height };
                FillRect(dc, &area, HBRUSH(GetStockObject(WHITE_BRUSH).0));
                let font = CreateFontW(
                    48,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    DEFAULT_QUALITY,
                    0,
                    w!("Segoe UI"),
                );
                let before = SelectObject(dc, font.into());
                for (row, text) in ["Meeting at noon", "Bring 25 chairs"].iter().enumerate() {
                    let letters: Vec<u16> = text.encode_utf16().collect();
                    TextOutW(dc, 30, 20 + 80 * row as i32, &letters).ok()?;
                }
                SelectObject(dc, before);
                let _ = DeleteObject(font.into());
                Ok(())
            })
        };
        let text = recognize(&pixels.unwrap(), width, height).unwrap();
        assert_eq!(text, "Meeting at noon\nBring 25 chairs");
    }

    #[test]
    fn area_can_be_dragged_in_any_direction() {
        let area = span((POINT { x: 50, y: 10 }, POINT { x: 20, y: 40 }));
        assert_eq!((area.left, area.top, area.right, area.bottom), (20, 10, 50, 40));
    }
}
