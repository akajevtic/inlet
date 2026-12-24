#![cfg_attr(not(test), windows_subsystem = "windows")]

mod hover;
mod layout;
mod media;
mod motion;
mod render;
mod tray;

use std::cell::RefCell;
use std::time::Instant;

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result, w};

use hover::Hover;
use layout::Hit;
use media::{Command, Media, Snapshot, WM_MEDIA};
use motion::Spring;
use render::{Scene, Surface};

const POLL: usize = 1;
const REDRAW: usize = 2;
const POLL_MS: u32 = 15;
const HIDDEN_POLL_MS: u32 = 500;
const BARS_MS: u32 = 33;
const PLAYER_MS: u32 = 250;
const COVER_CHECK_MS: u64 = 500;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<T>(action: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(action))
}

pub fn is_hidden() -> bool {
    with_app(|app| app.hidden).unwrap_or(false)
}

pub fn toggle_hidden() {
    with_app(|app| app.hidden = !app.hidden);
}

struct App {
    hwnd: HWND,
    surface: Surface,
    media: Media,
    snapshot: Snapshot,
    hover: Hover,
    open: Spring,
    wide: Spring,
    scale: f32,
    center: i32,
    top: i32,
    hot: Option<Hit>,
    drag: Option<Hit>,
    hidden: bool,
    covered: bool,
    visible: bool,
    dirty: bool,
    animating: bool,
    redraw_ms: u32,
    started: Instant,
    last_frame: Instant,
    last_cover_check: u64,
}

impl App {
    fn new(hwnd: HWND) -> Result<Self> {
        let (scale, center, top) = placement();
        let now = Instant::now();
        Ok(Self {
            hwnd,
            surface: Surface::new(scale)?,
            media: Media::start(hwnd, (layout::ART.w * scale).ceil() as u32),
            snapshot: Snapshot::default(),
            hover: Hover::default(),
            open: Spring::default(),
            wide: Spring::default(),
            scale,
            center,
            top,
            hot: None,
            drag: None,
            hidden: false,
            covered: false,
            visible: false,
            dirty: true,
            animating: false,
            redraw_ms: 0,
            started: now,
            last_frame: now,
            last_cover_check: 0,
        })
    }

    fn relocate(&mut self) {
        let (scale, center, top) = placement();
        if scale != self.scale
            && let Ok(surface) = Surface::new(scale)
        {
            self.surface = surface;
            self.scale = scale;
        }
        (self.center, self.top) = (center, top);
        self.dirty = true;
    }

    fn is_open(&self) -> bool {
        self.open.target() > 0.5
    }

    fn local(&self, at: POINT) -> (f32, f32) {
        let left = self.center as f32 - layout::OPEN.0 * self.scale / 2.0;
        (
            (at.x as f32 - left) / self.scale,
            (at.y - self.top) as f32 / self.scale,
        )
    }

    fn covers(&self, at: POINT) -> bool {
        let (x, y) = self.local(at);
        let (width, height) = if self.is_open() {
            layout::OPEN
        } else if self.wide.target() > 0.5 {
            layout::PLAYING
        } else {
            layout::IDLE
        };
        (x - layout::OPEN.0 / 2.0).abs() <= width / 2.0 && (0.0..height).contains(&y)
    }

    fn frame(&mut self) -> bool {
        let now_ms = self.started.elapsed().as_millis() as u64;
        if now_ms - self.last_cover_check >= COVER_CHECK_MS {
            self.last_cover_check = now_ms;
            self.covered = full_screen_in_front(self.hwnd);
        }
        self.show(!self.hidden && !self.covered);
        if !self.visible {
            return false;
        }

        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        let pressed = self.drag.is_some() || (!self.is_open() && button_down());
        if let Some(open) = self
            .hover
            .update(now_ms, self.covers(at), (at.x, at.y), pressed)
        {
            self.set_open(open);
        }
        if self.is_open() && self.drag.is_none() {
            let (x, y) = self.local(at);
            let hot = layout::hit(x, y);
            if hot.map(|hit| std::mem::discriminant(&hit))
                != self.hot.map(|hit| std::mem::discriminant(&hit))
            {
                self.dirty = true;
            }
            self.hot = hot;
        }

        let seconds = if self.animating {
            self.last_frame.elapsed().as_secs_f32()
        } else {
            1.0 / 120.0
        };
        self.last_frame = Instant::now();
        self.animating = !(self.open.settled() && self.wide.settled());
        if self.animating {
            if animations_enabled() {
                self.open.step(seconds);
                self.wide.step(seconds);
            } else {
                self.open.finish();
                self.wide.finish();
            }
        }
        if self.animating || self.dirty {
            self.dirty = false;
            self.draw();
        }
        self.schedule();
        self.animating
    }

    fn draw(&mut self) {
        let scene = Scene {
            open: self.open.value(),
            wide: self.wide.value(),
            snapshot: &self.snapshot,
            hot: self.hot,
            seeking: match self.drag {
                Some(Hit::Seek(part)) => Some(part),
                _ => None,
            },
            seconds: self.started.elapsed().as_secs_f32() % 3600.0,
        };
        if self
            .surface
            .present(self.hwnd, self.center, self.top, &scene)
            .is_err()
            && let Ok(surface) = Surface::new(self.scale)
        {
            self.surface = surface;
        }
    }

    fn schedule(&mut self) {
        let playing = self
            .snapshot
            .track
            .as_ref()
            .is_some_and(|track| track.playing);
        let wanted = if playing {
            BARS_MS
        } else if self.is_open() {
            PLAYER_MS
        } else {
            0
        };
        if wanted != self.redraw_ms {
            self.redraw_ms = wanted;
            unsafe {
                if wanted == 0 {
                    let _ = KillTimer(Some(self.hwnd), REDRAW);
                } else {
                    SetTimer(Some(self.hwnd), REDRAW, wanted, None);
                }
            }
        }
    }

    fn show(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        unsafe {
            if visible {
                self.draw();
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                SetTimer(Some(self.hwnd), POLL, POLL_MS, None);
            } else {
                self.hover = Hover::default();
                self.set_open(false);
                self.open.finish();
                self.redraw_ms = 0;
                let _ = KillTimer(Some(self.hwnd), REDRAW);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                SetTimer(Some(self.hwnd), POLL, HIDDEN_POLL_MS, None);
            }
        }
    }

    fn set_open(&mut self, open: bool) {
        self.open.set_target(if open { 1.0 } else { 0.0 });
        self.hot = None;
        self.drag = None;
        if open {
            self.media.send(Command::ReadVolume);
        }
        let through = if open {
            WINDOW_EX_STYLE(0)
        } else {
            WS_EX_TRANSPARENT
        };
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, (STYLE | through).0 as isize);
        }
    }

    fn refresh(&mut self) {
        let dragged = match self.drag {
            Some(Hit::Volume(_)) => Some(self.snapshot.volume),
            _ => None,
        };
        self.snapshot = self.media.snapshot();
        if let Some(volume) = dragged {
            self.snapshot.volume = volume;
        }
        self.wide.set_target(if self.snapshot.track.is_some() {
            1.0
        } else {
            0.0
        });
        self.dirty = true;
    }

    fn press(&mut self, at: POINT) {
        let (x, y) = self.local(at);
        let has_track = self.snapshot.track.is_some();
        match layout::hit(x, y).filter(|_| self.is_open() && has_track) {
            Some(Hit::Previous) => self.media.send(Command::Previous),
            Some(Hit::Toggle) => self.media.send(Command::Toggle),
            Some(Hit::Next) => self.media.send(Command::Next),
            Some(hit) => {
                self.drag = Some(hit);
                self.hot = Some(hit);
                self.slide(at);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            None => {}
        }
    }

    fn slide(&mut self, at: POINT) {
        let (x, _) = self.local(at);
        match &mut self.drag {
            Some(Hit::Seek(part)) => *part = layout::along(&layout::SEEK, x),
            Some(Hit::Volume(level)) => {
                *level = layout::along(&layout::VOLUME, x);
                self.snapshot.volume = *level;
                self.media.send(Command::Volume(*level));
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn release(&mut self) {
        if let Some(Hit::Seek(part)) = self.drag.take()
            && let Some(track) = &mut self.snapshot.track
            && let Some((_, duration)) = track.progress(Instant::now())
        {
            let seconds = part as f64 * duration;
            track.position = seconds;
            track.measured = Some(Instant::now());
            self.media.send(Command::Seek(seconds));
        }
        self.dirty = true;
    }
}

const STYLE: WINDOW_EX_STYLE =
    WINDOW_EX_STYLE(WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0);

fn button_down() -> bool {
    [VK_LBUTTON, VK_RBUTTON]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } < 0)
}

fn animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut _ as _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    enabled.as_bool()
}

fn placement() -> (f32, i32, i32) {
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut unused) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        let area = info.rcMonitor;
        (dpi as f32 / 96.0, (area.left + area.right) / 2, area.top)
    }
}

fn full_screen_in_front(own: HWND) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() || front == own || front == GetShellWindow() {
            return false;
        }
        let mut name = [0u16; 16];
        let length = GetClassNameW(front, &mut name) as usize;
        if String::from_utf16_lossy(&name[..length]) == "WorkerW" {
            return false;
        }
        let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY);
        if monitor != MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) {
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut area = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool()
            || GetWindowRect(front, &mut area).is_err()
        {
            return false;
        }
        let screen = info.rcMonitor;
        let captioned = GetWindowLongPtrW(front, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        !captioned
            && area.left <= screen.left
            && area.top <= screen.top
            && area.right >= screen.right
            && area.bottom >= screen.bottom
    }
}

extern "system" fn handle(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let at = || {
        let mut at = POINT {
            x: lparam.0 as i16 as i32,
            y: (lparam.0 >> 16) as i16 as i32,
        };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut at);
        }
        at
    };
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            if wparam.0 == REDRAW {
                with_app(|app| app.dirty = true);
            }
        }
        WM_MEDIA => {
            with_app(App::refresh);
        }
        WM_LBUTTONDOWN => {
            let at = at();
            with_app(|app| app.press(at));
        }
        WM_MOUSEMOVE => {
            let at = at();
            with_app(|app| app.slide(at));
        }
        WM_LBUTTONUP => {
            with_app(App::release);
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED => {
            with_app(|app| app.drag = None);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_app(App::relocate);
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn main() -> Result<()> {
    unsafe {
        let _single = CreateMutexW(None, false, w!("Inlet.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("InletNotch"),
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            STYLE | WS_EX_TRANSPARENT,
            w!("InletNotch"),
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
        let app = App::new(hwnd)?;
        APP.with(|slot| *slot.borrow_mut() = Some(app));
        let _tray = tray::Tray::new()?;

        let mut message = MSG::default();
        loop {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    return Ok(());
                }
                DispatchMessageW(&message);
            }
            if with_app(App::frame).unwrap_or(false) {
                let _ = DwmFlush();
            } else {
                let _ = WaitMessage();
            }
        }
    }
}
