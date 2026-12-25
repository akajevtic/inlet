use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

const FIRST_PAUSE: Duration = Duration::from_millis(250);
const PAUSE: Duration = Duration::from_secs(1);
const HARDWARE: u8 = 1;
const NO_BATTERY: u8 = 128;
const UNKNOWN: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub plugged: bool,
    pub seconds_left: Option<u32>,
}

impl Battery {
    pub fn note(&self) -> String {
        match self.seconds_left {
            _ if self.plugged && self.percent >= 100 => "Fully charged".into(),
            _ if self.plugged => "Plugged in".into(),
            Some(seconds) => {
                format!("{} h {:02} min left", seconds / 3600, seconds / 60 % 60)
            }
            None => "On battery".into(),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    idle: u64,
    total: u64,
    received: u64,
    sent: u64,
}

#[derive(Default)]
pub struct Monitor {
    last: Option<(Instant, Sample)>,
    pub load: Option<f32>,
    pub traffic: Option<(f64, f64)>,
    pub memory: (u64, u64),
    pub battery: Option<Battery>,
}

impl Monitor {
    pub fn rest(&mut self) {
        *self = Self { battery: battery(), ..Self::default() };
    }

    pub fn measure(&mut self) -> bool {
        let now = Instant::now();
        let pause = if self.load.is_some() { PAUSE } else { FIRST_PAUSE };
        if self.last.is_some_and(|(at, _)| now - at < pause) {
            return false;
        }
        let sample = sample();
        if let Some((at, last)) = self.last.replace((now, sample)) {
            self.load = Some(load(&last, &sample));
            self.traffic = Some(traffic(&last, &sample, (now - at).as_secs_f64()));
        }
        self.memory = memory();
        self.battery = battery();
        true
    }
}

fn load(last: &Sample, now: &Sample) -> f32 {
    let total = now.total.saturating_sub(last.total);
    if total == 0 {
        return 0.0;
    }
    (1.0 - now.idle.saturating_sub(last.idle) as f32 / total as f32).clamp(0.0, 1.0)
}

fn traffic(last: &Sample, now: &Sample, seconds: f64) -> (f64, f64) {
    let rate = |from: u64, to: u64| to.saturating_sub(from) as f64 / seconds.max(0.001);
    (rate(last.received, now.received), rate(last.sent, now.sent))
}

fn sample() -> Sample {
    let (mut idle, mut kernel, mut user) = Default::default();
    unsafe {
        let _ = GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user));
    }
    let ticks = |time: FILETIME| (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
    let (received, sent) = network();
    Sample { idle: ticks(idle), total: ticks(kernel) + ticks(user), received, sent }
}

fn network() -> (u64, u64) {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return (0, 0);
        }
        let first = &raw const (*table).Table as *const _;
        let rows: &[windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2] =
            std::slice::from_raw_parts(first, (*table).NumEntries as usize);
        let total = rows
            .iter()
            .filter(|row| row.InterfaceAndOperStatusFlags._bitfield & HARDWARE != 0)
            .filter(|row| row.OperStatus == IfOperStatusUp)
            .fold((0, 0), |sum, row| (sum.0 + row.InOctets, sum.1 + row.OutOctets));
        FreeMibTable(table as _);
        total
    }
}

fn memory() -> (u64, u64) {
    let mut state =
        MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut state);
    }
    (state.ullTotalPhys - state.ullAvailPhys, state.ullTotalPhys)
}

fn battery() -> Option<Battery> {
    let mut state = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut state) }.ok()?;
    describe(&state)
}

fn describe(state: &SYSTEM_POWER_STATUS) -> Option<Battery> {
    let missing = state.BatteryFlag == UNKNOWN || state.BatteryFlag & NO_BATTERY != 0;
    if missing || state.BatteryLifePercent == UNKNOWN {
        return None;
    }
    Some(Battery {
        percent: state.BatteryLifePercent.min(100),
        plugged: state.ACLineStatus == 1,
        seconds_left: (state.BatteryLifeTime != u32::MAX).then_some(state.BatteryLifeTime),
    })
}

pub fn rate_text(bytes: f64) -> String {
    match bytes {
        0.0..1_000_000.0 => format!("{:.0} KB/s", bytes / 1e3),
        0.0..10_000_000.0 => format!("{:.1} MB/s", bytes / 1e6),
        _ => format!("{:.0} MB/s", bytes / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_and_traffic_come_from_two_samples() {
        let last = Sample { idle: 100, total: 200, received: 1000, sent: 50 };
        let now = Sample { idle: 175, total: 300, received: 5000, sent: 50 };
        assert_eq!(load(&last, &now), 0.25);
        assert_eq!(load(&now, &now), 0.0);
        assert_eq!(traffic(&last, &now, 2.0), (2000.0, 0.0));
        assert_eq!(traffic(&now, &last, 1.0).0, 0.0);
    }

    #[test]
    fn battery_is_described() {
        let state = |line, flag, percent, left| SYSTEM_POWER_STATUS {
            ACLineStatus: line,
            BatteryFlag: flag,
            BatteryLifePercent: percent,
            BatteryLifeTime: left,
            ..Default::default()
        };
        let note = |state| describe(&state).map(|battery| battery.note());
        assert_eq!(note(state(1, 128, 255, u32::MAX)), None);
        assert_eq!(note(state(0, 1, 80, 7500)).unwrap(), "2 h 05 min left");
        assert_eq!(note(state(0, 1, 80, u32::MAX)).unwrap(), "On battery");
        assert_eq!(note(state(1, 8, 80, u32::MAX)).unwrap(), "Plugged in");
        assert_eq!(note(state(1, 1, 100, u32::MAX)).unwrap(), "Fully charged");
    }

    #[test]
    fn this_computer_can_be_measured() {
        let mut monitor = Monitor::default();
        assert!(monitor.measure() && monitor.load.is_none());
        assert!(!monitor.measure());
        std::thread::sleep(FIRST_PAUSE);
        assert!(monitor.measure());
        assert!((0.0..=1.0).contains(&monitor.load.unwrap()));
        assert!(monitor.memory.0 > 0 && monitor.memory.0 < monitor.memory.1);
    }

    #[test]
    fn rates_are_readable() {
        assert_eq!(rate_text(0.0), "0 KB/s");
        assert_eq!(rate_text(52_400.0), "52 KB/s");
        assert_eq!(rate_text(1_250_000.0), "1.2 MB/s");
        assert_eq!(rate_text(48_000_000.0), "48 MB/s");
    }
}
