use std::time::{Duration, Instant};

use crate::layout::time_text;

#[derive(Default)]
pub enum Timer {
    #[default]
    Idle,
    Running {
        ends: Instant,
        total: Duration,
    },
    Paused {
        left: Duration,
        total: Duration,
    },
    Finished,
}

impl Timer {
    pub fn start(now: Instant, total: Duration) -> Self {
        Self::Running { ends: now + total, total }
    }

    pub fn toggle(&mut self, now: Instant) {
        match *self {
            Self::Running { ends, total } => {
                *self = Self::Paused { left: ends.saturating_duration_since(now), total };
            }
            Self::Paused { left, total } => *self = Self::Running { ends: now + left, total },
            _ => {}
        }
    }

    pub fn just_finished(&mut self, now: Instant) -> bool {
        let finished = matches!(self, Self::Running { ends, .. } if *ends <= now);
        if finished {
            *self = Self::Finished;
        }
        finished
    }

    pub fn is_counting(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Paused { .. })
    }

    pub fn progress(&self, now: Instant) -> Option<(Duration, Duration)> {
        match *self {
            Self::Running { ends, total } => Some((ends.saturating_duration_since(now), total)),
            Self::Paused { left, total } => Some((left, total)),
            _ => None,
        }
    }

    pub fn label(&self, now: Instant) -> Option<String> {
        match self {
            Self::Finished => Some("Time is up".into()),
            _ => self.progress(now).map(|(left, _)| time_text(left.as_secs_f64().ceil())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUND: Duration = Duration::from_secs(25 * 60);

    #[test]
    fn counts_down_and_finishes_once() {
        let start = Instant::now();
        let mut timer = Timer::start(start, ROUND);
        assert_eq!(timer.label(start).unwrap(), "25:00");
        assert_eq!(timer.label(start + Duration::from_millis(1500)).unwrap(), "24:59");
        assert!(!timer.just_finished(start + ROUND - Duration::from_millis(1)));
        assert!(timer.just_finished(start + ROUND));
        assert!(!timer.just_finished(start + ROUND));
        assert_eq!(timer.label(start).unwrap(), "Time is up");
    }

    #[test]
    fn pause_keeps_the_time_left() {
        let start = Instant::now();
        let mut timer = Timer::start(start, ROUND);
        timer.toggle(start + Duration::from_secs(60));
        let later = start + ROUND * 3;
        assert!(!timer.just_finished(later));
        assert_eq!(timer.label(later).unwrap(), "24:00");
        timer.toggle(later);
        assert_eq!(timer.label(later + Duration::from_secs(1)).unwrap(), "23:59");
        assert!(timer.is_counting());
    }

    #[test]
    fn finishes_after_the_computer_slept() {
        let start = Instant::now();
        let mut timer = Timer::start(start, ROUND);
        assert!(timer.just_finished(start + ROUND * 10));
    }

    #[test]
    fn idle_shows_nothing() {
        let mut timer = Timer::default();
        timer.toggle(Instant::now());
        assert!(timer.label(Instant::now()).is_none() && !timer.is_counting());
    }
}
