use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation,
    SystemTimeToTzSpecificLocalTimeEx,
};
use windows::core::PCWSTR;

const MINUTES_PER_DAY: i64 = 24 * 60;

pub const ZONES: [(&str, &str); 20] = [
    ("New York", "Eastern Standard Time"),
    ("London", "GMT Standard Time"),
    ("Tokyo", "Tokyo Standard Time"),
    ("Los Angeles", "Pacific Standard Time"),
    ("Chicago", "Central Standard Time"),
    ("São Paulo", "E. South America Standard Time"),
    ("Paris", "Romance Standard Time"),
    ("Berlin", "W. Europe Standard Time"),
    ("Athens", "GTB Standard Time"),
    ("Cairo", "Egypt Standard Time"),
    ("Johannesburg", "South Africa Standard Time"),
    ("Istanbul", "Turkey Standard Time"),
    ("Moscow", "Russian Standard Time"),
    ("Dubai", "Arabian Standard Time"),
    ("Delhi", "India Standard Time"),
    ("Bangkok", "SE Asia Standard Time"),
    ("Singapore", "Singapore Standard Time"),
    ("Shanghai", "China Standard Time"),
    ("Sydney", "AUS Eastern Standard Time"),
    ("Auckland", "New Zealand Standard Time"),
];

#[derive(Default)]
pub struct Clocks {
    shown: Vec<(usize, DYNAMIC_TIME_ZONE_INFORMATION)>,
}

impl Clocks {
    pub fn follow(&mut self, zones: &[usize; 3]) {
        if self.shown.iter().map(|(zone, _)| *zone).eq(*zones) {
            return;
        }
        let find = |zone: &usize| rules(ZONES[*zone].1).map(|rules| (*zone, rules));
        self.shown = zones.iter().filter_map(find).collect();
    }

    pub fn read(&self) -> Vec<(&'static str, String, String)> {
        let (here, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
        let line = |(zone, rules): &(usize, DYNAMIC_TIME_ZONE_INFORMATION)| {
            let there = local(rules, &utc)?;
            let time = format!("{:02}:{:02}", there.wHour, there.wMinute);
            Some((ZONES[*zone].0, time, difference(&here, &there)))
        };
        self.shown.iter().filter_map(line).collect()
    }
}

fn rules(name: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
    let mut rules = DYNAMIC_TIME_ZONE_INFORMATION::default();
    let mut index = 0;
    while unsafe { EnumDynamicTimeZoneInformation(index, &mut rules) } == 0 {
        let length = rules.TimeZoneKeyName.iter().position(|letter| *letter == 0)?;
        if String::from_utf16_lossy(&rules.TimeZoneKeyName[..length]) == name {
            return Some(rules);
        }
        index += 1;
    }
    None
}

fn local(rules: &DYNAMIC_TIME_ZONE_INFORMATION, utc: &SYSTEMTIME) -> Option<SYSTEMTIME> {
    let mut there = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(rules), utc, &mut there) }.ok()?;
    Some(there)
}

fn difference(here: &SYSTEMTIME, there: &SYSTEMTIME) -> String {
    let date = |time: &SYSTEMTIME| days(time.wYear as i64, time.wMonth as i64, time.wDay as i64);
    let days = date(there) - date(here);
    let minutes = |time: &SYSTEMTIME| time.wHour as i64 * 60 + time.wMinute as i64;
    let total = days * MINUTES_PER_DAY + minutes(there) - minutes(here);
    let day = match days {
        0 => "Today",
        1.. => "Tomorrow",
        _ => "Yesterday",
    };
    let sign = if total < 0 { '−' } else { '+' };
    match (total.abs() / 60, total.abs() % 60) {
        (0, 0) => format!("{day}, same time"),
        (hours, 0) => format!("{day}, {sign}{hours} h"),
        (hours, minutes) => format!("{day}, {sign}{hours}:{minutes:02} h"),
    }
}

fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let century = year.div_euclid(400);
    let of_century = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    century * 146_097 + of_century * 365 + of_century / 4 - of_century / 100 + of_year
}

pub fn month(year: i64, month: i64, first_day: i64) -> (usize, usize) {
    const FIRST_MONDAY: i64 = 5;
    let start = days(year, month, 1);
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let weekday = (start - FIRST_MONDAY).rem_euclid(7);
    let lead = (weekday - first_day).rem_euclid(7);
    (lead as usize, (days(next_year, next_month, 1) - start) as usize)
}

pub fn first_day_of_week() -> i64 {
    let mut digit = [0u16; 2];
    unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut digit)) };
    (digit[0] as i64 - '0' as i64).clamp(0, 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            wHour: hour,
            wMinute: minute,
            ..Default::default()
        }
    }

    #[test]
    fn months_start_on_the_right_day() {
        assert_eq!(month(2026, 12, 0), (1, 31));
        assert_eq!(month(2026, 12, 6), (2, 31));
        assert_eq!(month(2024, 2, 0), (3, 29));
        assert_eq!(month(2100, 2, 0), (0, 28));
        assert_eq!(month(2027, 1, 0), (4, 31));
    }

    #[test]
    fn every_zone_exists_in_windows() {
        for (city, zone) in ZONES {
            assert!(rules(zone).is_some(), "{city}");
        }
    }

    #[test]
    fn summer_time_is_followed() {
        let hour = |zone, month| {
            local(&rules(zone).unwrap(), &time(2026, month, 15, 12, 0)).unwrap().wHour
        };
        assert_eq!(hour("GMT Standard Time", 1), 12);
        assert_eq!(hour("GMT Standard Time", 7), 13);
        assert_eq!(hour("Tokyo Standard Time", 7), 21);
    }

    #[test]
    fn differences_are_readable() {
        let here = time(2026, 12, 31, 20, 0);
        let to = |there| difference(&here, &there);
        assert_eq!(to(time(2026, 12, 31, 20, 0)), "Today, same time");
        assert_eq!(to(time(2026, 12, 31, 14, 0)), "Today, −6 h");
        assert_eq!(to(time(2027, 1, 1, 4, 0)), "Tomorrow, +8 h");
        assert_eq!(to(time(2027, 1, 1, 0, 30)), "Tomorrow, +4:30 h");
        assert_eq!(difference(&time(2027, 1, 1, 3, 0), &here), "Yesterday, −7 h");
    }
}
