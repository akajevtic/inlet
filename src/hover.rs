const SETTLE_MS: u64 = 60;
const SETTLE_RADIUS: i32 = 24;
const LEAVE_MS: u64 = 300;

#[derive(Default)]
pub struct Hover {
    open: bool,
    anchor: Option<(u64, (i32, i32))>,
    left_at: Option<u64>,
}

impl Hover {
    pub fn update(
        &mut self,
        now_ms: u64,
        inside: bool,
        pos: (i32, i32),
        button_down: bool,
    ) -> Option<bool> {
        if self.open {
            if inside || button_down {
                self.left_at = None;
                return None;
            }
            let left_at = *self.left_at.get_or_insert(now_ms);
            if now_ms - left_at < LEAVE_MS {
                return None;
            }
            *self = Self::default();
            return Some(false);
        }

        if !inside || button_down {
            self.anchor = None;
            return None;
        }
        let (since, from) = *self.anchor.get_or_insert((now_ms, pos));
        if (pos.0 - from.0).abs() > SETTLE_RADIUS || (pos.1 - from.1).abs() > SETTLE_RADIUS {
            self.anchor = Some((now_ms, pos));
            return None;
        }
        if now_ms - since < SETTLE_MS {
            return None;
        }
        self.anchor = None;
        self.open = true;
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> Hover {
        let mut hover = Hover::default();
        hover.update(0, true, (0, 0), false);
        assert_eq!(hover.update(60, true, (0, 0), false), Some(true));
        hover
    }

    #[test]
    fn opens_after_settling() {
        let mut hover = Hover::default();
        assert_eq!(hover.update(0, true, (0, 0), false), None);
        assert_eq!(hover.update(59, true, (3, 0), false), None);
        assert_eq!(hover.update(60, true, (3, 0), false), Some(true));
    }

    #[test]
    fn passing_over_does_not_open() {
        let mut hover = Hover::default();
        for step in 0..20 {
            let pos = (step * 30, 0);
            assert_eq!(hover.update(step as u64 * 15, true, pos, false), None);
        }
    }

    #[test]
    fn dragging_across_does_not_open() {
        let mut hover = Hover::default();
        assert_eq!(hover.update(0, true, (0, 0), true), None);
        assert_eq!(hover.update(500, true, (0, 0), true), None);
    }

    #[test]
    fn closes_after_leaving() {
        let mut hover = opened();
        assert_eq!(hover.update(100, false, (0, 0), false), None);
        assert_eq!(hover.update(399, false, (0, 0), false), None);
        assert_eq!(hover.update(400, false, (0, 0), false), Some(false));
    }

    #[test]
    fn returning_in_time_keeps_it_open() {
        let mut hover = opened();
        hover.update(100, false, (0, 0), false);
        hover.update(300, true, (0, 0), false);
        assert_eq!(hover.update(500, false, (0, 0), false), None);
        assert_eq!(hover.update(799, false, (0, 0), false), None);
    }

    #[test]
    fn held_button_keeps_it_open() {
        let mut hover = opened();
        assert_eq!(hover.update(100, false, (0, 0), true), None);
        assert_eq!(hover.update(900, false, (0, 0), true), None);
    }
}
