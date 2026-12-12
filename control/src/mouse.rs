//! A single eased light follows the mouse across the window. Keep this
//! separate from hit testing, which always uses the actual pointer.
use crate::State;

#[derive(Default)]
pub struct Light {
    target: [f32; 2],
    position: [f32; 2],
    tail: [f32; 2],
    inside: bool,
    strength: f32,
    last: Option<f64>,
}

#[derive(Default, Clone, Copy)]
pub struct Spot {
    pub xy: [f32; 2],
    pub trail: [f32; 2],
    pub strength: f32,
}

impl Spot {
    pub fn uniform(self) -> [f32; 4] {
        [self.xy[0], self.xy[1], self.strength, 0.0]
    }

    pub fn proximity(self, center: [f32; 2], radius: [f32; 2]) -> f32 {
        let x = (self.xy[0] - center[0]) / radius[0];
        let y = (self.xy[1] - center[1]) / radius[1];
        self.strength * (1.0 - x * x - y * y).max(0.0).powi(2)
    }
}

impl Light {
    pub fn track(&mut self, xy: [f32; 2]) {
        if !self.inside {
            self.position = xy;
            self.tail = xy;
        }
        self.target = xy;
        self.inside = true;
    }

    pub fn leave(&mut self) {
        self.inside = false;
    }

    // Use elapsed seconds, not frames. The slower second response describes
    // the direction of travel and relaxes to zero when the mouse rests.
    pub fn step(&mut self, now: f64) -> bool {
        let dt = self
            .last
            .map_or(1.0 / 60.0, |last| (now - last).clamp(0.0, 0.05)) as f32;
        self.last = Some(now);
        let mut changed = false;
        let mut ease = |v: &mut f32, target: f32, rate: f32, precision: f32| {
            let d = target - *v;
            if d == 0.0 {
                return;
            }
            *v = if d.abs() < precision {
                target
            } else {
                *v + d * (1.0 - (-rate * dt).exp())
            };
            changed = true;
        };
        ease(
            &mut self.strength,
            if self.inside { 1.0 } else { 0.0 },
            if self.inside { 20.0 } else { 10.0 },
            0.002,
        );
        if self.strength > 0.0 {
            for i in 0..2 {
                ease(&mut self.position[i], self.target[i], 28.0, 0.04);
                ease(&mut self.tail[i], self.target[i], 8.0, 0.10);
            }
        }
        changed
    }

    fn relative(&self, [x, y, w, h]: [f32; 4]) -> Spot {
        let xy = [self.position[0] - x, self.position[1] - y];
        if xy[0] < -360.0 || xy[1] < -360.0 || xy[0] > w + 360.0 || xy[1] > h + 360.0 {
            return Spot::default();
        }
        let dx = self.position[0] - self.tail[0];
        let dy = self.position[1] - self.tail[1];
        let limit = 110.0 / dx.hypot(dy).max(110.0);
        Spot {
            xy,
            trail: [dx * limit, dy * limit],
            strength: self.strength,
        }
    }
}

// Rune returns scroll-adjusted window coordinates in logical points, matching
// both PointerEvent and the shader's u_rune.size at any display scale.
pub fn local(s: &State, key: &str) -> Spot {
    if !s.animations
        || s.light.strength == 0.0
        || (s.tab == crate::Tab::Brain
            && !crate::brain_ui::idle_enabled(s, s.brain_ui.system_reduced_motion))
    {
        return Spot::default();
    }
    rune::memo::window_layout(key)
        .map(|rect| s.light.relative(rect))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_tracks_nested_controls_and_fades_on_exit() {
        let mut state = State::default();
        state.brain_ui.dev = true;
        state.tab = crate::Tab::Overview;
        let mut rt = rune::Runtime::new(
            state,
            crate::view,
            (1100.0, 720.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for (i, key) in [
            "nav-body-Brain",
            "open-brain",
            "wave-banner",
            "card-surface-SYSTEM",
        ]
        .iter()
        .enumerate()
        {
            let [x, y, w, h] = rt.presented(key).unwrap().0;
            let at = [x + 0.5 * w, y + 0.5 * h];
            rt.pointer_move(at[0], at[1]);
            rt.frame(0.1 + i as f64 * 0.1);
            assert!(rt.state.light.inside, "{key}");
            assert_eq!(rt.state.light.target, at);
        }
        rt.update(|st, _| {
            st.light.step(0.5);
        });
        assert!(rt.state.light.strength > 0.0);
        rt.pointer_leave();
        rt.frame(0.6);
        assert!(!rt.state.light.inside);
        rt.update(|st, _| {
            for i in 1..=60 {
                st.light.step(0.6 + i as f64 / 60.0);
            }
        });
        assert_eq!(rt.state.light.strength, 0.0);
    }

    #[test]
    fn disabling_decorative_motion_preserves_navigation() {
        for system in [false, true] {
            let mut state = State::default();
            state.brain_ui.dev = true;
            state.animations = system;
            state.tab = crate::Tab::Overview;
            let mut rt = rune::Runtime::new(
                state,
                crate::view,
                (1100.0, 720.0),
                rune::Env::new(true, 1.0),
            );
            rt.set_system_reduced_motion(system);
            rt.frame(0.0);
            let [x, y, w, h] = rt.presented("open-brain").unwrap().0;
            let (x, y) = (x + w * 0.5, y + h * 0.5);
            rt.pointer_move(x, y);
            rt.frame(0.1);
            assert!(!rt.state.light.inside);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.2);
            assert!(rt.state.tab == crate::Tab::Brain);
        }
    }

    #[test]
    fn settling_is_frame_rate_independent_and_stops_requesting_frames() {
        let mut positions = vec![];
        for fps in [30, 60, 120] {
            let mut l = Light::default();
            l.track([40.0, 80.0]);
            l.step(0.0);
            l.track([350.0, 240.0]);
            for i in 1..=fps / 10 {
                l.step(i as f64 / fps as f64);
            }
            let spot = l.relative([100.0, 60.0, 300.0, 200.0]);
            assert!(spot.trail[0] > 0.0 && spot.trail[0].hypot(spot.trail[1]) <= 110.01);
            positions.push(spot.xy[0]);
            for i in 1..=fps * 2 {
                l.step(0.1 + i as f64 / fps as f64);
            }
            assert!(!l.step(2.2));
            let spot = l.relative([100.0, 60.0, 300.0, 200.0]);
            assert_eq!(spot.xy, [250.0, 180.0]);
            assert_eq!(spot.trail, [0.0; 2]);
            assert_eq!(spot.proximity(spot.xy, [80.0; 2]), 1.0);
            l.leave();
            for i in 1..=fps {
                l.step(2.2 + i as f64 / fps as f64);
            }
            assert_eq!(l.strength, 0.0);
            assert!(!l.step(3.3));
        }
        assert!(positions.iter().all(|p| (*p - positions[0]).abs() < 0.01));
    }
}
