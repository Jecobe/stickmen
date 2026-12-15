//! Things the stick figures build on the floor and play in: a house, a lookout
//! tower, a slide and a swing (ported from structures.py).
//!
//! Pure logic, no drawing (that's render_struct.rs). A blueprint is a list of
//! build steps; each step has parts to draw, the spot the builder works from,
//! and maybe platforms or a ladder it adds when finished. Blueprint coordinates
//! are in units of H (figure size): x to the right, y up is negative, origin in
//! the middle of the base on the floor.
//!
//! The Python version read the figure size and floor from the world; here they
//! are cached in the structure (`h`, `base`) and refreshed by `step()` every
//! frame. Functions called from outside the frame (`make_plats`, drawing) take
//! them as parameters instead.
use std::collections::HashSet;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::modes::{GROUND, Mode};
use crate::util::*;
use crate::world::{FigId, Plat, World};

pub const KINDS: [&str; 4] = ["house", "tower", "slide", "swing"];
pub const NAMES: [(&str, &str); 4] = [("house", "House"), ("tower", "Lookout tower"), ("slide", "Slide"), ("swing", "Swing")];
pub const BUILD_LEVELS: [(&str, f32); 4] = [("Never", 0.0), ("Rarely", 0.12), ("Sometimes", 0.45), ("Often", 1.5)];
pub use crate::figure::g;

/// Display name of a kind ("tower" -> "Lookout tower").
pub fn name_of(kind: &str) -> &'static str {
    NAMES.iter().find(|(k, _)| *k == kind).map(|(_, n)| *n).unwrap_or("")
}

/// How keen figures are to start building at this level (0 = never).
pub fn build_weight(level: &str) -> f32 {
    BUILD_LEVELS.iter().find(|(n, _)| *n == level).map(|(_, w)| *w).unwrap_or(0.0)
}

fn kind_index(kind: &str) -> Option<usize> {
    KINDS.iter().position(|k| *k == kind)
}

// ------------------------------------------------------------------ blueprints
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PartKind {
    Line,
    Plank,
    Fill,
    Poly,
    Hatch,
    Ladder,
    Door,
    Window,
    Picture,
    Bed,
    Table,
    Chair,
    Flag,
    Bolt,
    Swing,
    Slide,
}

/// Something drawn: kind + geometry (H units) + the Python `extra` dict.
#[derive(Clone, Debug)]
pub struct Part {
    pub kind: PartKind,
    pub pts: Vec<P2>,
    /// fill alpha for Fill / Poly (Python extra["alpha"])
    pub alpha: Option<f32>,
    /// which wall a Door is in, -1 or 1
    pub side: i32,
    /// Window / Picture size (H units)
    pub size: f32,
    /// the chimney Poly (smokes while someone is inside)
    pub chimney: bool,
}

impl Part {
    fn new(kind: PartKind, pts: &[P2]) -> Part {
        Part { kind, pts: pts.to_vec(), alpha: None, side: 0, size: 0.0, chimney: false }
    }
    fn alpha(mut self, a: f32) -> Part {
        self.alpha = Some(a);
        self
    }
    fn side(mut self, s: i32) -> Part {
        self.side = s;
        self
    }
    fn size(mut self, s: f32) -> Part {
        self.size = s;
        self
    }
    fn chimney(mut self) -> Part {
        self.chimney = true;
        self
    }
}

fn l(a: P2, b: P2) -> Part {
    Part::new(PartKind::Line, &[a, b])
}

/// A platform a finished step adds: (key, x0, x1, y, jump, private, lreal, rreal).
#[derive(Clone, Copy, Debug)]
pub struct PlatSpec {
    pub key: &'static str,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub jump: bool,
    pub private: bool,
    pub lreal: bool,
    pub rreal: bool,
}

#[allow(clippy::too_many_arguments)]
const fn ps(key: &'static str, x0: f32, x1: f32, y: f32, jump: bool, private: bool, lreal: bool, rreal: bool) -> PlatSpec {
    PlatSpec { key, x0, x1, y, jump, private, lreal, rreal }
}

#[derive(Clone, Debug)]
pub struct Step {
    pub name: &'static str,
    pub parts: Vec<Part>,
    /// seconds of hammering by one figure
    pub work: f32,
    /// (x, level) where the builder works from; level = "floor" or a plat key
    pub at: (f32, &'static str),
    pub plats: Vec<PlatSpec>,
    /// (key of the platform it leads to, x, y_top)
    pub ladder: Option<(&'static str, f32, f32)>,
}

fn st(name: &'static str, parts: Vec<Part>, work: f32, at: (f32, &'static str)) -> Step {
    Step { name, parts, work, at, plats: Vec::new(), ladder: None }
}

impl Step {
    fn plats(mut self, p: &[PlatSpec]) -> Step {
        self.plats = p.to_vec();
        self
    }
    fn ladder(mut self, key: &'static str, x: f32, y: f32) -> Step {
        self.ladder = Some((key, x, y));
        self
    }
}

/// The slide's surface (H units) for x in [-0.7, 2.0].
pub fn slide_y(x: f32) -> f32 {
    let u = ((x + 0.7) / 2.45).clamp(0.0, 1.0);
    -1.8 + 1.6 * u * u * (3.0 - 2.0 * u)
}

pub const SLIDE_X: (f32, f32) = (-0.7, 2.05);
pub const SWING_PIVOT: P2 = (0.0, -2.05);
pub const SWING_LEN: f32 = 1.45;

fn house() -> Vec<Step> {
    use PartKind::*;
    vec![
        st("floor", vec![l((-1.3, 0.0), (1.3, 0.0))], 1.5, (-0.6, "floor")),
        st("left wall", vec![l((-1.3, 0.0), (-1.3, -1.4))], 2.5, (-0.95, "floor")),
        st("right wall", vec![l((1.3, 0.0), (1.3, -1.4))], 2.5, (0.95, "floor")),
        st("back wall", vec![Part::new(Fill, &[(-1.3, 0.0), (-1.3, -1.4), (1.3, -1.4), (1.3, 0.0)]).alpha(34.0)], 2.0, (0.0, "floor")),
        st("ceiling", vec![l((-1.3, -1.4), (1.3, -1.4))], 2.5, (0.0, "floor"))
            .plats(&[ps("attic", -0.8, 0.8, -1.4, false, true, false, false)]),
        st("ladder", vec![Part::new(Ladder, &[(0.2, 0.0), (0.2, -1.4)])], 2.0, (0.5, "floor")).ladder("attic", 0.2, -1.4),
        st(
            "roof",
            vec![
                Part::new(Poly, &[(-1.55, -1.35), (-0.4, -2.6), (0.4, -2.6), (1.55, -1.35)]).alpha(150.0),
                Part::new(Hatch, &[(-0.25, -2.6), (0.25, -2.6)]),
            ],
            4.0,
            (0.0, "attic"),
        )
        .plats(&[ps("ridge", -0.4, 0.4, -2.6, true, false, false, false)]),
        st("doors", vec![Part::new(Door, &[(-1.3, 0.0)]).side(-1), Part::new(Door, &[(1.3, 0.0)]).side(1)], 1.5, (-0.9, "floor")),
        st("window", vec![Part::new(Window, &[(-0.75, -0.95)]).size(0.42), Part::new(Picture, &[(0.8, -1.0)]).size(0.26)], 1.5, (-0.4, "floor")),
        st("bed", vec![Part::new(Bed, &[(-1.2, -0.3), (-0.4, 0.0)])], 2.0, (-0.1, "floor"))
            .plats(&[ps("bed", -1.2, -0.4, -0.3, false, true, false, false)]),
        st("table", vec![Part::new(Table, &[(0.6, -0.42), (1.15, 0.0)]), Part::new(Chair, &[(0.3, -0.3)])], 2.0, (0.0, "floor"))
            .plats(&[ps("chair", 0.2, 0.42, -0.3, false, true, false, false)]),
        st(
            "chimney",
            vec![Part::new(Poly, &[(0.75, -2.22), (0.75, -2.75), (1.05, -2.75), (1.05, -1.89)]).alpha(170.0).chimney()],
            1.0,
            (0.3, "attic"),
        ),
    ]
}

fn tower() -> Vec<Step> {
    use PartKind::*;
    vec![
        st("posts", vec![l((-0.6, 0.0), (-0.6, -2.9)), l((0.6, 0.0), (0.6, -2.9))], 4.0, (0.0, "floor")),
        st("braces", vec![l((-0.6, 0.0), (0.6, -1.45)), l((0.6, 0.0), (-0.6, -1.45))], 2.0, (0.0, "floor")),
        st("deck", vec![Part::new(Plank, &[(-0.8, -1.45), (0.8, -1.45)])], 2.5, (0.0, "floor"))
            .plats(&[ps("deck", -0.8, 0.8, -1.45, true, false, true, true)]),
        st("ladder", vec![Part::new(Ladder, &[(0.95, 0.0), (0.95, -2.9)])], 3.0, (1.25, "floor")).ladder("top", 0.95, -2.9),
        st("upper braces", vec![l((-0.6, -1.45), (0.6, -2.9)), l((0.6, -1.45), (-0.6, -2.9))], 2.0, (0.0, "deck")),
        st("top", vec![Part::new(Plank, &[(-0.85, -2.9), (0.85, -2.9)])], 2.5, (-0.2, "deck"))
            .plats(&[ps("top", -0.85, 0.85, -2.9, true, false, true, true)]),
        st("flag", vec![l((-0.7, -2.9), (-0.7, -3.85)), Part::new(Flag, &[(-0.7, -3.85)])], 1.5, (0.0, "top")),
    ]
}

fn slide() -> Vec<Step> {
    use PartKind::*;
    let xs: Vec<P2> = (0..25)
        .map(|i| {
            let x = SLIDE_X.0 + (SLIDE_X.1 - SLIDE_X.0) * i as f32 / 24.0;
            (x, slide_y(x))
        })
        .collect();
    vec![
        st("ladder", vec![Part::new(Ladder, &[(-1.25, 0.0), (-1.25, -1.8)])], 2.5, (-1.6, "floor")).ladder("slidetop", -1.25, -1.8),
        st("platform", vec![Part::new(Plank, &[(-1.4, -1.8), (-0.7, -1.8)]), l((-0.72, 0.0), (-0.72, -1.8))], 2.0, (-0.95, "floor"))
            .plats(&[ps("slidetop", -1.4, -0.7, -1.8, false, false, false, false)]),
        st("slide", vec![Part::new(Slide, &xs)], 3.5, (0.6, "floor")),
        st(
            "legs",
            vec![
                l((0.35, 0.0), (0.35, slide_y(0.35))),
                l((1.3, 0.0), (1.3, slide_y(1.3))),
                l((-1.4, -1.8), (-1.4, -2.15)),
                l((-1.4, -2.15), (-0.75, -2.15)),
            ],
            1.5,
            (0.9, "floor"),
        ),
    ]
}

fn swing() -> Vec<Step> {
    use PartKind::*;
    let p = SWING_PIVOT;
    vec![
        st("legs", vec![l((-0.9, 0.0), p), l((0.9, 0.0), p)], 3.0, (0.0, "floor")),
        st("brace", vec![l((-0.55, -0.8), (0.55, -0.8)), Part::new(Bolt, &[p])], 1.0, (0.0, "floor")),
        st("swing", vec![Part::new(Swing, &[p])], 2.0, (0.7, "floor")),
    ]
}

static BLUEPRINTS: LazyLock<[Vec<Step>; 4]> = LazyLock::new(|| [house(), tower(), slide(), swing()]);

/// Extra room each kind needs beyond its drawing (doors swinging open, the swing's arc).
static EXTENT: LazyLock<[(f32, f32); 4]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let xs = BLUEPRINTS[i].iter().flat_map(|s| s.parts.iter()).flat_map(|p| p.pts.iter()).map(|p| p.0);
        let (mut x0, mut x1) = xs.fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
        if KINDS[i] == "house" {
            x0 -= 0.6;
            x1 += 0.6;
        }
        if KINDS[i] == "swing" {
            (x0, x1) = (-1.6, 1.6);
        }
        (x0, x1)
    })
});

pub fn blueprint(kind: &str) -> &'static [Step] {
    &BLUEPRINTS[kind_index(kind).unwrap_or(0)]
}

/// (x0, x1) in H units, before flipping.
pub fn extent_of(kind: &str) -> (f32, f32) {
    EXTENT[kind_index(kind).unwrap_or(0)]
}

// ------------------------------------------------------------------ structure
#[derive(Clone, Copy, Debug)]
pub struct Debris {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub a: f32,
    pub va: f32,
    /// half length
    pub hl: f32,
    pub t: f32,
}

/// Blueprint units -> world px for one building at a given figure size / floor.
#[derive(Clone, Copy, Debug)]
pub struct Geo {
    pub x: f32,
    pub flip: f32,
    pub h: f32,
    pub base: f32,
}

impl Geo {
    #[inline]
    pub fn wx(&self, x: f32) -> f32 {
        self.x + x * self.flip * self.h
    }
    #[inline]
    pub fn wy(&self, y: f32) -> f32 {
        self.base + y * self.h
    }
    #[inline]
    pub fn w(&self, p: P2) -> P2 {
        (self.wx(p.0), self.wy(p.1))
    }
}

static IDS: AtomicU64 = AtomicU64::new(0);

pub struct Structure {
    pub id: String,
    pub kind: &'static str,
    pub x: f32,
    pub color: String,
    /// 1.0 or -1.0 (mirrored)
    pub flip: f32,
    pub steps: &'static [Step],
    /// steps finished
    pub cur: usize,
    /// work done on the current step
    pub prog: f32,
    pub alive: bool,
    /// changes whenever the drawing would change
    pub version: u64,
    pub t: f32,
    /// how far each door is open, 0..1: [left (-1), right (+1)]
    pub doors: [f32; 2],
    /// swing angle (rad, + = toward +x)
    pub swing_a: f32,
    pub swing_v: f32,
    /// figure on the swing / slide
    pub rider: Option<FigId>,
    /// figures playing inside the house
    pub occupants: HashSet<FigId>,
    pub builders: HashSet<FigId>,
    pub debris: Option<Vec<Debris>>,
    pub debris_t: f32,
    flag_t: f32,
    smoke: bool,
    /// figure size and floor y as of the last step()
    pub h: f32,
    pub base: f32,
}

impl Structure {
    /// None for an unknown kind.
    #[allow(clippy::too_many_arguments)]
    pub fn new(kind: &str, x: f32, color: &str, flip: f32, cur: usize, prog: f32, h: f32, floor_y: f32) -> Option<Structure> {
        let i = kind_index(kind)?;
        let n = IDS.fetch_add(1, Ordering::Relaxed) + 1;
        let steps: &'static [Step] = &BLUEPRINTS[i];
        Some(Structure {
            id: format!("b{n}"),
            kind: KINDS[i],
            x,
            color: color.to_string(),
            flip: if flip >= 0.0 { 1.0 } else { -1.0 },
            steps,
            cur: cur.min(steps.len()),
            prog,
            alive: true,
            version: 0,
            t: 0.0,
            doors: [0.0, 0.0],
            swing_a: 0.0,
            swing_v: 0.0,
            rider: None,
            occupants: HashSet::new(),
            builders: HashSet::new(),
            debris: None,
            debris_t: 0.0,
            flag_t: 0.0,
            smoke: false,
            h,
            base: floor_y,
        })
    }

    // --- geometry ----------------------------------------------------------
    pub fn geo(&self) -> Geo {
        Geo { x: self.x, flip: self.flip, h: self.h, base: self.base }
    }

    pub fn geo_at(&self, h: f32, floor_y: f32) -> Geo {
        Geo { x: self.x, flip: self.flip, h, base: floor_y }
    }

    pub fn done(&self) -> bool {
        self.cur >= self.steps.len()
    }

    pub fn name(&self) -> &'static str {
        name_of(self.kind)
    }

    pub fn wx(&self, x: f32) -> f32 {
        self.geo().wx(x)
    }

    pub fn wy(&self, y: f32) -> f32 {
        self.geo().wy(y)
    }

    pub fn w(&self, p: P2) -> P2 {
        self.geo().w(p)
    }

    pub fn extent(&self) -> (f32, f32) {
        self.extent_at(self.h)
    }

    pub fn extent_at(&self, h: f32) -> (f32, f32) {
        let (a, b) = extent_of(self.kind);
        let g = self.geo_at(h, self.base);
        let (x0, x1) = (g.wx(a), g.wx(b));
        (x0.min(x1), x0.max(x1))
    }

    pub fn pid(&self, key: &str) -> String {
        format!("{}:{}", self.id, key)
    }

    pub fn plat_specs(&self) -> impl Iterator<Item = &'static PlatSpec> + use<> {
        let steps: &'static [Step] = self.steps;
        steps[..self.cur].iter().flat_map(|s| s.plats.iter())
    }

    pub fn make_plats(&self, floor_y: f32, h: f32) -> Vec<Plat> {
        let mut out = Vec::new();
        if !self.alive {
            return out;
        }
        let g = self.geo_at(h, floor_y);
        for sp in self.plat_specs() {
            let (a, b) = (g.wx(sp.x0), g.wx(sp.x1));
            out.push(Plat {
                pid: self.pid(sp.key),
                y: g.wy(sp.y),
                x0: a.min(b),
                x1: a.max(b),
                lreal: sp.lreal,
                rreal: sp.rreal,
                jump: sp.jump,
                private: if sp.private { Some(self.id.clone()) } else { None },
                sid: Some(self.id.clone()),
            });
        }
        out
    }

    /// (x, y_top) of a finished ladder leading to platform `key`.
    pub fn ladder(&self, key: &str) -> Option<(f32, f32)> {
        self.steps[..self.cur]
            .iter()
            .find_map(|s| s.ladder.filter(|l| l.0 == key))
            .map(|(_, x, y)| (self.wx(x), self.wy(y)))
    }

    pub fn has(&self, step_name: &str) -> bool {
        self.steps[..self.cur].iter().any(|s| s.name == step_name)
    }

    pub fn plat_y(&self, key: &str) -> Option<f32> {
        self.plat_specs().find(|p| p.key == key).map(|p| self.wy(p.y))
    }

    pub fn door_x(&self, side: f32) -> f32 {
        self.wx(1.3 * side)
    }

    pub fn seat_pos(&self) -> P2 {
        let (px, py) = SWING_PIVOT;
        let a = self.swing_a;
        let l = SWING_LEN * self.h;
        (self.wx(px) + a.sin() * l, self.wy(py) + a.cos() * l)
    }

    // --- building ----------------------------------------------------------
    /// Where the part being built is growing right now (world px).
    pub fn tip(&self) -> P2 {
        if self.done() {
            return (self.x, self.base);
        }
        let st = &self.steps[self.cur];
        let u = (self.prog / st.work).min(1.0);
        let part = &st.parts[0];
        let pts = &part.pts;
        use PartKind::*;
        let p = match part.kind {
            Line | Plank | Slide | Ladder if pts.len() >= 2 => along(pts, u),
            Poly | Fill => {
                let mut q = pts.clone();
                q.push(pts[0]);
                along(&q, u)
            }
            k => {
                let (x, mut y) = pts[0];
                if k == Swing {
                    y += SWING_LEN * u;
                }
                (x, y)
            }
        };
        self.w(p)
    }

    /// Hammer away for dt seconds. Returns Some(rebuild) when it finished a
    /// step; then the caller sets `w.structures_dirty = true`, and calls
    /// `w.rebuild()` if rebuild is true (the step added platforms or a ladder).
    /// `add_work_in` does all of that.
    pub fn add_work(&mut self, dt: f32) -> Option<bool> {
        if self.done() || !self.alive {
            return None;
        }
        self.prog += dt;
        self.version += 1;
        let st = &self.steps[self.cur];
        if self.prog >= st.work {
            self.cur += 1;
            self.prog = 0.0;
            return Some(!st.plats.is_empty() || st.ladder.is_some());
        }
        None
    }

    pub fn fraction(&self) -> f32 {
        let total: f32 = self.steps.iter().map(|s| s.work).sum();
        let done: f32 = self.steps[..self.cur].iter().map(|s| s.work).sum::<f32>() + if self.done() { 0.0 } else { self.prog };
        done / total
    }

    // --- per frame -----------------------------------------------------------
    /// figs: (mode, standing on the floor, x) for every figure
    pub fn step(&mut self, dt: f32, figs: &[(Mode, bool, f32)], floor_y: f32, h: f32) {
        if h != self.h || floor_y != self.base {
            self.h = h;
            self.base = floor_y;
            self.version += 1;
        }
        self.t += dt;
        if self.debris.is_some() {
            self.step_debris(dt);
            self.version += 1;
            return;
        }
        let mut changed = false;
        if self.kind == "house" && self.has("doors") {
            for (i, side) in [(0usize, -1.0f32), (1, 1.0)] {
                let dx = self.door_x(side);
                let near = figs.iter().any(|&(m, fl, x)| m == GROUND && fl && (x - dx).abs() < 0.55 * h);
                let tgt = if near { 1.0 } else { 0.0 };
                let d = self.doors[i];
                let nd = d + (tgt - d) * (dt * if near { 14.0 } else { 6.0 }).min(1.0);
                if (nd - d).abs() > 0.002 {
                    self.doors[i] = nd;
                    changed = true;
                }
            }
            let smoke = !self.occupants.is_empty() && self.has("chimney");
            if smoke || smoke != self.smoke {
                changed = true; // smoke (and once more when it stops)
            }
            self.smoke = smoke;
        }
        if self.kind == "swing" && self.has("swing") {
            let l = SWING_LEN * h;
            // pendulum; the rider (if any) pumps it, see play.rs
            self.swing_v += -g() / l * self.swing_a.sin() * dt;
            self.swing_v *= 1.0 - (if self.rider.is_some() { 0.25 } else { 0.6 }) * dt;
            self.swing_a += self.swing_v * dt;
            if self.swing_v.abs() > 1e-3 || self.swing_a.abs() > 1e-3 {
                changed = true;
            }
        }
        if self.kind == "tower" && self.has("flag") {
            self.flag_t += dt;
            if self.flag_t > 1.0 / 15.0 {
                // the flag waves at 15 fps, enough
                self.flag_t = 0.0;
                changed = true;
            }
        }
        if changed {
            self.version += 1;
        }
    }

    // --- tearing down --------------------------------------------------------
    /// Fall to bits. Returns false if it already had. The caller then calls
    /// `w.rebuild()` and sets `w.structures_dirty` (`collapse_in` does).
    pub fn collapse(&mut self, floor_y: f32, h: f32) -> bool {
        if !self.alive {
            return false;
        }
        self.alive = false;
        self.h = h;
        self.base = floor_y;
        let mut deb = Vec::new();
        for st in &self.steps[..self.cur] {
            for part in &st.parts {
                for (p0, p1) in part_segments(part) {
                    let (a0, b0) = (self.w(p0), self.w(p1));
                    let (cx, cy) = ((a0.0 + b0.0) / 2.0, (a0.1 + b0.1) / 2.0);
                    let hl = hypot(b0.0 - a0.0, b0.1 - a0.1) / 2.0;
                    if hl < 1.0 {
                        continue;
                    }
                    let ang = (b0.1 - a0.1).atan2(b0.0 - a0.0);
                    let out = (cx - self.x) / h.max(1.0);
                    deb.push(Debris {
                        x: cx,
                        y: cy,
                        vx: out * uni(60.0, 160.0) + uni(-80.0, 80.0),
                        vy: uni(-380.0, -80.0),
                        a: ang,
                        va: uni(-6.0, 6.0),
                        hl,
                        t: 0.0,
                    });
                }
            }
        }
        self.debris = Some(deb);
        self.debris_t = 0.0;
        self.version += 1;
        true
    }

    fn step_debris(&mut self, dt: f32) {
        self.debris_t += dt;
        let fy = self.base;
        for d in self.debris.iter_mut().flatten() {
            d.t += dt;
            d.vy += g() * dt;
            d.x += d.vx * dt;
            d.y += d.vy * dt;
            d.a += d.va * dt;
            let low = d.y + d.a.sin().abs() * d.hl;
            if low > fy {
                d.y -= low - fy;
                d.vy *= -0.2;
                d.vx *= 0.6;
                d.va *= 0.5;
            }
        }
    }

    pub fn gone(&self) -> bool {
        self.debris.is_some() && self.debris_t > 1.8
    }

    /// Drawing box in world px (x0, y0, x1, y1).
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        self.bounds_at(self.h, self.base)
    }

    pub fn bounds_at(&self, h: f32, floor_y: f32) -> (f32, f32, f32, f32) {
        if let Some(deb) = &self.debris {
            if deb.is_empty() {
                return (self.x - 0.3 * h, floor_y - 0.3 * h, self.x + 0.3 * h, floor_y + 0.3 * h);
            }
            let m = deb.iter().map(|d| d.hl).fold(0.0, f32::max) + 0.3 * h;
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, floor_y);
            for d in deb {
                x0 = x0.min(d.x);
                x1 = x1.max(d.x);
                y0 = y0.min(d.y);
                y1 = y1.max(d.y);
            }
            return (x0 - m, y0 - m, x1 + m, y1 + m);
        }
        let (a, b) = self.extent_at(h);
        let ys = self.steps.iter().flat_map(|s| s.parts.iter()).flat_map(|p| p.pts.iter()).map(|p| p.1);
        let top = ys.fold(f32::MAX, f32::min) - if self.kind == "house" { 1.4 } else { 0.6 }; // smoke / flag
        (a - 0.3 * h, floor_y + top * h, b + 0.3 * h, floor_y + 0.3 * h)
    }

    // --- saving --------------------------------------------------------------
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "x": (self.x as f64 * 10.0).round() / 10.0,
            "color": self.color,
            "flip": self.flip as i32,
            "cur": self.cur,
            "prog": (self.prog as f64 * 100.0).round() / 100.0,
        })
    }

    /// One saved building (as written by to_json); None if it's not valid.
    /// The caller keeps x on screen (Python load_structures clamped it to
    /// left + 2H .. right - 2H). Figure size / floor are filled in by step().
    pub fn from_json(d: &Value) -> Option<Structure> {
        let kind = d.get("kind")?.as_str()?;
        kind_index(kind)?;
        let x = d.get("x")?.as_f64()? as f32;
        let color = d.get("color").and_then(|c| c.as_str()).unwrap_or("#ff8a1f");
        let flip = d.get("flip").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
        let cur = d.get("cur").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as usize;
        let prog = d.get("prog").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        Structure::new(kind, x, color, flip, cur, prog, 0.0, 0.0)
    }
}

// ------------------------------------------------------------ world helpers
/// Structure::add_work plus the world bookkeeping Python did inside it
/// (rebuild the platforms, mark the buildings for saving). True when it
/// finished a step.
pub fn add_work_in(w: &mut World, sid: &str, dt: f32) -> bool {
    let Some(r) = w.structure_mut(sid).and_then(|s| s.add_work(dt)) else { return false };
    if r {
        w.rebuild();
    }
    w.structures_dirty = true;
    true
}

/// Structure::collapse plus the world bookkeeping.
pub fn collapse_in(w: &mut World, sid: &str) -> bool {
    let (fy, h) = (w.floor.y, w.h);
    if !w.structure_mut(sid).map(|s| s.collapse(fy, h)).unwrap_or(false) {
        return false;
    }
    w.rebuild();
    w.structures_dirty = true;
    true
}

// ------------------------------------------------------------------ geometry
/// The point a fraction u along a polyline.
pub fn along(pts: &[P2], u: f32) -> P2 {
    let segs: Vec<(P2, P2, f32)> = pts.windows(2).map(|w| (w[0], w[1], hypot(w[1].0 - w[0].0, w[1].1 - w[0].1))).collect();
    let total: f32 = segs.iter().map(|s| s.2).sum();
    let total = if total == 0.0 { 1.0 } else { total };
    let mut d = u * total;
    for (a, b, l) in segs {
        if d <= l || l == 0.0 {
            let k = if l != 0.0 { d / l } else { 0.0 };
            return (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
        }
        d -= l;
    }
    *pts.last().unwrap_or(&(0.0, 0.0))
}

/// Line segments (H units) a part breaks into when it collapses (also the
/// dashed blueprint of unbuilt parts).
pub fn part_segments(part: &Part) -> Vec<(P2, P2)> {
    use PartKind::*;
    let p = &part.pts;
    match part.kind {
        Line | Plank | Slide => {
            let step = if part.kind == Slide { 4 } else { 1 };
            let mut idx: Vec<usize> = (0..p.len()).step_by(step).collect();
            if idx.last() != Some(&(p.len() - 1)) {
                idx.push(p.len() - 1);
            }
            idx.windows(2).map(|w| (p[w[0]], p[w[1]])).collect()
        }
        Poly => {
            let mut q = p.clone();
            q.push(p[0]);
            q.windows(2).map(|w| (w[0], w[1])).collect()
        }
        Fill => Vec::new(),
        Ladder => {
            let ((x, y0), (_, y1)) = (p[0], p[1]);
            let n = (((y1 - y0).abs() / 0.3) as usize).max(1);
            let mut segs = vec![((x - 0.12, y0), (x - 0.12, y1)), ((x + 0.12, y0), (x + 0.12, y1))];
            for i in 1..n {
                let y = y0 + (y1 - y0) * i as f32 / n as f32;
                segs.push(((x - 0.12, y), (x + 0.12, y)));
            }
            segs
        }
        Door => {
            let (x, y) = p[0];
            vec![((x, y), (x, y - 1.0))]
        }
        Window => {
            let ((x, y), s) = (p[0], part.size / 2.0);
            vec![
                ((x - s, y - s), (x + s, y - s)),
                ((x - s, y + s), (x + s, y + s)),
                ((x - s, y - s), (x - s, y + s)),
                ((x + s, y - s), (x + s, y + s)),
            ]
        }
        Bed => {
            let ((x0, y0), (x1, y1)) = (p[0], p[1]);
            vec![((x0, y0), (x1, y0)), ((x0, y0), (x0, y1)), ((x1, y0 + 0.1), (x1, y1))]
        }
        Table => {
            let ((x0, y0), (x1, y1)) = (p[0], p[1]);
            vec![((x0, y0), (x1, y0)), ((x0 + 0.08, y0), (x0 + 0.08, y1)), ((x1 - 0.08, y0), (x1 - 0.08, y1))]
        }
        Chair => {
            let (x, y) = p[0];
            vec![((x - 0.12, y), (x + 0.12, y)), ((x - 0.12, y), (x - 0.12, y - 0.35))]
        }
        Swing => {
            let (px, py) = p[0];
            vec![((px, py), (px, py + SWING_LEN)), ((px - 0.18, py + SWING_LEN), (px + 0.18, py + SWING_LEN))]
        }
        Flag => {
            let (x, y) = p[0];
            vec![((x, y), (x + 0.5, y + 0.15))]
        }
        Hatch | Picture | Bolt => Vec::new(),
    }
}

/// Somewhere on the floor with room for `kind`, preferring near near_x.
/// Returns (x, flip) or None.
pub fn find_site(w: &World, kind: &str, near_x: f32) -> Option<(f32, f32)> {
    let h = w.h;
    let (a, b) = extent_of(kind);
    let taken: Vec<(f32, f32)> = w.structures.iter().filter(|s| s.alive).map(|s| s.extent_at(h)).collect();
    let lo = w.left() + 4.5 * h; // keep clear of the start button
    let hi = w.right() - 1.5 * h;
    let mut best: Option<(f32, f32, f32)> = None;
    for _ in 0..40 {
        let flip = pick_sign();
        let x = near_x + uni(-12.0, 12.0) * h;
        let (e0, e1) = (x + a * flip * h, x + b * flip * h);
        let (x0, x1) = (e0.min(e1), e0.max(e1));
        if x0 < lo || x1 > hi {
            continue;
        }
        if taken.iter().any(|&(t0, t1)| x0 < t1 + 0.6 * h && x1 > t0 - 0.6 * h) {
            continue;
        }
        let d = (x - near_x).abs();
        if best.map(|b| d < b.0).unwrap_or(true) {
            best = Some((d, x, flip));
        }
    }
    best.map(|(_, x, flip)| (x, flip))
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn ok<T: Send + Sync>() {}
    ok::<Structure>();
}
