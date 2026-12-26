/// Bound the semi-implicit Euler step for slow or irregular frame intervals.
pub(crate) fn spring_substeps(dt:f32, omega:f32)->(u32,f32) {
    let max_step=(1.0_f32/120.0).min(0.4/omega);
    let steps=(dt/max_step).ceil().max(1.0) as u32;
    (steps,dt/steps as f32)
}

/// Critically- or under-damped 1D spring for click compression and rebound animations.
#[derive(Debug, Clone, Copy)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
}

impl Default for Spring1D {
    fn default() -> Self {
        Self {
            value: 0.0,
            velocity: 0.0,
        }
    }
}

impl Spring1D {
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
        }
    }

    pub fn reset(&mut self, value: f32) {
        self.value = value;
        self.velocity = 0.0;
    }

    /// Advances the spring toward `target`.
    /// `omega` is angular frequency (rad/s); `damping` is the damping ratio (1.0 = critical).
    pub fn step(&mut self, target: f32, dt: f32, omega: f32, damping: f32) -> f32 {
        let clamped_dt = dt.clamp(0.0, 0.05);
        if clamped_dt <= 0.0 {
            return self.value;
        }
        let w = omega.clamp(1.0, 60.0);
        let z = damping.clamp(0.1, 2.0);
        let (steps,h)=spring_substeps(clamped_dt,w);
        for _ in 0..steps {
            let accel = (target - self.value) * (w * w) - self.velocity * (2.0 * z * w);
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        self.value
    }

    pub fn is_settled(&self, target: f32, epsilon: f32) -> bool {
        (self.value - target).abs() <= epsilon && self.velocity.abs() <= epsilon * 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_presets_settle_at_low_and_jittered_update_rates() {
        for curve in crate::MotionCurve::ALL {
            let (omega,damping)=curve.spring_tuning();
            for hz in [30.0,32.0,59.94,144.0] {
                for jitter in [false,true] {
                    let mut s=Spring1D::default();let mut elapsed=0.0;let mut i=0;
                    while elapsed<5.0 {
                        let dt=if jitter && i%7==0 {0.05} else {1.0/hz};
                        s.step(if elapsed<0.2 {1.0}else{0.0},dt,30.0*omega,(damping-0.1).clamp(0.32,1.0));
                        assert!(s.value.is_finite() && s.value.abs()<2.0 && s.velocity.is_finite());
                        elapsed+=dt;i+=1;
                    }
                    assert!(s.is_settled(0.0,0.005),"{curve:?} {hz}Hz jitter={jitter}: {s:?}");
                }
            }
        }
    }

    #[test]
    fn default_high_refresh_keeps_original_single_step() {
        let mut s=Spring1D {value:0.2,velocity:1.5};
        let dt=1.0/144.0;let w=30.0_f32;let z=0.78_f32;
        let expected_v=s.velocity+((1.0-s.value)*w*w-s.velocity*2.0*z*w)*dt;
        let expected=s.value+expected_v*dt;
        s.step(1.0,dt,w,z);
        assert!((s.value-expected).abs()<1e-6);
        assert!((s.velocity-expected_v).abs()<1e-6);
    }

    #[test]
    fn spring_converges_to_target() {
        let mut s = Spring1D::new(0.0);
        for _ in 0..120 {
            s.step(1.0, 1.0 / 120.0, 24.0, 0.86);
        }
        assert!(s.is_settled(1.0, 0.01));
    }
}
