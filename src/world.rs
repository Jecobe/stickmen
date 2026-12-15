//! The world the stick figures live in: floor, window-top platforms, the cursor
//! (as reported by the KWin script), buildings and short-lived visual effects.
//!
//! A frame is two passes: behaviour (activities, serial, figures can touch each
//! other and the world) and physics (springs, ragdolls, collisions, joint
//! positions), which runs on all cores because each figure only reads the world.
use rayon::prelude::*;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Instant;

use crate::act;
use crate::apps::AppBridge;
use crate::figure::Figure;
use crate::structures::{Structure, KINDS};

pub type FigId = u32;

/// A figure's height for a given scale: giants are capped at 85% of the work area.
pub fn size_for(h: f32, scale: f32, area_h: f32) -> f32 {
    if scale > 1.0 { (h * scale).min(area_h * 0.85).max(h) } else { h }
}

pub const FIGHT_LEVELS: [(&str, f32); 5] =
    [("Never", 0.0), ("Rarely", 0.4), ("Sometimes", 1.4), ("Often", 4.5), ("All the time", 14.0)];

pub fn fight_weight(level: &str) -> f32 {
    FIGHT_LEVELS.iter().find(|(n, _)| *n == level).map(|(_, w)| *w).unwrap_or(0.0)
}

/// A walkable horizontal segment: the visible part of a window's top edge, the
/// floor (top of the panel), an app widget, or part of a building.
#[derive(Clone, Debug)]
pub struct Plat {
    pub pid: String,
    pub y: f32,
    pub x0: f32,
    pub x1: f32,
    /// whether each end is a real edge (you can sit on it / drop off it)
    pub lreal: bool,
    pub rreal: bool,
    /// somewhere figures may jump to on a whim
    pub jump: bool,
    /// inside a building: only figures inside it (Figure::inside) land here
    pub private: Option<String>,
    /// the building it belongs to
    pub sid: Option<String>,
}

impl Plat {
    pub fn new(pid: &str, y: f32, x0: f32, x1: f32, lreal: bool, rreal: bool) -> Plat {
        Plat { pid: pid.to_string(), y, x0, x1, lreal, rreal, jump: true, private: None, sid: None }
    }
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn is_floor(&self) -> bool {
        self.pid == "floor"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffKind {
    Impact,
    Spark,
    Dust,
    Poof,
    /// an explosion
    Boom,
    /// what's left of a burnt figure
    Ash,
    /// lava meeting water
    Steam,
}

#[derive(Clone, Debug)]
pub struct Effect {
    pub kind: EffKind,
    pub x: f32,
    pub y: f32,
    pub t: f32,
    pub dur: f32,
    pub size: f32,
    /// fixed random angle per effect
    pub angle: f32,
    pub id: u64,
}

fn subtract(segs: Vec<(f32, f32, bool, bool)>, a: f32, b: f32) -> Vec<(f32, f32, bool, bool)> {
    let mut out = Vec::new();
    for (s0, s1, lr, rr) in segs {
        if b <= s0 || a >= s1 {
            out.push((s0, s1, lr, rr));
            continue;
        }
        if a > s0 {
            out.push((s0, a, lr, false));
        }
        if b < s1 {
            out.push((b, s1, false, rr));
        }
    }
    out
}

pub struct World {
    pub screen: (f32, f32, f32, f32),
    /// work area (screen minus panels)
    pub area: (f32, f32, f32, f32),
    pub h: f32,
    /// a slot is None while that figure's activity runs (it's borrowed out)
    pub figures: Vec<Option<Box<Figure>>>,
    /// figure id -> slot in `figures`
    index: HashMap<FigId, usize>,
    pub next_id: FigId,
    pub effects: Vec<Effect>,
    next_eff: u64,
    pub geo: HashMap<String, (f32, f32, f32, f32)>,
    /// window id -> caption, for this app's own windows
    pub tags: HashMap<String, String>,
    pub pids: HashMap<String, i64>,
    /// window id -> top-left of its content (inside the frame)
    pub client: HashMap<String, (f32, f32)>,
    /// temporary platforms on app widgets: pid -> (wid, rx, ry, rw)
    pub extra: HashMap<String, (String, f32, f32, f32)>,
    /// window ids, bottom to top
    pub order: Vec<String>,
    pub platforms: Vec<Plat>,
    pub floor: Plat,
    pub cursor: Option<(f32, f32)>,
    pub cursor_v: (f32, f32),
    pub cursor_speed: f32,
    cursor_t: f64,
    pub last_cursor_move: Instant,
    pub have_feed: bool,
    pub fullscreen: bool,
    win_t: f64,
    pub cursor_seg: Option<((f32, f32), (f32, f32))>,
    cursor_prev: Option<(f32, f32)>,
    // settings
    pub fight: String,
    pub cursor_fun: bool,
    pub blur: bool,
    pub push: bool,
    pub grab_enabled: bool,
    pub grab_idle: f32,
    pub grab_gap: f32,
    pub grab_next: Instant,
    pub grabber: Option<FigId>,
    /// the cursor portal is ready to move the pointer
    pub cursor_ready: bool,
    /// relative pointer moves waiting to be sent to the portal
    pub cursor_moves: Vec<(f32, f32)>,
    // buildings
    pub structures: Vec<Structure>,
    pub structures_dirty: bool,
    pub build: String,
    pub max_buildings: usize,
    pub build_kinds: Vec<String>,
    pub apps: AppBridge,
    /// balls, explosives, cannons, wrecking balls, torches, buckets and their drops
    pub toys: crate::toys::Toys,
    /// gravity multiplier (1 = normal)
    pub gravity: f32,
    /// monotonic seconds since start, for timing
    pub clock: f64,
    t0: Instant,
    /// time spent in each part of the last frame (ms): buildings, behaviour, physics
    pub timing: (f32, f32, f32),
    /// figures that burnt up (so the app knows to save the crew)
    pub figures_died: u32,
}

impl World {
    pub fn new(screen: (f32, f32, f32, f32), h: f32) -> World {
        let mut w = World {
            screen,
            area: screen,
            h,
            figures: Vec::new(),
            index: HashMap::new(),
            next_id: 1,
            effects: Vec::new(),
            next_eff: 1,
            geo: HashMap::new(),
            tags: HashMap::new(),
            pids: HashMap::new(),
            client: HashMap::new(),
            extra: HashMap::new(),
            order: Vec::new(),
            platforms: Vec::new(),
            floor: Plat::new("floor", screen.1 + screen.3, screen.0, screen.0 + screen.2, true, true),
            cursor: None,
            cursor_v: (0.0, 0.0),
            cursor_speed: 0.0,
            cursor_t: 0.0,
            last_cursor_move: Instant::now(),
            have_feed: false,
            fullscreen: false,
            win_t: 0.0,
            cursor_seg: None,
            cursor_prev: None,
            fight: "Sometimes".into(),
            cursor_fun: true,
            blur: true,
            push: false,
            grab_enabled: false,
            grab_idle: 2.5,
            grab_gap: 30.0,
            grab_next: Instant::now(),
            grabber: None,
            cursor_ready: false,
            cursor_moves: Vec::new(),
            structures: Vec::new(),
            structures_dirty: false,
            build: "Sometimes".into(),
            max_buildings: 3,
            build_kinds: KINDS.iter().map(|s| s.to_string()).collect(),
            apps: AppBridge::new(),
            toys: crate::toys::Toys::default(),
            gravity: 1.0,
            clock: 0.0,
            t0: Instant::now(),
            timing: (0.0, 0.0, 0.0),
            figures_died: 0,
        };
        w.rebuild();
        w
    }

    pub fn left(&self) -> f32 {
        self.screen.0
    }
    pub fn right(&self) -> f32 {
        self.screen.0 + self.screen.2
    }
    pub fn top(&self) -> f32 {
        self.screen.1
    }

    pub fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    pub fn set_screen(&mut self, screen: (f32, f32, f32, f32)) {
        self.screen = screen;
        if !self.have_feed {
            self.area = screen;
        }
        self.rebuild();
    }

    pub fn set_size(&mut self, h: f32) {
        self.h = h;
        let area_h = self.area.3;
        for f in self.figures.iter_mut().flatten() {
            f.h = size_for(h, f.scale, area_h);
        }
        self.rebuild();
    }

    /// Summon the giant: ten times everyone's size (but it has to fit on screen).
    pub fn add_giant(&mut self, x: Option<f32>) -> FigId {
        let id = self.add_figure("#7a1f1f", "Giant", x);
        let (h, area_h) = (self.h, self.area.3);
        if let Some(f) = self.fig_mut(id) {
            f.scale = 10.0;
            f.giant = true;
            f.h = size_for(h, 10.0, area_h);
            f.spar_range = 9.0 * f.h;
            f.stride = 1.0;
        }
        id
    }

    // --- figures -----------------------------------------------------------
    pub fn add_figure(&mut self, color: &str, name: &str, x: Option<f32>) -> FigId {
        let id = self.next_id;
        self.next_id += 1;
        let f = Figure::new(self, id, color, name, x);
        self.index.insert(id, self.figures.len());
        self.figures.push(Some(Box::new(f)));
        id
    }

    pub fn figs(&self) -> impl Iterator<Item = &Figure> {
        self.figures.iter().flatten().map(|b| b.as_ref())
    }

    pub fn figs_mut(&mut self) -> impl Iterator<Item = &mut Figure> {
        self.figures.iter_mut().flatten().map(|b| b.as_mut())
    }

    pub fn count(&self) -> usize {
        self.figures.len()
    }

    pub fn fig(&self, id: FigId) -> Option<&Figure> {
        let &i = self.index.get(&id)?;
        self.figures.get(i)?.as_deref()
    }

    pub fn fig_mut(&mut self, id: FigId) -> Option<&mut Figure> {
        let &i = self.index.get(&id)?;
        self.figures.get_mut(i)?.as_deref_mut()
    }

    fn reindex(&mut self) {
        self.index = self.figures.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|b| (b.id, i))).collect();
    }

    /// Take a figure out of the world and work on it together with the world.
    pub fn with_fig<R>(&mut self, id: FigId, f: impl FnOnce(&mut Figure, &mut World) -> R) -> Option<R> {
        let &i = self.index.get(&id)?;
        let mut b = self.figures.get_mut(i)?.take()?;
        let r = f(&mut b, self);
        self.figures[i] = Some(b);
        Some(r)
    }

    pub fn remove_figure(&mut self, id: FigId) {
        if let Some(&i) = self.index.get(&id) {
            let Some(f) = self.figures.remove(i) else {
                self.reindex();
                return;
            };
            self.reindex();
            if let Some(o) = f.opponent {
                if let Some(of) = self.fig_mut(o) {
                    of.opponent = None;
                }
            }
            if self.grabber == Some(id) {
                self.grabber = None;
            }
            drop(f);
            self.run_cleanups();
        }
    }

    pub fn run_cleanups(&mut self) {
        loop {
            let c = act::take_cleanups();
            if c.is_empty() {
                break;
            }
            for f in c {
                f(self);
            }
        }
    }

    // --- geometry ----------------------------------------------------------
    pub fn rebuild(&mut self) {
        let (ax, ay, aw, ah) = self.area;
        let _ = (ax, aw);
        let (l, r) = (self.left(), self.right());
        self.floor = Plat::new("floor", ay + ah, l, r, true, true);
        let h = self.h;
        let floor_y = self.floor.y;
        let mut plats = Vec::new();
        for (i, wid) in self.order.iter().enumerate() {
            let Some(&(x, y, w, _hh)) = self.geo.get(wid) else { continue };
            if y < ay + h * 1.1 || y > floor_y - 8.0 {
                continue;
            }
            let mut segs = vec![(x.max(l), (x + w).min(r), x >= l, x + w <= r)];
            for wid2 in &self.order[i + 1..] {
                let Some(&(x2, y2, w2, h2)) = self.geo.get(wid2) else { continue };
                if y2 <= y + 2.0 && y2 + h2 >= y - h * 0.55 {
                    segs = subtract(segs, x2, x2 + w2);
                    if segs.is_empty() {
                        break;
                    }
                }
            }
            for (s0, s1, lr, rr) in segs {
                if s1 - s0 >= h * 0.6 {
                    plats.push(Plat::new(wid, y, s0, s1, lr, rr));
                }
            }
        }
        for (pid, (wid, rx, ry, rw)) in &self.extra {
            let (Some(_), Some(&(cx, cy))) = (self.geo.get(wid), self.client.get(wid)) else { continue };
            let (y, x0, x1) = (cy + ry, cx + rx, cx + rx + rw);
            let mut segs = vec![(x0.max(l), x1.min(r), true, true)];
            if let Some(idx) = self.order.iter().position(|o| o == wid) {
                for wid2 in &self.order[idx + 1..] {
                    let Some(&(gx, gy, gw, gh)) = self.geo.get(wid2) else { continue };
                    if gy <= y + 2.0 && gy + gh >= y - h * 0.55 {
                        segs = subtract(segs, gx, gx + gw);
                    }
                }
            }
            for (s0, s1, lr, rr) in segs {
                if s1 - s0 >= 10.0 {
                    plats.push(Plat::new(pid, y, s0, s1, lr, rr));
                }
            }
        }
        for s in &self.structures {
            plats.extend(s.make_plats(floor_y, h));
        }
        self.platforms = plats;
    }

    pub fn set_extra(&mut self, extra: HashMap<String, (String, f32, f32, f32)>) {
        self.extra = extra;
        self.rebuild();
    }

    pub fn tagged(&self, prefix: &str) -> Option<String> {
        self.tags.iter().find(|(wid, c)| c.starts_with(prefix) && self.geo.contains_key(*wid)).map(|(w, _)| w.clone())
    }

    pub fn plats_of(&self, wid: &str) -> Vec<Plat> {
        self.platforms.iter().filter(|p| p.pid == wid).cloned().collect()
    }

    pub fn find_plat(&self, pid: &str, x: f32, tol: f32) -> Option<&Plat> {
        if pid == "floor" {
            return Some(&self.floor);
        }
        self.platforms.iter().find(|p| p.pid == pid && p.x0 - tol <= x && x <= p.x1 + tol)
    }

    /// Any platform with this id, wherever it is.
    pub fn plat_by_id(&self, pid: &str) -> Option<&Plat> {
        if pid == "floor" {
            return Some(&self.floor);
        }
        self.platforms.iter().find(|p| p.pid == pid)
    }

    pub fn all_plats(&self) -> impl Iterator<Item = &Plat> {
        self.platforms.iter().chain(std::iter::once(&self.floor))
    }

    pub fn structure(&self, sid: &str) -> Option<&Structure> {
        self.structures.iter().find(|s| s.id == sid)
    }

    pub fn structure_mut(&mut self, sid: &str) -> Option<&mut Structure> {
        self.structures.iter_mut().find(|s| s.id == sid)
    }

    // --- feed from KWin -------------------------------------------------------
    pub fn apply_feed(&mut self, msg: &Value, now: f64) {
        self.have_feed = true;
        if let Some(c) = msg.get("c").and_then(|v| v.as_array()) {
            if c.len() >= 2 {
                let (cx, cy) = (c[0].as_f64().unwrap_or(0.0) as f32, c[1].as_f64().unwrap_or(0.0) as f32);
                let moved = self.cursor.map(|p| p != (cx, cy)).unwrap_or(true);
                if let (Some(p), true) = (self.cursor, moved) {
                    let dt = (now - self.cursor_t) as f32;
                    if dt > 0.0 && dt < 0.3 {
                        let (vx, vy) = ((cx - p.0) / dt, (cy - p.1) / dt);
                        let a = 0.5;
                        self.cursor_v = (self.cursor_v.0 + (vx - self.cursor_v.0) * a, self.cursor_v.1 + (vy - self.cursor_v.1) * a);
                    }
                }
                self.cursor = Some((cx, cy));
                if moved {
                    self.cursor_t = now;
                    self.last_cursor_move = Instant::now();
                }
            }
        }
        if let Some(a) = msg.get("a").and_then(|v| v.as_array()) {
            if a.len() >= 4 {
                let f = |i: usize| a[i].as_f64().unwrap_or(0.0) as f32;
                let area = (f(0), f(1), f(2), f(3));
                if area != self.area {
                    self.area = area;
                    let h = self.h;
                    self.set_size(h);
                }
            }
        }
        if let Some(fs) = msg.get("fs") {
            self.fullscreen = fs.as_bool().unwrap_or_else(|| fs.as_i64().unwrap_or(0) != 0);
        }
        if let Some(ws) = msg.get("w").and_then(|v| v.as_array()) {
            self.apply_windows(ws, now);
        }
    }

    fn apply_windows(&mut self, wins: &[Value], now: f64) {
        let mut new = HashMap::new();
        let mut order = Vec::new();
        self.tags.clear();
        self.pids.clear();
        self.client.clear();
        for w in wins {
            let Some(a) = w.as_array() else { continue };
            if a.len() < 5 {
                continue;
            }
            let id = a[0].as_str().unwrap_or("").to_string();
            let n = |i: usize| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            new.insert(id.clone(), (n(1), n(2), n(3), n(4)));
            if let Some(c) = a.get(5).and_then(|v| v.as_str()) {
                if !c.is_empty() {
                    self.tags.insert(id.clone(), c.to_string());
                }
            }
            if let Some(p) = a.get(6).and_then(|v| v.as_i64()) {
                self.pids.insert(id.clone(), p);
            }
            if a.len() > 8 {
                self.client.insert(id.clone(), (n(7), n(8)));
            }
            order.push(id);
        }
        let dtw = ((now - self.win_t) as f32).clamp(1.0 / 120.0, 0.25);
        self.win_t = now;
        let mut moves = Vec::new();
        for f in self.figs() {
            if f.on_window(self) {
                let plat = f.plat.clone();
                match (self.geo.get(&plat), new.get(&plat)) {
                    (_, None) => moves.push((f.id, None)),
                    (Some(old), Some(g)) if g.0 != old.0 || g.1 != old.1 => {
                        let (dx, dy) = (g.0 - old.0, g.1 - old.1);
                        moves.push((f.id, Some((dx, dy, dx / dtw, dy / dtw))));
                    }
                    _ => {}
                }
            }
        }
        for (id, m) in moves {
            self.with_fig(id, |f, w| match m {
                None => f.lose_ground(w, true, None, 0.0, false),
                Some((dx, dy, vx, vy)) => f.carried(w, dx, dy, vx, vy),
            });
        }
        self.geo = new;
        self.order = order;
        self.rebuild();
        let ids: Vec<FigId> = self.figs().filter(|f| f.on_window(self)).map(|f| f.id).collect();
        for id in ids {
            self.with_fig(id, |f, w| f.check_ground(w));
        }
        self.run_cleanups();
    }

    // --- per frame -------------------------------------------------------------
    pub fn idle_time(&self) -> f32 {
        if !self.have_feed {
            return 0.0;
        }
        self.last_cursor_move.elapsed().as_secs_f32()
    }

    pub fn step(&mut self, dt: f32, now: f64) {
        self.clock = now;
        if self.cursor.is_some() && now - self.cursor_t > 0.08 {
            self.cursor_v = (0.0, 0.0);
        }
        self.cursor_speed = (self.cursor_v.0.powi(2) + self.cursor_v.1.powi(2)).sqrt();
        if let Some(c) = self.cursor {
            self.cursor_seg = Some((self.cursor_prev.unwrap_or(c), c));
            self.cursor_prev = Some(c);
        }
        let tm0 = Instant::now();
        // buildings: doors, swing, flag, debris
        let views: Vec<(u8, bool, f32)> = self.figs().map(|f| (f.mode, f.plat == "floor", f.x)).collect();
        let (floor_y, h) = (self.floor.y, self.h);
        let mut any_gone = false;
        for s in self.structures.iter_mut() {
            s.step(dt, &views, floor_y, h);
            any_gone |= s.gone();
        }
        if any_gone {
            self.structures.retain(|s| !s.gone());
        }
        let tm1 = Instant::now();
        // behaviour: one figure at a time, each may touch the others
        for i in 0..self.figures.len() {
            if i >= self.figures.len() {
                break;
            }
            if let Some(mut f) = self.figures[i].take() {
                f.behave(dt, self);
                if i < self.figures.len() && self.figures[i].is_none() {
                    self.figures[i] = Some(f);
                } else {
                    self.figures.push(Some(f));
                    self.reindex();
                }
            }
            self.run_cleanups();
        }
        // toys and liquid (they push figures around, so before physics)
        crate::figure::set_gravity(self.gravity);
        let mut toys = std::mem::take(&mut self.toys);
        toys.step(self, dt);
        self.toys = toys;
        self.run_cleanups();
        let tm2 = Instant::now();
        // physics: every figure in parallel; they only read the world
        let mut figs = std::mem::take(&mut self.figures);
        {
            let w: &World = self;
            if figs.len() >= 8 {
                figs.par_iter_mut().flatten().for_each(|f| f.physics(dt, w));
            } else {
                figs.iter_mut().flatten().for_each(|f| f.physics(dt, w));
            }
        }
        self.figures = figs;
        let mut fx = Vec::new();
        for f in self.figures.iter_mut().flatten() {
            fx.append(&mut f.fx);
        }
        for (k, x, y, s) in fx {
            self.effect(k, x, y, s);
        }
        self.run_cleanups();
        // burnt to a crisp: crumble to ash
        let dead: Vec<(FigId, (f32, f32))> = self.figs().filter(|f| f.dead).map(|f| (f.id, f.center())).collect();
        for (id, (x, y)) in dead {
            let size = self.fig(id).map(|f| f.h / self.h.max(1.0)).unwrap_or(1.0);
            self.effect(EffKind::Ash, x, y, 1.2 * size.min(6.0));
            self.effect(EffKind::Poof, x, y, 0.8 * size.min(6.0));
            self.remove_figure(id);
            self.figures_died += 1;
        }
        for e in self.effects.iter_mut() {
            e.t += dt;
        }
        self.effects.retain(|e| e.t < e.dur);
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f32() * 1000.0;
        self.timing = (ms(tm0, tm1), ms(tm1, tm2), ms(tm2, Instant::now()));
    }

    pub fn effect(&mut self, kind: EffKind, x: f32, y: f32, size: f32) {
        let dur = match kind {
            EffKind::Impact => 0.30,
            EffKind::Spark => 0.2,
            EffKind::Dust => 0.45,
            EffKind::Poof => 0.55,
            EffKind::Boom => 0.75,
            EffKind::Ash => 1.3,
            EffKind::Steam => 0.9,
        };
        let id = self.next_eff;
        self.next_eff += 1;
        self.effects.push(Effect { kind, x, y, t: 0.0, dur, size: size * self.h, angle: crate::util::uni(0.0, std::f32::consts::PI), id });
    }
}
