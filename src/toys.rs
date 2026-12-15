//! Toys you can spawn and play with: balls, explosives, a cannon you can load
//! (with balls, explosives or stick figures), a wrecking ball, a torch that
//! sets figures on fire, and buckets of lava and water whose drops pour,
//! pool, flow off edges, burn, put out fires and turn lava into stone.
use std::collections::HashMap;
use std::f32::consts::PI;

use crate::figure::{g, MOUSE_FORCE};
use crate::modes::*;
use crate::poses as P;
use crate::util::*;
use crate::world::{EffKind, FigId, World};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Ball,
    Shot,
    Bomb,
    Cannon,
    Wrecker,
    Torch,
    Lava,
    Water,
}

/// What can be spawned: kind, command name, menu label.
pub const KINDS: [(Kind, &str, &str); 7] = [
    (Kind::Wrecker, "wrecker", "Wrecking ball"),
    (Kind::Cannon, "cannon", "Cannon"),
    (Kind::Ball, "ball", "Ball"),
    (Kind::Bomb, "bomb", "Explosive"),
    (Kind::Torch, "torch", "Torch"),
    (Kind::Lava, "lava", "Lava bucket"),
    (Kind::Water, "water", "Water bucket"),
];

pub fn kind_of(name: &str) -> Option<Kind> {
    KINDS.iter().find(|k| k.1 == name).map(|k| k.0)
}

pub enum Load {
    Toy(Toy),
    Fig(FigId),
}

pub struct Toy {
    pub id: u32,
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub r: f32,
    pub ang: f32,
    pub held: bool,
    pub on_ground: bool,
    /// explosive: seconds until it goes off (0 = not lit)
    pub fuse: f32,
    /// explosive: goes off when it hits something, while > 0
    pub armed: f32,
    /// thrown by you recently: what it hits gets angry at the mouse
    pub thrown_t: f32,
    /// cannon barrel angle (screen radians; -PI/2 is straight up)
    pub aim: f32,
    pub load: Vec<Load>,
    /// wrecking ball: where the chain hangs from, and its length
    pub anchor: (f32, f32),
    pub rope: f32,
    /// torch
    pub lit: bool,
    pub t: f32,
    pub version: u64,
    pub dead: bool,
    prev_y: f32,
    pour_acc: f32,
}

impl Toy {
    pub fn mass(&self) -> f32 {
        match self.kind {
            Kind::Ball => 1.0,
            Kind::Shot => 3.0,
            Kind::Bomb => 1.2,
            Kind::Wrecker => 12.0,
            Kind::Lava | Kind::Water => 1.5,
            Kind::Torch => 0.6,
            Kind::Cannon => 6.0,
        }
    }

    fn bounce(&self) -> f32 {
        match self.kind {
            Kind::Ball => 0.62,
            Kind::Shot => 0.25,
            Kind::Bomb => 0.3,
            Kind::Wrecker => 0.2,
            _ => 0.08,
        }
    }

    /// Cannon: the barrel's pivot and muzzle.
    pub fn pivot(&self) -> (f32, f32) {
        (self.x, self.y - 6.0)
    }

    pub fn muzzle(&self) -> (f32, f32) {
        let (px, py) = self.pivot();
        (px + self.aim.cos() * 62.0, py + self.aim.sin() * 62.0)
    }

    /// Torch: where the flame is.
    pub fn flame(&self) -> (f32, f32) {
        (self.x + self.ang.sin() * 46.0, self.y - self.ang.cos() * 46.0)
    }

    /// Bucket: the lip it pours from.
    pub fn lip(&self) -> (f32, f32) {
        let side = if self.ang >= 0.0 { 1.0 } else { -1.0 };
        (self.x + side * self.r * 0.9, self.y - self.r * 0.7)
    }

    pub fn speed(&self) -> f32 {
        hypot(self.vx, self.vy)
    }

    /// Drawing box in world px.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        match self.kind {
            Kind::Wrecker => {
                let (ax, ay) = self.anchor;
                (self.x.min(ax) - self.r - 6.0, ay - 14.0, self.x.max(ax) + self.r + 6.0, self.y + self.r + 6.0)
            }
            Kind::Cannon => (self.x - 80.0, self.y - 80.0, self.x + 80.0, self.y + self.r + 6.0),
            Kind::Torch => (self.x - 60.0, self.y - 90.0, self.x + 60.0, self.y + 20.0),
            Kind::Bomb => (self.x - self.r - 14.0, self.y - self.r - 24.0, self.x + self.r + 14.0, self.y + self.r + 6.0),
            _ => (self.x - self.r - 8.0, self.y - self.r - 8.0, self.x + self.r + 8.0, self.y + self.r + 8.0),
        }
    }

    /// Where it can be grabbed (wrecking ball: the ball and the anchor, not the chain).
    pub fn grab_rects(&self) -> Vec<(i32, i32, i32, i32)> {
        let r = self.r + 6.0;
        let mut v = vec![((self.x - r) as i32, (self.y - r) as i32, (2.0 * r) as i32, (2.0 * r) as i32)];
        match self.kind {
            Kind::Wrecker => v.push(((self.anchor.0 - 16.0) as i32, (self.anchor.1 - 14.0) as i32, 32, 28)),
            Kind::Cannon => {
                let (mx, my) = self.muzzle();
                v.push(((mx - 16.0) as i32, (my - 16.0) as i32, 32, 32));
                let (px, py) = self.pivot();
                let (cx, cy) = ((px + mx) / 2.0, (py + my) / 2.0);
                v.push(((cx - 14.0) as i32, (cy - 14.0) as i32, 28, 28));
            }
            Kind::Torch => {
                let (fx, fy) = self.flame();
                let (cx, cy) = ((self.x + fx) / 2.0, (self.y + fy) / 2.0);
                v.push(((cx - 10.0) as i32, (cy - 16.0) as i32, 20, 32));
            }
            _ => {}
        }
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Liquid {
    Water,
    Lava,
    Stone,
}

#[derive(Clone)]
pub struct Drop {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub kind: Liquid,
    pub rest: bool,
    /// the platform it rests on (pid) and that platform's height
    plat: String,
    plat_y: f32,
    layer: u16,
    pub age: f32,
}

pub const DROP_R: f32 = 3.2;
const LAYER: f32 = 2.6;
const BIN: f32 = 6.0;
const MAX_DROPS: usize = 5000;

/// The part of a toy being dragged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Body,
    Muzzle,
    Anchor,
}

#[derive(Default)]
pub struct Toys {
    pub items: Vec<Toy>,
    pub drops: Vec<Drop>,
    next: u32,
    /// bumps whenever the liquid needs redrawing
    pub drops_version: u64,
    steam_cd: f32,
    /// where lava lies this frame: 8 px column -> heights of lava there (so figures can avoid it)
    pub lava_cols: HashMap<i32, Vec<f32>>,
}

impl Toys {
    pub fn spawn(&mut self, kind: Kind, w: &World) -> u32 {
        self.next += 1;
        let id = self.next;
        let cx = (w.left() + w.right()) / 2.0 + uni(-0.25, 0.25) * (w.right() - w.left());
        let top = w.top();
        let floor = w.floor.y;
        let r = match kind {
            Kind::Ball => 17.0,
            Kind::Shot => 13.0,
            Kind::Bomb => 15.0,
            Kind::Cannon => 26.0,
            Kind::Wrecker => 42.0,
            Kind::Torch => 9.0,
            Kind::Lava | Kind::Water => 20.0,
        };
        let mut t = Toy {
            id,
            kind,
            x: cx,
            y: top + 160.0,
            vx: 0.0,
            vy: 0.0,
            r,
            ang: 0.0,
            held: false,
            on_ground: false,
            fuse: 0.0,
            armed: 0.0,
            thrown_t: 0.0,
            aim: -PI / 4.0 * if cx > (w.left() + w.right()) / 2.0 { 3.0 } else { 1.0 },
            load: Vec::new(),
            anchor: (cx, top + 12.0),
            rope: 0.0,
            lit: kind == Kind::Torch,
            t: 0.0,
            version: 1,
            dead: false,
            prev_y: top + 160.0,
            pour_acc: 0.0,
        };
        if kind == Kind::Wrecker {
            t.rope = ((floor - top) * 0.62).min(floor - top - r - 40.0).max(80.0);
            t.x = cx + t.rope * 0.7; // starts pulled back, so it swings right away
            t.y = t.anchor.1 + t.rope * 0.7;
        }
        t.prev_y = t.y;
        self.items.push(t);
        id
    }

    pub fn get(&self, id: u32) -> Option<&Toy> {
        self.items.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Toy> {
        self.items.iter_mut().find(|t| t.id == id)
    }

    /// The topmost toy (and which part of it) under a point.
    pub fn at(&self, x: f32, y: f32) -> Option<(u32, Part)> {
        for t in self.items.iter().rev() {
            let hit = |cx: f32, cy: f32, r: f32| hypot(x - cx, y - cy) < r;
            match t.kind {
                Kind::Cannon => {
                    let (mx, my) = t.muzzle();
                    let (px, py) = t.pivot();
                    if hit(mx, my, 20.0) || hit((px + mx) / 2.0, (py + my) / 2.0, 16.0) {
                        return Some((t.id, Part::Muzzle));
                    }
                }
                Kind::Wrecker => {
                    if hit(t.anchor.0, t.anchor.1, 18.0) {
                        return Some((t.id, Part::Anchor));
                    }
                }
                Kind::Torch => {
                    let (fx, fy) = t.flame();
                    if crate::util::seg_dist(x, y, (t.x, t.y), (fx, fy)) < 12.0 {
                        return Some((t.id, Part::Body));
                    }
                }
                _ => {}
            }
            if hit(t.x, t.y, t.r + 6.0) {
                return Some((t.id, Part::Body));
            }
        }
        None
    }

    /// Remove a toy; a cannon drops whoever was loaded inside.
    pub fn remove(&mut self, id: u32, w: &mut World) {
        if let Some(i) = self.items.iter().position(|t| t.id == id) {
            let mut t = self.items.remove(i);
            w.effect(EffKind::Poof, t.x, t.y, 0.8);
            for l in t.load.drain(..) {
                if let Load::Fig(fid) = l {
                    let (x, y) = (t.x, t.y - 30.0);
                    if let Some(f) = w.fig_mut(fid) {
                        unstow(f, x, y, uni(-200.0, 200.0), -300.0);
                    }
                }
            }
        }
    }

    pub fn clear(&mut self, w: &mut World) {
        let ids: Vec<u32> = self.items.iter().map(|t| t.id).collect();
        for id in ids {
            self.remove(id, w);
        }
        self.drops.clear();
        self.drops_version += 1;
    }

    /// Click a bucket: a quick splash out of it.
    pub fn splash(&mut self, id: u32) {
        let Some(t) = self.get(id) else { return };
        let liquid = if t.kind == Kind::Lava { Liquid::Lava } else { Liquid::Water };
        let (lx, ly) = (t.x, t.y - t.r);
        for _ in 0..50 {
            self.drops.push(Drop {
                x: lx + uni(-6.0, 6.0),
                y: ly + uni(-4.0, 4.0),
                vx: uni(-220.0, 220.0),
                vy: uni(-520.0, -200.0),
                kind: liquid,
                rest: false,
                plat: String::new(),
                plat_y: 0.0,
                layer: 0,
                age: 0.0,
            });
        }
        self.drops_version += 1;
    }

    /// Put something into a cannon.
    pub fn load_cannon(&mut self, cannon: u32, item: Load) -> bool {
        match self.get_mut(cannon) {
            Some(c) if c.kind == Kind::Cannon && c.load.len() < 24 => {
                c.load.push(item);
                c.version += 1;
                true
            }
            _ => false,
        }
    }

    /// A cannon that's close enough to drop something into.
    pub fn cannon_near(&self, x: f32, y: f32, except: u32) -> Option<u32> {
        self.items
            .iter()
            .filter(|t| t.kind == Kind::Cannon && t.id != except)
            .find(|t| {
                let (mx, my) = t.muzzle();
                hypot(x - mx, y - my) < 46.0 || hypot(x - t.x, y - t.y) < 44.0
            })
            .map(|t| t.id)
    }

    /// Fire everything that's loaded at once (an iron ball if it's empty).
    pub fn fire(&mut self, cannon: u32, w: &mut World) {
        let Some(ci) = self.items.iter().position(|t| t.id == cannon) else { return };
        let (aim, (mx, my)) = (self.items[ci].aim, self.items[ci].muzzle());
        let mut load: Vec<Load> = self.items[ci].load.drain(..).collect();
        if load.is_empty() {
            self.next += 1;
            let mut shot = Toy { kind: Kind::Shot, r: 13.0, id: self.next, ..blank(mx, my) };
            shot.version = 1;
            load.push(Load::Toy(shot));
        }
        let n = load.len() as f32;
        {
            let c = &mut self.items[ci];
            c.vx -= aim.cos() * 120.0;
            c.version += 1;
        }
        w.effect(EffKind::Boom, mx, my, 0.45);
        w.effect(EffKind::Dust, mx, my, 1.2);
        for (i, item) in load.into_iter().enumerate() {
            let a = aim + (i as f32 - (n - 1.0) / 2.0) * 0.07 + uni(-0.02, 0.02);
            let (dx, dy) = (a.cos(), a.sin());
            match item {
                Load::Toy(mut t) => {
                    let sp = uni(1750.0, 2050.0);
                    t.x = mx + dx * 6.0 * i as f32;
                    t.y = my + dy * 6.0 * i as f32;
                    t.prev_y = t.y;
                    t.vx = dx * sp;
                    t.vy = dy * sp;
                    t.held = false;
                    t.on_ground = false;
                    t.thrown_t = 3.0;
                    if t.kind == Kind::Bomb {
                        t.armed = 4.0;
                    }
                    t.version += 1;
                    self.items.push(t);
                }
                Load::Fig(fid) => {
                    let sp = uni(1400.0, 1700.0);
                    if let Some(f) = w.fig_mut(fid) {
                        unstow(f, mx, my, dx * sp, dy * sp);
                        f.annoy(0.3);
                        f.user_hurt_t = 3.0;
                        f.say(pick(&["!!", "@#!"]), 0.9);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ frame
    pub fn step(&mut self, w: &mut World, dt: f32) {
        if self.items.is_empty() && self.drops.is_empty() {
            return;
        }
        let gr = g();
        let mut booms: Vec<(f32, f32, f32, bool)> = Vec::new();
        let (l, r, top) = (w.left(), w.right(), w.top());
        // --- toys
        for i in 0..self.items.len() {
            let t = &mut self.items[i];
            t.t += dt;
            t.thrown_t = (t.thrown_t - dt).max(0.0);
            t.armed = (t.armed - dt).max(0.0);
            let (ox, oy) = (t.x, t.y);
            if !t.held {
                match t.kind {
                    Kind::Wrecker => {
                        t.vy += gr * dt;
                        t.vx *= 1.0 - 0.05 * dt;
                        t.x += t.vx * dt;
                        t.y += t.vy * dt;
                        // the chain: never longer than its length; pulling it taut kills the outward speed
                        let (ax, ay) = t.anchor;
                        let (dx, dy) = (t.x - ax, t.y - ay);
                        let d = hypot(dx, dy).max(1e-3);
                        if d > t.rope {
                            let (ux, uy) = (dx / d, dy / d);
                            t.x = ax + ux * t.rope;
                            t.y = ay + uy * t.rope;
                            let vr = t.vx * ux + t.vy * uy;
                            if vr > 0.0 {
                                t.vx -= vr * ux;
                                t.vy -= vr * uy;
                            }
                        }
                        collide_world(t, w, l, r, top);
                    }
                    _ => {
                        t.vy = (t.vy + gr * dt).min(3600.0);
                        t.x += t.vx * dt;
                        t.y += t.vy * dt;
                        let hard = collide_world(t, w, l, r, top);
                        if t.kind == Kind::Bomb && t.armed > 0.0 && hard > 600.0 {
                            t.dead = true;
                            booms.push((t.x, t.y, 1.0, t.thrown_t > 0.0));
                        }
                        if t.on_ground {
                            let k = if matches!(t.kind, Kind::Ball | Kind::Shot | Kind::Bomb) { 1.2 } else { 9.0 };
                            t.vx *= (-k * dt).exp();
                            if matches!(t.kind, Kind::Ball | Kind::Shot | Kind::Bomb) {
                                t.ang += t.vx / t.r * dt;
                            }
                        }
                        if matches!(t.kind, Kind::Torch | Kind::Lava | Kind::Water) {
                            t.ang *= (-6.0 * dt).exp(); // stand back up
                        }
                    }
                }
            } else {
                if t.kind == Kind::Torch {
                    t.ang = clamp(-t.vx * 0.0007, -0.9, 0.9);
                }
                if matches!(t.kind, Kind::Lava | Kind::Water) {
                    // held = pouring, tipped the way it's moving (or right)
                    let want = if t.vx.abs() > 30.0 { sgn(t.vx) * 1.1 } else if t.ang.abs() > 0.1 { sgn(t.ang) * 1.1 } else { 1.1 };
                    t.ang += (want - t.ang) * (1.0 - (-8.0 * dt).exp());
                }
            }
            if t.kind == Kind::Bomb && t.fuse > 0.0 {
                t.fuse -= dt;
                if t.fuse <= 0.0 {
                    t.dead = true;
                    booms.push((t.x, t.y, 1.0, t.thrown_t > 0.0));
                }
            }
            if t.kind == Kind::Shot && t.t > 25.0 {
                t.dead = true;
            }
            if (t.x - ox).abs() > 0.2 || (t.y - oy).abs() > 0.2 || t.kind == Kind::Torch && t.lit || t.fuse > 0.0 || t.held {
                t.version += 1;
            }
        }
        // --- toys against figures
        for i in 0..self.items.len() {
            let (kind, sp) = (self.items[i].kind, self.items[i].speed());
            let fast = match kind {
                Kind::Wrecker => sp > 140.0,
                Kind::Cannon | Kind::Lava | Kind::Water => false,
                _ => sp > 230.0,
            };
            if fast && !self.items[i].dead {
                hit_figures(&mut self.items[i], w, &mut booms);
            }
            if kind == Kind::Torch && self.items[i].lit {
                let (fx, fy) = self.items[i].flame();
                burn_near(w, fx, fy, 13.0);
                for j in 0..self.items.len() {
                    let o = &mut self.items[j];
                    if o.kind == Kind::Bomb && o.fuse <= 0.0 && hypot(o.x - fx, o.y - fy) < o.r + 12.0 {
                        o.fuse = 1.6;
                    }
                }
            }
            if matches!(kind, Kind::Lava | Kind::Water) && self.items[i].held {
                let t = &mut self.items[i];
                t.pour_acc += dt * 110.0;
                let (lx, ly) = t.lip();
                let liquid = if kind == Kind::Lava { Liquid::Lava } else { Liquid::Water };
                let side = if t.ang >= 0.0 { 1.0 } else { -1.0 };
                while t.pour_acc >= 1.0 {
                    t.pour_acc -= 1.0;
                    self.drops.push(Drop {
                        x: lx + uni(-3.0, 3.0),
                        y: ly + uni(-2.0, 2.0),
                        vx: t.vx * 0.5 + side * uni(60.0, 160.0),
                        vy: t.vy * 0.5 + uni(-60.0, 20.0),
                        kind: liquid,
                        rest: false,
                        plat: String::new(),
                        plat_y: 0.0,
                        layer: 0,
                        age: 0.0,
                    });
                }
            }
        }
        // --- the wrecking ball smashes buildings it swings through
        for t in self.items.iter().filter(|t| t.kind == Kind::Wrecker && !t.held && t.speed() > 520.0) {
            smash_structures(w, t.x, t.y, t.r);
        }
        // --- toys bump into each other
        let n = self.items.len();
        for a in 0..n {
            for b in a + 1..n {
                let (ka, kb) = (self.items[a].kind, self.items[b].kind);
                let round = |k: Kind| matches!(k, Kind::Ball | Kind::Shot | Kind::Bomb | Kind::Wrecker | Kind::Lava | Kind::Water);
                if !round(ka) || !round(kb) {
                    continue;
                }
                let (dx, dy) = (self.items[b].x - self.items[a].x, self.items[b].y - self.items[a].y);
                let d = hypot(dx, dy).max(1e-3);
                let rr = self.items[a].r + self.items[b].r;
                if d >= rr {
                    continue;
                }
                let (nx, ny) = (dx / d, dy / d);
                let (ma, mb) = (self.items[a].mass(), self.items[b].mass());
                let (wa, wb) = (if self.items[a].held { 0.0 } else { mb / (ma + mb) }, if self.items[b].held { 0.0 } else { ma / (ma + mb) });
                let push = rr - d;
                let rel = (self.items[b].vx - self.items[a].vx) * nx + (self.items[b].vy - self.items[a].vy) * ny;
                {
                    let ta = &mut self.items[a];
                    ta.x -= nx * push * wa;
                    ta.y -= ny * push * wa;
                    if rel < 0.0 {
                        ta.vx += nx * rel * 1.6 * wa;
                        ta.vy += ny * rel * 1.6 * wa;
                    }
                }
                {
                    let tb = &mut self.items[b];
                    tb.x += nx * push * wb;
                    tb.y += ny * push * wb;
                    if rel < 0.0 {
                        tb.vx -= nx * rel * 1.6 * wb;
                        tb.vy -= ny * rel * 1.6 * wb;
                    }
                }
                for k in [a, b] {
                    let t = &mut self.items[k];
                    if t.kind == Kind::Bomb && t.armed > 0.0 && rel.abs() > 500.0 && !t.dead {
                        t.dead = true;
                        booms.push((t.x, t.y, 1.0, t.thrown_t > 0.0));
                    }
                }
            }
        }
        // --- liquid
        self.step_drops(w, dt, &mut booms);
        self.lava_cols.clear();
        for d in self.drops.iter().filter(|d| d.kind == Liquid::Lava && d.rest) {
            let c = self.lava_cols.entry((d.x / 8.0).floor() as i32).or_default();
            if c.len() < 4 {
                c.push(d.y);
            }
        }
        // --- explosions (they can set off more)
        let mut guard = 0;
        while let Some((x, y, p, user)) = booms.pop() {
            guard += 1;
            if guard > 64 {
                break;
            }
            explode(self, w, x, y, p, user, &mut booms);
        }
        self.items.retain(|t| !t.dead);
    }

    fn step_drops(&mut self, w: &mut World, dt: f32, booms: &mut Vec<(f32, f32, f32, bool)>) {
        if self.drops.is_empty() {
            return;
        }
        if self.drops.len() > MAX_DROPS {
            let extra = self.drops.len() - MAX_DROPS;
            self.drops.drain(..extra);
        }
        let gr = g();
        let (l, r) = (w.left(), w.right());
        self.steam_cd = (self.steam_cd - dt).max(0.0);
        let mut changed = false;
        // how full each column is: (platform, bin) -> resting drops
        let mut height: HashMap<(String, i32), u16> = HashMap::new();
        for d in self.drops.iter_mut() {
            d.age += dt;
            if d.rest {
                // is what we're resting on still there (windows move and close)?
                let ok = w.find_plat(&d.plat, d.x, 1.0).map(|p| (p.y - d.plat_y).abs() < 0.5).unwrap_or(false);
                if !ok {
                    d.rest = false;
                    changed = true;
                } else {
                    let k = (d.plat.clone(), (d.x / BIN).floor() as i32);
                    let h = height.entry(k).or_insert(0);
                    *h = (*h).max(d.layer + 1);
                }
            }
        }
        for i in 0..self.drops.len() {
            let d = &mut self.drops[i];
            if d.rest || d.kind == Liquid::Stone && d.rest {
                continue;
            }
            changed = true;
            let py = d.y;
            d.vy = (d.vy + gr * dt).min(2400.0);
            d.vx *= 1.0 - 0.6 * dt;
            d.x += d.vx * dt;
            d.y += d.vy * dt;
            if d.x < l + DROP_R || d.x > r - DROP_R {
                d.x = clamp(d.x, l + DROP_R, r - DROP_R);
                d.vx = -d.vx * 0.3;
            }
            if d.vy <= 0.0 {
                continue;
            }
            // land on the highest surface we fell onto (floor, window tops, buildings)
            let mut best: Option<(String, f32)> = None;
            let fy = w.floor.y;
            for p in w.platforms.iter().filter(|p| p.private.is_none()) {
                if p.x0 <= d.x && d.x <= p.x1 && py + DROP_R <= p.y + 1.0 && d.y + DROP_R >= p.y - 40.0 && best.as_ref().map(|b| p.y < b.1).unwrap_or(true) {
                    let bin = (d.x / BIN).floor() as i32;
                    let stack = *height.get(&(p.pid.clone(), bin)).unwrap_or(&0) as f32 * LAYER;
                    if d.y + DROP_R >= p.y - stack {
                        best = Some((p.pid.clone(), p.y));
                    }
                }
            }
            if best.is_none() {
                let bin = (d.x / BIN).floor() as i32;
                let stack = *height.get(&("floor".to_string(), bin)).unwrap_or(&0) as f32 * LAYER;
                if d.y + DROP_R >= fy - stack {
                    best = Some(("floor".to_string(), fy));
                }
            }
            if let Some((pid, py)) = best {
                let bin = (d.x / BIN).floor() as i32;
                let h = height.entry((pid.clone(), bin)).or_insert(0);
                d.layer = *h;
                *h += 1;
                d.x = (bin as f32 + 0.5) * BIN + uni(-1.0, 1.0);
                d.y = py - DROP_R - d.layer as f32 * LAYER;
                d.rest = true;
                d.vx = 0.0;
                d.vy = 0.0;
                d.plat = pid;
                d.plat_y = py;
            }
        }
        // flowing: the top drop of a tall column slides to a lower neighbour, or off the edge
        let mut moves: Vec<(usize, i32)> = Vec::new();
        for (i, d) in self.drops.iter().enumerate() {
            if !d.rest || d.kind == Liquid::Stone {
                continue;
            }
            let bin = (d.x / BIN).floor() as i32;
            let me = *height.get(&(d.plat.clone(), bin)).unwrap_or(&0);
            if d.layer + 1 != me || me < 2 {
                continue;
            }
            let viscous = if d.kind == Liquid::Lava { 0.25 } else { 0.9 };
            if !chance(viscous) {
                continue;
            }
            let lft = *height.get(&(d.plat.clone(), bin - 1)).unwrap_or(&0);
            let rgt = *height.get(&(d.plat.clone(), bin + 1)).unwrap_or(&0);
            let dir = if lft + 1 < me && (lft < rgt || (lft == rgt && chance(0.5))) {
                -1
            } else if rgt + 1 < me {
                1
            } else {
                0
            };
            if dir != 0 {
                moves.push((i, dir));
            }
        }
        for (i, dir) in moves {
            let d = &mut self.drops[i];
            let bin = (d.x / BIN).floor() as i32 + dir;
            let nx = (bin as f32 + 0.5) * BIN;
            let on = w.find_plat(&d.plat, nx, 0.0).is_some();
            let key_old = (d.plat.clone(), bin - dir);
            if let Some(h) = height.get_mut(&key_old) {
                *h = h.saturating_sub(1);
            }
            if on {
                let h = height.entry((d.plat.clone(), bin)).or_insert(0);
                d.layer = *h;
                *h += 1;
                d.x = nx + uni(-1.0, 1.0);
                d.y = d.plat_y - DROP_R - d.layer as f32 * LAYER;
            } else {
                // over the edge
                d.rest = false;
                d.x = nx;
                d.vx = dir as f32 * uni(40.0, 90.0);
                d.vy = 0.0;
            }
            changed = true;
        }
        // lava meets water: stone and steam; water and lava age out
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, d) in self.drops.iter().enumerate() {
            if d.kind != Liquid::Stone {
                grid.entry(((d.x / 8.0) as i32, (d.y / 8.0) as i32)).or_default().push(i);
            }
        }
        let mut gone = vec![false; self.drops.len()];
        let mut steam: Vec<(f32, f32)> = Vec::new();
        for (i, d) in self.drops.iter().enumerate() {
            if d.kind != Liquid::Lava || gone[i] {
                continue;
            }
            let (gx, gy) = ((d.x / 8.0) as i32, (d.y / 8.0) as i32);
            'n: for ox in -1..=1 {
                for oy in -1..=1 {
                    if let Some(v) = grid.get(&(gx + ox, gy + oy)) {
                        for &j in v {
                            let e = &self.drops[j];
                            if e.kind == Liquid::Water && !gone[j] && hypot(e.x - d.x, e.y - d.y) < 2.4 * DROP_R {
                                gone[j] = true;
                                steam.push((d.x, d.y));
                                break 'n;
                            }
                        }
                    }
                }
            }
        }
        for (i, d) in self.drops.iter_mut().enumerate() {
            if steam.iter().any(|s| s.0 == d.x && s.1 == d.y) && d.kind == Liquid::Lava {
                d.kind = Liquid::Stone;
                d.age = 0.0;
                changed = true;
            }
            let life = match d.kind {
                Liquid::Water => 50.0,
                Liquid::Lava => 40.0,
                Liquid::Stone => 120.0,
            };
            if d.age > life {
                if d.kind == Liquid::Lava {
                    d.kind = Liquid::Stone; // cooled down
                    d.age = 0.0;
                } else {
                    gone[i] = true;
                }
                changed = true;
            }
        }
        for (x, y) in steam.iter().take(4) {
            if self.steam_cd <= 0.0 {
                w.effect(EffKind::Steam, *x, *y, 0.5);
                self.steam_cd = 0.08;
            }
        }
        if gone.iter().any(|g| *g) {
            let mut k = 0;
            self.drops.retain(|_| {
                k += 1;
                !gone[k - 1]
            });
            changed = true;
        }
        // drops against figures: lava burns, water puts fires out
        if !self.drops.is_empty() {
            let mut cols: HashMap<i32, Vec<FigId>> = HashMap::new();
            for f in w.figs() {
                if f.stowed.is_some() || !f.has_pts {
                    continue;
                }
                let (x0, _, x1, _) = f.bbox;
                for c in ((x0 / 32.0).floor() as i32)..=((x1 / 32.0).floor() as i32) {
                    cols.entry(c).or_default().push(f.id);
                }
            }
            let mut ignite: Vec<FigId> = Vec::new();
            let mut lava_on: Vec<FigId> = Vec::new();
            let mut douse: Vec<FigId> = Vec::new();
            for d in &self.drops {
                if d.kind == Liquid::Stone {
                    continue;
                }
                let Some(ids) = cols.get(&((d.x / 32.0).floor() as i32)) else { continue };
                for &id in ids {
                    let Some(f) = w.fig(id) else { continue };
                    let (x0, y0, x1, y1) = f.bbox;
                    if d.x < x0 || d.x > x1 || d.y < y0 || d.y > y1 {
                        continue;
                    }
                    let near = crate::figure::BODY_SEGS.iter().any(|&(a, b)| seg_dist(d.x, d.y, f.pts[a], f.pts[b]) < DROP_R + P::LINE * f.h);
                    if !near {
                        continue;
                    }
                    match d.kind {
                        Liquid::Lava => {
                            lava_on.push(id);
                            if f.burning <= 0.0 {
                                ignite.push(id);
                            }
                        }
                        Liquid::Water => {
                            if f.burning > 0.0 {
                                douse.push(id);
                            }
                        }
                        Liquid::Stone => {}
                    }
                }
            }
            for id in ignite {
                w.with_fig(id, |f, _| f.ignite());
            }
            for id in lava_on {
                if let Some(f) = w.fig_mut(id) {
                    f.in_lava = true;
                }
            }
            for id in douse {
                w.with_fig(id, |f, _| f.extinguish());
            }
            w.run_cleanups();
        }
        // drops against toys: lava sets off bombs and lights torches, water puts torches out
        for t in self.items.iter_mut() {
            if !matches!(t.kind, Kind::Bomb | Kind::Torch) {
                continue;
            }
            let (px, py, rad) = if t.kind == Kind::Torch {
                let (fx, fy) = t.flame();
                (fx, fy, 10.0)
            } else {
                (t.x, t.y, t.r + DROP_R)
            };
            for d in &self.drops {
                if hypot(d.x - px, d.y - py) > rad && !(t.kind == Kind::Torch && hypot(d.x - t.x, d.y - t.y) < t.r + DROP_R) {
                    continue;
                }
                match (t.kind, d.kind) {
                    (Kind::Bomb, Liquid::Lava) if !t.dead => {
                        t.dead = true;
                        booms.push((t.x, t.y, 1.0, false));
                    }
                    (Kind::Torch, Liquid::Lava) if !t.lit => {
                        t.lit = true;
                        t.version += 1;
                    }
                    (Kind::Torch, Liquid::Water) if t.lit => {
                        t.lit = false;
                        t.version += 1;
                    }
                    _ => {}
                }
            }
        }
        if changed {
            self.drops_version += 1;
        }
    }

    /// Drawing box around all drops (world px).
    pub fn drops_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        if self.drops.is_empty() {
            return None;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for d in &self.drops {
            x0 = x0.min(d.x);
            y0 = y0.min(d.y);
            x1 = x1.max(d.x);
            y1 = y1.max(d.y);
        }
        Some((x0 - 6.0, y0 - 6.0, x1 + 6.0, y1 + 6.0))
    }
}

fn blank(x: f32, y: f32) -> Toy {
    Toy {
        id: 0,
        kind: Kind::Ball,
        x,
        y,
        vx: 0.0,
        vy: 0.0,
        r: 16.0,
        ang: 0.0,
        held: false,
        on_ground: false,
        fuse: 0.0,
        armed: 0.0,
        thrown_t: 0.0,
        aim: 0.0,
        load: Vec::new(),
        anchor: (x, y),
        rope: 0.0,
        lit: false,
        t: 0.0,
        version: 1,
        dead: false,
        prev_y: y,
        pour_acc: 0.0,
    }
}

/// Take a toy out of the world (to load it into a cannon).
pub fn take(toys: &mut Toys, id: u32) -> Option<Toy> {
    let i = toys.items.iter().position(|t| t.id == id)?;
    Some(toys.items.remove(i))
}

/// Bring a figure out of a cannon, flying.
fn unstow(f: &mut crate::figure::Figure, x: f32, y: f32, vx: f32, vy: f32) {
    f.stowed = None;
    f.mode = AIR;
    f.x = x;
    f.y = y;
    f.vx = vx;
    f.vy = vy;
    f.rot = 0.0;
    f.compute_points();
    f.prev_pts = Some(f.pts);
    f.to_rag(vx, vy, sgn(vx) * uni(4.0, 8.0), true, None, 0.0);
}

/// Floor, window tops, buildings and screen edges. Returns the impact speed if it hit something.
fn collide_world(t: &mut Toy, w: &World, l: f32, r: f32, top: f32) -> f32 {
    let mut hard = 0.0f32;
    let half = if t.kind == Kind::Cannon { t.r } else { t.r };
    if t.x < l + half || t.x > r - half {
        hard = hard.max(t.vx.abs());
        t.x = clamp(t.x, l + half, r - half);
        t.vx = -t.vx * t.bounce();
    }
    if t.y < top + half && t.vy < 0.0 && t.kind != Kind::Wrecker {
        hard = hard.max(t.vy.abs());
        t.y = top + half;
        t.vy = -t.vy * t.bounce();
    }
    t.on_ground = false;
    if t.vy >= 0.0 {
        let (pb, nb) = (t.prev_y + half, t.y + half);
        let mut best: Option<f32> = None;
        for p in w.platforms.iter().filter(|p| p.private.is_none()) {
            if p.x0 <= t.x && t.x <= p.x1 && pb <= p.y + 1.0 && nb >= p.y && best.map(|b| p.y < b).unwrap_or(true) {
                best = Some(p.y);
            }
        }
        if best.is_none() && nb >= w.floor.y {
            best = Some(w.floor.y);
        }
        if let Some(py) = best {
            hard = hard.max(t.vy);
            t.y = py - half;
            t.vy = if t.vy > 140.0 { -t.vy * t.bounce() } else { 0.0 };
            t.on_ground = t.vy == 0.0;
        }
    }
    t.prev_y = t.y;
    hard
}

/// Anything moving fast knocks figures over (giants barely notice).
fn hit_figures(t: &mut Toy, w: &mut World, booms: &mut Vec<(f32, f32, f32, bool)>) {
    let (tx, ty, tr) = (t.x, t.y, t.r);
    let ids: Vec<FigId> = w
        .figs()
        .filter(|f| {
            if f.stowed.is_some() || !f.has_pts || f.hit_cd > 0.0 || f.mode == HELD {
                return false;
            }
            let (x0, y0, x1, y1) = f.bbox;
            if tx + tr < x0 || tx - tr > x1 || ty + tr < y0 || ty - tr > y1 {
                return false;
            }
            let (hx, hy) = f.pts[P::HEAD];
            hypot(tx - hx, ty - hy) < tr + P::HEAD_R * f.h
                || crate::figure::BODY_SEGS.iter().any(|&(a, b)| seg_dist(tx, ty, f.pts[a], f.pts[b]) < tr + P::LINE * f.h)
        })
        .map(|f| f.id)
        .collect();
    for id in ids {
        let m = t.mass();
        let user = t.thrown_t > 0.0;
        let soft = if user { MOUSE_FORCE } else { 1.0 };
        let (vx, vy, kind, armed) = (t.vx, t.vy, t.kind, t.armed > 0.0);
        let mut giant = false;
        w.with_fig(id, |f, w| {
            giant = f.giant;
            let fm = if f.giant { 30.0 } else { 1.0 };
            let k = (m / (m + 0.5 * fm)) * 1.25 * soft;
            let (ivx, ivy) = (vx * k, vy * k);
            let s = hypot(ivx, ivy);
            let c = f.center();
            f.hit_cd = 0.3;
            if user {
                f.annoy(0.12);
                f.user_hurt_t = 2.0;
            }
            if s > 260.0 {
                if f.mode == RAG {
                    f.rag_impulse(ivx, ivy, Some(c), None);
                } else {
                    f.to_rag(ivx, ivy - 150.0, sgn(ivx) * (s / 400.0).min(8.0), s > 900.0, Some(c), 0.5);
                }
                if s > 700.0 {
                    w.effect(EffKind::Impact, c.0, c.1, if kind == Kind::Wrecker { 1.2 } else { 0.7 });
                }
                if chance(0.4) {
                    f.say(pick(&["!", "!!"]), 0.6);
                }
            } else if f.mode == GROUND {
                f.pushed(w, ivx / MOUSE_FORCE, ivy / MOUSE_FORCE, c.0, c.1);
            }
        });
        w.run_cleanups();
        if kind == Kind::Bomb && armed {
            t.dead = true;
            booms.push((t.x, t.y, 1.0, user));
            return;
        }
        // the toy loses speed hitting them (the wrecking ball hardly at all, giants stop anything)
        let keep = if giant {
            -0.3
        } else if kind == Kind::Wrecker {
            0.92
        } else {
            0.6
        };
        t.vx *= keep;
        t.vy *= if giant { -0.3 } else { keep };
    }
}

/// Set fire to figures touching a point (the torch's flame).
fn burn_near(w: &mut World, x: f32, y: f32, rad: f32) {
    let ids: Vec<FigId> = w
        .figs()
        .filter(|f| {
            if f.stowed.is_some() || !f.has_pts || f.burning > 0.0 {
                return false;
            }
            let (x0, y0, x1, y1) = f.bbox;
            if x + rad < x0 || x - rad > x1 || y + rad < y0 || y - rad > y1 {
                return false;
            }
            let (hx, hy) = f.pts[P::HEAD];
            hypot(x - hx, y - hy) < rad + P::HEAD_R * f.h
                || crate::figure::BODY_SEGS.iter().any(|&(a, b)| seg_dist(x, y, f.pts[a], f.pts[b]) < rad + P::LINE * f.h)
        })
        .map(|f| f.id)
        .collect();
    for id in ids {
        w.with_fig(id, |f, _| f.ignite());
    }
    w.run_cleanups();
}

/// Buildings caught in a blast or by the wrecking ball fall down.
fn smash_structures(w: &mut World, x: f32, y: f32, rad: f32) {
    let (h, fy) = (w.h, w.floor.y);
    let mut any = false;
    for s in w.structures.iter_mut() {
        if !s.alive {
            continue;
        }
        let (x0, y0, x1, y1) = crate::render_struct::structure_bounds(s, h, fy);
        let (cx, cy) = (clamp(x, x0, x1), clamp(y, y0, y1));
        if hypot(x - cx, y - cy) < rad && s.collapse(fy, h) {
            any = true;
        }
    }
    if any {
        w.rebuild();
        w.structures_dirty = true;
        w.effect(EffKind::Dust, x, y, 2.0);
    }
}

/// Boom: everything nearby flies, close ones catch fire, buildings fall,
/// other explosives go off.
fn explode(toys: &mut Toys, w: &mut World, x: f32, y: f32, power: f32, user: bool, booms: &mut Vec<(f32, f32, f32, bool)>) {
    let rad = 170.0 * power;
    w.effect(EffKind::Boom, x, y, 1.6 * power);
    w.effect(EffKind::Impact, x, y, 1.2 * power);
    w.effect(EffKind::Dust, x, y + 10.0, 2.0 * power);
    let ids: Vec<FigId> = w.figs().filter(|f| f.stowed.is_none() && f.has_pts && hypot(f.center().0 - x, f.center().1 - y) < rad).map(|f| f.id).collect();
    for id in ids {
        w.with_fig(id, |f, _| {
            let (cx, cy) = f.center();
            let (dx, dy) = (cx - x, cy - y);
            let d = hypot(dx, dy).max(1.0);
            let k = (1.0 - d / rad).max(0.0);
            let heavy = if f.giant { 0.12 } else { 1.0 };
            let soft = if user { MOUSE_FORCE } else { 1.0 };
            let s = 2400.0 * k * power * heavy * soft * (f.h / 72.0).sqrt().min(1.6);
            let (vx, vy) = (dx / d * s, dy / d * s - 300.0 * k * heavy);
            if f.mode == RAG {
                f.rag_impulse(vx, vy, None, None);
            } else if f.mode != HELD {
                f.to_rag(vx, vy, sgn(dx) * uni(4.0, 9.0) * k, true, None, 0.0);
            }
            if d < rad * 0.38 && chance(0.6) {
                f.ignite();
            }
            if user {
                f.annoy(0.2);
                f.user_hurt_t = 3.0;
            }
        });
    }
    w.run_cleanups();
    for t in toys.items.iter_mut() {
        if t.dead || t.held {
            continue;
        }
        let (dx, dy) = (t.x - x, t.y - y);
        let d = hypot(dx, dy).max(1.0);
        if d > rad {
            continue;
        }
        let k = 1.0 - d / rad;
        let s = 1800.0 * k * power / t.mass().sqrt();
        t.vx += dx / d * s;
        t.vy += dy / d * s - 200.0 * k;
        t.on_ground = false;
        if t.kind == Kind::Bomb {
            t.dead = true;
            booms.push((t.x, t.y, 1.0, user)); // chain reaction
        }
    }
    for d in toys.drops.iter_mut() {
        let (dx, dy) = (d.x - x, d.y - y);
        let dd = hypot(dx, dy).max(1.0);
        if dd < rad * 0.8 {
            let k = 1.0 - dd / (rad * 0.8);
            d.rest = false;
            d.vx = dx / dd * 900.0 * k;
            d.vy = dy / dd * 900.0 * k - 300.0 * k;
        }
    }
    toys.drops_version += 1;
    smash_structures(w, x, y, rad * 0.6);
}

/// Is there lava just ahead of a figure walking at vx (at its feet's height)?
pub fn lava_ahead(toys: &Toys, x: f32, gy: f32, vx: f32, h: f32) -> bool {
    if toys.lava_cols.is_empty() || vx == 0.0 {
        return false;
    }
    let ahead = x + vx.signum() * (0.25 * h + 6.0);
    let (a, b) = (((x.min(ahead)) / 8.0).floor() as i32, ((x.max(ahead)) / 8.0).floor() as i32);
    (a..=b).any(|c| toys.lava_cols.get(&c).map(|ys| ys.iter().any(|y| (y - gy).abs() < 0.3 * h + 12.0)).unwrap_or(false))
}
