//! Stick figure skeleton: proportions, forward kinematics and the pose library.
//!
//! All angles are radians.
//!   torso   lean from straight up, positive = leaning forward
//!   head    extra tilt of the neck on top of the torso
//!   ft/bt   front/back thigh, measured from straight down, positive = forward
//!   fk/bk   knee bend, positive bends the shin backward (shin = thigh - knee)
//!   fa/ba   front/back upper arm, from straight down, positive = forward
//!   fe/be   elbow bend, positive bends the forearm forward (fore = upper + elbow)
use std::f32::consts::PI;

pub const THIGH: f32 = 0.235;
pub const SHIN: f32 = 0.235;
pub const TORSO: f32 = 0.30;
pub const SHOULDER: f32 = 0.90;
pub const NECK: f32 = 0.035;
pub const HEAD_R: f32 = 0.095;
pub const UPPER: f32 = 0.175;
pub const FORE: f32 = 0.165;
pub const LINE: f32 = 0.075;
pub const LEG: f32 = THIGH + SHIN;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub torso: f32,
    pub head: f32,
    pub ft: f32,
    pub fk: f32,
    pub bt: f32,
    pub bk: f32,
    pub fa: f32,
    pub fe: f32,
    pub ba: f32,
    pub be: f32,
}

impl Pose {
    pub fn arr(&self) -> [f32; 10] {
        [self.torso, self.head, self.ft, self.fk, self.bt, self.bk, self.fa, self.fe, self.ba, self.be]
    }
    pub fn from_arr(a: [f32; 10]) -> Pose {
        Pose { torso: a[0], head: a[1], ft: a[2], fk: a[3], bt: a[4], bk: a[5], fa: a[6], fe: a[7], ba: a[8], be: a[9] }
    }
    pub fn zero() -> Pose {
        Pose::default()
    }
}

/// Joint indices into a `Pts` array.
pub const HIP: usize = 0;
pub const NECKJ: usize = 1;
pub const SH: usize = 2;
pub const HEAD: usize = 3;
pub const FKNEE: usize = 4;
pub const FFOOT: usize = 5;
pub const BKNEE: usize = 6;
pub const BFOOT: usize = 7;
pub const FELBOW: usize = 8;
pub const FHAND: usize = 9;
pub const BELBOW: usize = 10;
pub const BHAND: usize = 11;
pub const NJ: usize = 12;
pub const JOINT_NAMES: [&str; NJ] =
    ["hip", "neck", "sh", "head", "fknee", "ffoot", "bknee", "bfoot", "felbow", "fhand", "belbow", "bhand"];

pub type P2 = (f32, f32);
pub type Pts = [P2; NJ];

pub fn joint_index(name: &str) -> Option<usize> {
    JOINT_NAMES.iter().position(|n| *n == name)
}

/// Joint positions relative to the hip (y points down). f = facing, from -1
/// (left) to +1 (right); in between the figure is turning toward the viewer,
/// so the limbs spread apart sideways like a front view.
pub fn fk(p: &Pose, h: f32, f: f32) -> Pts {
    let t = p.torso;
    let (tx, ty) = (t.sin() * f, -t.cos());
    let neck = (tx * TORSO * h, ty * TORSO * h);
    let sh = (neck.0 * SHOULDER, neck.1 * SHOULDER);
    let hh = t + p.head;
    let d = (NECK + HEAD_R) * h;
    let head = (neck.0 + hh.sin() * f * d, neck.1 - hh.cos() * d);
    let limb = |ox: f32, oy: f32, a1: f32, a2: f32, l1: f32, l2: f32| -> (P2, P2) {
        let j = (ox + a1.sin() * f * l1 * h, oy + a1.cos() * l1 * h);
        (j, (j.0 + a2.sin() * f * l2 * h, j.1 + a2.cos() * l2 * h))
    };
    let (mut fkn, mut ffo) = limb(0.0, 0.0, p.ft, p.ft - p.fk, THIGH, SHIN);
    let (mut bkn, mut bfo) = limb(0.0, 0.0, p.bt, p.bt - p.bk, THIGH, SHIN);
    let (mut fel, mut fha) = limb(sh.0, sh.1, p.fa, p.fa + p.fe, UPPER, FORE);
    let (mut bel, mut bha) = limb(sh.0, sh.1, p.ba, p.ba + p.be, UPPER, FORE);
    let spread = 1.0 - f.abs().min(1.0);
    if spread > 0.01 {
        let s = spread * h;
        fkn.0 += 0.05 * s;
        ffo.0 += 0.08 * s;
        bkn.0 -= 0.05 * s;
        bfo.0 -= 0.08 * s;
        fel.0 += 0.09 * s;
        fha.0 += 0.14 * s;
        bel.0 -= 0.09 * s;
        bha.0 -= 0.14 * s;
    }
    [(0.0, 0.0), neck, sh, head, fkn, ffo, bkn, bfo, fel, fha, bel, bha]
}

pub fn mix(a: &Pose, b: &Pose, u: f32) -> Pose {
    let (x, y) = (a.arr(), b.arr());
    let mut o = [0.0; 10];
    for i in 0..10 {
        o[i] = x[i] + (y[i] - x[i]) * u;
    }
    Pose::from_arr(o)
}

/// The base pose with defaults, like the Python `_p()`.
#[derive(Clone, Copy)]
pub struct B {
    pub torso: f32,
    pub head: f32,
    pub ft: f32,
    pub fk: f32,
    pub bt: f32,
    pub bk: f32,
    pub fa: f32,
    pub fe: f32,
    pub ba: f32,
    pub be: f32,
}

pub const D: B = B { torso: 0.0, head: 0.0, ft: 0.07, fk: 0.05, bt: -0.07, bk: 0.05, fa: 0.10, fe: 0.14, ba: -0.12, be: 0.16 };

impl B {
    pub fn p(self) -> Pose {
        Pose { torso: self.torso, head: self.head, ft: self.ft, fk: self.fk, bt: self.bt, bk: self.bk, fa: self.fa, fe: self.fe, ba: self.ba, be: self.be }
    }
}

fn s(x: f32) -> f32 {
    x.sin()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Relaxed,
    Hips,
    Hip,
}

// --- standing around ---------------------------------------------------------
pub fn stand(t: f32, style: Style) -> Pose {
    let b = s(t * 1.7) * 0.012;
    let mut p = B { torso: 0.03 + b, head: -0.03 - b * 0.5, ft: 0.12, fk: 0.10, bt: -0.11, bk: 0.08, fa: 0.08 + b, fe: 0.16, ba: -0.14 - b, be: 0.22 }.p();
    match style {
        Style::Hips => {
            p.fa = -0.5;
            p.fe = 1.9;
            p.ba = 0.6;
            p.be = -1.9;
            p.torso = -0.02 + b;
        }
        Style::Hip => {
            p.fa = -0.5;
            p.fe = 1.9;
        }
        Style::Relaxed => {}
    }
    p
}

pub fn stand0(t: f32) -> Pose {
    stand(t, Style::Relaxed)
}

pub fn walk(ph: f32, run: bool, stride: f32) -> Pose {
    let a = (if run { 0.78 } else { 0.40 }) * stride;
    let ka = if run { 1.5 } else { 0.68 };
    let arm = if run { 0.95 } else { 0.52 };
    let el = if run { 1.5 } else { 0.15 };
    let lean = if run { 0.6 } else { 0.06 };
    let (s1, c1) = (ph.sin(), ph.cos());
    let give = 0.36 * s1.max(0.0) * (-c1).max(0.0);
    let give_b = 0.36 * (-s1).max(0.0) * c1.max(0.0);
    let bob = (2.0 * ph).sin();
    Pose {
        torso: lean + 0.03 * s1.abs() + 0.02 * bob,
        head: -lean * 0.7 - 0.04 * bob,
        ft: a * s1,
        fk: 0.06 + ka * c1.max(0.0) + give,
        bt: -a * s1,
        bk: 0.06 + ka * (-c1).max(0.0) + give_b,
        fa: 0.08 - arm * s1,
        fe: el + 0.3 * (-s1).max(0.0),
        ba: 0.08 + arm * s1,
        be: el + 0.3 * s1.max(0.0),
    }
}

pub fn crouch(d: f32) -> Pose {
    B { torso: 0.35 * d, head: -0.3 * d, ft: 0.95 * d, fk: 1.7 * d, bt: 0.5 * d, bk: 1.5 * d, fa: 0.55 * d, fe: 0.4, ba: -0.4 * d, be: 0.5 }.p()
}

pub fn hero_land() -> Pose {
    B { torso: 0.95, head: -0.7, ft: 1.45, fk: 1.75, bt: 0.05, bk: 1.75, fa: 0.15, fe: 0.0, ba: -1.6, be: 0.2 }.p()
}

pub fn wave(t: f32) -> Pose {
    B { torso: -0.03, head: 0.1, fa: 2.65, fe: 0.45 + 0.45 * s(t * 11.0), ba: -0.1, be: 0.15, ..D }.p()
}

pub fn stretch(t: f32) -> Pose {
    let w = s(t * 2.0) * 0.06;
    B { torso: -0.14 + w, head: 0.3, fa: 3.0, fe: 0.1, ba: 3.05, be: 0.1, ft: 0.05, bt: -0.05, ..D }.p()
}

pub fn scratch(t: f32) -> Pose {
    B { torso: 0.0, head: 0.15, fa: 2.35, fe: 2.05 + 0.3 * s(t * 15.0), ba: -0.1, be: 0.2, ..D }.p()
}

pub fn curious(t: f32) -> Pose {
    B { torso: 0.08, head: 0.2 + 0.05 * s(t * 1.7), fa: 1.0, fe: 2.3, ba: -0.15, be: 0.3, ..D }.p()
}

pub fn shrug(_t: f32) -> Pose {
    B { torso: -0.02, head: 0.15, fa: 0.9, fe: 1.6, ba: -0.9, be: 1.6, ..D }.p()
}

pub fn look_down(_t: f32) -> Pose {
    B { torso: 0.25, head: 0.4, fa: 0.3, fe: 0.3, ba: -0.2, be: 0.3, ..D }.p()
}

pub fn dance(t: f32) -> Pose {
    let b = s(t * 8.0);
    let w = s(t * 4.0);
    B {
        torso: 0.12 * b,
        head: -0.15 * b,
        ft: 0.25 + 0.35 * b.max(0.0),
        fk: 0.2 + 0.9 * b.max(0.0),
        bt: -0.2 + 0.35 * (-b).max(0.0),
        bk: 0.2 + 0.9 * (-b).max(0.0),
        fa: 0.4 + 2.3 * (0.5 + 0.5 * w),
        fe: 0.6,
        ba: 0.4 + 2.3 * (0.5 - 0.5 * w),
        be: 0.6,
    }
    .p()
}

pub fn pushup(t: f32) -> Pose {
    let u = 0.5 + 0.5 * s(t * 4.5);
    let up = B { torso: 1.10, head: -0.5, ft: -1.10, fk: 0.0, bt: -1.10, bk: 0.0, fa: 0.0, fe: 0.0, ba: 0.05, be: 0.0 }.p();
    let dn = B { torso: 1.22, head: -0.55, ft: -1.22, fk: 0.0, bt: -1.22, bk: 0.0, fa: -0.9, fe: 0.9, ba: -0.85, be: 0.85 }.p();
    mix(&up, &dn, u)
}

pub fn sit(t: f32) -> Pose {
    B { torso: -0.08 + 0.012 * s(t * 2.0), head: 0.05, ft: 2.2, fk: 1.26, bt: 2.0, bk: 1.1, fa: 0.95, fe: 0.6, ba: 0.8, be: 0.7 }.p()
}

pub fn sit_edge(t: f32) -> Pose {
    let w = s(t * 3.0);
    B { torso: -0.06, head: 0.12, ft: 1.5, fk: 1.45 + 0.35 * w, bt: 1.4, bk: 1.35 - 0.35 * w, fa: -0.55, fe: 0.15, ba: -0.7, be: 0.1 }.p()
}

pub fn lie_back(t: f32) -> Pose {
    let b = s(t * 1.6) * 0.03;
    B { torso: -1.45, head: -0.15, ft: 1.45, fk: 0.15 + b, bt: 1.25, bk: 0.45, fa: -2.2, fe: 0.3, ba: -1.6, be: 0.2 }.p()
}

pub fn sleep(t: f32) -> Pose {
    let b = s(t * 1.3) * 0.04;
    B { torso: -1.47 + b * 0.3, head: -0.25, ft: 1.6, fk: 0.9, bt: 1.35, bk: 1.1, fa: -0.6 + b, fe: 1.9, ba: -1.2, be: 1.2 }.p()
}

pub fn shake_off(t: f32) -> Pose {
    let w = s(t * 18.0) * 0.25;
    B { torso: 0.15, head: 0.1, fa: 0.6 + w, fe: 1.0, ba: 0.4 - w, be: 1.0, ..D }.p()
}

pub fn victory(t: f32) -> Pose {
    let b = s(t * 7.0).abs();
    B { torso: -0.08, head: 0.25, fa: 2.85 - 0.2 * b, fe: 0.15, ba: 2.7 - 0.2 * b, be: 0.2, ft: 0.05 + 0.15 * b, fk: 0.05 + 0.3 * b, bt: -0.05 + 0.1 * b, bk: 0.05 + 0.3 * b }.p()
}

pub fn duck(_t: f32) -> Pose {
    B { torso: 0.6, head: 0.2, ft: 1.1, fk: 2.0, bt: 0.6, bk: 1.9, fa: 2.3, fe: 1.9, ba: 2.5, be: 1.8 }.p()
}

// --- airborne ----------------------------------------------------------------
pub fn air_up() -> Pose {
    B { torso: 0.12, head: 0.05, ft: 0.85, fk: 1.3, bt: 0.25, bk: 0.9, fa: 2.5, fe: 0.3, ba: 2.2, be: 0.5 }.p()
}

pub fn air_down(t: f32) -> Pose {
    let w = s(t * 9.0);
    B { torso: 0.05, head: -0.1, ft: 0.35 + 0.1 * w, fk: 0.5, bt: -0.15 - 0.1 * w, bk: 0.4, fa: 1.7 + 0.25 * w, fe: 0.3, ba: 1.4 - 0.25 * w, be: 0.4 }.p()
}

pub fn flail(t: f32) -> Pose {
    let (a, b) = (s(t * 17.0), s(t * 13.0 + 1.0));
    B {
        torso: -0.1 + 0.08 * a,
        head: 0.15,
        ft: 0.6 + 0.5 * a,
        fk: 0.6 + 0.3 * b,
        bt: -0.3 - 0.5 * a,
        bk: 0.8 - 0.3 * b,
        fa: 2.4 + 0.7 * a,
        fe: 0.4 + 0.4 * b,
        ba: 1.9 - 0.7 * b,
        be: 0.6 + 0.3 * a,
    }
    .p()
}

pub fn tuck() -> Pose {
    B { torso: 0.5, head: -0.3, ft: 1.9, fk: 2.3, bt: 1.7, bk: 2.2, fa: 1.2, fe: 1.4, ba: 1.0, be: 1.5 }.p()
}

pub fn dash_wind() -> Pose {
    B { torso: 0.75, head: -0.6, ft: 1.0, fk: 1.9, bt: -0.2, bk: 1.4, fa: -0.9, fe: 0.6, ba: -1.2, be: 0.5 }.p()
}

pub fn dash() -> Pose {
    B { torso: 1.05, head: -0.85, ft: -0.35, fk: 0.9, bt: -0.85, bk: 0.5, fa: -1.6, fe: 0.2, ba: -1.9, be: 0.15 }.p()
}

pub fn skid() -> Pose {
    B { torso: -0.35, head: 0.2, ft: 0.95, fk: 0.1, bt: -0.1, bk: 0.9, fa: 1.3, fe: 0.4, ba: -0.6, be: 0.6 }.p()
}

pub fn drag_walk(ph: f32) -> Pose {
    let mut q = walk(ph, false, 1.0);
    q.torso = 0.38;
    q.head = -0.25;
    q.fa = -1.05;
    q.fe = 0.1;
    q
}

pub fn hold_up(t: f32) -> Pose {
    B { torso: -0.05, head: 0.3, ft: 0.3 + 0.2 * s(t * 9.0), fk: 0.6, bt: -0.2 - 0.2 * s(t * 9.0), bk: 0.7, fa: 2.95, fe: 0.05, ba: 0.8 + 0.4 * s(t * 7.0), be: 0.6 }.p()
}

pub fn toss() -> Pose {
    B { torso: -0.25, head: 0.3, ft: 0.3, fk: 0.2, bt: -0.4, bk: 0.3, fa: 2.5, fe: 0.0, ba: -0.6, be: 0.4 }.p()
}

pub fn climb(ph: f32) -> Pose {
    let w = ph.sin();
    B { torso: 0.08, head: -0.25, ft: 0.9 + 0.5 * w, fk: 1.6 + 0.4 * w, bt: 0.9 - 0.5 * w, bk: 1.6 - 0.4 * w, fa: 2.75 + 0.3 * w, fe: 0.25 - 0.2 * w, ba: 2.75 - 0.3 * w, be: 0.25 + 0.2 * w }.p()
}

pub fn ground_pound() -> Pose {
    B { torso: 0.0, head: 0.25, ft: 0.1, fk: 0.0, bt: -0.12, bk: 0.05, fa: 2.9, fe: 0.1, ba: 2.75, be: 0.15 }.p()
}

pub fn kneel_type(t: f32) -> Pose {
    let (a, b) = (s(t * 24.0), s(t * 24.0 + 2.1));
    B { torso: 0.85, head: -0.2, ft: 1.55, fk: 2.25, bt: 0.55, bk: 2.35, fa: 0.25 + 0.25 * a.max(0.0), fe: 0.5 - 0.3 * a, ba: 0.15 + 0.25 * b.max(0.0), be: 0.5 - 0.3 * b }.p()
}

pub fn read_back(_t: f32) -> Pose {
    B { torso: 0.6, head: 0.1, ft: 1.55, fk: 2.25, bt: 0.55, bk: 2.35, fa: 1.0, fe: 2.2, ba: 0.2, be: 0.4 }.p()
}

pub fn balance(t: f32) -> Pose {
    let a = s(t * 14.0);
    B { torso: 0.1 * a, head: -0.1 * a, ft: 0.2, fk: 0.25, bt: -0.2, bk: 0.25, fa: 1.6 + 1.2 * a, fe: 0.3, ba: 1.6 - 1.2 * a, be: 0.3 }.p()
}

/// Limp pose while held by the cursor. grip is the joint being held.
pub fn dangle(grip: usize, t: f32, kick: f32) -> Pose {
    let (k1, k2) = (s(t * 9.0) * kick, s(t * 7.0 + 2.0) * kick);
    let sway = s(t * 3.0) * 0.08;
    if grip == FFOOT || grip == BFOOT {
        let held = (0.0, 0.0);
        let free = (-0.6 + 0.4 * k1, 0.9 + 0.3 * k2);
        let (l0, l1) = if grip == FFOOT { (held, free) } else { (free, held) };
        return B { torso: 0.1 * k2, head: 0.25, ft: l0.0, fk: l0.1, bt: l1.0, bk: l1.1, fa: PI - 0.25 + 0.5 * k1, fe: 0.2, ba: -PI + 0.3 + 0.5 * k2, be: 0.2 }.p();
    }
    let mut p = B {
        torso: 0.05 * k1,
        head: 0.3,
        ft: 0.15 + 0.45 * k1,
        fk: 0.25 + 0.5 * k1.max(0.0),
        bt: -0.1 + 0.45 * k2,
        bk: 0.25 + 0.5 * k2.max(0.0),
        fa: 0.15 + sway + 0.6 * k2,
        fe: 0.15 + 0.4 * k1.abs(),
        ba: -0.1 - sway + 0.6 * k1,
        be: 0.2,
    }
    .p();
    if grip == FHAND {
        p.fa = PI;
        p.fe = 0.0;
        p.head = 0.15;
    } else if grip == BHAND {
        p.ba = PI;
        p.be = 0.0;
        p.head = 0.15;
    }
    p
}

// --- fighting ------------------------------------------------------------------
pub fn stance(t: f32) -> Pose {
    let b = s(t * 7.0) * 0.06;
    B { torso: 0.18, head: -0.12, ft: 0.42 + b, fk: 0.45 + 2.0 * b, bt: -0.42 + b, bk: 0.38 + 2.0 * b, fa: 1.25, fe: 1.95, ba: 0.95, be: 2.15 }.p()
}

pub fn shuffle(ph: f32, t: f32) -> Pose {
    let mut p = stance(t);
    let (w, c) = (ph.sin(), ph.cos());
    p.ft = 0.42 + 0.22 * w;
    p.bt = -0.42 + 0.22 * w;
    p.fk = 0.45 + 0.55 * c.max(0.0);
    p.bk = 0.38 + 0.55 * (-c).max(0.0);
    p.torso += 0.03 * (2.0 * ph).sin();
    p
}

pub fn guard_run(ph: f32) -> Pose {
    let mut p = walk(ph, true, 1.0);
    p.fa = 1.1 - 0.25 * ph.sin();
    p.fe = 2.0;
    p.ba = 0.9 + 0.25 * ph.sin();
    p.be = 2.15;
    p
}

pub fn block(_t: f32) -> Pose {
    B { torso: 0.0, head: -0.25, ft: 0.35, fk: 0.4, bt: -0.45, bk: 0.35, fa: 1.0, fe: 2.5, ba: 1.15, be: 2.4 }.p()
}

pub fn hit() -> Pose {
    B { torso: -0.5, head: -0.45, ft: 0.3, fk: 0.3, bt: -0.5, bk: 0.2, fa: -0.6, fe: 0.6, ba: -1.1, be: 0.5 }.p()
}

pub fn jab_wind(t: f32) -> Pose {
    let mut p = stance(t);
    p.fa = 1.0;
    p.fe = 2.3;
    p.torso = 0.12;
    p
}

pub fn jab(t: f32) -> Pose {
    let mut p = stance(t);
    p.fa = 1.57;
    p.fe = 0.05;
    p.torso = 0.32;
    p
}

pub fn cross_wind(t: f32) -> Pose {
    let mut p = stance(t);
    p.ba = 0.7;
    p.be = 2.3;
    p.torso = 0.05;
    p
}

pub fn cross(t: f32) -> Pose {
    let mut p = stance(t);
    p.ba = 1.6;
    p.be = 0.0;
    p.fa = 1.1;
    p.fe = 2.1;
    p.torso = 0.45;
    p
}

pub fn kick_wind(_t: f32) -> Pose {
    B { torso: 0.0, head: -0.1, ft: 1.5, fk: 1.9, bt: -0.15, bk: 0.15, fa: 0.9, fe: 1.6, ba: -0.6, be: 1.0 }.p()
}

pub fn kick(_t: f32) -> Pose {
    B { torso: -0.25, head: -0.05, ft: 1.62, fk: 0.05, bt: -0.2, bk: 0.1, fa: 0.6, fe: 1.2, ba: -0.8, be: 0.8 }.p()
}

pub fn upper_wind(_t: f32) -> Pose {
    B { torso: 0.45, head: -0.4, ft: 0.8, fk: 1.3, bt: 0.0, bk: 1.0, fa: 1.2, fe: 1.9, ba: 0.2, be: 1.9 }.p()
}

pub fn uppercut(_t: f32) -> Pose {
    B { torso: -0.1, head: 0.1, ft: 0.1, fk: 0.05, bt: -0.3, bk: 0.1, fa: 1.0, fe: 2.0, ba: 2.75, be: 0.4 }.p()
}

pub fn flying_kick() -> Pose {
    B { torso: -0.35, head: 0.0, ft: 1.55, fk: 0.05, bt: 0.3, bk: 1.9, fa: 0.4, fe: 1.4, ba: -1.2, be: 0.5 }.p()
}

pub fn air_punch() -> Pose {
    B { torso: 0.0, head: 0.2, ft: 0.4, fk: 0.9, bt: -0.2, bk: 0.6, fa: 2.6, fe: 0.0, ba: 0.6, be: 1.4 }.p()
}

// --- building and playing ----------------------------------------------------
pub fn hammer(aim: f32, lift: f32, t: f32) -> Pose {
    let b = s(t * 1.3) * 0.02;
    B { torso: 0.14 + 0.06 * lift + b, head: -0.12 + 0.05 * lift, ft: 0.32, fk: 0.32, bt: -0.22, bk: 0.22, fa: aim + 1.05 * lift, fe: 0.15 + 0.75 * lift, ba: 0.55, be: 1.0 }.p()
}

pub fn sit_chair(t: f32, eat: bool) -> Pose {
    let mut p = B { torso: 0.08, head: 0.05, ft: 1.5, fk: 1.45, bt: 1.45, bk: 1.5, fa: 1.25, fe: 0.45, ba: 1.1, be: 0.5 }.p();
    if eat {
        let a = 0.5 + 0.5 * s(t * 6.0);
        p.fa = 0.9 + 0.6 * a;
        p.fe = 1.2 + 1.2 * a;
        p.head = 0.05 - 0.08 * a;
    }
    p
}

pub fn ride_slide(t: f32, ang: f32) -> Pose {
    let w = s(t * 8.0) * 0.08;
    B { torso: -0.25 - 0.5 * ang, head: 0.25, ft: 1.45, fk: 0.15, bt: 1.35, bk: 0.25, fa: 2.6 + w, fe: 0.2, ba: 2.4 - w, be: 0.3 }.p()
}

pub fn swing_ride(u: f32) -> Pose {
    let k = 0.5 + 0.5 * u;
    B { torso: 0.2 - 0.45 * k, head: 0.1 + 0.15 * k, ft: 1.25 + 0.3 * k, fk: 1.6 - 1.4 * k, bt: 1.2 + 0.3 * k, bk: 1.65 - 1.4 * k, fa: 2.75, fe: 0.2, ba: 2.7, be: 0.25 }.p()
}
