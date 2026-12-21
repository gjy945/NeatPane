//! Closed-form underdamped spring helpers shared by the island and the
//! organizer/drop presentation layer.
//!
//! The island's shell springs use a fixed-substep integrator for historical
//! parity, while transient motion that can be retargeted mid-flight (dropped
//! icons gliding to a new landing slot, companion offsets) uses the analytic
//! solution instead: position/velocity can be sampled at any elapsed time and
//! a running spring can be re-aimed without losing its current velocity.

/// Damped harmonic oscillator `x'' + 2 ζ ω x' + ω² (x - target) = 0`.
/// Returns `(position, velocity)` at `dt` seconds for an under-damped spring.
#[must_use]
pub fn spring_step_axis(
    position: f32,
    velocity: f32,
    target: f32,
    omega: f32,
    damping_ratio: f32,
    dt: f32,
) -> (f32, f32) {
    if dt <= 0.0 || !dt.is_finite() || omega <= 0.0 {
        return (position, velocity);
    }
    let delta = position - target;
    let zeta = damping_ratio.max(0.0);
    if (zeta - 1.0).abs() < 1e-4 {
        // Critically damped.
        let decay = (-omega * dt).exp();
        let b = velocity + omega * delta;
        let x = target + decay * (delta + b * dt);
        let v = decay * (velocity - omega * b * dt);
        return (x, v);
    }
    if zeta > 1.0 {
        // Over-damped: solve with real roots.
        let root = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - root);
        let r2 = -omega * (zeta + root);
        let e1 = (r1 * dt).exp();
        let e2 = (r2 * dt).exp();
        // c1 + c2 = delta ; r1*c1 + r2*c2 = velocity
        let c1 = (velocity - r2 * delta) / (r1 - r2);
        let c2 = delta - c1;
        let x = target + c1 * e1 + c2 * e2;
        let v = r1 * c1 * e1 + r2 * c2 * e2;
        return (x, v);
    }
    // Under-damped closed form.
    let omega_d = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * dt).exp();
    let cos = (omega_d * dt).cos();
    let sin = (omega_d * dt).sin();
    let a = delta;
    let b = (velocity + zeta * omega * delta) / omega_d;
    let x = target + decay * (a * cos + b * sin);
    let v = decay
        * ((-zeta * omega * a + omega_d * b) * cos
            + (-zeta * omega * b - omega_d * a) * sin);
    (x, v)
}

/// Settling predicate for a closed-form spring sample.
#[must_use]
pub fn spring_is_settled(position: f32, velocity: f32, target: f32) -> bool {
    (position - target).abs() < 0.25 && velocity.abs() < 2.0
}

/// Smoothstep influence falloff for hover proximity (1 at center, 0 at the
/// radius). Used for organizer target glow influence.
#[must_use]
pub fn hover_influence_smoothstep(distance_px: f32, radius_px: f32) -> f32 {
    if radius_px <= 0.0 {
        return if distance_px <= 0.0 { 1.0 } else { 0.0 };
    }
    let t = (1.0 - distance_px.max(0.0) / radius_px).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Lume-style companion offsets for a grouped drag: the primary drags the
/// pointer while at most two companions trail at 8 and 6 DIP offsets. The
/// returned vectors are in DIP and scaled by the caller.
#[must_use]
pub fn drag_companion_offsets(count: usize) -> Vec<(f32, f32)> {
    let count = count.min(2);
    let mut offsets = Vec::with_capacity(count);
    if count >= 1 {
        offsets.push((8.0, 4.0));
    }
    if count >= 2 {
        offsets.push((6.0, -4.0));
    }
    offsets
}

/// Two-dimensional under-damped spring used by drop-settle glides. The
/// analytic solution lets `start_settle` retarget an in-flight icon while
/// preserving its current position and velocity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpringVec2 {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
}

impl SpringVec2 {
    pub fn at_rest(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
        }
    }

    /// Samples the spring at `dt` seconds toward `target` without mutating.
    #[must_use]
    pub fn sample(
        &self,
        target_x: f32,
        target_y: f32,
        omega: f32,
        damping_ratio: f32,
        dt: f32,
    ) -> Self {
        let (x, vx) = spring_step_axis(self.x, self.vx, target_x, omega, damping_ratio, dt);
        let (y, vy) = spring_step_axis(self.y, self.vy, target_y, omega, damping_ratio, dt);
        Self { x, y, vx, vy }
    }

    /// Advances the spring to `dt` seconds in place.
    pub fn step(&mut self, target_x: f32, target_y: f32, omega: f32, damping_ratio: f32, dt: f32) {
        *self = self.sample(target_x, target_y, omega, damping_ratio, dt);
    }
}

/// Closed-form spring tuning for the drop-settle glide: fast and only mildly
/// under-damped, so the icon lands softly without a long ring.
pub const SETTLE_OMEGA: f32 = 30.0;
pub const SETTLE_ZETA: f32 = 0.78;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_step_converges_and_matches_initial_derivative() {
        let (x0, v0) = spring_step_axis(10.0, 4.0, 0.0, 24.0, 0.72, 0.0);
        assert_eq!((x0, v0), (10.0, 4.0));
        // Sample a very short step so the initial derivative dominates.
        let (x1, _) = spring_step_axis(10.0, 4.0, 0.0, 24.0, 0.72, 0.00001);
        assert!(x1 > 10.0, "positive initial velocity must move forward");
        let (x_end, v_end) = spring_step_axis(10.0, 0.0, 0.0, 24.0, 0.72, 2.0);
        assert!(x_end.abs() < 0.01);
        assert!(v_end.abs() < 0.1);
        assert!(spring_is_settled(x_end, v_end, 0.0));
    }

    #[test]
    fn spring_handles_critical_and_overdamped_cases() {
        let (x, v) = spring_step_axis(5.0, 0.0, 0.0, 20.0, 1.0, 1.0);
        assert!(x.abs() < 0.01 && v.abs() < 0.1);
        let (x, v) = spring_step_axis(5.0, 0.0, 0.0, 20.0, 1.5, 1.0);
        assert!(x.abs() < 0.01 && v.abs() < 0.1);
    }

    #[test]
    fn retargeted_spring_preserves_position_and_velocity() {
        // Sample an in-flight spring toward A after 30 ms, then re-seed a new
        // spring with that state toward B; the first instant of the retargeted
        // trajectory must continue the old position/velocity.
        let old = SpringVec2::at_rest(10.0, 20.0);
        let mid = old.sample(100.0, 120.0, SETTLE_OMEGA, SETTLE_ZETA, 0.03);
        assert!(mid.vx > 0.0 && mid.vy > 0.0);
        let retargeted = mid.sample(200.0, 80.0, SETTLE_OMEGA, SETTLE_ZETA, 0.0);
        assert_eq!((retargeted.x, retargeted.y), (mid.x, mid.y));
        assert_eq!((retargeted.vx, retargeted.vy), (mid.vx, mid.vy));
        let next = retargeted.sample(200.0, 80.0, SETTLE_OMEGA, SETTLE_ZETA, 0.000001);
        assert!(next.x > retargeted.x);
        // Velocity is continuous in the small-dt limit.
        assert!((next.vx - retargeted.vx).abs() < 1.0);
    }

    #[test]
    fn companions_are_capped_at_two_with_stable_offsets() {
        assert!(drag_companion_offsets(0).is_empty());
        assert_eq!(drag_companion_offsets(1), vec![(8.0, 4.0)]);
        assert_eq!(drag_companion_offsets(9), vec![(8.0, 4.0), (6.0, -4.0)]);
    }

    #[test]
    fn hover_influence_is_smooth_monotonic_and_bounded() {
        assert_eq!(hover_influence_smoothstep(0.0, 150.0), 1.0);
        assert_eq!(hover_influence_smoothstep(150.0, 150.0), 0.0);
        assert_eq!(hover_influence_smoothstep(300.0, 150.0), 0.0);
        let mut previous = 1.0;
        for step in 1..=15 {
            let value = hover_influence_smoothstep(step as f32 * 10.0, 150.0);
            assert!((0.0..=1.0).contains(&value));
            assert!(value <= previous);
            previous = value;
        }
    }
}
