#![cfg_attr(not(test), windows_subsystem = "windows")]

mod agents;
mod assistant;
mod clipboard;
mod clock;
mod drag;
mod editor;
mod files;
mod gemini;
mod history;
mod hooks;
mod hover;
mod http;
mod json;
mod layout;
mod lyrics;
mod media;
mod motion;
mod picture;
mod render;
mod report;
mod screen;
mod settings;
mod startup;
mod store;
mod system;
mod timer;
mod tray;
mod vault;
mod volume;
mod weather;

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, RevokeDragDrop};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result, w};

use agents::{Agents, News};
use assistant::{Assistant, Key, WM_ASSISTANT, split_translation};
use clock::{Clocks, ZONES};
use editor::{Editor, Move};
use files::{Files, Look, WM_FILES};
use history::{History, WM_CLIPBOARD};
use hover::Hover;
use layout::{Hit, Page};
use lyrics::{Lyrics, WM_LYRICS};
use media::{Command, Media, Snapshot, WM_MEDIA};
use motion::Spring;
use render::{Change, Scene, Surface};
use report::Report;
use screen::WM_SCREEN;
use settings::{Card, Settings, Spot};
use system::Monitor;
use timer::Timer;
use weather::{Found, WM_WEATHER, Weather};

const POLL: usize = 1;
const REDRAW: usize = 2;
const POLL_MS: u32 = 15;
const HIDDEN_POLL_MS: u32 = 500;
const BARS_MS: u32 = 33;
const PLAYER_MS: u32 = 250;
const COVER_CHECK_MS: u64 = 500;
const MINUTE: u64 = 60;
const TYPING_PAUSE_MS: u128 = 600;
const BLINK_MS: u128 = 530;
const PAGE_TURN_MS: u128 = 220;
const WHEEL_STEP: f32 = 36.0;
const LONGEST_GLIDE: f32 = 4.0;
const NOTICE_MS: u128 = 2200;
const CATCH_MS: u128 = 120;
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
    with_app(|app| {
        app.hidden = !app.hidden;
        app.follow_lyrics();
    });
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

pub fn files_arrive(at: POINT) -> bool {
    with_app(|app| app.offer(at)).unwrap_or(false)
}

pub fn files_leave() {
    with_app(|app| {
        app.dropping = None;
        app.dirty = true;
    });
}

pub fn files_dropped(at: POINT, paths: &[String]) {
    with_app(|app| app.take_files(at, paths));
}

pub fn area_chosen(area: Option<RECT>) {
    with_app(|app| app.scan(area));
}

struct App {
    hwnd: HWND,
    settings: Settings,
    pages: Vec<Page>,
    weather: Weather,
    clocks: Clocks,
    monitor: Monitor,
    rearranged: bool,
    retranslate: bool,
    choosing: bool,
    scans: Sender<Result<String>>,
    scanned: Receiver<Result<String>>,
    notice: Option<(&'static str, Instant)>,
    files: Files,
    history: History,
    scroll: f32,
    dropping: Option<Page>,
    lifted: Option<(usize, POINT)>,
    carrying_out: bool,
    carried_since: Option<Instant>,
    pressed_outside: bool,
    was_down: bool,
    through: bool,
    assistant: Assistant,
    agents: Agents,
    news: Option<News>,
    bubble: Spring,
    called: Option<layout::Rect>,
    page: Page,
    from: (Page, f32),
    forward: bool,
    turn: Spring,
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
    minute: u16,
    hover: Hover,
    open: Spring,
    wide: Spring,
    strip: Spring,
    played: Option<Instant>,
    waiting: Option<(String, Instant)>,
    tints: (render::Tint, render::Tint),
    fade: Spring,
    scale: f32,
    area: layout::Rect,
    share: (f32, f32),
    grab: (f32, f32),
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
        let (scale, area) = placement();
        let now = Instant::now();
        let (mut width, mut height) = (Spring::default(), Spring::default());
        width.set_target(Page::Music.size().0);
        height.set_target(Page::Music.size().1);
        width.finish();
        height.finish();
        let preview =
            [layout::PREVIEW.0, layout::PREVIEW.1].map(|side| (side * scale).ceil() as u32);
        let mut turn = Spring::default();
        turn.set_target(1.0);
        turn.finish();
        let settings = Settings::load();
        let (scans, scanned) = channel();
        Ok(Self {
            hwnd,
            pages: settings.visible(),
            settings,
            weather: Weather::new(hwnd),
            clocks: Clocks::default(),
            monitor: Monitor::default(),
            rearranged: false,
            retranslate: false,
            choosing: false,
            scans,
            scanned,
            notice: None,
            files: Files::new(hwnd),
            history: History::new(hwnd, preview.into()),
            scroll: 0.0,
            dropping: None,
            lifted: None,
            carrying_out: false,
            carried_since: None,
            pressed_outside: false,
            was_down: false,
            through: true,
            assistant: Assistant::new(hwnd),
            agents: Agents::default(),
            news: None,
            bubble: Spring::default(),
            called: None,
            page: Page::Music,
            from: (Page::Music, 0.0),
            forward: true,
            turn,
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
            minute: 0,
            hover: Hover::default(),
            open: Spring::default(),
            wide: Spring::default(),
            strip: Spring::default(),
            played: None,
            waiting: None,
            tints: (render::tint(None), render::tint(None)),
            fade: Spring::default(),
            scale,
            area,
            share: layout::HOME,
            grab: (0.0, 0.0),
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
        let (scale, area) = placement();
        if scale != self.scale
            && let Ok(surface) = Surface::new(scale)
        {
            self.surface = surface;
            self.scale = scale;
        }
        self.area = area;
        self.dirty = true;
    }

    fn is_open(&self) -> bool {
        self.open.target() > 0.5
    }

    fn pointer(&self, at: POINT) -> (f32, f32) {
        (at.x as f32 / self.scale, at.y as f32 / self.scale)
    }

    fn local(&self, at: POINT) -> (f32, f32) {
        let (x, y) = self.pointer(at);
        let body = layout::place(&self.area, self.share, self.page.size(), layout::GAP);
        (x - body.x, y - body.y)
    }

    fn covers(&self, at: POINT) -> bool {
        let (x, y) = self.pointer(at);
        let closed = layout::closed(self.wide.target(), self.strip.target());
        layout::place(&self.area, self.share, closed, 0.0).contains(x, y)
            || (self.is_open() && layout::covers(&self.area, self.share, self.reach, x, y))
    }

    fn hit(&self, at: POINT) -> Option<Hit> {
        let (x, y) = self.local(at);
        let ready = match self.page {
            Page::Focus => self.timer.is_counting(),
            _ => self.assistant.ready(),
        };
        let widget = || self.widget(x, y);
        let item = || self.page.grid()?.index(self.scroll, x, y).map(Hit::Item);
        layout::hit(self.page, ready, self.pages.len(), x, y)
            .or_else(item)
            .or_else(widget)
            .filter(|hit| self.allowed(*hit))
            .or_else(|| {
                let strip = layout::Rect::new(0.0, 0.0, self.page.size().0, layout::GRIP);
                strip.contains(x, y).then_some(Hit::Grip)
            })
    }

    fn widget(&self, x: f32, y: f32) -> Option<Hit> {
        if self.page != Page::Widgets {
            return None;
        }
        let slot = layout::SLOTS.iter().position(|slot| slot.contains(x, y))?;
        if self.monitor.battery.is_some() && layout::swap(slot).contains(x, y) {
            return Some(Hit::SwapCard(slot));
        }
        match self.settings.cards[slot] {
            Card::Clock => {
                (0..3).find(|row| layout::zone(slot, *row).contains(x, y)).map(Hit::Zone)
            }
            Card::Weather if self.settings.spot.is_none() => Some(Hit::OpenSettings),
            _ => None,
        }
    }

    fn settings_changed(&mut self) {
        self.settings.save();
        self.pages = self.settings.visible();
        self.follow_widgets();
        self.dirty = true;
    }

    fn follow_widgets(&mut self) {
        if !self.is_open() || self.page != Page::Widgets {
            return;
        }
        self.clocks.follow(&self.settings.zones);
        if self.settings.cards.contains(&Card::Weather)
            && let Some(spot) = &self.settings.spot
        {
            self.weather.follow(spot);
        }
    }

    fn choose_spot(&mut self, spot: Spot) {
        self.settings.spot = Some(spot);
        self.weather.forget_search();
        self.stop_typing();
        self.settings_changed();
    }

    fn rearrange(&mut self, at: POINT) {
        let (x, y) = self.local(at);
        let Some(from) = self.lifted.map(|(index, _)| index) else { return };
        let to = (0..self.settings.pages.len()).find(|index| layout::chip(*index).contains(x, y));
        if let Some(to) = to.filter(|to| *to != from) {
            self.settings.move_page(from, to);
            self.lifted = Some((to, at));
            self.rearranged = true;
            self.hot = Some(Hit::Chip(to));
            self.dirty = true;
        }
    }

    fn choose_area(&mut self) {
        self.hover.dismiss();
        self.set_open(false);
        self.choosing = screen::choose_area().is_ok();
    }

    fn scan(&mut self, area: Option<RECT>) {
        self.choosing = false;
        if let Some(area) = area {
            let scans = self.scans.clone();
            screen::read(self.hwnd, area, move |text| {
                let _ = scans.send(text);
            });
        }
    }

    fn receive_scan(&mut self) {
        while let Ok(result) = self.scanned.try_recv() {
            let text = match result {
                Err(_) => "Could not read",
                Ok(text) if text.trim().is_empty() => "No text found",
                Ok(text) if clipboard::write(self.hwnd, &text).is_ok() => "Text copied",
                Ok(_) => "Could not copy",
            };
            self.notice = Some((text, Instant::now()));
        }
    }

    fn allowed(&self, hit: Hit) -> bool {
        let track = self.snapshot.track.as_ref();
        match hit {
            Hit::Previous => track.is_some_and(|track| track.can_previous),
            Hit::Next => track.is_some_and(|track| track.can_next),
            Hit::Seek(_) => track.is_some_and(|track| track.can_seek),
            Hit::Toggle => track.is_some(),
            Hit::Volume(_) => track.is_some() && self.snapshot.volume.is_some(),
            Hit::Item(index) => index < self.item_count(),
            Hit::Clear => self.item_count() > 0,
            Hit::Found(row) => {
                matches!(&self.weather.found, Found::Cities(cities) if row < cities.len())
            }
            _ => true,
        }
    }

    fn item_count(&self) -> usize {
        match self.page {
            Page::Clipboard => self.history.clips.len(),
            page => self.files.list(page).len(),
        }
    }

    fn scroll_room(&self) -> f32 {
        self.page.grid().map_or(0.0, |grid| grid.room(self.item_count()))
    }

    fn list_changed(&mut self) {
        self.scroll = self.scroll.min(self.scroll_room());
        if self.is_open() && matches!(self.page, Page::Shelf | Page::Launch) {
            self.files.show(self.page, (layout::ICON * self.scale).round() as u32);
        }
        self.dirty = true;
    }

    fn offer(&mut self, at: POINT) -> bool {
        if self.carrying_out {
            return false;
        }
        if !self.is_open() {
            self.hover.hold_open();
            self.set_open(true);
        }
        if self.dropping.is_none() {
            self.turn_to(Page::Shelf);
        }
        let zone = Some(layout::drop_zone(self.local(at).0));
        self.dirty |= zone != self.dropping;
        self.dropping = zone;
        true
    }

    fn take_files(&mut self, at: POINT, paths: &[String]) {
        let page = layout::drop_zone(self.local(at).0);
        self.dropping = None;
        self.files.add(page, paths);
        self.turn_to(page);
    }

    fn lift(&mut self, at: POINT) -> Option<String> {
        let (index, from) = self.lifted?;
        let limit = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
        let moved = (at.x - from.x).abs() > limit.0 || (at.y - from.y).abs() > limit.1;
        if !moved || self.page != Page::Shelf {
            return None;
        }
        self.lifted = None;
        let item = self.files.list(self.page).get(index)?;
        if !matches!(item.look, Look::Ready(_)) {
            return None;
        }
        self.carrying_out = true;
        Some(item.path.clone())
    }

    fn change_zone(&mut self, row: usize, step: usize) {
        self.settings.zones[row] = (self.settings.zones[row] + step) % ZONES.len();
        self.settings_changed();
    }

    fn put_down(&mut self) {
        self.carrying_out = false;
        self.dirty = true;
    }

    fn remove(&mut self, at: POINT) {
        if let Some(Hit::Zone(row)) = self.hit(at).filter(|_| self.is_open()) {
            return self.change_zone(row, ZONES.len() - 1);
        }
        if let Some(Hit::Item(index)) = self.hit(at).filter(|_| self.is_open())
            && matches!(self.page, Page::Shelf | Page::Launch)
        {
            self.lifted = None;
            self.files.remove(self.page, index);
            self.list_changed();
        }
    }

    fn watch_for_files(&mut self, inside: bool, at: POINT) {
        let down = button_down();
        if down && !self.was_down {
            self.pressed_outside = !inside;
        }
        self.was_down = down;
        if !down && self.dropping.take().is_some() {
            self.dirty = true;
        }
        if self.is_open() {
            return;
        }
        if !(down && inside && self.pressed_outside) {
            self.carried_since = None;
            return self.let_through(!self.on_bubble(at));
        }
        let since = *self.carried_since.get_or_insert_with(Instant::now);
        self.let_through(since.elapsed().as_millis() < CATCH_MS);
    }

    fn start_turn(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        let place = |page: Page| self.pages.iter().position(|known| *known == page);
        self.forward = place(page) >= place(self.page);
        self.from = (self.page, self.scroll);
        self.turn = Spring::default();
        self.turn.set_target(1.0);
        if self.open.value() < 0.5 {
            self.turn.finish();
        }
    }

    fn turn_to(&mut self, page: Page) {
        self.start_turn(page);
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
        if matches!(page, Page::System | Page::Widgets) {
            self.monitor.rest();
        }
        if page == Page::Agents {
            self.agents.look();
        }
        self.follow_widgets();
        self.scroll = 0.0;
        self.history.copied = false;
        self.list_changed();
        self.lyrics.retry();
        self.follow_lyrics();
    }

    fn follow_lyrics(&mut self) {
        if !self.hidden
            && self.page == Page::Lyrics
            && let Some(track) = &self.snapshot.track
        {
            self.lyrics.follow(track);
        }
    }

    fn hold_strip(&mut self) {
        let track = self.snapshot.track.as_ref();
        if track.is_some_and(|track| track.playing) {
            self.played = Some(Instant::now());
        }
        let already = self.strip.target() > 0.5;
        let stays = self.page == Page::Lyrics
            && track.is_some()
            && self.played.is_some_and(|played| self.lyrics.stay(already, played.elapsed()));
        self.strip.set_target(if stays { 1.0 } else { 0.0 });
    }

    fn glide(&mut self) {
        let Some((position, _)) =
            self.snapshot.track.as_ref().and_then(|track| track.progress(Instant::now()))
        else {
            return;
        };
        if self.page != Page::Lyrics {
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

    fn follow_agents(&mut self) {
        if self.is_open() && self.page == Page::Agents {
            self.agents.seen();
        }
        let news = self.agents.news(Instant::now()).cloned();
        self.bubble.set_target(if news.is_some() { 1.0 } else { 0.0 });
        if news.is_some() && news != self.news {
            self.news = news;
            self.dirty = true;
        }
    }

    fn on_bubble(&self, at: POINT) -> bool {
        let (x, y) = self.pointer(at);
        self.bubble.target() > 0.5 && self.surface.bubble.is_some_and(|place| place.contains(x, y))
    }

    fn answer_call(&mut self) {
        self.called = self.surface.bubble;
        self.hover.hold_open();
        if !self.is_open() {
            self.set_open(true);
        }
        self.turn_to(Page::Agents);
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
        self.notice = self.notice.filter(|(_, since)| since.elapsed().as_millis() < NOTICE_MS);
        let notice = self.notice.map(|(text, _)| text.to_string());
        let label = notice.or_else(|| self.timer.label(now));
        if label != self.timer_label {
            self.timer_label = label;
            self.dirty = true;
        }
        let minute = unsafe { GetLocalTime() }.wMinute;
        if minute != self.minute {
            self.minute = minute;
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
            Page::Settings => Some(&mut self.weather.query),
            _ => None,
        }
    }

    fn submit(&mut self) {
        match self.page {
            Page::Ask => self.assistant.ask(),
            Page::Translate => {
                self.retranslate = false;
                self.assistant.translate();
            }
            Page::Settings => self.weather.search(),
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
        self.retranslate = self.page == Page::Translate;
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
            VK_RETURN if !shift || self.page != Page::Translate => return self.submit(),
            _ => {}
        }
        self.retranslate = self.page == Page::Translate;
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
            _ => {
                let room = self.scroll_room();
                (&mut self.scroll, room)
            }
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
        let index = self.pages.iter().position(|page| *page == self.page).unwrap_or(0);
        let next = if up { index.checked_sub(1) } else { Some(index + 1) };
        if let Some(page) = next.and_then(|next| self.pages.get(next)) {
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
        if self.waiting.is_some() {
            self.refresh();
        }
        if self.retranslate && self.last_key.elapsed().as_millis() >= TYPING_PAUSE_MS {
            self.retranslate = false;
            self.assistant.translate_changes();
            self.dirty = true;
        }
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
        self.follow_agents();
        let (x, y) = self.pointer(at);
        self.called = self.called.filter(|place| place.contains(x, y));
        let inside = (self.covers(at) || self.called.is_some()) && !self.choosing;
        self.watch_for_files(inside, at);
        let held = self.drag.is_some() || self.selecting || self.typing || self.lifted.is_some();
        let pressed = held || (!self.is_open() && button_down());
        if let Some(open) = self.hover.update(now_ms, inside, (at.x, at.y), pressed) {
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
            let hot = self.hit(at).filter(|_| self.dropping.is_none());
            if hot != self.hot {
                self.dirty = true;
            }
            self.hot = hot;
        }

        self.hold_strip();
        self.glide();
        if self.is_open()
            && matches!(self.page, Page::System | Page::Widgets)
            && self.monitor.measure()
        {
            self.dirty = true;
        }
        let seconds =
            if self.animating { self.last_frame.elapsed().as_secs_f32() } else { 1.0 / 120.0 };
        self.last_frame = Instant::now();
        let mut springs = [
            &mut self.open,
            &mut self.wide,
            &mut self.strip,
            &mut self.width,
            &mut self.height,
            &mut self.line,
            &mut self.fade,
            &mut self.bubble,
            &mut self.turn,
        ];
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
            turn: Change {
                from: self.from.0,
                scroll: self.from.1,
                part: self.turn.value(),
                forward: self.forward,
            },
            open: self.open.value(),
            wide: self.wide.value(),
            strip: self.strip.value(),
            tint: self.tint(),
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
            files: &self.files,
            history: &self.history,
            scroll: self.scroll,
            dropping: self.dropping,
            pages: &self.pages,
            settings: &self.settings,
            weather: &self.weather,
            clocks: &self.clocks,
            monitor: &self.monitor,
            agents: &self.agents,
            bubble: self.bubble.value(),
            news: self.news.as_ref(),
        };
        if self.surface.present(self.hwnd, &self.area, self.share, &scene).is_err()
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
            let known = self.pages.contains(&self.page);
            let page = if known { self.page } else { self.pages[0] };
            self.turn_to(if finished { Page::Focus } else { page });
        }
        self.lifted = None;
        self.dropping = None;
        if !open {
            self.files.forget_looks();
        }
        self.let_through(!open);
    }

    fn let_through(&mut self, through: bool) {
        if through == self.through {
            return;
        }
        self.through = through;
        let through = if through { WS_EX_TRANSPARENT } else { WINDOW_EX_STYLE(0) };
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, (STYLE | through).0 as isize);
        }
    }

    fn refresh(&mut self) {
        let dragged = match self.drag {
            Some(Hit::Volume(_)) => Some(self.snapshot.volume),
            _ => None,
        };
        let fresh = self.media.snapshot();
        let wait = media::wait_for(self.snapshot.track.as_ref(), fresh.track.as_ref());
        if !wait.is_zero() {
            let title = fresh.track.as_ref().map_or("", |track| track.title.as_str());
            let started = match &self.waiting {
                Some((waited, started)) if waited == title => *started,
                _ => Instant::now(),
            };
            self.waiting = Some((title.to_string(), started));
            if started.elapsed() < wait {
                return;
            }
        }
        self.waiting = None;
        self.snapshot = fresh;
        if let Some(volume) = dragged {
            self.snapshot.volume = volume;
        }
        self.wide.set_target(if self.snapshot.track.is_some() { 1.0 } else { 0.0 });
        let tint = render::tint(self.snapshot.track.as_ref());
        if tint != self.tints.1 {
            self.tints = (self.tint(), tint);
            self.fade = Spring::default();
            self.fade.set_target(1.0);
        }
        self.follow_lyrics();
        self.dirty = true;
    }

    fn tint(&self) -> render::Tint {
        let (from, to) = &self.tints;
        let part = self.fade.value().clamp(0.0, 1.0);
        std::array::from_fn(|shade| {
            std::array::from_fn(|channel| {
                layout::mix(from[shade][channel], to[shade][channel], part)
            })
        })
    }

    fn press(&mut self, at: POINT) {
        if self.on_bubble(at) {
            return self.answer_call();
        }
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
            Hit::Grip => {
                self.drag = Some(hit);
                self.hot = Some(hit);
                self.grab = self.local(at);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Hit::Page(index) => self.turn_to(self.pages[index]),
            Hit::Field => {
                self.start_typing();
                self.selecting = true;
                self.point_caret(at, false);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Hit::Connect(index) => self.agents.toggle(index),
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
            Hit::Item(index) if self.page == Page::Clipboard => {
                self.history.copy(index);
                self.scroll = 0.0;
            }
            Hit::Scan => self.choose_area(),
            Hit::SwapCard(slot) => {
                self.settings.swap_card(slot);
                self.settings_changed();
            }
            Hit::Zone(row) => self.change_zone(row, 1),
            Hit::OpenSettings => self.turn_to(Page::Settings),
            Hit::MyLocation => self.choose_spot(Spot::Here),
            Hit::Found(row) => {
                if let Found::Cities(cities) = &self.weather.found {
                    let city = cities[row].clone();
                    let (latitude, longitude) = (city.latitude, city.longitude);
                    self.choose_spot(Spot::City { name: city.name, latitude, longitude });
                }
            }
            Hit::Item(index) | Hit::Chip(index) => {
                self.rearranged = false;
                self.lifted = Some((index, at));
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Hit::Clear => {
                match self.page {
                    Page::Clipboard => self.history.clips.clear(),
                    page => self.files.clear(page),
                }
                self.list_changed();
            }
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
            Page::Settings => &mut self.weather.query,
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
        if self.lifted.is_some() && self.page == Page::Settings {
            return self.rearrange(at);
        }
        if self.drag == Some(Hit::Grip) {
            let (x, y) = self.pointer(at);
            let corner = (x - self.grab.0, y - self.grab.1);
            self.share = layout::share(&self.area, corner, self.page.size(), layout::GAP);
            self.dirty = true;
            return;
        }
        let (x, _) = self.local(at);
        match &mut self.drag {
            Some(Hit::Seek(part)) => {
                let player = self.page.player().unwrap_or(&layout::PLAYER);
                *part = layout::along(&player.seek, x);
            }
            Some(Hit::Volume(level)) => {
                *level = layout::along(&layout::VOLUME, x);
                self.snapshot.volume = Some(*level);
                self.media.send(Command::Volume(*level));
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn release(&mut self, at: POINT) {
        self.selecting = false;
        let lifted = self.lifted.take().map(|(index, _)| index);
        if let Some(index) = lifted.filter(|_| self.page == Page::Settings) {
            if self.rearranged {
                self.settings_changed();
            } else if self.hit(at) == Some(Hit::Chip(index)) {
                self.settings.pages[index].1 ^= true;
                self.settings_changed();
            }
        } else if let Some(index) = lifted
            && self.hit(at) == Some(Hit::Item(index))
        {
            files::open(self.files.list(self.page)[index].path.clone());
            self.hover.dismiss();
            self.set_open(false);
        }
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

fn placement() -> (f32, layout::Rect) {
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut unused) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        let scale = dpi as f32 / 96.0;
        let (left, right) =
            (info.rcMonitor.left as f32 / scale, info.rcMonitor.right as f32 / scale);
        let (top, bottom) = (info.rcMonitor.top as f32 / scale, info.rcWork.bottom as f32 / scale);
        (scale, layout::Rect::new(left, top, right - left, bottom - top))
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
            with_app(|app| app.carrying_out && app.frame());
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
            let lifted = with_app(|app| {
                app.slide(at);
                app.lift(at)
            });
            if let Some(path) = lifted.flatten() {
                let _ = drag::carry_out(hwnd, &path);
                with_app(App::put_down);
            }
        }
        WM_RBUTTONUP => {
            let at = at();
            with_app(|app| app.remove(at));
        }
        WM_LBUTTONUP => {
            let at = at();
            with_app(|app| app.release(at));
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED => {
            with_app(|app| {
                app.drag = None;
                app.selecting = false;
                app.lifted = None;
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
        WM_CLIPBOARDUPDATE => {
            with_app(|app| app.history.changed());
        }
        WM_CLIPBOARD => {
            with_app(|app| {
                app.history.receive();
                app.list_changed();
            });
        }
        WM_COPYDATA => {
            let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() };
            let Some(data) = data.filter(|data| data.dwData == report::MARK) else {
                return LRESULT(0);
            };
            let (start, length) = (data.lpData as *const u8, data.cbData as usize);
            if start.is_null() {
                return LRESULT(0);
            }
            let bytes = unsafe { std::slice::from_raw_parts(start, length) };
            if let Some(report) = std::str::from_utf8(bytes).ok().and_then(Report::read) {
                with_app(|app| {
                    app.agents.receive(report, Instant::now());
                    app.dirty = true;
                });
            }
            return LRESULT(1);
        }
        WM_WEATHER => {
            with_app(|app| {
                app.weather.receive();
                app.dirty = true;
            });
        }
        WM_SCREEN => {
            with_app(App::receive_scan);
        }
        WM_FILES => {
            with_app(|app| {
                app.files.receive();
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
    let mut words = std::env::args().skip(1);
    match (words.next().as_deref(), words.next()) {
        (Some("--report"), Some(agent)) => {
            report::send(&agent);
            return Ok(());
        }
        (Some("--disconnect"), _) => {
            hooks::disconnect_all();
            return Ok(());
        }
        _ => {}
    }
    unsafe {
        let _single = CreateMutexW(None, false, w!("Inlet.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;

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
        let _ = drag::accept(hwnd);
        #[cfg(not(debug_assertions))]
        startup::follow_moved_program();
        let _tray = tray::Tray::new()?;

        let mut message = MSG::default();
        loop {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    let app = APP.take();
                    let _ = RevokeDragDrop(hwnd);
                    let _ = DestroyWindow(hwnd);
                    drop(app);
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
