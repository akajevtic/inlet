use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackControls as Controls,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{WICDecodeMetadataCacheOnDemand, WICRect};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, IStream};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::Result;

use crate::picture;
use crate::volume::Player;

pub const WM_MEDIA: u32 = WM_APP + 1;
const FAVORITE_PLAYER: &str = "deezer";
const PALENESS: f32 = 0.25;
const BRIGHTEST_SHADE: f32 = 0.24;
const STRONGEST_CHANNEL: f32 = 0.6;
const TICKS_PER_SECOND: f64 = 10_000_000.0;
const LONGEST_GAP: Duration = Duration::from_millis(4000);
const LATE_ART: Duration = Duration::from_millis(500);

pub struct Art {
    pub size: u32,
    pub pixels: Vec<u8>,
    pub accent: [f32; 3],
    pub shades: [[f32; 3]; 2],
}

#[derive(Clone, Default)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub art: Option<Arc<Art>>,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
    pub position: f64,
    pub duration: f64,
    pub measured: Option<Instant>,
}

impl Track {
    pub fn progress(&self, now: Instant) -> Option<(f64, f64)> {
        if self.duration <= 0.0 {
            return None;
        }
        let passed = match self.measured {
            Some(measured) if self.playing => now.saturating_duration_since(measured).as_secs_f64(),
            _ => 0.0,
        };
        Some(((self.position + passed).clamp(0.0, self.duration), self.duration))
    }
}

pub fn wait_for(old: Option<&Track>, new: Option<&Track>) -> Duration {
    match (old, new) {
        (Some(_), None) => LONGEST_GAP,
        (Some(old), Some(new)) if new.app != old.app && !new.playing => LONGEST_GAP,
        (Some(old), Some(new)) if new.title != old.title && new.art.is_none() => LATE_ART,
        _ => Duration::ZERO,
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub track: Option<Track>,
    pub volume: Option<f32>,
}

#[derive(Clone, Copy)]
pub enum Command {
    Previous,
    Toggle,
    Next,
    Seek(f64),
    Volume(f32),
    ReadVolume,
}

enum Event {
    Command(Command),
    Session,
    Track,
    State,
}

pub struct Media {
    events: Sender<Event>,
    shared: Arc<Mutex<Snapshot>>,
}

impl Media {
    pub fn start(hwnd: HWND, art_size: u32) -> Self {
        let (events, inbox) = channel();
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        let (window, own_events, own_shared) = (hwnd.0 as isize, events.clone(), shared.clone());
        thread::spawn(move || {
            let worker = Worker {
                window,
                art_size,
                events: own_events,
                shared: own_shared,
                session: None,
                others: Vec::new(),
                player: Player::default(),
            };
            worker.run(inbox)
        });
        Self { events, shared }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared.lock().unwrap().clone()
    }

    pub fn send(&self, command: Command) {
        let _ = self.events.send(Event::Command(command));
    }
}

struct Attached {
    session: Session,
    properties: i64,
    playback: i64,
    timeline: i64,
}

struct Worker {
    window: isize,
    art_size: u32,
    events: Sender<Event>,
    shared: Arc<Mutex<Snapshot>>,
    session: Option<Attached>,
    others: Vec<(Session, i64)>,
    player: Player,
}

impl Worker {
    fn run(mut self, inbox: Receiver<Event>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let manager = Manager::RequestAsync().and_then(|request| request.join()).ok();
        if let Some(manager) = &manager {
            let events = self.events.clone();
            let _ = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                let _ = events.send(Event::Session);
                Ok(())
            }));
            let events = self.events.clone();
            let _ = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
                let _ = events.send(Event::Session);
                Ok(())
            }));
            self.attach(manager);
        }
        self.publish();

        while let Ok(first) = inbox.recv() {
            let (mut session, mut track, mut state) = (false, false, false);
            for event in std::iter::once(first).chain(inbox.try_iter()) {
                match event {
                    Event::Command(command) => {
                        let _ = self.execute(command);
                    }
                    Event::Session => session = true,
                    Event::Track => track = true,
                    Event::State => state = true,
                }
            }
            if let Some(manager) = &manager
                && (session || state && self.is_outdated(manager))
            {
                self.attach(manager);
            } else {
                if track {
                    self.read_track();
                    self.read_volume();
                }
                if state || track {
                    self.read_state();
                }
            }
            self.publish();
        }
    }

    fn publish(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.window as _)), WM_MEDIA, WPARAM(0), LPARAM(0));
        }
    }

    fn is_outdated(&self, manager: &Manager) -> bool {
        let attached = self.session.as_ref().map(|attached| id(&attached.session));
        choose(manager).is_ok_and(|session| Some(id(&session)) != attached)
    }

    fn attach(&mut self, manager: &Manager) {
        if let Some(old) = self.session.take() {
            let _ = old.session.RemoveMediaPropertiesChanged(old.properties);
            let _ = old.session.RemovePlaybackInfoChanged(old.playback);
            let _ = old.session.RemoveTimelinePropertiesChanged(old.timeline);
        }
        for (session, playback) in self.others.drain(..) {
            let _ = session.RemovePlaybackInfoChanged(playback);
        }
        self.session = choose(manager).and_then(|session| self.subscribe(session)).ok();
        self.others = self.watch_others(manager).unwrap_or_default();
        self.shared.lock().unwrap().track = None;
        self.read_track();
        self.read_state();
        self.read_volume();
    }

    fn watch_others(&self, manager: &Manager) -> Result<Vec<(Session, i64)>> {
        let attached = self.session.as_ref().map(|attached| id(&attached.session));
        let watch = |session: Session| {
            let events = self.events.clone();
            let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                let _ = events.send(Event::State);
                Ok(())
            }));
            Some((session, playback.ok()?))
        };
        let others = manager.GetSessions()?.into_iter();
        Ok(others.filter(|session| Some(id(session)) != attached).filter_map(watch).collect())
    }

    fn subscribe(&self, session: Session) -> Result<Attached> {
        let (track, playback, timeline) =
            (self.events.clone(), self.events.clone(), self.events.clone());
        Ok(Attached {
            properties: session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = track.send(Event::Track);
                Ok(())
            }))?,
            playback: session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                let _ = playback.send(Event::State);
                Ok(())
            }))?,
            timeline: session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = timeline.send(Event::State);
                Ok(())
            }))?,
            session,
        })
    }

    fn read_track(&self) {
        let Some(attached) = &self.session else {
            return;
        };
        let read = || -> Result<Track> {
            let properties = attached.session.TryGetMediaPropertiesAsync()?.join()?;
            let art = properties
                .Thumbnail()
                .and_then(|reference| reference.OpenReadAsync()?.join())
                .and_then(|stream| unsafe {
                    decode(&CreateStreamOverRandomAccessStream(&stream)?, self.art_size)
                })
                .ok();
            Ok(Track {
                app: id(&attached.session),
                title: properties.Title()?.to_string_lossy(),
                artist: properties
                    .Artist()
                    .map(|artist| artist.to_string_lossy())
                    .unwrap_or_default(),
                art: art.map(Arc::new),
                ..Default::default()
            })
        };
        let fresh = read().ok().filter(|track| !track.title.is_empty());
        let mut shared = self.shared.lock().unwrap();
        shared.track = fresh.map(|fresh| match shared.track.take() {
            Some(old) => Track {
                playing: old.playing,
                can_previous: old.can_previous,
                can_next: old.can_next,
                can_seek: old.can_seek,
                position: old.position,
                duration: old.duration,
                measured: old.measured,
                ..fresh
            },
            None => fresh,
        });
    }

    fn read_state(&self) {
        let Some(attached) = &self.session else {
            return;
        };
        let info = attached.session.GetPlaybackInfo();
        let playing = info
            .as_ref()
            .is_ok_and(|info| info.PlaybackStatus().is_ok_and(|status| status == Status::Playing));
        let controls = info.and_then(|info| info.Controls()).ok();
        let allowed = |check: fn(&Controls) -> Result<bool>| {
            controls.as_ref().is_some_and(|controls| check(controls).unwrap_or(false))
        };
        let timeline = || -> Result<(f64, f64, f64)> {
            let timeline = attached.session.GetTimelineProperties()?;
            let start = timeline.StartTime()?.duration;
            let now = unsafe { GetSystemTimeAsFileTime() };
            let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
            Ok((
                (timeline.Position()?.duration - start) as f64 / TICKS_PER_SECOND,
                (timeline.EndTime()?.duration - start) as f64 / TICKS_PER_SECOND,
                (now - timeline.LastUpdatedTime()?.universal_time) as f64 / TICKS_PER_SECOND,
            ))
        };
        let (position, duration, age) = timeline().unwrap_or_default();
        let age = Duration::from_secs_f64(age.clamp(0.0, duration.max(0.0)));
        if let Some(track) = &mut self.shared.lock().unwrap().track {
            track.playing = playing;
            track.can_previous = allowed(Controls::IsPreviousEnabled);
            track.can_next = allowed(Controls::IsNextEnabled);
            track.can_seek = allowed(Controls::IsPlaybackPositionEnabled);
            track.position = position;
            track.duration = duration;
            track.measured = Instant::now().checked_sub(age);
        }
    }

    fn read_volume(&mut self) {
        let app = self.session.as_ref().and_then(|old| old.session.SourceAppUserModelId().ok());
        self.player = app.map(|app| Player::find(&app.to_string_lossy())).unwrap_or_default();
        self.shared.lock().unwrap().volume = self.player.level();
    }

    fn execute(&mut self, command: Command) -> Result<()> {
        match command {
            Command::ReadVolume => {
                self.read_volume();
                return Ok(());
            }
            Command::Volume(level) => {
                self.shared.lock().unwrap().volume = Some(level);
                self.player.set(level);
                return Ok(());
            }
            _ => {}
        }
        let Some(Attached { session, .. }) = &self.session else {
            return Ok(());
        };
        match command {
            Command::Previous => session.TrySkipPreviousAsync()?.join()?,
            Command::Toggle => session.TryTogglePlayPauseAsync()?.join()?,
            Command::Next => session.TrySkipNextAsync()?.join()?,
            Command::Seek(seconds) => {
                if let Some(track) = &mut self.shared.lock().unwrap().track {
                    track.position = seconds;
                    track.measured = Some(Instant::now());
                }
                let start = session.GetTimelineProperties()?.StartTime()?.duration;
                let ticks = start + (seconds * TICKS_PER_SECOND) as i64;
                session.TryChangePlaybackPositionAsync(ticks)?.join()?
            }
            Command::Volume(_) | Command::ReadVolume => true,
        };
        Ok(())
    }
}

fn choose(manager: &Manager) -> Result<Session> {
    let sessions: Vec<Session> = manager.GetSessions()?.into_iter().collect();
    let players: Vec<(String, bool)> =
        sessions.iter().map(|session| (id(session), is_playing(session))).collect();
    let current = manager.GetCurrentSession();
    match pick(&players, current.as_ref().map(id).unwrap_or_default().as_str()) {
        Some(index) => Ok(sessions[index].clone()),
        None => current,
    }
}

fn pick(players: &[(String, bool)], current: &str) -> Option<usize> {
    let favorite =
        players.iter().position(|(name, _)| name.to_lowercase().contains(FAVORITE_PLAYER))?;
    let current = players.iter().position(|(name, playing)| *playing && name == current);
    current.filter(|_| !players[favorite].1).or(Some(favorite))
}

fn id(session: &Session) -> String {
    session.SourceAppUserModelId().unwrap_or_default().to_string_lossy()
}

fn is_playing(session: &Session) -> bool {
    session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .is_ok_and(|status| status == Status::Playing)
}

unsafe fn decode(stream: &IStream, size: u32) -> Result<Art> {
    unsafe {
        let factory = picture::factory()?;
        let decoder = factory.CreateDecoderFromStream(
            stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (width, height) = picture::size(&frame)?;
        let side = width.min(height);
        let square = WICRect {
            X: ((width - side) / 2) as i32,
            Y: ((height - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let clipper = factory.CreateBitmapClipper()?;
        clipper.Initialize(&frame, &square)?;
        let pixels = picture::scaled(&factory, &clipper, (size, size))?.pixels;
        Ok(Art { size, accent: accent(&pixels), shades: shades(&pixels), pixels })
    }
}

fn accent(pixels: &[u8]) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let mut total = 0.0;
    for pixel in pixels.as_chunks::<4>().0 {
        let [b, g, r] = [pixel[0], pixel[1], pixel[2]].map(|channel| channel as f32 / 255.0);
        let high = r.max(g).max(b);
        let weight = high - r.min(g).min(b);
        for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
            *sum += channel * weight;
        }
        total += weight;
    }
    let count = (pixels.len() / 4).max(1) as f32;
    let high = sum[0].max(sum[1]).max(sum[2]);
    if total / count < 0.04 || high <= 0.0 {
        return [1.0; 3];
    }
    sum.map(|channel| PALENESS + (1.0 - PALENESS) * channel / high)
}

fn shades(pixels: &[u8]) -> [[f32; 3]; 2] {
    let (upper, lower) = pixels.split_at(pixels.len() / 8 * 4);
    [upper, lower].map(|half| {
        let tint = accent(half).map(|channel| (channel - PALENESS) / (1.0 - PALENESS));
        let light = brightness(tint);
        tint.map(|channel| channel * (BRIGHTEST_SHADE / light).min(STRONGEST_CHANNEL))
    })
}

fn brightness([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(playing: bool, position: f64, duration: f64, measured: Instant) -> Track {
        Track { playing, position, duration, measured: Some(measured), ..Default::default() }
    }

    #[test]
    fn position_advances_only_while_playing() {
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        assert_eq!(track(true, 10.0, 60.0, start).progress(later), Some((15.0, 60.0)));
        assert_eq!(track(false, 10.0, 60.0, start).progress(later), Some((10.0, 60.0)));
    }

    #[test]
    fn position_stays_within_the_track() {
        let start = Instant::now();
        let later = start + Duration::from_secs(500);
        assert_eq!(track(true, 10.0, 60.0, start).progress(later), Some((60.0, 60.0)));
    }

    #[test]
    fn live_streams_have_no_progress() {
        let start = Instant::now();
        assert_eq!(track(true, 10.0, 0.0, start).progress(start), None);
    }

    #[test]
    #[ignore = "briefly lowers the volume of the program that plays now"]
    fn real_player_changes_only_its_own_volume() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let manager = Manager::RequestAsync().unwrap().join().unwrap();
        let app = choose(&manager).unwrap().SourceAppUserModelId().unwrap().to_string_lossy();
        let before = crate::volume::levels();
        let player = Player::find(&app);
        let level = player.level().unwrap();
        player.set(level * 0.9);
        let during = crate::volume::levels();
        player.set(level);
        println!("{app}: {level}\nbefore {before:?}\nduring {during:?}");
        assert!((player.level().unwrap() - level).abs() < 0.001);
        assert!(before.len() == during.len() && before != during);
        for (old, new) in before.iter().zip(&during) {
            assert!(old == new || app.to_lowercase().contains(&old.0));
        }
    }

    #[test]
    fn the_old_song_stays_until_the_new_one_is_ready() {
        let song = |app: &str, title: &str, art: bool, playing| Track {
            app: app.into(),
            title: title.into(),
            art: art.then(|| {
                let shades = [[0.0; 3]; 2];
                Arc::new(Art { size: 0, pixels: Vec::new(), accent: [0.0; 3], shades })
            }),
            playing,
            ..Default::default()
        };
        let old = song("Deezer", "One", true, true);
        let wait = |new: Option<Track>| wait_for(Some(&old), new.as_ref());
        assert_eq!(wait(None), LONGEST_GAP);
        assert_eq!(wait(Some(song("Deezer", "Two", false, true))), LATE_ART);
        assert_eq!(wait(Some(song("Deezer", "Two", true, true))), Duration::ZERO);
        assert_eq!(wait(Some(song("Deezer", "One", false, true))), Duration::ZERO);
        assert_eq!(wait(Some(song("Brave", "Video", true, false))), LONGEST_GAP);
        assert_eq!(wait(Some(song("Brave", "Video", true, true))), Duration::ZERO);
        assert_eq!(wait_for(None, None), Duration::ZERO);
    }

    #[test]
    fn deezer_comes_first_unless_something_else_plays() {
        let pick = |players: &[(&str, bool)], current| {
            let players: Vec<_> =
                players.iter().map(|(name, playing)| (name.to_string(), *playing)).collect();
            pick(&players, current)
        };
        let deezer = "com.deezer.deezer-desktop";
        assert_eq!(pick(&[("Brave", true), (deezer, true)], "Brave"), Some(1));
        assert_eq!(pick(&[("Brave", true), (deezer, false)], "Brave"), Some(0));
        assert_eq!(pick(&[("Brave", false), (deezer, false)], "Brave"), Some(1));
        assert_eq!(pick(&[("Deezer.exe", false), ("Brave", true)], "Deezer.exe"), Some(0));
        assert_eq!(pick(&[("Brave", true), ("Spotify", false)], "Brave"), None);
    }

    #[test]
    fn grey_art_gives_white() {
        assert_eq!(accent(&[90, 90, 90, 255].repeat(16)), [1.0; 3]);
        assert_eq!(accent(&[]), [1.0; 3]);
    }

    #[test]
    fn red_art_gives_red() {
        let [r, g, b] = accent(&[20, 20, 200, 255].repeat(16));
        assert_eq!(r, 1.0);
        assert!(g < 0.5 && b < 0.5);
    }

    #[test]
    fn shades_follow_the_halves_and_stay_dark() {
        let art = [[20, 20, 200, 255].repeat(8), [200, 40, 20, 255].repeat(8)].concat();
        let [upper, lower] = shades(&art);
        assert!(upper[0] > 2.0 * upper[2] && lower[2] > 2.0 * lower[0]);
        for pixel in [[255, 255, 255, 255], [0, 255, 255, 255], [255, 0, 0, 255]] {
            for shade in shades(&pixel.repeat(16)) {
                assert!(brightness(shade) <= BRIGHTEST_SHADE + 0.001);
            }
        }
    }
}
