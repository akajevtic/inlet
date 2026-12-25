use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use windows::Data::Json::{JsonArray, JsonObject};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::HSTRING;

use crate::http::{self, Server};
use crate::media::Track;

pub const WM_LYRICS: u32 = WM_APP + 4;
const HOST: &str = "lrclib.net";
const LARGEST_REPLY: usize = 4 << 20;
const MOST_ARTISTS: usize = 3;
const DURATION_SLACK: f64 = 3.0;
const LONGEST_REST: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: f64,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub enum State {
    Loading,
    Missing,
    Failed,
    Ready(Vec<Line>),
}

#[derive(Clone, PartialEq)]
struct Song {
    title: String,
    artist: String,
    seconds: u32,
}

pub struct Lyrics {
    window: isize,
    updates: Sender<(Song, State)>,
    inbox: Receiver<(Song, State)>,
    song: Option<Song>,
    pub state: State,
}

impl Lyrics {
    pub fn new(hwnd: HWND) -> Self {
        let (updates, inbox) = channel();
        Self { window: hwnd.0 as isize, updates, inbox, song: None, state: State::Missing }
    }

    pub fn follow(&mut self, track: &Track) {
        let song = Song {
            title: track.title.clone(),
            artist: track.artist.trim_end_matches(" - Topic").to_string(),
            seconds: track.duration.round() as u32,
        };
        if self.song.as_ref() == Some(&song) {
            return;
        }
        self.song = Some(song.clone());
        if song.seconds == 0 {
            self.state = State::Missing;
            return;
        }
        self.state = State::Loading;
        let (window, updates) = (self.window, self.updates.clone());
        thread::spawn(move || {
            let state = fetch(&http::server(HOST), &song);
            let _ = updates.send((song, state));
            unsafe {
                let _ = PostMessageW(Some(HWND(window as _)), WM_LYRICS, WPARAM(0), LPARAM(0));
            }
        });
    }

    pub fn receive(&mut self) {
        while let Ok((song, state)) = self.inbox.try_recv() {
            if self.song.as_ref() == Some(&song) {
                self.state = state;
            }
        }
    }

    pub fn retry(&mut self) {
        if self.state == State::Failed {
            self.song = None;
        }
    }

    pub fn stay(&self, already: bool, rest: Duration) -> bool {
        let known = match self.state {
            State::Ready(_) => true,
            State::Loading => already,
            State::Missing | State::Failed => false,
        };
        known && rest < LONGEST_REST
    }

    pub fn line_at(&self, position: f64) -> Option<f32> {
        match &self.state {
            State::Ready(lines) => {
                Some(lines.partition_point(|line| line.at <= position) as f32 - 1.0)
            }
            _ => None,
        }
    }
}

fn fetch(server: &Server, song: &Song) -> State {
    let exact = format!(
        "/api/get?track_name={}&artist_name={}&duration={}",
        http::encode(&song.title),
        http::encode(&song.artist),
        song.seconds
    );
    match get(server, &exact) {
        Some((200, reply)) => {
            let lines = JsonObject::Parse(&HSTRING::from(reply))
                .map(|found| parse(&synced(&found)))
                .unwrap_or_default();
            if !lines.is_empty() {
                return State::Ready(lines);
            }
        }
        Some((404, _)) => {}
        _ => return State::Failed,
    }
    for artist in artists(&song.artist) {
        let search = format!(
            "/api/search?track_name={}&artist_name={}",
            http::encode(plain_title(&song.title)),
            http::encode(artist)
        );
        match get(server, &search) {
            Some((200, reply)) => {
                let lines = parse(&closest(&reply, song.seconds as f64));
                if !lines.is_empty() {
                    return State::Ready(lines);
                }
            }
            Some((404, _)) => {}
            _ => return State::Failed,
        }
    }
    State::Missing
}

fn artists(all: &str) -> Vec<&str> {
    let mut names = vec![all];
    for name in all.split([',', '&', ';']).map(str::trim) {
        if !name.is_empty() && !names.contains(&name) && names.len() <= MOST_ARTISTS {
            names.push(name);
        }
    }
    names
}

fn get(server: &Server, path: &str) -> Option<(u32, String)> {
    let mut reply = Vec::new();
    let status = http::send(server, "GET", path, "", "", &mut |bytes| {
        if reply.len() < LARGEST_REPLY {
            reply.extend_from_slice(bytes);
        }
    })
    .ok()?;
    Some((status, String::from_utf8_lossy(&reply).into_owned()))
}

fn synced(song: &JsonObject) -> String {
    song.GetNamedString(&HSTRING::from("syncedLyrics")).unwrap_or_default().to_string_lossy()
}

fn closest(reply: &str, seconds: f64) -> String {
    let Ok(songs) = JsonArray::Parse(&HSTRING::from(reply)) else { return String::new() };
    (0..songs.Size().unwrap_or(0))
        .filter_map(|index| songs.GetObjectAt(index).ok())
        .filter_map(|song| {
            let away = (song.GetNamedNumber(&HSTRING::from("duration")).ok()? - seconds).abs();
            let text = synced(&song);
            (away <= DURATION_SLACK && !text.is_empty()).then_some((away, text))
        })
        .min_by(|(one, _), (other, _)| one.total_cmp(other))
        .map_or(String::new(), |(_, text)| text)
}

fn plain_title(title: &str) -> &str {
    let end = [" (", " ["].iter().filter_map(|mark| title.find(mark)).min();
    title[..end.unwrap_or(title.len())].trim()
}

fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in text.lines() {
        let mut rest = row.trim();
        let mut times = Vec::new();
        while let Some((stamp, after)) =
            rest.strip_prefix('[').and_then(|inside| inside.split_once(']'))
        {
            let Some(at) = seconds(stamp) else { break };
            times.push(at);
            rest = after.trim_start();
        }
        let words = if rest.is_empty() { "♪" } else { rest };
        lines.extend(times.into_iter().map(|at| Line { at, text: words.to_string() }));
    }
    lines.sort_by(|one, other| one.at.total_cmp(&other.at));
    lines
}

fn seconds(stamp: &str) -> Option<f64> {
    let (minutes, seconds) = stamp.split_once(':')?;
    let seconds: f64 = seconds.parse().ok()?;
    let valid = (0.0..60.0).contains(&seconds);
    valid.then_some(minutes.parse::<u32>().ok()? as f64 * 60.0 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::serve;

    fn song() -> Song {
        Song { title: "One & Two (Live)".into(), artist: "Three".into(), seconds: 100 }
    }

    #[test]
    fn reads_times_and_skips_the_rest() {
        let lines = parse("[ar:Someone]\n[00:12.50] First\n\nno time\n[01:02.00]\n[00:99.00]bad");
        let expected =
            [Line { at: 12.5, text: "First".into() }, Line { at: 62.0, text: "♪".into() }];
        assert_eq!(lines, expected);
    }

    #[test]
    fn repeated_lines_are_put_in_order() {
        let lines = parse("[00:30.00][00:10.00] Chorus\n[00:20.00] Verse");
        let order: Vec<_> = lines.iter().map(|line| (line.at, line.text.as_str())).collect();
        assert_eq!(order, [(10.0, "Chorus"), (20.0, "Verse"), (30.0, "Chorus")]);
    }

    #[test]
    fn finds_the_line_being_sung() {
        let mut lyrics = Lyrics::new(HWND::default());
        assert_eq!(lyrics.line_at(5.0), None);
        lyrics.state = State::Ready(parse("[00:10.00] a\n[00:20.00] b"));
        assert_eq!(lyrics.line_at(9.9), Some(-1.0));
        assert_eq!(lyrics.line_at(10.0), Some(0.0));
        assert_eq!(lyrics.line_at(500.0), Some(1.0));
    }

    #[test]
    fn the_strip_stays_only_while_there_is_something_to_sing() {
        let mut lyrics = Lyrics::new(HWND::default());
        let (now, late) = (Duration::ZERO, LONGEST_REST);
        assert!(!lyrics.stay(true, now));
        lyrics.state = State::Loading;
        assert!(lyrics.stay(true, now) && !lyrics.stay(false, now));
        lyrics.state = State::Ready(parse("[00:10.00] a"));
        assert!(lyrics.stay(false, now) && !lyrics.stay(true, late));
        lyrics.state = State::Failed;
        assert!(!lyrics.stay(true, now));
    }

    #[test]
    fn takes_the_exact_song() {
        let reply = br#"{"duration":100,"syncedLyrics":"[00:01.00] Hello"}"#.to_vec();
        let (server, seen) = serve("200 OK", vec![reply]);
        let expected = State::Ready(vec![Line { at: 1.0, text: "Hello".into() }]);
        assert_eq!(fetch(&server, &song()), expected);
        let request = seen.join().unwrap();
        let path =
            "/api/get?track_name=One%20%26%20Two%20%28Live%29&artist_name=Three&duration=100";
        assert!(request.starts_with(&format!("GET {path} ")));
    }

    #[test]
    fn service_trouble_can_be_retried() {
        let (server, _) = serve("500 Internal Server Error", vec![]);
        assert_eq!(fetch(&server, &song()), State::Failed);
        let mut lyrics = Lyrics::new(HWND::default());
        lyrics.song = Some(song());
        lyrics.state = State::Failed;
        lyrics.retry();
        assert!(lyrics.song.is_none());
    }

    #[test]
    fn search_takes_the_closest_synced_version() {
        let reply = r#"[
            {"duration":100,"syncedLyrics":null},
            {"duration":103,"syncedLyrics":"far"},
            {"duration":101,"syncedLyrics":"near"},
            {"duration":200,"syncedLyrics":"other"}]"#;
        assert_eq!(closest(reply, 100.0), "near");
        assert_eq!(closest(reply, 150.0), "");
        assert_eq!(closest("not json", 100.0), "");
    }

    #[test]
    fn every_artist_is_tried_after_all_of_them_together() {
        assert_eq!(artists("Spiro, Tej"), ["Spiro, Tej", "Spiro", "Tej"]);
        assert_eq!(artists("Queen"), ["Queen"]);
        assert_eq!(artists("a & b, c; d"), ["a & b, c; d", "a", "b", "c"]);
    }

    #[test]
    fn title_loses_its_additions() {
        assert_eq!(plain_title("Song (feat. X) [Live]"), "Song");
        assert_eq!(plain_title("(Intro) Song"), "(Intro) Song");
    }

    #[test]
    fn late_reply_for_another_song_is_dropped() {
        let mut lyrics = Lyrics::new(HWND::default());
        lyrics.song = Some(song());
        lyrics.state = State::Loading;
        let other = Song { seconds: 7, ..song() };
        lyrics.updates.send((other, State::Failed)).unwrap();
        lyrics.receive();
        assert_eq!(lyrics.state, State::Loading);
    }

    #[test]
    #[ignore = "needs the internet"]
    fn real_service_answers() {
        let server = Server { host: HOST, port: 443, secure: true };
        let find = |title: &str, artist: &str, seconds| {
            fetch(&server, &Song { title: title.into(), artist: artist.into(), seconds })
        };
        let count = |state| if let State::Ready(lines) = state { lines.len() } else { 0 };
        assert!(count(find("Bohemian Rhapsody", "Queen", 354)) > 20);
        assert!(count(find("Bohemian Rhapsody (zzqqxx)", "Queen", 354)) > 20);
        assert!(count(find("Under Pressure", "Queen, Zzqqxx", 248)) > 20);
        assert_eq!(find("zzqqxx", "zzqqxx", 100), State::Missing);
    }
}
