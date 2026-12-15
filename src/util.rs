//! Small math and randomness helpers shared by everything.
use rand::RngExt;
use std::f32::consts::PI;

pub type P2 = (f32, f32);

#[inline]
pub fn clamp(v: f32, a: f32, b: f32) -> f32 {
    if v < a {
        a
    } else if v > b {
        b
    } else {
        v
    }
}

#[inline]
pub fn sgn(v: f32) -> f32 {
    if v >= 0.0 { 1.0 } else { -1.0 }
}

#[inline]
pub fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(2.0 * PI) - PI
}

#[inline]
pub fn hypot(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

pub fn seg_dist(px: f32, py: f32, a: P2, b: P2) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let u = if l == 0.0 { 0.0 } else { clamp(((px - a.0) * dx + (py - a.1) * dy) / l, 0.0, 1.0) };
    hypot(px - (a.0 + u * dx), py - (a.1 + u * dy))
}

/// Uniform float in [a, b).
#[inline]
pub fn uni(a: f32, b: f32) -> f32 {
    if b <= a {
        return a;
    }
    rand::rng().random_range(a..b)
}

/// Random float in [0, 1).
#[inline]
pub fn rnd() -> f32 {
    rand::rng().random::<f32>()
}

#[inline]
pub fn chance(p: f32) -> bool {
    rnd() < p
}

pub fn randint(a: i32, b: i32) -> i32 {
    rand::rng().random_range(a..=b)
}

pub fn pick<T: Clone>(items: &[T]) -> T {
    items[rand::rng().random_range(0..items.len())].clone()
}

pub fn pick_sign() -> f32 {
    if chance(0.5) { 1.0 } else { -1.0 }
}

/// Weighted choice; returns an index.
pub fn weighted(weights: &[f32]) -> usize {
    let total: f32 = weights.iter().sum();
    let mut r = uni(0.0, total.max(1e-9));
    for (i, w) in weights.iter().enumerate() {
        r -= w;
        if r <= 0.0 {
            return i;
        }
    }
    weights.len().saturating_sub(1)
}

pub fn shuffle<T>(v: &mut [T]) {
    use rand::seq::SliceRandom;
    v.shuffle(&mut rand::rng());
}
