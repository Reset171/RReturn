/// Monotone / clamped cubic Hermite spline helpers for smooth sub-tick scrub interpolation.
/// Passes exactly through `p1` at `t == 0` and `p2` at `t == 1`, without overshoot on stops or turns.

#[inline]
pub fn spline_lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn spline_lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn spline_wrap_degrees(deg: f32) -> f32 {
    let mut d = deg % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Computes a clamped Catmull-Rom / Fritsch-Carlson tangent for the center sample `b`.
/// Returns 0.0 on extrema (sign change) to guarantee zero overshoot, and clamps magnitude to
/// `<= 2.0 * min(|d0|, |d1|)` so abrupt speed changes never ring.
#[inline]
fn clamped_tangent_f64(d0: f64, d1: f64) -> f64 {
    if d0 * d1 <= 0.0 {
        return 0.0;
    }
    let avg = 0.5 * (d0 + d1);
    let limit = 2.0 * d0.abs().min(d1.abs());
    avg.clamp(-limit, limit)
}

/// Smooth overshoot-free cubic Hermite interpolation between `p1` and `p2` using neighbors `p0`, `p3`.
/// Falls back to linear interpolation when any step exceeds `max_jump` (e.g. teleportation).
#[inline]
pub fn spline_clamped_f64(p0: f64, p1: f64, p2: f64, p3: f64, t: f64, max_jump: f64) -> f64 {
    if t <= 0.0 {
        return p1;
    }
    if t >= 1.0 {
        return p2;
    }
    let d1 = p2 - p1;
    if d1.abs() > max_jump {
        return spline_lerp_f64(p1, p2, t);
    }
    let d0 = if (p1 - p0).abs() > max_jump {
        d1
    } else {
        p1 - p0
    };
    let d2 = if (p3 - p2).abs() > max_jump {
        d1
    } else {
        p3 - p2
    };
    let m1 = clamped_tangent_f64(d0, d1);
    let m2 = clamped_tangent_f64(d1, d2);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    h00 * p1 + h10 * m1 + h01 * p2 + h11 * m2
}

#[inline]
pub fn spline_clamped_f32(p0: f32, p1: f32, p2: f32, p3: f32, t: f32, max_jump: f32) -> f32 {
    spline_clamped_f64(
        f64::from(p0),
        f64::from(p1),
        f64::from(p2),
        f64::from(p3),
        f64::from(t),
        f64::from(max_jump),
    ) as f32
}

/// Interpolates a 3D world position using overshoot-free cubic Hermite spline.
/// If any axis jumps more than `max_jump` blocks in a single tick (teleport), uses linear lerp.
#[inline]
pub fn spline_pos3(
    p0: [f64; 3],
    p1: [f64; 3],
    p2: [f64; 3],
    p3: [f64; 3],
    t: f64,
    max_jump: f64,
) -> [f64; 3] {
    let jump_sq = max_jump * max_jump;
    let d1_sq = (p2[0] - p1[0]).powi(2) + (p2[1] - p1[1]).powi(2) + (p2[2] - p1[2]).powi(2);
    if d1_sq > jump_sq {
        return [
            spline_lerp_f64(p1[0], p2[0], t),
            spline_lerp_f64(p1[1], p2[1], t),
            spline_lerp_f64(p1[2], p2[2], t),
        ];
    }
    let d0_sq = (p1[0] - p0[0]).powi(2) + (p1[1] - p0[1]).powi(2) + (p1[2] - p0[2]).powi(2);
    let d2_sq = (p3[0] - p2[0]).powi(2) + (p3[1] - p2[1]).powi(2) + (p3[2] - p2[2]).powi(2);
    let eff_p0 = if d0_sq > jump_sq {
        [p1[0] - (p2[0] - p1[0]), p1[1] - (p2[1] - p1[1]), p1[2] - (p2[2] - p1[2])]
    } else {
        p0
    };
    let eff_p3 = if d2_sq > jump_sq {
        [p2[0] + (p2[0] - p1[0]), p2[1] + (p2[1] - p1[1]), p2[2] + (p2[2] - p1[2])]
    } else {
        p3
    };
    [
        spline_clamped_f64(eff_p0[0], p1[0], p2[0], eff_p3[0], t, max_jump),
        spline_clamped_f64(eff_p0[1], p1[1], p2[1], eff_p3[1], t, max_jump),
        spline_clamped_f64(eff_p0[2], p1[2], p2[2], eff_p3[2], t, max_jump),
    ]
}

/// Interpolates an angle in degrees (handling ±180° wrap seamlessly) with overshoot-free cubic Hermite.
#[inline]
pub fn spline_angle_f32(a0: f32, a1: f32, a2: f32, a3: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return a1;
    }
    if t >= 1.0 {
        return a2;
    }
    let u1 = a1;
    let u0 = u1 + spline_wrap_degrees(a0 - u1);
    let u2 = u1 + spline_wrap_degrees(a2 - u1);
    let u3 = u2 + spline_wrap_degrees(a3 - a2);
    spline_clamped_f32(u0, u1, u2, u3, t, 175.0)
}
