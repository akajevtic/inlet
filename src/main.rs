#![cfg_attr(not(test), windows_subsystem = "windows")]

mod assistant;
mod clipboard;
mod editor;
mod gemini;
mod hover;
mod http;
mod layout;
mod lyrics;
mod media;
mod motion;
mod render;
mod timer;
mod tray;
mod vault;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result, w};

use assistant::{Assistant, Key, WM_ASSISTANT, split_translation};
use editor::{Editor, Move};
use hover::Hover;
use layout::{Hit, Page};
use lyrics::{Lyrics, WM_LYRICS};
use media::{Command, Media, Snapshot, WM_MEDIA};
use motion::Spring;
use render::{Scene, Surface};
use timer::Timer;

const POLL: usize = 1;
const REDRAW: usize = 2;
const POLL_MS: u32 = 15;
const HIDDEN_POLL_MS: u32 = 500;
const BARS_MS: u32 = 33;
const PLAYER_MS: u32 = 250;
const COVER_CHECK_MS: u64 = 500;
const MINUTE: u64 = 60;
const BLINK_MS: u128 = 530;
const PAGE_TURN_MS: u128 = 220;
const WHEEL_STEP: f32 = 36.0;
const LONGEST_GLIDE: f32 = 4.0;
const KEY_PAGE: windows::core::PCWSTR = w!("https://aistudio.google.com/apikey");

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

pub fn has_key() -> bool {
    with_app(|app| app.assistant.ready()).unwrap_or(false)
}

pub fn forget_key() {
    with_app(|app| {
        app.assistant.forget_key();
        app.dirty = true;
    });
}

struct App {
    hwnd: HWND,
    assistant: Assistant,
    page: Page,
    reach: (f32, f32),
    width: Spring,
    height: Spring,
    typing: bool,
    selecting: bool,
    high_surrogate: Option<u16>,
    returns_to: HWND,
    last_key: Instant,
    last_turn: Instant,
    surface: Surface,
    media: Media,
    snapshot: Snapshot,
    lyrics: Lyrics,
    line: Spring,
    timer: Timer,
    timer_label: Option<String>,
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
        let (mut width, mut height) = (Spring::default(), Spring::default());
        width.set_target(Page::Music.size().0);
        height.set_target(Page::Music.size().1);
        width.finish();
        height.finish();
        Ok(Self {
            hwnd,
            assistant: Assistant::new(hwnd),
            page: Page::Music,
            reach: Page::Music.size(),
            width,
            height,
            typing: false,
            selecting: false,
            high_surrogate: None,
            returns_to: HWND::default(),
            last_key: now,
            last_turn: now,
            surface: Surface::new(scale)?,
            media: Media::start(hwnd, (layout::PLAYER.art.w * scale).ceil() as u32),
            snapshot: Snapshot::default(),
            lyrics: Lyrics::new(hwnd),
            line: Spring::default(),
            timer: Timer::default(),
            timer_label: None,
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
        let left = self.center as f32 - self.page.size().0 * self.scale / 2.0;
        let y = (at.y - self.top) as f32 / self.scale;
        ((at.x as f32 - left) / self.scale, if self.is_open() { y - layout::GAP } else { y })
    }

    fn covers(&self, at: POINT) -> bool {
        let (x, y) = self.local(at);
        let (width, height) = if self.is_open() {
            self.reach
        } else if self.wide.target() > 0.5 {
            layout::PLAYING
        } else {
            layout::IDLE
        };
        let top = if self.is_open() { -layout::GAP } else { 0.0 };
        (x - self.page.size().0 / 2.0).abs() <= width / 2.0 && (top..height).contains(&y)
    }

    fn hit(&self, at: POINT) -> Option<Hit> {
        let (x, y) = self.local(at);
        let ready = match self.page {
            Page::Focus => self.timer.is_counting(),
            _ => self.assistant.ready(),
        };
        layout::hit(self.page, ready, x, y).filter(|hit| self.allowed(*hit))
    }

    fn allowed(&self, hit: Hit) -> bool {
        let track = self.snapshot.track.as_ref();
        match hit {
            Hit::Previous => track.is_some_and(|track| track.can_previous),
            Hit::Next => track.is_some_and(|track| track.can_next),
            Hit::Seek(_) => track.is_some_and(|track| track.can_seek),
            Hit::Toggle | Hit::Volume(_) => track.is_some(),
            _ => true,
        }
    }

    fn turn_to(&mut self, page: Page) {
        let (old, new) = (self.page.size(), page.size());
        self.reach = (old.0.max(new.0), old.1.max(new.1));
        self.page = page;
        self.width.set_target(page.size().0);
        self.height.set_target(page.size().1);
        self.hot = None;
        self.dirty = true;
        if page.field().is_none() {
            self.stop_typing();
        }
        self.lyrics.retry();
        self.follow_lyrics();
    }

    fn follow_lyrics(&mut self) {
        if self.is_open()
            && self.page == Page::Lyrics
            && let Some(track) = &self.snapshot.track
        {
            self.lyrics.follow(track);
        }
    }

    fn glide(&mut self) {
        let Some((position, _)) =
            self.snapshot.track.as_ref().and_then(|track| track.progress(Instant::now()))
        else {
            return;
        };
        if self.page != Page::Lyrics || !self.is_open() {
            return;
        }
        if let Some(line) = self.lyrics.line_at(position)
            && line != self.line.target()
        {
            self.line.set_target(line);
            if (line - self.line.value()).abs() > LONGEST_GLIDE {
                self.line.finish();
            }
            self.dirty = true;
        }
    }

    fn count_down(&mut self) {
        let now = Instant::now();
        if self.timer.just_finished(now) {
            unsafe {
                let _ = PlaySoundW(w!("Notification.Default"), None, SND_ALIAS | SND_ASYNC);
            }
            if self.is_open() && !self.typing {
                self.turn_to(Page::Focus);
            }
        }
        let label = self.timer.label(now);
        if label != self.timer_label {
            self.timer_label = label;
            self.dirty = true;
        }
    }

    fn start_typing(&mut self) {
        self.last_key = Instant::now();
        if self.typing {
            return;
        }
        unsafe {
            self.returns_to = GetForegroundWindow();
            self.typing = SetForegroundWindow(self.hwnd).as_bool();
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    fn stop_typing(&mut self) {
        if std::mem::take(&mut self.typing) {
            unsafe {
                let _ = SetForegroundWindow(self.returns_to);
            }
        }
    }

    fn editor(&mut self) -> Option<&mut Editor> {
        match self.page {
            Page::Ask => Some(&mut self.assistant.question),
            Page::Translate => Some(&mut self.assistant.source),
            _ => None,
        }
    }

    fn submit(&mut self) {
        match self.page {
            Page::Ask => self.assistant.ask(),
            Page::Translate => self.assistant.translate(),
            _ => {}
        }
        self.dirty = true;
    }

    fn letter(&mut self, letter: char) {
        if !self.typing || letter.is_control() {
            return;
        }
        if let Some(editor) = self.editor() {
            editor.insert(letter.encode_utf8(&mut [0; 4]));
        }
        self.last_key = Instant::now();
        self.dirty = true;
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        if !self.typing {
            return;
        }
        let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
        let (control, shift) = (down(VK_CONTROL) && !down(VK_MENU), down(VK_SHIFT));
        let hwnd = self.hwnd;
        self.last_key = Instant::now();
        self.dirty = true;
        match key {
            VK_ESCAPE => {
                self.stop_typing();
                self.hover.dismiss();
                self.set_open(false);
                return;
            }
            VK_RETURN if !shift || self.page == Page::Ask => return self.submit(),
            _ => {}
        }
        let Some(editor) = self.editor() else { return };
        let word = |one, many| if control { many } else { one };
        match key {
            VK_RETURN => editor.insert("\n"),
            VK_BACK => editor.erase(word(Move::Left, Move::WordLeft)),
            VK_DELETE => editor.erase(word(Move::Right, Move::WordRight)),
            VK_LEFT => editor.go(word(Move::Left, Move::WordLeft), shift),
            VK_RIGHT => editor.go(word(Move::Right, Move::WordRight), shift),
            VK_HOME | VK_UP => editor.go(Move::Start, shift),
            VK_END | VK_DOWN => editor.go(Move::End, shift),
            VK_A if control => editor.select_all(),
            VK_V if control => {
                if let Ok(text) = clipboard::read(hwnd) {
                    editor.insert(&text);
                }
            }
            VK_C | VK_X
                if control
                    && !editor.selection().is_empty()
                    && clipboard::write(hwnd, &editor.selected()).is_ok()
                    && key == VK_X =>
            {
                editor.insert("");
            }
            _ => {}
        }
    }

    fn wheel(&mut self, up: bool) {
        if !self.is_open() {
            return;
        }
        let change = if up { -WHEEL_STEP } else { WHEEL_STEP };
        let (scroll, room) = match self.page {
            Page::Ask => {
                let answer = self.assistant.turns.last().map_or("", |turn| turn.answer.as_str());
                let height = self.surface.text_height(answer, layout::ANSWER.w);
                let room = height + layout::QUESTION_HEIGHT - layout::ANSWER.h;
                (&mut self.assistant.scroll, if answer.is_empty() { 0.0 } else { room })
            }
            Page::Translate => {
                let turn = self.assistant.translation.as_ref();
                let (_, text) = split_translation(turn.map_or("", |turn| turn.answer.as_str()));
                let height = self.surface.text_height(text, layout::RESULT_TEXT.w);
                (&mut self.assistant.translation_scroll, height - layout::RESULT_TEXT.h)
            }
            _ => (&mut self.assistant.scroll, 0.0),
        };
        if room > 0.0 {
            *scroll = (*scroll + change).clamp(0.0, room);
            self.dirty = true;
            return;
        }
        if self.last_turn.elapsed().as_millis() < PAGE_TURN_MS {
            return;
        }
        self.last_turn = Instant::now();
        let index = Page::ALL.iter().position(|page| *page == self.page).unwrap_or(0);
        let next = if up { index.checked_sub(1) } else { Some(index + 1) };
        if let Some(page) = next.and_then(|next| Page::ALL.get(next)) {
            self.turn_to(*page);
        }
    }

    fn frame(&mut self) -> bool {
        let now_ms = self.started.elapsed().as_millis() as u64;
        if now_ms - self.last_cover_check >= COVER_CHECK_MS {
            self.last_cover_check = now_ms;
            self.covered = full_screen_in_front(self.hwnd);
        }
        self.count_down();
        self.show(!self.hidden && !self.covered);
        if !self.visible {
            return false;
        }

        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        if self.typing && unsafe { GetForegroundWindow() } != self.hwnd {
            self.typing = false;
            self.dirty = true;
        }
        let held = self.drag.is_some() || self.selecting || self.typing;
        let pressed = held || (!self.is_open() && button_down());
        if let Some(open) = self.hover.update(now_ms, self.covers(at), (at.x, at.y), pressed) {
            self.set_open(open);
        }
        if self.is_open() {
            let (x, y) = self.local(at);
            let (width, height) = self.page.size();
            if (0.0..width).contains(&x) && (0.0..height).contains(&y) {
                self.reach = (width, height);
            }
        }
        if self.is_open() && self.drag.is_none() {
            let hot = self.hit(at);
            if hot != self.hot {
                self.dirty = true;
            }
            self.hot = hot;
        }

        self.glide();
        let seconds =
            if self.animating { self.last_frame.elapsed().as_secs_f32() } else { 1.0 / 120.0 };
        self.last_frame = Instant::now();
        let mut springs =
            [&mut self.open, &mut self.wide, &mut self.width, &mut self.height, &mut self.line];
        self.animating = springs.iter().any(|spring| !spring.settled());
        if self.animating {
            let animated = animations_enabled();
            for spring in &mut springs {
                if animated {
                    spring.step(seconds);
                } else {
                    spring.finish();
                }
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
            page: self.page,
            size: (self.width.value(), self.height.value()),
            assistant: &self.assistant,
            typing: self.typing,
            caret_on: self.last_key.elapsed().as_millis() / BLINK_MS % 2 == 0,
            lyrics: &self.lyrics,
            line: self.line.value(),
            timer: &self.timer,
            timer_label: self.timer_label.as_deref(),
        };
        if self.surface.present(self.hwnd, self.center, self.top, &scene).is_err()
            && let Ok(surface) = Surface::new(self.scale)
        {
            self.surface = surface;
        }
    }

    fn schedule(&mut self) {
        let playing = self.snapshot.track.as_ref().is_some_and(|track| track.playing);
        let bars = playing && (!self.is_open() || self.page == Page::Music);
        let wanted = if bars {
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
                self.typing = false;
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
        let finished = matches!(self.timer, Timer::Finished);
        if finished && self.is_open() && !open {
            self.timer = Timer::Idle;
        }
        self.open.set_target(if open { 1.0 } else { 0.0 });
        self.hot = None;
        self.drag = None;
        self.selecting = false;
        if open {
            self.media.send(Command::ReadVolume);
            self.turn_to(if finished { Page::Focus } else { self.page });
        }
        let through = if open { WINDOW_EX_STYLE(0) } else { WS_EX_TRANSPARENT };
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
        self.wide.set_target(if self.snapshot.track.is_some() { 1.0 } else { 0.0 });
        self.follow_lyrics();
        self.dirty = true;
    }

    fn press(&mut self, at: POINT) {
        let Some(hit) = self.hit(at).filter(|_| self.is_open()) else { return };
        self.dirty = true;
        match hit {
            Hit::Previous => self.media.send(Command::Previous),
            Hit::Toggle => self.media.send(Command::Toggle),
            Hit::Next => self.media.send(Command::Next),
            Hit::Seek(_) | Hit::Volume(_) => {
                self.drag = Some(hit);
                self.hot = Some(hit);
                self.slide(at);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Hit::Page(index) => self.turn_to(Page::ALL[index]),
            Hit::Field => {
                self.start_typing();
                self.selecting = true;
                self.point_caret(at, false);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Hit::Send => self.submit(),
            Hit::NewChat => self.assistant.new_chat(),
            Hit::CopyAnswer => {
                if let Some(turn) = self.assistant.turns.last() {
                    let _ = clipboard::write(self.hwnd, &turn.answer);
                }
            }
            Hit::CopyTranslation => {
                if let Some(turn) = &self.assistant.translation {
                    let _ = clipboard::write(self.hwnd, split_translation(&turn.answer).1);
                }
            }
            Hit::PreviousLanguage => {
                self.assistant.change_target(assistant::LANGUAGES.len() - 1);
            }
            Hit::NextLanguage => self.assistant.change_target(1),
            Hit::PasteKey => {
                if !matches!(self.assistant.key, Key::Checking(_)) {
                    self.assistant.try_key(&clipboard::read(self.hwnd).unwrap_or_default());
                }
            }
            Hit::Start(minutes) => {
                self.timer = Timer::start(Instant::now(), Duration::from_secs(minutes * MINUTE));
            }
            Hit::PauseTimer => self.timer.toggle(Instant::now()),
            Hit::CancelTimer => self.timer = Timer::Idle,
            Hit::GetKey => unsafe {
                ShellExecuteW(None, w!("open"), KEY_PAGE, None, None, SW_SHOWNORMAL);
            },
        }
    }

    fn point_caret(&mut self, at: POINT, select: bool) {
        let (x, y) = self.local(at);
        let editor = match self.page {
            Page::Ask => &mut self.assistant.question,
            Page::Translate => &mut self.assistant.source,
            _ => return,
        };
        let index = self.surface.index_at(editor, self.page, x, y);
        editor.go(Move::To(index), select);
        self.dirty = true;
    }

    fn slide(&mut self, at: POINT) {
        if self.selecting {
            return self.point_caret(at, true);
        }
        let (x, _) = self.local(at);
        match &mut self.drag {
            Some(Hit::Seek(part)) => {
                let player = self.page.player().unwrap_or(&layout::PLAYER);
                *part = layout::along(&player.seek, x);
            }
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
        self.selecting = false;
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
    [VK_LBUTTON, VK_RBUTTON].iter().any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } < 0)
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
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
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
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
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
        let mut at = POINT { x: lparam.0 as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 };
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
            with_app(|app| {
                app.drag = None;
                app.selecting = false;
            });
        }
        WM_ASSISTANT => {
            with_app(|app| {
                app.assistant.receive();
                app.dirty = true;
            });
        }
        WM_LYRICS => {
            with_app(|app| {
                app.lyrics.receive();
                app.dirty = true;
            });
        }
        WM_CHAR => {
            with_app(|app| {
                let unit = wparam.0 as u16;
                let units = match app.high_surrogate.take() {
                    Some(high) => vec![high, unit],
                    None => vec![unit],
                };
                match char::decode_utf16(units).next() {
                    Some(Ok(letter)) => app.letter(letter),
                    _ => app.high_surrogate = Some(unit),
                }
            });
        }
        WM_KEYDOWN => {
            with_app(|app| app.key(VIRTUAL_KEY(wparam.0 as u16)));
        }
        WM_MOUSEWHEEL => {
            with_app(|app| app.wheel((wparam.0 >> 16) as i16 > 0));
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
                let _ = TranslateMessage(&message);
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
