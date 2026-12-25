use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use windows::Data::Json::{IJsonValue, JsonArray, JsonObject};
use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
use windows::Foundation::TimeSpan;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{HSTRING, Interface, Result};

use crate::editor::Editor;
use crate::http::{self, Server};
use crate::settings::Spot;

pub const WM_WEATHER: u32 = WM_APP + 7;
pub const MOST_CITIES: usize = 3;
const FORECASTS: &str = "api.met.no";
const CITIES: &str = "geocoding-api.open-meteo.com";
const FRESH: Duration = Duration::from_secs(30 * 60);
const RETRY: Duration = Duration::from_secs(60);
const LARGEST_REPLY: usize = 4 << 20;
const DAY: usize = 24;
const TICKS_PER_SECOND: i64 = 10_000_000;
const NAME_LIMIT: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub picture: &'static str,
    pub sky: String,
    pub now: f64,
    pub high: f64,
    pub low: f64,
    pub wind: f64,
}

#[derive(Debug, PartialEq)]
pub enum State {
    Loading,
    Failed(String),
    Ready(Report),
}

#[derive(Clone, Debug, PartialEq)]
pub struct City {
    pub name: String,
    pub region: String,
    pub latitude: f64,
    pub longitude: f64,
}

pub enum Found {
    Nothing,
    Note(&'static str),
    Cities(Vec<City>),
}

enum Update {
    Report(Spot, std::result::Result<Report, &'static str>),
    Cities(String, Option<Vec<City>>),
}

pub struct Weather {
    window: isize,
    updates: Sender<Update>,
    inbox: Receiver<Update>,
    asked: Option<(Spot, Instant)>,
    searched: String,
    pub state: State,
    pub query: Editor,
    pub found: Found,
}

impl Weather {
    pub fn new(hwnd: HWND) -> Self {
        let (updates, inbox) = channel();
        Self {
            window: hwnd.0 as isize,
            updates,
            inbox,
            asked: None,
            searched: String::new(),
            state: State::Loading,
            query: Editor::new(NAME_LIMIT, false),
            found: Found::Nothing,
        }
    }

    pub fn follow(&mut self, spot: &Spot) {
        let pause = if matches!(self.state, State::Failed(_)) { RETRY } else { FRESH };
        match &self.asked {
            Some((known, at)) if known == spot && at.elapsed() < pause => return,
            Some((known, _)) if known == spot => {}
            _ => self.state = State::Loading,
        }
        self.asked = Some((spot.clone(), Instant::now()));
        let spot = spot.clone();
        self.start(move || {
            let report = look(&http::server(FORECASTS), &spot);
            Update::Report(spot, report)
        });
    }

    pub fn search(&mut self) {
        if self.query.is_blank() {
            return;
        }
        let name = self.query.text().trim().to_string();
        self.searched = name.clone();
        self.found = Found::Note("Searching…");
        self.start(move || {
            let cities = search(&http::server(CITIES), &name);
            Update::Cities(name, cities)
        });
    }

    pub fn forget_search(&mut self) {
        self.searched.clear();
        self.query.clear();
        self.found = Found::Nothing;
    }

    pub fn receive(&mut self) {
        while let Ok(update) = self.inbox.try_recv() {
            match update {
                Update::Report(spot, report) => {
                    if self.asked.as_ref().is_some_and(|(known, _)| *known == spot) {
                        self.state = match report {
                            Ok(report) => State::Ready(report),
                            Err(problem) => State::Failed(problem.into()),
                        };
                    }
                }
                Update::Cities(name, cities) if name == self.searched => {
                    self.found = match cities {
                        Some(cities) if cities.is_empty() => Found::Note("No such city"),
                        Some(cities) => Found::Cities(cities),
                        None => Found::Note("The city search did not answer"),
                    };
                }
                Update::Cities(..) => {}
            }
        }
    }

    fn start(&self, job: impl FnOnce() -> Update + Send + 'static) {
        let (window, updates) = (self.window, self.updates.clone());
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = updates.send(job());
            let _ = PostMessageW(Some(HWND(window as _)), WM_WEATHER, WPARAM(0), LPARAM(0));
        });
    }
}

fn look(server: &Server, spot: &Spot) -> std::result::Result<Report, &'static str> {
    let (latitude, longitude) = match spot {
        Spot::City { latitude, longitude, .. } => (*latitude, *longitude),
        Spot::Here => here().map_err(|_| "Windows did not give the location")?,
    };
    let path = format!(
        "/weatherapi/locationforecast/2.0/compact?lat={}&lon={}",
        rounded(latitude),
        rounded(longitude)
    );
    get(server, &path).and_then(|reply| report(&reply)).ok_or("The weather service did not answer")
}

fn rounded(degrees: f64) -> String {
    format!("{degrees:.2}")
}

fn here() -> Result<(f64, f64)> {
    let refused = || windows::core::Error::from(windows::Win32::Foundation::E_ACCESSDENIED);
    if Geolocator::RequestAccessAsync()?.join()? != GeolocationAccessStatus::Allowed {
        return Err(refused());
    }
    let seconds = |seconds: i64| TimeSpan { duration: seconds * TICKS_PER_SECOND };
    let found = Geolocator::new()?
        .GetGeopositionAsyncWithAgeAndTimeout(seconds(FRESH.as_secs() as i64), seconds(20))?
        .join()?;
    let point = found.Coordinate()?.Point()?.Position()?;
    Ok((point.Latitude, point.Longitude))
}

fn search(server: &Server, name: &str) -> Option<Vec<City>> {
    let name = http::encode(name);
    let path = format!("/v1/search?name={name}&count={MOST_CITIES}&language=en&format=json");
    cities(&get(server, &path)?)
}

fn get(server: &Server, path: &str) -> Option<String> {
    let mut reply = Vec::new();
    let status = http::send(server, "GET", path, "", "", &mut |bytes| {
        if reply.len() < LARGEST_REPLY {
            reply.extend_from_slice(bytes);
        }
    });
    String::from_utf8(reply).ok().filter(|_| status.is_ok_and(|status| status == 200))
}

fn object(value: impl Interface) -> Option<JsonObject> {
    value.cast::<IJsonValue>().ok()?.GetObject().ok()
}

fn report(reply: &str) -> Option<Report> {
    let child = |from: &JsonObject, name: &str| from.GetNamedObject(&HSTRING::from(name)).ok();
    let number = |from: &JsonObject, name: &str| from.GetNamedNumber(&HSTRING::from(name)).ok();
    let root = JsonObject::Parse(&HSTRING::from(reply)).ok()?;
    let hours: JsonArray =
        child(&root, "properties")?.GetNamedArray(&HSTRING::from("timeseries")).ok()?;
    let hours: Vec<JsonObject> =
        hours.into_iter().take(DAY).filter_map(|hour| child(&object(hour)?, "data")).collect();
    let details = |hour: &JsonObject| child(&child(hour, "instant")?, "details");
    let first = hours.first()?;
    let now = number(&details(first)?, "air_temperature")?;
    let temperatures = hours.iter().filter_map(|hour| number(&details(hour)?, "air_temperature"));
    let (low, high) = temperatures.fold((now, now), |(low, high), t| (low.min(t), high.max(t)));
    let code = ["next_1_hours", "next_6_hours", "next_12_hours"].iter().find_map(|period| {
        let summary = child(&child(first, period)?, "summary")?;
        summary.GetNamedString(&HSTRING::from("symbol_code")).ok()
    })?;
    let (picture, sky) = describe(&code.to_string_lossy());
    let wind = number(&details(first)?, "wind_speed").unwrap_or(0.0);
    Some(Report { picture, sky, now, high, low, wind })
}

fn describe(code: &str) -> (&'static str, String) {
    let night = code.ends_with("_night");
    let code = code.split('_').next().unwrap_or(code);
    let plain = |picture, sky: &str| (picture, sky.to_string());
    match code {
        "clearsky" => return plain(if night { "🌙" } else { "☀️" }, "Clear sky"),
        "fair" => return plain(if night { "🌙" } else { "🌤️" }, "Mostly clear"),
        "partlycloudy" => return plain(if night { "☁️" } else { "⛅" }, "Partly cloudy"),
        "cloudy" => return plain("☁️", "Cloudy"),
        "fog" => return plain("🌫️", "Fog"),
        _ if code.contains("thunder") => return plain("⛈️", "Thunderstorm"),
        _ => {}
    }
    let strength = match code.get(..5) {
        Some("light") => "Light ",
        Some("heavy") => "Heavy ",
        _ => "",
    };
    let (picture, kind) = if code.contains("sleet") {
        ("🌨️", "sleet")
    } else if code.contains("snow") {
        ("🌨️", "snow")
    } else {
        ("🌧️", "rain")
    };
    let showers = if code.contains("showers") { " showers" } else { "" };
    let sky = format!("{strength}{kind}{showers}");
    let mut letters = sky.chars();
    let first = letters.next().map(|letter| letter.to_ascii_uppercase());
    (picture, first.into_iter().chain(letters).collect())
}

fn cities(reply: &str) -> Option<Vec<City>> {
    let root = JsonObject::Parse(&HSTRING::from(reply)).ok()?;
    let Ok(results) = root.GetNamedArray(&HSTRING::from("results")) else {
        return Some(Vec::new());
    };
    let city = |city: JsonObject| {
        let text = |name: &str| {
            let text = city.GetNamedString(&HSTRING::from(name)).ok()?.to_string_lossy();
            Some(text.replace(['\t', '\n', '\r'], " "))
        };
        let number = |name: &str| city.GetNamedNumber(&HSTRING::from(name)).ok();
        let name = text("name")?;
        let region = [text("admin1"), text("country")];
        let region: Vec<String> =
            region.into_iter().flatten().filter(|part| *part != name).collect();
        Some(City {
            name,
            region: region.join(", "),
            latitude: number("latitude")?,
            longitude: number("longitude")?,
        })
    };
    let found = results.into_iter().filter_map(|value| city(object(value)?));
    Some(found.take(MOST_CITIES).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::serve;

    const HOUR: &str = r#"{"time":"t","data":{"instant":{"details":{"air_temperature":TEMP,"wind_speed":3.4}},"next_1_hours":{"summary":{"symbol_code":"lightrainshowers_day"}}}}"#;

    fn forecast(temperatures: &[f64]) -> String {
        let hours: Vec<String> =
            temperatures.iter().map(|t| HOUR.replace("TEMP", &t.to_string())).collect();
        format!(r#"{{"properties":{{"timeseries":[{}]}}}}"#, hours.join(","))
    }

    #[test]
    fn forecast_is_read() {
        let mut temperatures = vec![4.5, -2.0, 7.25];
        temperatures.resize(24, 5.0);
        temperatures.push(30.0);
        let (server, request) = serve("200 OK", vec![forecast(&temperatures).into_bytes()]);
        let city = Spot::City { name: "X".into(), latitude: 51.50853, longitude: -0.12574 };
        let report = look(&server, &city).unwrap();
        assert_eq!((report.now, report.low, report.high), (4.5, -2.0, 7.25));
        assert_eq!((report.picture, report.sky.as_str()), ("🌧️", "Light rain showers"));
        assert_eq!(report.wind, 3.4);
        let request = request.join().unwrap();
        assert!(request.contains("compact?lat=51.51&lon=-0.13 "), "{request}");
    }

    #[test]
    fn trouble_is_reported() {
        let city = Spot::City { name: "X".into(), latitude: 0.0, longitude: 0.0 };
        for (status, body) in [("200 OK", "{}"), ("200 OK", "oops"), ("403 Forbidden", "")] {
            let (server, _) = serve(status, vec![body.into()]);
            assert!(look(&server, &city).is_err());
        }
    }

    #[test]
    fn sky_is_described() {
        let sky = |code| describe(code).1;
        assert_eq!(sky("clearsky_night"), "Clear sky");
        assert_eq!(describe("clearsky_night").0, "🌙");
        assert_eq!(sky("heavysnow"), "Heavy snow");
        assert_eq!(sky("sleetshowers_day"), "Sleet showers");
        assert_eq!(sky("lightssnowshowersandthunder_day"), "Thunderstorm");
        assert_eq!(sky("rain"), "Rain");
    }

    #[test]
    fn cities_are_found() {
        let reply = r#"{"results":[{"name":"London","latitude":51.5,"longitude":-0.1,"admin1":"England","country":"United Kingdom"},{"name":"Singapore","latitude":1.3,"longitude":103.8,"country":"Singapore"},{"name":"broken"}]}"#;
        let (server, request) = serve("200 OK", vec![reply.into()]);
        let found = search(&server, "New Town").unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].region, "England, United Kingdom");
        assert_eq!(found[1].region, "");
        assert!(request.join().unwrap().contains("name=New%20Town&count=3"));
        assert_eq!(cities(r#"{"generationtime_ms":0.1}"#), Some(Vec::new()));
        assert_eq!(cities("oops"), None);
    }

    #[test]
    #[ignore = "asks the real services"]
    fn real_services_answer() {
        let found = search(&http::server(CITIES), "London").unwrap();
        assert_eq!(found[0].name, "London");
        let City { name, latitude, longitude, .. } = found[0].clone();
        let report = look(&http::server(FORECASTS), &Spot::City { name, latitude, longitude });
        assert!((-60.0..60.0).contains(&report.unwrap().now));
    }
}
