use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{HSTRING, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::agents::{Agents, News, State as Doing, age};
use crate::assistant::{Assistant, Key, LANGUAGES, Status, Turn, split_translation};
use crate::clock::{Clocks, first_day_of_week, month};
use crate::editor::Editor;
use crate::files::{Files, Look, MOST};
use crate::history::{Content, History};
use crate::hooks::{Agent, Link};
use crate::layout::{self, Hit, Page, Player, Rect, mix};
use crate::lyrics::{Line, Lyrics, State};
use crate::media::{Art, Snapshot, Track};
use crate::picture::Picture;
use crate::settings::{Card, Settings, Spot};
use crate::system::{Monitor, rate_text};
use crate::timer::Timer;
use crate::weather::{Found, State as Sky, Weather};

const CANVAS_WIDTH: f32 = layout::WIDEST.0 + 2.0 * layout::OVERSHOOT + layout::BUBBLE_ROOM;
const BODY_ROOM: f32 = layout::WIDEST.0 / 2.0 + layout::OVERSHOOT;
const CANVAS_HEIGHT: f32 = layout::WIDEST.1 + layout::GAP + layout::OVERSHOOT;
const DETACH: f32 = 0.25;
const EMPTY_LINE: f32 = 19.0;
const LINE_GAP: f32 = 5.0;
const NEXT_LINE: f32 = 0.65;
const LYRIC_SIZE: f32 = 14.0;
const TIGHTEST: f32 = 0.76;
const FITTED_LINES: usize = 4;
const FADE: f32 = 26.0;
const SLIDE: f32 = 56.0;
const SELECTION: [f32; 3] = [0.2, 0.45, 0.95];
const BOX: f32 = 0.085;
const GLASS: f32 = 0.95;
const DUSK: [[f32; 3]; 2] = [[0.2, 0.165, 0.38], [0.08, 0.22, 0.27]];
const WHITE: [f32; 3] = [1.0; 3];
const CLIP_LETTERS: usize = 160;
const BLACK: [f32; 3] = [0.0; 3];
const GIB: f64 = (1u64 << 30) as f64;
const DAYS: [&str; 7] =
    ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub type Tint = [[f32; 3]; 3];

pub fn tint(track: Option<&Track>) -> Tint {
    let art = track.and_then(|track| track.art.as_ref());
    art.map_or([BLACK, DUSK[0], DUSK[1]], |art| [art.accent, art.shades[0], art.shades[1]])
}

#[derive(Clone, Copy)]
pub struct Change {
    pub from: Page,
    pub scroll: f32,
    pub part: f32,
    pub forward: bool,
}

#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub turn: Change,
    pub tint: Tint,
    pub open: f32,
    pub wide: f32,
    pub strip: f32,
    pub snapshot: &'a Snapshot,
    pub hot: Option<Hit>,
    pub seeking: Option<f32>,
    pub seconds: f32,
    pub page: Page,
    pub size: (f32, f32),
    pub assistant: &'a Assistant,
    pub typing: bool,
    pub caret_on: bool,
    pub lyrics: &'a Lyrics,
    pub line: f32,
    pub timer: &'a Timer,
    pub timer_label: Option<&'a str>,
    pub files: &'a Files,
    pub history: &'a History,
    pub scroll: f32,
    pub dropping: Option<Page>,
    pub pages: &'a [Page],
    pub settings: &'a Settings,
    pub weather: &'a Weather,
    pub clocks: &'a Clocks,
    pub monitor: &'a Monitor,
    pub agents: &'a Agents,
    pub bubble: f32,
    pub news: Option<&'a News>,
}

struct Fonts {
    factory: IDWriteFactory,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    small: IDWriteTextFormat,
    time: IDWriteTextFormat,
    closed: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    large_icon: IDWriteTextFormat,
    small_icon: IDWriteTextFormat,
    lyric: IDWriteTextFormat,
    clock: IDWriteTextFormat,
    large: IDWriteTextFormat,
    date: IDWriteTextFormat,
    number: IDWriteTextFormat,
    emoji: IDWriteTextFormat,
}

pub struct Surface {
    scale: f32,
    middle: f32,
    pub bubble: Option<Rect>,
    dc: HDC,
    memory: HBITMAP,
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: Fonts,
    art: Option<(Arc<Art>, ID2D1BitmapBrush)>,
    fitted: RefCell<Vec<(String, f32, Option<IDWriteTextLayout>)>>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.memory.into());
        }
    }
}

impl Surface {
    pub fn new(scale: f32) -> Result<Self> {
        unsafe {
            let width = (CANVAS_WIDTH * scale).ceil() as i32;
            let height = (CANVAS_HEIGHT * scale).ceil() as i32;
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
            let memory = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(dc, memory.into());

            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                ..Default::default()
            })?;
            target.BindDC(dc, &RECT { left: 0, top: 0, right: width, bottom: height })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&color(WHITE, 1.0), None)?;
            Ok(Self {
                scale,
                middle: BODY_ROOM,
                bubble: None,
                dc,
                memory,
                factory,
                target,
                brush,
                fonts: Fonts::new()?,
                art: None,
                fitted: RefCell::default(),
            })
        }
    }

    pub fn present(
        &mut self,
        hwnd: HWND,
        area: &Rect,
        share: (f32, f32),
        scene: &Scene,
    ) -> Result<()> {
        let closed = layout::closed(scene.wide, scene.strip);
        let width = mix(closed.0, scene.size.0, scene.open);
        let height = mix(closed.1, scene.size.1, scene.open);
        let resting = layout::place(area, share, closed, 0.0);
        let sides = (resting.x - area.x).min(area.x + area.w - resting.x - resting.w);
        let attached = share.1 == 0.0 && sides >= layout::CLOSED_EAR;
        let ear = if attached {
            layout::CLOSED_EAR * (1.0 - scene.open / DETACH).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let detached = ((scene.open - DETACH) / (1.0 - DETACH)).max(0.0);
        let radius = mix(layout::CLOSED_RADIUS, layout::OPEN_RADIUS, scene.open).max(0.0);
        let corner = if attached { layout::OPEN_RADIUS * detached.min(1.0) } else { radius };
        let outline = if attached { detached.min(1.0) } else { 1.0 };
        let gap = layout::GAP * detached;
        let there = layout::place(area, share, (width, height), gap);
        let news = scene.news.filter(|_| scene.bubble > 0.0);
        let bubble = news.map(|news| self.bubble_size(news));
        let on_left = there.x - area.x >= layout::BUBBLE_ROOM;
        self.middle = if on_left { CANVAS_WIDTH - BODY_ROOM } else { BODY_ROOM };
        let body = Rect::new(self.middle - width / 2.0, gap, width, height);
        let bubble = bubble.map(|width| {
            let away = layout::BUBBLE_GAP + ear - 24.0 * (1.0 - scene.bubble);
            let x = if on_left { body.x - away - width } else { body.x + body.w + away };
            Rect::new(x, body.y + 3.0, width, layout::BUBBLE.1)
        });

        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&color([0.0; 3], 0.0)));
            let shape = self.shape(&body, ear, corner, radius)?;
            if let (Some(bubble), Some(news)) = (&bubble, news) {
                self.bubble(bubble, news, scene.bubble.clamp(0.0, 1.0))?;
            }
            self.target.FillGeometry(&shape, &self.backdrop(&body, scene)?, None);
            self.target.PushAxisAlignedClip(&bounds(&body), D2D1_ANTIALIAS_MODE_ALIASED);
            self.content(&body, scene)?;
            self.target.PopAxisAlignedClip();
            if outline > 0.0 {
                self.brush.SetColor(&color(WHITE, 0.12 * outline));
                self.target.DrawGeometry(&shape, &self.brush, 1.0, None);
            }
            self.target.EndDraw(None, None)?;

            let ends = |place: &Rect, room: f32| (place.x - room, place.x + place.w + room);
            let (mut left, mut right) = ends(&body, ear + 1.0);
            if let Some(bubble) = &bubble {
                let (from, to) = ends(bubble, 1.0);
                (left, right) = (left.min(from), right.max(to));
            }
            let left = (left * self.scale).floor() as i32;
            let right = (right * self.scale).ceil() as i32;
            let canvas = (self.middle * self.scale).round() as i32;
            self.bubble = bubble.map(|bubble| Rect {
                x: bubble.x - self.middle + there.x + there.w / 2.0,
                y: bubble.y - gap + there.y,
                ..bubble
            });
            let center = ((there.x + there.w / 2.0) * self.scale).round() as i32;
            let top = ((there.y - gap) * self.scale).round() as i32;
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&POINT { x: center - canvas + left, y: top }),
                Some(&SIZE {
                    cx: right - left,
                    cy: ((body.y + height + 1.0) * self.scale).ceil() as i32,
                }),
                Some(self.dc),
                Some(&POINT { x: left, y: 0 }),
                COLORREF(0),
                Some(&BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                    ..Default::default()
                }),
                ULW_ALPHA,
            )
        }
    }

    unsafe fn backdrop(&self, body: &Rect, scene: &Scene) -> Result<ID2D1LinearGradientBrush> {
        let open = scene.open.clamp(0.0, 1.0);
        let [_, first, last] = scene.tint;
        let middle = [0, 1, 2].map(|channel| 0.25 * (first[channel] + last[channel]));
        let stops = [(0.0, first), (0.55, middle), (1.0, last)].map(|(position, shade)| {
            let shade = shade.map(|channel| channel * open);
            D2D1_GRADIENT_STOP { position, color: color(shade, mix(1.0, GLASS, open)) }
        });
        unsafe {
            let stops = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: vector(body.x, body.y),
                    endPoint: vector(body.x + body.w, body.y + body.h),
                },
                None,
                &stops,
            )
        }
    }

    unsafe fn shape(
        &self,
        body: &Rect,
        ear: f32,
        corner: f32,
        radius: f32,
    ) -> Result<ID2D1PathGeometry> {
        const CURVE: f32 = 0.5523;
        unsafe {
            let (left, top, right, bottom) = (body.x, body.y, body.x + body.w, body.y + body.h);
            let radius = radius.min(body.h - ear.max(corner)).max(0.0);
            let (e, c, r) = (ear * (1.0 - CURVE), corner * (1.0 - CURVE), radius * (1.0 - CURVE));
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let curve = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: point(a),
                    point2: point(b),
                    point3: point(c),
                })
            };
            if ear > 0.0 {
                sink.BeginFigure(vector(left - ear, top), D2D1_FIGURE_BEGIN_FILLED);
                curve((left - e, top), (left, top + e), (left, top + ear));
            } else {
                sink.BeginFigure(vector(left + corner, top), D2D1_FIGURE_BEGIN_FILLED);
                curve((left + c, top), (left, top + c), (left, top + corner));
            }
            sink.AddLine(vector(left, bottom - radius));
            curve((left, bottom - r), (left + r, bottom), (left + radius, bottom));
            sink.AddLine(vector(right - radius, bottom));
            curve((right - r, bottom), (right, bottom - r), (right, bottom - radius));
            if ear > 0.0 {
                sink.AddLine(vector(right, top + ear));
                curve((right, top + e), (right + e, top), (right + ear, top));
            } else {
                sink.AddLine(vector(right, top + corner));
                curve((right, top + c), (right - c, top), (right - corner, top));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(path)
        }
    }

    unsafe fn content(&mut self, body: &Rect, scene: &Scene) -> Result<()> {
        unsafe {
            let origin = self.middle - scene.page.size().0 / 2.0;
            let shown = ((scene.open - 0.45) / 0.5).clamp(0.0, 1.0);
            let track = scene.snapshot.track.as_ref();
            let closed = (1.0 - scene.open * 2.5).clamp(0.0, 1.0);
            let wide = scene.wide.clamp(0.0, 1.0);
            let (going, coming) = passing(scene.turn.part);
            let stays = |on: fn(Page) -> bool| {
                let kept = match (on(scene.turn.from), on(scene.page)) {
                    (true, true) => 1.0,
                    (true, false) => going,
                    (false, true) => coming,
                    (false, false) => 0.0,
                };
                mix(wide * closed, wide.max(scene.open.min(1.0)), kept)
            };

            if let Some(track) = track {
                self.glow(scene.tint[0], body, (1.0 - scene.open) * scene.wide)?;
                self.album(track, body, scene, stays(|page| page.player().is_some()))?;
                self.bars(track, body, scene, stays(|page| page == Page::Music));
            }
            if closed > 0.0 {
                let now = GetLocalTime();
                let clock = format!("{:02}:{:02}", now.wHour, now.wMinute);
                let middle = Rect { y: body.y + 1.0, h: layout::IDLE.1, ..*body };
                let label = scene.timer_label.unwrap_or(&clock);
                let strip = scene.strip.clamp(0.0, 1.0);
                self.centered(label, &self.fonts.closed, &middle, closed * (1.0 - strip));
                if let Some(track) = track.filter(|_| strip > 0.0) {
                    self.strip(track, body, scene, closed * strip);
                }
            }
            if shown > 0.0 {
                let side = if scene.turn.forward { SLIDE } else { -SLIDE };
                if going > 0.0 && scene.dropping.is_none() {
                    let old = Scene {
                        page: scene.turn.from,
                        scroll: scene.turn.scroll,
                        hot: None,
                        typing: false,
                        ..*scene
                    };
                    self.page(&old, -side * scene.turn.part, going * shown)?;
                }
                self.page(scene, side * (1.0 - scene.turn.part), coming * shown)?;
                self.target.SetTransform(&Matrix3x2::translation(origin, layout::GAP));
                if scene.hot == Some(Hit::Grip) {
                    self.pill(&layout::handle(scene.page), WHITE, 0.4 * shown);
                }
                self.dots(scene, shown);
                self.target.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        }
    }

    unsafe fn page(&self, scene: &Scene, away: f32, shown: f32) -> Result<()> {
        unsafe {
            let away = (away * self.scale).round() / self.scale;
            let origin = self.middle - scene.page.size().0 / 2.0 + away;
            let track = scene.snapshot.track.as_ref();
            self.target.SetTransform(&Matrix3x2::translation(origin, layout::GAP));
            match (scene.page, track) {
                _ if scene.dropping.is_some() => self.drop_zones(scene, shown),
                (Page::Music, Some(track)) => {
                    self.header(shown)?;
                    self.player(track, &layout::PLAYER, scene, shown)?;
                    self.volume(scene, shown);
                }
                (Page::Music, None) => {
                    self.header(shown)?;
                    let middle = Rect::new(0.0, 60.0, scene.page.size().0, 80.0);
                    self.centered("Nothing playing", &self.fonts.body, &middle, 0.65 * shown);
                }
                (Page::Lyrics, Some(track)) => {
                    self.player(track, &layout::SMALL_PLAYER, scene, shown)?;
                    self.lyrics(scene, shown)?;
                }
                (Page::Lyrics, None) => {
                    let middle = Rect::new(0.0, 0.0, scene.page.size().0, 170.0);
                    self.centered("Nothing playing", &self.fonts.body, &middle, 0.65 * shown);
                }
                (Page::Shelf | Page::Launch, _) => self.tiles(scene, shown)?,
                (Page::Clipboard, _) => self.clips(scene, shown)?,
                (Page::Widgets, _) => self.widgets(scene, shown)?,
                (Page::Calendar, _) => self.calendar(shown),
                (Page::System, _) => self.system(scene, shown),
                (Page::Settings, _) => self.settings(scene, shown)?,
                (Page::Focus, _) => self.focus(scene, shown),
                (Page::Agents, _) => self.agents(scene, shown),
                _ if !scene.assistant.ready() => self.key_setup(scene, shown),
                (Page::Ask, _) => self.ask(scene, shown)?,
                (Page::Translate, _) => self.translate(scene, shown)?,
            }
            Ok(())
        }
    }

    unsafe fn lyrics(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            self.pill(&layout::LYRICS_RULE, WHITE, 0.12 * shown);
            let area = layout::LYRICS;
            let note = match &scene.lyrics.state {
                State::Loading => "Looking for lyrics…",
                State::Missing => "No synced lyrics for this song",
                State::Failed => "The lyrics service did not answer",
                State::Ready(lines) => return self.sung(lines, scene.line, &area, shown),
            };
            self.centered(note, &self.fonts.body, &area, 0.65 * shown);
            Ok(())
        }
    }

    unsafe fn strip(&self, track: &Track, body: &Rect, scene: &Scene, shown: f32) {
        let (lines, current) = match &scene.lyrics.state {
            State::Ready(lines) => (Some(lines), scene.line),
            _ => (None, -1.0),
        };
        let text = |index: isize| match (usize::try_from(index), lines) {
            (Ok(index), Some(lines)) => lines.get(index).map(|line| line.text.as_str()),
            (Ok(0), None) => Some(track.artist.as_str()),
            (Err(_), _) if index == -1 => Some(track.title.as_str()),
            _ => None,
        };
        let top = body.y + layout::STRIP.1 / 2.0 - layout::STRIP_ROW;
        let width = body.w - 2.0 * layout::STRIP_SIDE;
        let row = |away: f32| {
            let y = top + away * layout::STRIP_ROW;
            Rect::new(body.x + layout::STRIP_SIDE, y, width, layout::STRIP_ROW)
        };
        let first = current.floor() as isize;
        for index in first..=first + 2 {
            let away = index as f32 - current;
            let opacity = strip_opacity(away) * shown;
            let covered = scene.timer_label.is_some() && away > 0.5;
            if let Some(text) = text(index).filter(|_| opacity > 0.0 && !covered) {
                unsafe { self.fitted(text, &row(away), opacity) };
            }
        }
        if let Some(label) = scene.timer_label {
            unsafe { self.centered(label, &self.fonts.closed, &row(1.0), 0.8 * shown) };
        }
    }

    unsafe fn fitted(&self, text: &str, place: &Rect, opacity: f32) {
        let mut lines = self.fitted.borrow_mut();
        let known = lines.iter().position(|(known, width, _)| known == text && *width == place.w);
        let index = known.unwrap_or_else(|| {
            let line = unsafe { self.fit(text, place) };
            lines.truncate(FITTED_LINES - 1);
            lines.insert(0, (text.to_string(), place.w, line.ok()));
            0
        });
        if let Some(line) = &lines[index].2 {
            unsafe {
                self.brush.SetColor(&color(WHITE, opacity));
                self.put(line, place.x, place.y);
            }
        }
    }

    unsafe fn fit(&self, text: &str, place: &Rect) -> Result<IDWriteTextLayout> {
        unsafe {
            let line =
                self.paragraph(text, &self.fonts.lyric, f32::from(u16::MAX), place.h, false)?;
            let size = LYRIC_SIZE * (place.w / measured(&line)?.width).clamp(TIGHTEST, 1.0);
            line.SetFontSize(size, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX })?;
            line.SetMaxWidth(place.w)?;
            line.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            Ok(line)
        }
    }

    unsafe fn sung(&self, lines: &[Line], current: f32, area: &Rect, shown: f32) -> Result<()> {
        unsafe {
            let base = current.floor() as isize;
            let around = base - 6..=base + 7;
            let mut rows = Vec::new();
            let (mut top, mut middles) = (0.0, [0.0; 2]);
            for index in around {
                let text = usize::try_from(index).ok().and_then(|index| lines.get(index));
                let row = match text {
                    Some(line) => {
                        Some(self.paragraph(&line.text, &self.fonts.lyric, area.w, 0.0, true)?)
                    }
                    None => None,
                };
                let height = match &row {
                    Some(row) => measured(row)?.height,
                    None => EMPTY_LINE,
                };
                if let Ok(slot) = usize::try_from(index - base)
                    && slot < 2
                {
                    middles[slot] = top + height / 2.0;
                }
                rows.extend(row.map(|row| (index, row, top, height)));
                top += height + LINE_GAP;
            }
            let middle = area.y + area.h / 2.0;
            let shift = middle - mix(middles[0], middles[1], current - current.floor());
            self.target.PushAxisAlignedClip(&bounds(area), D2D1_ANTIALIAS_MODE_ALIASED);
            for (index, row, top, height) in rows {
                let y = top + shift;
                let near = 1.0 - (index as f32 - current).abs().min(1.0);
                let edge = (area.h / 2.0 - (y + height / 2.0 - middle).abs()) / FADE;
                let opacity = mix(0.3, 1.0, near) * edge.clamp(0.0, 1.0);
                self.brush.SetColor(&color(WHITE, opacity * shown));
                self.put(&row, area.x, y);
            }
            self.target.PopAxisAlignedClip();
            Ok(())
        }
    }

    unsafe fn focus(&self, scene: &Scene, shown: f32) {
        unsafe {
            if let Some((left, total)) = scene.timer.progress(Instant::now()) {
                let running = matches!(scene.timer, Timer::Running { .. });
                let label = scene.timer_label.unwrap_or_default();
                let bright = if running { shown } else { 0.5 * shown };
                self.centered(label, &self.fonts.clock, &layout::FOCUS_TIME, bright);
                let part = 1.0 - left.as_secs_f32() / total.as_secs_f32();
                self.slider(&layout::FOCUS_BAR, part, false, bright);
                let pause = if running { "Pause" } else { "Resume" };
                let hot = |hit| scene.hot == Some(hit);
                self.button(pause, &layout::PAUSE_TIMER, hot(Hit::PauseTimer), shown);
                self.button("Cancel", &layout::CANCEL_TIMER, hot(Hit::CancelTimer), shown);
                return;
            }
            let (title, note) = match scene.timer_label {
                Some(label) => (label, "Start another round?"),
                None => ("Focus", "The time left stays in the notch, a sound marks the end"),
            };
            self.centered(title, &self.fonts.title, &layout::FOCUS_TITLE, shown);
            self.centered(note, &self.fonts.body, &layout::FOCUS_NOTE, 0.65 * shown);
            for (place, minutes) in &layout::PRESETS {
                let hot = scene.hot == Some(Hit::Start(*minutes));
                self.button(&format!("{minutes} min"), place, hot, shown);
            }
        }
    }

    fn bubble_size(&self, news: &News) -> f32 {
        let widths = [&news.project[..], news.state.news()].map(|text| self.line_width(text));
        (widths[0] + widths[1] + 42.0).min(layout::BUBBLE.0)
    }

    fn line_width(&self, text: &str) -> f32 {
        unsafe {
            self.paragraph(text, &self.fonts.closed, f32::from(u16::MAX), 0.0, false)
                .and_then(|text| measured(&text))
                .map_or(0.0, |size| size.width.ceil())
        }
    }

    unsafe fn bubble(&self, place: &Rect, news: &News, shown: f32) -> Result<()> {
        unsafe {
            self.pill(place, BLACK, shown);
            let radius = place.h / 2.0;
            self.brush.SetColor(&color(WHITE, 0.16 * shown));
            let edge = D2D1_ROUNDED_RECT { rect: bounds(place), radiusX: radius, radiusY: radius };
            self.target.DrawRoundedRectangle(&edge, &self.brush, 1.0, None);
            let dot = Rect::new(place.x + 11.0, place.y + radius - 4.0, 8.0, 8.0);
            self.pill(&dot, signal(news.state), shown);
            let state = self.line_width(news.state.news()) + 1.0;
            let end = Rect { x: place.x + place.w - state - 10.0, w: state, ..*place };
            let from = dot.x + dot.w + 7.0;
            let name = Rect { x: from, w: (end.x - from - 5.0).max(0.0), ..*place };
            self.text(&news.project, &self.fonts.closed, &name, shown);
            self.text(news.state.news(), &self.fonts.closed, &end, 0.65 * shown);
            Ok(())
        }
    }

    unsafe fn agents(&self, scene: &Scene, shown: f32) {
        unsafe {
            self.text("Agents", &self.fonts.title, &layout::LIST_TITLE, shown);
            let links = &scene.agents.links;
            for (index, agent) in Agent::ALL.into_iter().enumerate() {
                let hot = scene.hot == Some(Hit::Connect(index));
                let place = &layout::CONNECT[index];
                let name = agent.name();
                match links[index] {
                    Link::Absent => {
                        let text = format!("No {name} here");
                        self.centered(&text, &self.fonts.body, place, 0.35 * shown);
                    }
                    Link::Off => self.button(&format!("Connect {name}"), place, hot, shown),
                    Link::On if hot => self.button("Disconnect", place, hot, shown),
                    Link::On => {
                        self.pill(place, signal(Doing::Done), 0.28 * shown);
                        self.centered(&format!("{name} is on"), &self.fonts.body, place, shown);
                    }
                    Link::Trouble => self.button("Settings not readable", place, hot, shown),
                }
            }
            let rows = scene.agents.rows();
            if rows.is_empty() {
                let (title, note) = if links[1] == Link::On {
                    (
                        "Nothing is running",
                        "Codex runs the hooks after you approve them with /hooks",
                    )
                } else if links[0] == Link::On {
                    ("Nothing is running", "Agents show up here when they get a task")
                } else {
                    (
                        "See what your agents do",
                        "Connecting adds small hooks to the settings of the program",
                    )
                };
                self.centered(title, &self.fonts.title, &layout::EMPTY_TITLE, shown);
                self.centered(note, &self.fonts.body, &layout::EMPTY_NOTE, 0.65 * shown);
            }
            let now = Instant::now();
            for (index, session) in rows.into_iter().enumerate() {
                let row = layout::agent(index);
                let part = |x: f32, w: f32| Rect { x: row.x + x, w, ..row };
                let dot = Rect::new(row.x, row.y + row.h / 2.0 - 4.0, 8.0, 8.0);
                self.pill(&dot, signal(session.state), shown);
                self.text(&session.project, &self.fonts.closed, &part(16.0, 122.0), shown);
                let detail = match (session.state, session.detail.as_str()) {
                    (Doing::Working, "") => "Thinking",
                    (Doing::Stopped, _) => "Interrupted",
                    (state, "") => state.news(),
                    (_, detail) => detail,
                };
                let bright = if session.state == Doing::Waiting { 1.0 } else { 0.7 };
                self.text(detail, &self.fonts.body, &part(144.0, 168.0), bright * shown);
                let time = age(now.duration_since(session.since));
                let note = format!("{} · {time}", session.agent.short_name());
                let end = DWRITE_TEXT_ALIGNMENT_TRAILING;
                self.aligned(&note, &self.fonts.small, &part(312.0, 88.0), 0.6 * shown, end);
            }
        }
    }

    unsafe fn drop_zones(&self, scene: &Scene, shown: f32) {
        for ((place, page), (glyph, title)) in
            layout::DROP_ZONES.iter().zip([('\u{E8B7}', "Shelf"), ('\u{E945}', "Quick launch")])
        {
            let chosen = scene.dropping == Some(*page);
            let opacity = if chosen { shown } else { 0.5 * shown };
            let icon = Rect { y: place.y + 34.0, h: 40.0, ..*place };
            let label = Rect { y: icon.y + icon.h, h: 24.0, ..*place };
            unsafe {
                self.rounded(place, 16.0, WHITE, if chosen { 0.2 } else { BOX } * shown);
                self.icon(glyph, &self.fonts.large_icon, &icon, WHITE, opacity);
                self.centered(title, &self.fonts.title, &label, opacity);
            }
        }
    }

    unsafe fn list_header(&self, title: &str, note: &str, scene: &Scene, shown: f32) {
        unsafe {
            let place = match scene.page {
                Page::Clipboard => &layout::CLIP_NOTE,
                _ => &layout::LIST_NOTE,
            };
            self.text(title, &self.fonts.title, &layout::LIST_TITLE, shown);
            self.centered(note, &self.fonts.body, place, 0.6 * shown);
            if scene.page != Page::Launch {
                self.button("Clear all", &layout::CLEAR, scene.hot == Some(Hit::Clear), shown);
            }
        }
    }

    unsafe fn widgets(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            for (slot, card) in scene.settings.cards.iter().enumerate() {
                let place = &layout::SLOTS[slot];
                self.rounded(place, 16.0, WHITE, BOX * shown);
                match card {
                    Card::Weather => self.weather(place, scene, shown)?,
                    Card::Clock => {
                        for (row, (city, time, note)) in scene.clocks.read().iter().enumerate() {
                            let line = layout::zone(slot, row);
                            if scene.hot == Some(Hit::Zone(row)) {
                                self.rounded(&line, 10.0, WHITE, 0.17 * shown);
                            }
                            let spare = if scene.monitor.battery.is_some() { 36.0 } else { 18.0 };
                            let inside = Rect { x: line.x + 9.0, w: line.w - spare, ..line };
                            let upper = Rect { y: line.y + 5.0, h: 18.0, ..inside };
                            let lower = Rect { y: line.y + 22.0, h: 16.0, ..inside };
                            self.text(city, &self.fonts.time, &upper, shown);
                            self.text(note, &self.fonts.small, &lower, 0.65 * shown);
                            let end = DWRITE_TEXT_ALIGNMENT_TRAILING;
                            self.aligned(time, &self.fonts.number, &inside, shown, end);
                        }
                    }
                    Card::Battery => self.battery(place, scene, shown),
                }
                if scene.monitor.battery.is_some() {
                    let hot = scene.hot == Some(Hit::SwapCard(slot));
                    let opacity = if hot { 1.0 } else { 0.4 };
                    let font = &self.fonts.small_icon;
                    self.icon('\u{E76C}', font, &layout::swap(slot), WHITE, opacity * shown);
                }
            }
            Ok(())
        }
    }

    unsafe fn weather(&self, place: &Rect, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let row = |y: f32, h: f32| Rect::new(place.x + 14.0, place.y + y, place.w - 28.0, h);
            let Some(spot) = &scene.settings.spot else {
                let bright = if scene.hot == Some(Hit::OpenSettings) { 1.0 } else { 0.6 };
                self.centered("Weather", &self.fonts.title, &row(48.0, 24.0), shown);
                let note = "Choose a city in Settings";
                self.centered(note, &self.fonts.body, &row(72.0, 20.0), bright * shown);
                return Ok(());
            };
            let title = Rect { w: place.w - 44.0, ..row(9.0, 18.0) };
            self.text(spot.name(), &self.fonts.time, &title, 0.7 * shown);
            let report = match &scene.weather.state {
                Sky::Ready(report) => report,
                Sky::Loading => {
                    self.centered("Loading…", &self.fonts.body, &row(60.0, 24.0), 0.65 * shown);
                    return Ok(());
                }
                Sky::Failed(problem) => {
                    self.centered(problem, &self.fonts.small, &row(60.0, 24.0), 0.6 * shown);
                    return Ok(());
                }
            };
            let now = format!("{:.0}°", report.now + 0.0);
            self.text(&now, &self.fonts.large, &row(32.0, 48.0), shown);
            let sky = self.paragraph(report.picture, &self.fonts.emoji, 60.0, 48.0, false)?;
            self.brush.SetColor(&color(WHITE, shown));
            self.put(&sky, place.x + place.w - 66.0, place.y + 32.0);
            self.text(&report.sky, &self.fonts.time, &row(82.0, 20.0), shown);
            let range = format!(
                "High {:.0}°, low {:.0}°, wind {:.0} m/s",
                report.high + 0.0,
                report.low + 0.0,
                report.wind
            );
            self.text(&range, &self.fonts.small, &row(102.0, 16.0), 0.6 * shown);
            self.text("MET Norway", &self.fonts.small, &row(121.0, 16.0), 0.5 * shown);
            Ok(())
        }
    }

    unsafe fn battery(&self, place: &Rect, scene: &Scene, shown: f32) {
        unsafe {
            let row = |y: f32, h: f32| Rect::new(place.x + 14.0, place.y + y, place.w - 28.0, h);
            self.text("Battery", &self.fonts.time, &row(9.0, 18.0), 0.7 * shown);
            let Some(battery) = &scene.monitor.battery else {
                self.centered("No battery", &self.fonts.body, &row(60.0, 24.0), 0.65 * shown);
                return;
            };
            let level = format!("{}%", battery.percent);
            self.text(&level, &self.fonts.large, &row(32.0, 48.0), shown);
            self.slider(&row(90.0, 5.0), battery.percent as f32 / 100.0, false, shown);
            self.text(&battery.note(), &self.fonts.small, &row(102.0, 16.0), 0.6 * shown);
        }
    }

    unsafe fn calendar(&self, shown: f32) {
        unsafe {
            let today = GetLocalTime();
            let name = MONTHS[(today.wMonth as usize + 11) % 12];
            let area = layout::TODAY;
            let row = |y: f32, h: f32| Rect { y: area.y + y, h, ..area };
            let weekday = DAYS[today.wDayOfWeek as usize % 7];
            self.centered(weekday, &self.fonts.time, &row(0.0, 20.0), 0.6 * shown);
            self.centered(&today.wDay.to_string(), &self.fonts.date, &row(18.0, 76.0), shown);
            let title = format!("{name} {}", today.wYear);
            self.centered(&title, &self.fonts.title, &row(96.0, 22.0), shown);

            let first = first_day_of_week();
            let (lead, days) = month(today.wYear as i64, today.wMonth as i64, first);
            for column in 0..7 {
                let day = DAYS[(first as usize + column + 1) % 7];
                let place = layout::weekday(column);
                self.centered(&day[..2], &self.fonts.small, &place, 0.6 * shown);
            }
            for day in 1..=days {
                let place = layout::day(lead + day - 1);
                let text = day.to_string();
                if day == today.wDay as usize {
                    let side = place.h;
                    let left = place.x + (place.w - side) / 2.0;
                    self.pill(&Rect::new(left, place.y, side, side), WHITE, shown);
                    self.tinted(&text, &place, BLACK, shown);
                } else {
                    self.centered(&text, &self.fonts.body, &place, 0.85 * shown);
                }
            }
        }
    }

    unsafe fn tinted(&self, text: &str, place: &Rect, tint: [f32; 3], opacity: f32) {
        unsafe {
            let _ = self.fonts.body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            self.brush.SetColor(&color(tint, opacity));
            self.draw(text, &self.fonts.body, place);
        }
    }

    unsafe fn system(&self, scene: &Scene, shown: f32) {
        unsafe {
            let monitor = scene.monitor;
            let load = monitor.load.map_or("…".into(), |load| format!("{:.0}%", load * 100.0));
            self.gauge(&layout::gauge(0, 0, false), "Processor", &load, monitor.load, shown);
            let (used, total) = (monitor.memory.0 as f64 / GIB, monitor.memory.1 as f64 / GIB);
            let (memory, part) = match monitor.memory.1 {
                0 => ("…".into(), None),
                _ => (format!("{used:.1} of {total:.0} GB"), Some((used / total) as f32)),
            };
            self.gauge(&layout::gauge(0, 1, false), "Memory", &memory, part, shown);

            let place = layout::gauge(1, 0, monitor.battery.is_none());
            self.gauge(&place, "Network", "", None, shown);
            let half = (place.w - 28.0) / 2.0;
            let rates = monitor.traffic.map(|(down, up)| [rate_text(down), rate_text(up)]);
            let rates = rates.unwrap_or_else(|| ["…".into(), "…".into()]);
            for (index, (glyph, rate)) in ['\u{E74B}', '\u{E74A}'].iter().zip(&rates).enumerate() {
                let x = place.x + 14.0 + half * index as f32;
                let icon = Rect::new(x, place.y + 40.0, 12.0, 18.0);
                self.icon(*glyph, &self.fonts.small_icon, &icon, WHITE, 0.6 * shown);
                let text = Rect::new(x + 17.0, place.y + 40.0, half - 17.0, 18.0);
                self.text(rate, &self.fonts.time, &text, shown);
            }
            if let Some(battery) = &monitor.battery {
                let level = format!("{}%", battery.percent);
                let part = Some(battery.percent as f32 / 100.0);
                self.gauge(&layout::gauge(1, 1, false), &battery.note(), &level, part, shown);
            }
        }
    }

    unsafe fn gauge(&self, place: &Rect, title: &str, value: &str, part: Option<f32>, shown: f32) {
        unsafe {
            self.rounded(place, 14.0, WHITE, BOX * shown);
            let line = Rect::new(place.x + 14.0, place.y + 12.0, place.w - 28.0, 20.0);
            self.text(title, &self.fonts.body, &line, 0.6 * shown);
            let end = DWRITE_TEXT_ALIGNMENT_TRAILING;
            self.aligned(value, &self.fonts.title, &line, shown, end);
            if let Some(part) = part {
                let bar = Rect { y: place.y + 46.0, h: 5.0, ..line };
                self.slider(&bar, part, false, shown);
            }
        }
    }

    unsafe fn settings(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let hot = |hit| scene.hot == Some(hit);
            self.text("Weather", &self.fonts.title, &layout::WEATHER_TITLE, shown);
            let spot = match &scene.settings.spot {
                Some(spot) => format!("Showing {}", spot.name()),
                None => "No city chosen yet".into(),
            };
            self.text(&spot, &self.fonts.body, &layout::SPOT, 0.65 * shown);
            self.pill(&layout::CITY_BOX, WHITE, 0.13 * shown);
            let hint = "City, then Enter";
            self.field(&scene.weather.query, Page::Settings, hint, scene, shown)?;
            match &scene.weather.found {
                Found::Nothing => {}
                Found::Note(note) => {
                    self.text(note, &self.fonts.body, &layout::CITY_NOTE, 0.6 * shown);
                }
                Found::Cities(cities) => {
                    for (row, city) in cities.iter().enumerate() {
                        let place = layout::found(row);
                        if hot(Hit::Found(row)) {
                            self.rounded(&place, 7.0, WHITE, 0.2 * shown);
                        }
                        let text = match city.region.as_str() {
                            "" => city.name.clone(),
                            region => format!("{}, {region}", city.name),
                        };
                        let inside = Rect { x: place.x + 8.0, w: place.w - 16.0, ..place };
                        self.text(&text, &self.fonts.body, &inside, 0.9 * shown);
                    }
                }
            }
            let here = scene.settings.spot == Some(Spot::Here);
            let lit = hot(Hit::MyLocation) || here;
            self.button("My location", &layout::MY_LOCATION, lit, shown);
            self.text("Cities: GeoNames", &self.fonts.small, &layout::CREDIT, 0.5 * shown);

            self.text("Pages", &self.fonts.title, &layout::PAGES_TITLE, shown);
            let note = "Click hides, drag moves";
            let end = DWRITE_TEXT_ALIGNMENT_TRAILING;
            self.aligned(note, &self.fonts.small, &layout::PAGES_NOTE, 0.6 * shown, end);
            for (index, (page, visible)) in scene.settings.pages.iter().enumerate() {
                let place = layout::chip(index);
                let tint = match (hot(Hit::Chip(index)), visible) {
                    (true, _) => 0.32,
                    (_, true) => 0.19,
                    _ => 0.07,
                };
                self.pill(&place, WHITE, tint * shown);
                let opacity = if *visible { shown } else { 0.35 * shown };
                self.centered(page.name(), &self.fonts.small, &place, opacity);
            }
            Ok(())
        }
    }

    unsafe fn tiles(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let items = scene.files.list(scene.page);
            let (title, note, empty) = match scene.page {
                Page::Launch => (
                    "Quick launch",
                    "Click opens · Right click removes",
                    "Drag apps and folders here",
                ),
                _ => ("Shelf", "Drag out to copy · Right click removes", "Drag files here"),
            };
            if items.is_empty() {
                self.centered(title, &self.fonts.title, &layout::EMPTY_TITLE, shown);
                self.centered(empty, &self.fonts.body, &layout::EMPTY_NOTE, 0.65 * shown);
                return Ok(());
            }
            let full = format!("Full, {MOST} is the most it holds");
            let note = if items.len() < MOST { note } else { &full };
            self.list_header(title, note, scene, shown);
            self.target
                .PushAxisAlignedClip(&bounds(&layout::LIST), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            for (index, item) in items.iter().enumerate() {
                let place = layout::TILES.place(index, scene.scroll);
                if !in_list(&place) {
                    continue;
                }
                if scene.hot == Some(Hit::Item(index)) {
                    self.rounded(&place.grow(-1.0), 10.0, WHITE, 0.2 * shown);
                }
                let side = layout::ICON;
                let icon = Rect::new(place.x + (place.w - side) / 2.0, place.y + 6.0, side, side);
                let name = Rect::new(place.x + 4.0, place.y + 40.0, place.w - 8.0, 18.0);
                let mut opacity = shown;
                match &item.look {
                    Look::Ready(picture) => self.picture(picture, &icon, shown)?,
                    Look::Missing => {
                        opacity *= 0.4;
                        self.icon('\u{E9CE}', &self.fonts.large_icon, &icon, WHITE, opacity);
                    }
                    Look::Unknown | Look::Loading => {}
                }
                self.centered(&item.name, &self.fonts.small, &name, opacity);
            }
            self.target.PopAxisAlignedClip();
            Ok(())
        }
    }

    unsafe fn clips(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let clips = &scene.history.clips;
            let hot = scene.hot == Some(Hit::Scan);
            self.button("Scan text", &layout::SCAN, hot, shown);
            if clips.is_empty() {
                let note = "Copied texts and images show up here. Scan text reads the screen.";
                self.centered("Clipboard", &self.fonts.title, &layout::EMPTY_TITLE, shown);
                self.centered(note, &self.fonts.body, &layout::EMPTY_NOTE, 0.65 * shown);
                return Ok(());
            }
            let note = if scene.history.copied { "Copied" } else { "Click to copy again" };
            self.list_header("Clipboard", note, scene, shown);
            self.target
                .PushAxisAlignedClip(&bounds(&layout::LIST), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            for (index, clip) in clips.iter().enumerate() {
                let place = layout::CARDS.place(index, scene.scroll);
                if !in_list(&place) {
                    continue;
                }
                let card = place.grow(-3.0);
                let tint = if scene.hot == Some(Hit::Item(index)) { 0.2 } else { 0.11 };
                self.rounded(&card, 10.0, WHITE, tint * shown);
                let inside = card.grow(-6.0);
                if let Some(preview) = &clip.preview {
                    let (w, h) = (preview.width as f32, preview.height as f32);
                    let zoom = (inside.w / w).min(inside.h / h).min(1.0 / self.scale);
                    let (w, h) = (w * zoom, h * zoom);
                    let (x, y) = (inside.x + (inside.w - w) / 2.0, inside.y + (inside.h - h) / 2.0);
                    self.picture(preview, &Rect::new(x, y, w, h), shown)?;
                }
                if let Content::Text(text) = &clip.content {
                    let start: String = text.trim_start().chars().take(CLIP_LETTERS).collect();
                    let text = self.paragraph(&start, &self.fonts.small, inside.w, 0.0, true)?;
                    let rows = Rect { y: inside.y - 1.0, h: inside.h + 2.0, ..inside };
                    self.target
                        .PushAxisAlignedClip(&bounds(&rows), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.brush.SetColor(&color(WHITE, 0.9 * shown));
                    self.put(&text, rows.x, rows.y);
                    self.target.PopAxisAlignedClip();
                }
            }
            self.target.PopAxisAlignedClip();
            Ok(())
        }
    }

    unsafe fn picture(&self, picture: &Picture, place: &Rect, opacity: f32) -> Result<()> {
        unsafe {
            let bitmap = self.bitmap(picture.width, picture.height, &picture.pixels)?;
            let smooth = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
            self.target.DrawBitmap(&bitmap, Some(&bounds(place)), opacity, smooth, None);
            Ok(())
        }
    }

    unsafe fn dots(&self, scene: &Scene, shown: f32) {
        let part = scene.turn.part.clamp(0.0, 1.0);
        for (index, page) in scene.pages.iter().enumerate() {
            let cell = layout::dot(scene.page, scene.pages.len(), index);
            let on = |chosen: Page| if *page == chosen { 1.0 } else { 0.0 };
            let chosen = mix(on(scene.turn.from), on(scene.page), part);
            let width = mix(4.0, 12.0, chosen);
            let top = cell.y - scene.page.size().1 + scene.size.1 + 4.0;
            let place = Rect::new(cell.x + (cell.w - width) / 2.0, top, width, 4.0);
            let hot = scene.hot == Some(Hit::Page(index));
            let bright = if hot { 1.0 } else { mix(0.35, 1.0, chosen) };
            unsafe { self.pill(&place, WHITE, bright * shown) };
        }
    }

    unsafe fn key_setup(&self, scene: &Scene, shown: f32) {
        unsafe {
            let note = match &scene.assistant.key {
                Key::Checking(_) => "Checking the key…",
                Key::Refused(problem) => problem,
                _ => "On the free plan Google may use what you send to improve its products.",
            };
            let title = "Ask and Translate use your own free Gemini key";
            self.centered(title, &self.fonts.title, &layout::KEY_TITLE, shown);
            self.centered(note, &self.fonts.body, &layout::KEY_NOTE, 0.6 * shown);
            self.button("Paste key", &layout::PASTE_KEY, scene.hot == Some(Hit::PasteKey), shown);
            self.button("Get a key", &layout::GET_KEY, scene.hot == Some(Hit::GetKey), shown);
        }
    }

    unsafe fn ask(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let assistant = scene.assistant;
            self.icon('\u{E8BD}', &self.fonts.icon, &layout::ASK_ICON, WHITE, 0.7 * shown);
            self.field(&assistant.question, Page::Ask, "Ask anything", scene, shown)?;
            if scene.hot == Some(Hit::Send) {
                self.pill(&layout::SEND, WHITE, 0.14 * shown);
            }
            let ready = if assistant.question.is_blank() { 0.35 } else { 1.0 };
            self.icon('\u{E724}', &self.fonts.icon, &layout::SEND, WHITE, ready * shown);
            self.pill(&layout::RULE, WHITE, 0.12 * shown);
            self.text("Gemini · Enter to send", &self.fonts.body, &layout::HINT, 0.6 * shown);

            let Some(turn) = assistant.turns.last() else { return Ok(()) };
            self.target.PushAxisAlignedClip(&bounds(&layout::ANSWER), D2D1_ANTIALIAS_MODE_ALIASED);
            let area = layout::ANSWER;
            let top = area.y - assistant.scroll;
            let asked = self.paragraph(&turn.question, &self.fonts.time, 280.0, 24.0, false)?;
            let width = measured(&asked)?.width + 22.0;
            let bubble = Rect::new(area.x + area.w - width, top, width, 26.0);
            self.pill(&bubble, WHITE, 0.17 * shown);
            self.brush.SetColor(&color(WHITE, shown));
            self.put(&asked, bubble.x + 11.0, top + 1.0);
            let (text, opacity) = reply(turn, &turn.answer, "Thinking…");
            let answer = self.paragraph(text, &self.fonts.time, area.w, 0.0, true)?;
            self.brush.SetColor(&color(WHITE, opacity * shown));
            self.put(&answer, area.x, top + layout::QUESTION_HEIGHT);
            self.target.PopAxisAlignedClip();

            if turn.status == Status::Done {
                let hot = scene.hot == Some(Hit::CopyAnswer);
                self.button("Copy", &layout::COPY, hot, shown);
            }
            self.button("New chat", &layout::NEW_CHAT, scene.hot == Some(Hit::NewChat), shown);
            Ok(())
        }
    }

    unsafe fn translate(&self, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            let assistant = scene.assistant;
            let answer = assistant.translation.as_ref().map_or("", |turn| turn.answer.as_str());
            let (language, translated) = split_translation(answer);
            for place in [&layout::SOURCE_PILL, &layout::TARGET_PILL] {
                self.pill(place, WHITE, 0.11 * shown);
            }
            let source = language.unwrap_or("Detect language");
            self.centered(source, &self.fonts.body, &layout::SOURCE_PILL, shown);
            let target = LANGUAGES[assistant.target];
            self.centered(target, &self.fonts.body, &layout::TARGET_PILL, shown);
            for (glyph, place, hit) in [
                ('\u{E76B}', &layout::PREVIOUS_LANGUAGE, Hit::PreviousLanguage),
                ('\u{E76C}', &layout::NEXT_LANGUAGE, Hit::NextLanguage),
            ] {
                let opacity = if scene.hot == Some(hit) { 1.0 } else { 0.5 };
                self.icon(glyph, &self.fonts.small_icon, place, WHITE, opacity * shown);
            }
            for place in [&layout::SOURCE_BOX, &layout::RESULT_BOX] {
                self.rounded(place, 12.0, WHITE, BOX * shown);
            }
            self.field(&assistant.source, Page::Translate, "Type or paste text", scene, shown)?;
            let count = format!("{} / {}", assistant.source.len(), assistant.source.limit());
            self.aligned(
                &count,
                &self.fonts.body,
                &layout::COUNTER,
                0.6 * shown,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
            if let Some(turn) = &assistant.translation {
                let (text, opacity) = reply(turn, translated, "Translating…");
                let area = layout::RESULT_TEXT;
                let result = self.paragraph(text, &self.fonts.time, area.w, 0.0, true)?;
                self.target.PushAxisAlignedClip(&bounds(&area), D2D1_ANTIALIAS_MODE_ALIASED);
                self.brush.SetColor(&color(WHITE, opacity * shown));
                self.put(&result, area.x, area.y - assistant.translation_scroll);
                self.target.PopAxisAlignedClip();
                if turn.status == Status::Done {
                    let hot = scene.hot == Some(Hit::CopyTranslation);
                    self.button("Copy", &layout::COPY_RESULT, hot, shown);
                }
            }
            self.centered(
                "Translates while you type · Shift+Enter for a new line",
                &self.fonts.body,
                &layout::TRANSLATE_HINT,
                0.6 * shown,
            );
            Ok(())
        }
    }

    unsafe fn field(
        &self,
        editor: &Editor,
        page: Page,
        hint: &str,
        scene: &Scene,
        shown: f32,
    ) -> Result<()> {
        let Some(place) = page.field() else { return Ok(()) };
        unsafe {
            if editor.len() == 0 {
                let line = Rect { h: 24.0_f32.min(place.h), ..place };
                self.text(hint, &self.fonts.time, &line, 0.6 * shown);
            }
            let (text, caret, shift) = self.field_text(editor, page, &place)?;
            let area = place.grow(2.0);
            self.target.PushAxisAlignedClip(&bounds(&area), D2D1_ANTIALIAS_MODE_ALIASED);
            let (x, y) = (place.x - shift.0, place.y - shift.1);
            let chosen = editor.selection();
            if !chosen.is_empty() && scene.typing {
                let start = editor.to_utf16(chosen.start);
                let length = editor.to_utf16(chosen.end) - start;
                let mut parts = [DWRITE_HIT_TEST_METRICS::default(); 64];
                let mut count = 0;
                let _ = text.HitTestTextRange(start, length, x, y, Some(&mut parts), &mut count);
                self.brush.SetColor(&color(SELECTION, 0.6 * shown));
                for part in parts.iter().take(count as usize) {
                    let place = Rect::new(part.left, part.top, part.width, part.height);
                    self.target.FillRectangle(&bounds(&place), &self.brush);
                }
            }
            self.brush.SetColor(&color(WHITE, shown));
            self.put(&text, x, y);
            if scene.typing && scene.caret_on {
                self.pill(&Rect { x: x + caret.x, y: y + caret.y, ..caret }, WHITE, shown);
            }
            self.target.PopAxisAlignedClip();
            Ok(())
        }
    }

    unsafe fn field_text(
        &self,
        editor: &Editor,
        page: Page,
        place: &Rect,
    ) -> Result<(IDWriteTextLayout, Rect, (f32, f32))> {
        unsafe {
            let wrap = page == Page::Translate;
            let height = if wrap { 0.0 } else { place.h };
            let width = if wrap { place.w } else { f32::from(u16::MAX) };
            let text = self.paragraph(&editor.text(), &self.fonts.time, width, height, wrap)?;
            text.SetTrimming(&DWRITE_TRIMMING::default(), None)?;
            let (mut x, mut y) = (0.0, 0.0);
            let mut spot = DWRITE_HIT_TEST_METRICS::default();
            let at = editor.to_utf16(editor.caret());
            text.HitTestTextPosition(at, false, &mut x, &mut y, &mut spot)?;
            let caret = Rect::new(x, y, 1.4, spot.height);
            let shift = if wrap {
                (0.0, (y + spot.height - place.h).max(0.0))
            } else {
                ((x + 2.0 - place.w).max(0.0), 0.0)
            };
            Ok((text, caret, shift))
        }
    }

    pub fn index_at(&self, editor: &Editor, page: Page, x: f32, y: f32) -> usize {
        let Some(place) = page.field() else { return 0 };
        let find = || unsafe {
            let (text, _, shift) = self.field_text(editor, page, &place)?;
            let (mut trailing, mut inside) = Default::default();
            let mut spot = DWRITE_HIT_TEST_METRICS::default();
            let (x, y) = (x - place.x + shift.0, y - place.y + shift.1);
            text.HitTestPoint(x, y, &mut trailing, &mut inside, &mut spot)?;
            let after = if trailing.as_bool() { spot.length } else { 0 };
            Result::Ok(editor.index_at_utf16(spot.textPosition + after))
        };
        find().unwrap_or(editor.len())
    }

    pub fn text_height(&self, text: &str, width: f32) -> f32 {
        unsafe {
            self.paragraph(text, &self.fonts.time, width, 0.0, true)
                .and_then(|text| measured(&text))
                .map_or(0.0, |size| size.height)
        }
    }

    unsafe fn paragraph(
        &self,
        text: &str,
        font: &IDWriteTextFormat,
        width: f32,
        height: f32,
        wrap: bool,
    ) -> Result<IDWriteTextLayout> {
        unsafe {
            let letters: Vec<u16> = text.encode_utf16().collect();
            let layout = self.fonts.factory.CreateTextLayout(&letters, font, width, height)?;
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            if wrap {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                layout.SetTrimming(&DWRITE_TRIMMING::default(), None)?;
                layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            }
            Ok(layout)
        }
    }

    unsafe fn put(&self, text: &IDWriteTextLayout, x: f32, y: f32) {
        let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        unsafe { self.target.DrawTextLayout(vector(x, y), text, &self.brush, options) };
    }

    unsafe fn button(&self, text: &str, place: &Rect, hot: bool, shown: f32) {
        unsafe {
            self.pill(place, WHITE, if hot { 0.32 } else { 0.19 } * shown);
            self.centered(text, &self.fonts.body, place, shown);
        }
    }

    unsafe fn centered(&self, text: &str, font: &IDWriteTextFormat, place: &Rect, opacity: f32) {
        unsafe { self.aligned(text, font, place, opacity, DWRITE_TEXT_ALIGNMENT_CENTER) }
    }

    unsafe fn rounded(&self, place: &Rect, radius: f32, tint: [f32; 3], opacity: f32) {
        unsafe {
            self.brush.SetColor(&color(tint, opacity));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: bounds(place), radiusX: radius, radiusY: radius },
                &self.brush,
            );
        }
    }

    fn moved(&self, scene: &Scene, find: impl Fn(Page) -> Option<Rect>) -> Rect {
        let find = |page: Page| {
            let origin = self.middle - page.size().0 / 2.0;
            find(page).map(|place| Rect { x: place.x + origin, y: place.y + layout::GAP, ..place })
        };
        let side = if scene.turn.forward { SLIDE } else { -SLIDE };
        let part = scene.turn.part;
        match (find(scene.turn.from), find(scene.page)) {
            (Some(from), Some(to)) => from.mix(&to, part),
            (Some(from), None) => Rect { x: from.x - side * part, ..from },
            (None, Some(to)) => Rect { x: to.x + side * (1.0 - part), ..to },
            (None, None) => find(Page::Music).unwrap_or(layout::PLAYER.art),
        }
    }

    unsafe fn album(
        &mut self,
        track: &Track,
        body: &Rect,
        scene: &Scene,
        opacity: f32,
    ) -> Result<()> {
        unsafe {
            let side = mix(20.0, 30.0, scene.strip);
            let top = (layout::closed(scene.wide, scene.strip).1 - side) / 2.0;
            let small = Rect::new(body.x + 8.0, top, side, side);
            let large = self.moved(scene, |page| page.player().map(|player| player.art));
            let place = small.mix(&large, scene.open);
            let radius = mix(5.0, 9.0, scene.open).max(0.0);
            let rounded =
                D2D1_ROUNDED_RECT { rect: bounds(&place), radiusX: radius, radiusY: radius };

            let current = self.art.as_ref().map(|(art, _)| Arc::as_ptr(art));
            if current != track.art.as_ref().map(Arc::as_ptr) {
                self.art = match &track.art {
                    Some(art) => Some((art.clone(), self.upload(art)?)),
                    None => None,
                };
            }
            match &self.art {
                Some((art, brush)) => {
                    let zoom = place.w / art.size as f32;
                    brush.SetTransform(
                        &(Matrix3x2::scale(zoom, zoom) * Matrix3x2::translation(place.x, place.y)),
                    );
                    brush.SetOpacity(opacity);
                    self.target.FillRoundedRectangle(&rounded, brush);
                }
                None => {
                    self.brush.SetColor(&color(WHITE, 0.16 * opacity));
                    self.target.FillRoundedRectangle(&rounded, &self.brush);
                    let shown = ((scene.open - 0.45) / 0.5).clamp(0.0, 1.0);
                    let font = self.fonts.large_icon.clone();
                    self.icon('\u{E8D6}', &font, &place, WHITE, 0.6 * shown * opacity);
                }
            }
            Ok(())
        }
    }

    unsafe fn upload(&self, art: &Art) -> Result<ID2D1BitmapBrush> {
        unsafe {
            let bitmap = self.bitmap(art.size, art.size, &art.pixels)?;
            self.target.CreateBitmapBrush(&bitmap, None, None)
        }
    }

    unsafe fn bitmap(&self, width: u32, height: u32, pixels: &[u8]) -> Result<ID2D1Bitmap> {
        unsafe {
            self.target.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(pixels.as_ptr() as _),
                width * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            )
        }
    }

    unsafe fn glow(&self, accent: [f32; 3], body: &Rect, strength: f32) -> Result<()> {
        if strength <= 0.01 {
            return Ok(());
        }
        unsafe {
            let stops = [(0.3, 0.0), (1.0, 0.45 * strength.min(1.0))].map(|(position, opacity)| {
                D2D1_GRADIENT_STOP { position, color: color(accent, opacity) }
            });
            let stops = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let gradient = self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: vector(0.0, 0.0),
                    endPoint: vector(0.0, body.h),
                },
                None,
                &stops,
            )?;
            let radius = mix(layout::OPEN_RADIUS, layout::CLOSED_RADIUS, strength).max(0.0);
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bounds(&Rect::new(body.x, -radius, body.w, body.h + radius)),
                    radiusX: radius,
                    radiusY: radius,
                },
                &gradient,
            );
            Ok(())
        }
    }

    unsafe fn bars(&self, track: &Track, body: &Rect, scene: &Scene, opacity: f32) {
        let top = layout::closed(scene.wide, scene.strip).1 / 2.0 - 7.0;
        let small = Rect::new(body.x + body.w - 28.0, top, 18.0, 14.0);
        let large = self.moved(scene, |page| (page == Page::Music).then_some(layout::BARS));
        let place = small.mix(&large, scene.open);
        let step = place.w / 5.0;
        for (index, (speed, shift)) in
            [(7.1, 0.0), (9.3, 1.7), (6.2, 3.1), (8.4, 4.6), (7.7, 0.9)].into_iter().enumerate()
        {
            let level = if track.playing {
                0.3 + 0.7 * (scene.seconds * speed + shift).sin().abs()
            } else {
                0.2
            };
            let height = place.h * level;
            let bar = Rect::new(
                place.x + index as f32 * step,
                place.y + (place.h - height) / 2.0,
                step * 0.55,
                height,
            );
            unsafe { self.pill(&bar, WHITE, opacity) };
        }
    }

    unsafe fn header(&self, shown: f32) -> Result<()> {
        unsafe {
            let time = GetLocalTime();
            let date = format!(
                "{} {} {} {}  ",
                &DAYS[time.wDayOfWeek as usize % 7][..3],
                time.wDay,
                &MONTHS[(time.wMonth as usize + 11) % 12][..3],
                time.wYear
            );
            let text = format!("{date}{:02}:{:02}", time.wHour, time.wMinute);
            let place = layout::HEADER;
            let layout = self.fonts.factory.CreateTextLayout(
                &text.encode_utf16().collect::<Vec<_>>(),
                &self.fonts.time,
                place.w,
                place.h,
            )?;
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            layout.SetFontWeight(
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_RANGE { startPosition: date.len() as u32, length: 5 },
            )?;
            self.brush.SetColor(&color(WHITE, shown));
            self.target.DrawTextLayout(
                vector(place.x, place.y),
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            Ok(())
        }
    }

    unsafe fn player(
        &self,
        track: &Track,
        places: &Player,
        scene: &Scene,
        shown: f32,
    ) -> Result<()> {
        unsafe {
            self.text(&track.title, &self.fonts.title, &places.title, shown);
            self.text(&track.artist, &self.fonts.body, &places.artist, 0.65 * shown);

            if let Some((position, duration)) = track.progress(Instant::now()) {
                let part = scene.seeking.unwrap_or((position / duration) as f32);
                let position = part as f64 * duration;
                let hot = scene.seeking.is_some() || matches!(scene.hot, Some(Hit::Seek(_)));
                self.slider(&places.seek, part, hot, shown);
                self.text(&layout::time_text(position), &self.fonts.time, &places.elapsed, shown);
                self.aligned(
                    &format!("-{}", layout::time_text(duration - position)),
                    &self.fonts.time,
                    &places.remaining,
                    shown,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }

            let dim = |allowed: bool| if allowed { shown } else { 0.25 * shown };
            for (place, hit, allowed) in [
                (&places.previous, Hit::Previous, track.can_previous),
                (&places.toggle, Hit::Toggle, true),
                (&places.next, Hit::Next, track.can_next),
            ] {
                if allowed && scene.hot == Some(hit) {
                    self.pill(place, WHITE, 0.14 * shown);
                }
            }
            let middle = places.toggle.y + places.toggle.h / 2.0;
            let center = |place: &Rect| place.x + place.w / 2.0;
            self.brush.SetColor(&color(WHITE, dim(track.can_previous)));
            for (at, width) in [(0.0, -7.5), (8.0, -7.5)] {
                self.triangle(center(&places.previous) + at, middle, width, 10.0)?;
            }
            self.brush.SetColor(&color(WHITE, dim(track.can_next)));
            for (at, width) in [(0.0, 7.5), (-8.0, 7.5)] {
                self.triangle(center(&places.next) + at, middle, width, 10.0)?;
            }
            self.brush.SetColor(&color(WHITE, shown));
            let at = center(&places.toggle);
            if track.playing {
                for x in [at - 5.0, at + 1.2] {
                    self.pill(&Rect::new(x, middle - 7.0, 3.8, 14.0), WHITE, shown);
                }
            } else {
                self.triangle(at - 4.5, middle, 11.0, 14.0)?;
            }
            Ok(())
        }
    }

    unsafe fn volume(&self, scene: &Scene, shown: f32) {
        unsafe {
            let shown = if scene.snapshot.volume.is_some() { shown } else { 0.35 * shown };
            let volume = scene.snapshot.volume.unwrap_or(0.0);
            let glyph = if volume <= 0.0 { '\u{E74F}' } else { '\u{E767}' };
            self.icon(glyph, &self.fonts.icon, &layout::VOLUME_ICON, WHITE, 0.7 * shown);
            let hot = matches!(scene.hot, Some(Hit::Volume(_)));
            self.slider(&layout::VOLUME, volume, hot, shown);
        }
    }

    unsafe fn triangle(&self, x: f32, y: f32, width: f32, height: f32) -> Result<()> {
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(vector(x, y - height / 2.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(vector(x + width, y));
            sink.AddLine(vector(x, y + height / 2.0));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.target.FillGeometry(&path, &self.brush, None);
            Ok(())
        }
    }

    unsafe fn slider(&self, place: &Rect, part: f32, hot: bool, shown: f32) {
        unsafe {
            let place = if hot { place.grow(1.0) } else { *place };
            self.pill(&place, WHITE, 0.2 * shown);
            let filled = Rect { w: place.w * part.clamp(0.0, 1.0), ..place };
            if filled.w >= place.h {
                self.pill(&filled, WHITE, shown);
            }
        }
    }

    unsafe fn pill(&self, place: &Rect, tint: [f32; 3], opacity: f32) {
        unsafe { self.rounded(place, place.w.min(place.h) / 2.0, tint, opacity) }
    }

    unsafe fn icon(
        &self,
        glyph: char,
        font: &IDWriteTextFormat,
        place: &Rect,
        tint: [f32; 3],
        opacity: f32,
    ) {
        unsafe {
            self.brush.SetColor(&color(tint, opacity));
            self.draw(glyph.encode_utf8(&mut [0; 4]), font, place);
        }
    }

    unsafe fn text(&self, text: &str, font: &IDWriteTextFormat, place: &Rect, opacity: f32) {
        unsafe { self.aligned(text, font, place, opacity, DWRITE_TEXT_ALIGNMENT_LEADING) }
    }

    unsafe fn aligned(
        &self,
        text: &str,
        font: &IDWriteTextFormat,
        place: &Rect,
        opacity: f32,
        alignment: DWRITE_TEXT_ALIGNMENT,
    ) {
        unsafe {
            let _ = font.SetTextAlignment(alignment);
            self.brush.SetColor(&color(WHITE, opacity));
            self.draw(text, font, place);
        }
    }

    unsafe fn draw(&self, text: &str, font: &IDWriteTextFormat, place: &Rect) {
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.target.DrawText(
                &text,
                font,
                &bounds(place),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

impl Fonts {
    fn new() -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text = installed(&factory, &["Segoe UI Variable Display", "Segoe UI"])?;
            let icons = installed(&factory, &["Segoe Fluent Icons", "Segoe MDL2 Assets"])?;
            let emoji = HSTRING::from("Segoe UI Emoji");
            let make = |family: &HSTRING, weight, size, alignment| -> Result<IDWriteTextFormat> {
                let format = factory.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                format.SetTextAlignment(alignment)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                format.SetTrimming(&trimming, &factory.CreateEllipsisTrimmingSign(&format)?)?;
                Ok(format)
            };
            let (left, middle) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
            Ok(Self {
                title: make(&text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0, left)?,
                body: make(&text, DWRITE_FONT_WEIGHT_NORMAL, 12.0, left)?,
                small: make(&text, DWRITE_FONT_WEIGHT_NORMAL, 11.0, left)?,
                time: make(&text, DWRITE_FONT_WEIGHT_NORMAL, 13.0, left)?,
                closed: make(&text, DWRITE_FONT_WEIGHT_BOLD, 13.0, left)?,
                icon: make(&icons, DWRITE_FONT_WEIGHT_NORMAL, 14.0, middle)?,
                large_icon: make(&icons, DWRITE_FONT_WEIGHT_NORMAL, 24.0, middle)?,
                small_icon: make(&icons, DWRITE_FONT_WEIGHT_NORMAL, 9.0, middle)?,
                lyric: make(&text, DWRITE_FONT_WEIGHT_BOLD, LYRIC_SIZE, left)?,
                clock: make(&text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 38.0, middle)?,
                large: make(&text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 38.0, left)?,
                date: make(&text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 60.0, middle)?,
                number: make(&text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0, left)?,
                emoji: make(&emoji, DWRITE_FONT_WEIGHT_NORMAL, 34.0, left)?,
                factory,
            })
        }
    }
}

unsafe fn installed(factory: &IDWriteFactory, names: &[&str]) -> Result<HSTRING> {
    unsafe {
        let mut fonts = None;
        factory.GetSystemFontCollection(&mut fonts, false)?;
        for name in names {
            let name = HSTRING::from(*name);
            let (mut index, mut exists) = (0, Default::default());
            if let Some(fonts) = &fonts {
                fonts.FindFamilyName(&name, &mut index, &mut exists)?;
            }
            if exists.as_bool() {
                return Ok(name);
            }
        }
        Ok(HSTRING::from(names[names.len() - 1]))
    }
}

fn reply<'a>(turn: &'a Turn, text: &'a str, waiting: &'a str) -> (&'a str, f32) {
    match &turn.status {
        Status::Failed(problem) => (problem, 0.6),
        _ if text.is_empty() => (waiting, 0.5),
        Status::Waiting => (text, 0.5),
        _ => (text, 1.0),
    }
}

unsafe fn measured(text: &IDWriteTextLayout) -> Result<DWRITE_TEXT_METRICS> {
    let mut size = DWRITE_TEXT_METRICS::default();
    unsafe { text.GetMetrics(&mut size)? };
    Ok(size)
}

fn signal(state: Doing) -> [f32; 3] {
    match state {
        Doing::Waiting => [1.0, 0.72, 0.2],
        Doing::Working => [0.36, 0.62, 1.0],
        Doing::Done => [0.3, 0.85, 0.45],
        Doing::Failed => [1.0, 0.36, 0.33],
        Doing::Stopped => [0.55; 3],
    }
}

fn passing(part: f32) -> (f32, f32) {
    ((1.0 - part * 2.0).clamp(0.0, 1.0), (part * 1.6 - 0.6).clamp(0.0, 1.0))
}

fn strip_opacity(away: f32) -> f32 {
    if away < 0.0 {
        (1.0 + away).max(0.0)
    } else if away < 1.0 {
        mix(1.0, NEXT_LINE, away)
    } else {
        NEXT_LINE * (2.0 - away).max(0.0)
    }
}

fn in_list(place: &Rect) -> bool {
    place.y < layout::LIST.y + layout::LIST.h && place.y + place.h > layout::LIST.y
}

fn color(rgb: [f32; 3], a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: rgb[0], g: rgb[1], b: rgb[2], a }
}

fn bounds(rect: &Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: rect.x, top: rect.y, right: rect.x + rect.w, bottom: rect.y + rect.h }
}

fn vector(x: f32, y: f32) -> Vector2 {
    Vector2::new(x, y)
}

fn point(at: (f32, f32)) -> Vector2 {
    vector(at.0, at.1)
}
