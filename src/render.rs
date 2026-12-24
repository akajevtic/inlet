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

use crate::layout::{self, Hit, Rect, mix};
use crate::media::{Art, Snapshot, Track};

const CANVAS_WIDTH: f32 = layout::OPEN.0 + 2.0 * layout::OPEN_EAR + layout::OVERSHOOT;
const CANVAS_HEIGHT: f32 = layout::OPEN.1 + layout::OVERSHOOT;
const WHITE: [f32; 3] = [1.0; 3];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub struct Scene<'a> {
    pub open: f32,
    pub wide: f32,
    pub snapshot: &'a Snapshot,
    pub hot: Option<Hit>,
    pub seeking: Option<f32>,
    pub seconds: f32,
}

struct Fonts {
    factory: IDWriteFactory,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    time: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    large_icon: IDWriteTextFormat,
}

pub struct Surface {
    scale: f32,
    dc: HDC,
    bitmap: HBITMAP,
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: Fonts,
    art: Option<(Arc<Art>, ID2D1BitmapBrush)>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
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
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(dc, bitmap.into());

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
            target.BindDC(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
            )?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&color(WHITE, 1.0), None)?;
            Ok(Self {
                scale,
                dc,
                bitmap,
                factory,
                target,
                brush,
                fonts: Fonts::new()?,
                art: None,
            })
        }
    }

    pub fn present(&mut self, hwnd: HWND, center: i32, top: i32, scene: &Scene) -> Result<()> {
        let closed = mix(layout::IDLE.0, layout::PLAYING.0, scene.wide);
        let width = mix(closed, layout::OPEN.0, scene.open);
        let height = mix(layout::IDLE.1, layout::OPEN.1, scene.open);
        let ear = mix(layout::CLOSED_EAR, layout::OPEN_EAR, scene.open).max(0.0);
        let radius = mix(layout::CLOSED_RADIUS, layout::OPEN_RADIUS, scene.open).max(0.0);
        let body = Rect::new((CANVAS_WIDTH - width) / 2.0, 0.0, width, height);

        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&color([0.0; 3], 0.0)));
            self.brush.SetColor(&color([0.0; 3], 1.0));
            self.target
                .FillGeometry(&self.shape(&body, ear, radius)?, &self.brush, None);
            self.target
                .PushAxisAlignedClip(&bounds(&body), D2D1_ANTIALIAS_MODE_ALIASED);
            self.content(&body, scene)?;
            self.target.PopAxisAlignedClip();
            self.target.EndDraw(None, None)?;

            let left = ((body.x - ear) * self.scale).floor() as i32;
            let right = ((body.x + body.w + ear) * self.scale).ceil() as i32;
            let canvas = (CANVAS_WIDTH * self.scale / 2.0).round() as i32;
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&POINT {
                    x: center - canvas + left,
                    y: top,
                }),
                Some(&SIZE {
                    cx: right - left,
                    cy: (height * self.scale).ceil() as i32,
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

    unsafe fn shape(&self, body: &Rect, ear: f32, radius: f32) -> Result<ID2D1PathGeometry> {
        const CURVE: f32 = 0.5523;
        unsafe {
            let (left, right, bottom) = (body.x, body.x + body.w, body.h);
            let radius = radius.min(bottom - ear).max(0.0);
            let (e, r) = (ear * (1.0 - CURVE), radius * (1.0 - CURVE));
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let curve = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: point(a),
                    point2: point(b),
                    point3: point(c),
                })
            };
            sink.BeginFigure(vector(left - ear, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            curve((left - e, 0.0), (left, e), (left, ear));
            sink.AddLine(vector(left, bottom - radius));
            curve(
                (left, bottom - r),
                (left + r, bottom),
                (left + radius, bottom),
            );
            sink.AddLine(vector(right - radius, bottom));
            curve(
                (right - r, bottom),
                (right, bottom - r),
                (right, bottom - radius),
            );
            sink.AddLine(vector(right, ear));
            curve((right, e), (right + e, 0.0), (right + ear, 0.0));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(path)
        }
    }

    unsafe fn content(&mut self, body: &Rect, scene: &Scene) -> Result<()> {
        unsafe {
            let origin = (CANVAS_WIDTH - layout::OPEN.0) / 2.0;
            let shown = ((scene.open - 0.45) / 0.5).clamp(0.0, 1.0);
            let track = scene.snapshot.track.as_ref();

            if let Some(track) = track {
                self.glow(track, body, (1.0 - scene.open) * scene.wide)?;
                self.album(track, body, origin, scene)?;
                self.bars(track, body, origin, scene);
            }
            if shown > 0.0 {
                self.target
                    .SetTransform(&Matrix3x2::translation(origin, 0.0));
                self.header(shown)?;
                match track {
                    Some(track) => self.player(track, scene, shown)?,
                    None => {
                        let middle = Rect::new(0.0, 60.0, layout::OPEN.0, 80.0);
                        let font = self.fonts.body.clone();
                        self.aligned(
                            "Nothing playing",
                            &font,
                            &middle,
                            0.5 * shown,
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                        );
                    }
                }
                self.target.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        }
    }

    unsafe fn album(
        &mut self,
        track: &Track,
        body: &Rect,
        origin: f32,
        scene: &Scene,
    ) -> Result<()> {
        unsafe {
            let small = Rect::new(body.x + 8.0, 5.0, 20.0, 20.0);
            let large = Rect {
                x: layout::ART.x + origin,
                ..layout::ART
            };
            let place = small.mix(&large, scene.open);
            let radius = mix(5.0, 9.0, scene.open).max(0.0);
            let rounded = D2D1_ROUNDED_RECT {
                rect: bounds(&place),
                radiusX: radius,
                radiusY: radius,
            };
            let opacity = scene.wide.clamp(0.0, 1.0).max(scene.open.clamp(0.0, 1.0));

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
                    self.brush.SetColor(&color([0.16; 3], opacity));
                    self.target.FillRoundedRectangle(&rounded, &self.brush);
                    let shown = ((scene.open - 0.45) / 0.5).clamp(0.0, 1.0);
                    let font = self.fonts.large_icon.clone();
                    self.icon('\u{E8D6}', &font, &place, WHITE, 0.6 * shown);
                }
            }
            Ok(())
        }
    }

    unsafe fn upload(&self, art: &Art) -> Result<ID2D1BitmapBrush> {
        unsafe {
            let bitmap = self.target.CreateBitmap(
                D2D_SIZE_U {
                    width: art.size,
                    height: art.size,
                },
                Some(art.pixels.as_ptr() as _),
                art.size * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            )?;
            self.target.CreateBitmapBrush(&bitmap, None, None)
        }
    }

    unsafe fn glow(&self, track: &Track, body: &Rect, strength: f32) -> Result<()> {
        let Some(art) = track.art.as_ref().filter(|_| strength > 0.01) else {
            return Ok(());
        };
        unsafe {
            let stops = [(0.3, 0.0), (1.0, 0.45 * strength.min(1.0))].map(|(position, opacity)| {
                D2D1_GRADIENT_STOP {
                    position,
                    color: color(art.accent, opacity),
                }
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

    unsafe fn bars(&self, track: &Track, body: &Rect, origin: f32, scene: &Scene) {
        let small = Rect::new(body.x + body.w - 28.0, 8.0, 18.0, 14.0);
        let large = Rect {
            x: layout::BARS.x + origin,
            ..layout::BARS
        };
        let place = small.mix(&large, scene.open);
        let step = place.w / 5.0;
        for (index, (speed, shift)) in [(7.1, 0.0), (9.3, 1.7), (6.2, 3.1), (8.4, 4.6), (7.7, 0.9)]
            .into_iter()
            .enumerate()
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
            unsafe { self.pill(&bar, WHITE, scene.wide.clamp(0.0, 1.0)) };
        }
    }

    unsafe fn header(&self, shown: f32) -> Result<()> {
        unsafe {
            let time = GetLocalTime();
            let date = format!(
                "{} {} {} {}  ",
                DAYS[time.wDayOfWeek as usize % 7],
                time.wDay,
                MONTHS[(time.wMonth as usize + 11) % 12],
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
                DWRITE_TEXT_RANGE {
                    startPosition: date.len() as u32,
                    length: 5,
                },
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

    unsafe fn player(&self, track: &Track, scene: &Scene, shown: f32) -> Result<()> {
        unsafe {
            self.text(&track.title, &self.fonts.title, &layout::TITLE, shown);
            self.text(
                &track.artist,
                &self.fonts.body,
                &layout::ARTIST,
                0.5 * shown,
            );

            if let Some((position, duration)) = track.progress(Instant::now()) {
                let part = scene.seeking.unwrap_or((position / duration) as f32);
                let position = part as f64 * duration;
                let hot = scene.seeking.is_some() || matches!(scene.hot, Some(Hit::Seek(_)));
                self.slider(&layout::SEEK, part, hot, shown);
                self.text(
                    &layout::time_text(position),
                    &self.fonts.time,
                    &layout::ELAPSED,
                    shown,
                );
                self.aligned(
                    &format!("-{}", layout::time_text(duration - position)),
                    &self.fonts.time,
                    &layout::REMAINING,
                    shown,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }

            for (place, hit) in [
                (&layout::PREVIOUS, Hit::Previous),
                (&layout::TOGGLE, Hit::Toggle),
                (&layout::NEXT, Hit::Next),
            ] {
                if scene.hot == Some(hit) {
                    self.pill(place, WHITE, 0.14 * shown);
                }
            }
            let middle = layout::TOGGLE.y + layout::TOGGLE.h / 2.0;
            let center = |place: &Rect| place.x + place.w / 2.0;
            self.brush.SetColor(&color(WHITE, shown));
            for (at, width) in [(0.0, -7.5), (8.0, -7.5)] {
                self.triangle(center(&layout::PREVIOUS) + at, middle, width, 10.0)?;
            }
            for (at, width) in [(0.0, 7.5), (-8.0, 7.5)] {
                self.triangle(center(&layout::NEXT) + at, middle, width, 10.0)?;
            }
            let at = center(&layout::TOGGLE);
            if track.playing {
                for x in [at - 5.0, at + 1.2] {
                    self.pill(&Rect::new(x, middle - 7.0, 3.8, 14.0), WHITE, shown);
                }
            } else {
                self.triangle(at - 4.5, middle, 11.0, 14.0)?;
            }

            let volume = scene.snapshot.volume;
            let glyph = if volume <= 0.0 {
                '\u{E74F}'
            } else {
                '\u{E767}'
            };
            self.icon(
                glyph,
                &self.fonts.icon,
                &layout::VOLUME_ICON,
                WHITE,
                0.7 * shown,
            );
            let hot = matches!(scene.hot, Some(Hit::Volume(_)));
            self.slider(&layout::VOLUME, volume, hot, shown);
            Ok(())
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
            let filled = Rect {
                w: place.w * part.clamp(0.0, 1.0),
                ..place
            };
            if filled.w >= place.h {
                self.pill(&filled, WHITE, shown);
            }
        }
    }

    unsafe fn pill(&self, place: &Rect, tint: [f32; 3], opacity: f32) {
        unsafe {
            let radius = place.w.min(place.h) / 2.0;
            self.brush.SetColor(&color(tint, opacity));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bounds(place),
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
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
                time: make(&text, DWRITE_FONT_WEIGHT_NORMAL, 13.0, left)?,
                icon: make(&icons, DWRITE_FONT_WEIGHT_NORMAL, 14.0, middle)?,
                large_icon: make(&icons, DWRITE_FONT_WEIGHT_NORMAL, 24.0, middle)?,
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

fn color(rgb: [f32; 3], a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgb[0],
        g: rgb[1],
        b: rgb[2],
        a,
    }
}

fn bounds(rect: &Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

fn vector(x: f32, y: f32) -> Vector2 {
    Vector2::new(x, y)
}

fn point(at: (f32, f32)) -> Vector2 {
    vector(at.0, at.1)
}
