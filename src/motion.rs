const RISING: (f32, f32) = (420.0, 33.0);
const FALLING: (f32, f32) = (2600.0, 100.0);
const SUBSTEP: f32 = 0.002;
const LONGEST_FRAME: f32 = 0.1;

#[derive(Default)]
pub struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    falling: bool,
}

impl Spring {
    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    pub fn set_target(&mut self, target: f32) {
        if target != self.target {
            self.falling = target < self.value;
            self.target = target;
        }
    }

    pub fn finish(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    pub fn step(&mut self, seconds: f32) {
        if seconds > LONGEST_FRAME {
            return self.finish();
        }
        let (stiffness, damping) = if self.falling { FALLING } else { RISING };
        let mut left = seconds;
        while left > 0.0 {
            let dt = left.min(SUBSTEP);
            let force = stiffness * (self.target - self.value) - damping * self.velocity;
            self.velocity += force * dt;
            self.value += self.velocity * dt;
            left -= dt;
        }
        if (self.target - self.value).abs() < 0.0005 && self.velocity.abs() < 0.01 {
            self.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_its_target() {
        let mut spring = Spring::default();
        spring.set_target(1.0);
        let mut frames = 0;
        while !spring.settled() {
            spring.step(0.005);
            frames += 1;
            assert!(spring.value() < 1.1);
            assert!(frames < 200);
        }
        assert_eq!(spring.value(), 1.0);
    }

    #[test]
    fn moves_on_the_first_frame() {
        let mut spring = Spring::default();
        spring.set_target(1.0);
        spring.step(0.005);
        assert!(spring.value() > 0.0);
    }

    #[test]
    fn closing_is_nearly_done_after_120_ms() {
        let mut spring = Spring::default();
        spring.set_target(1.0);
        spring.finish();
        spring.set_target(0.0);
        for _ in 0..24 {
            spring.step(0.005);
        }
        assert!(spring.value() < 0.06, "{}", spring.value());
    }

    #[test]
    fn long_pause_settles() {
        let mut spring = Spring::default();
        spring.set_target(1.0);
        spring.step(10.0);
        assert!(spring.settled());
        assert_eq!(spring.value(), 1.0);
    }
}
