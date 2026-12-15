//! What figures decide to do: think() and the activities (ported from figure.py).
//!
//! Every activity is an `async fn`; `frame().await` is the Python `yield`.
//! References from `cx()`/`fig()` are never kept across an `.await`: each frame
//! the code fetches them again inside a `{ ... }` block.
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::act::{self, boxed, cx, fig, frame, hold, hold_k, hold_kz, hold_opt, Act, HoldOpt, OnDrop, HO};
use crate::figure::{g, Figure, OvrPose};
use crate::modes::*;
use crate::poses::{self as P, Pose, Style};
use crate::util::*;
use crate::world::{EffKind, FigId, Plat, World, FIGHT_LEVELS};

/// One choice for think(): weight, activity name, the activity.
pub struct Opt {
    pub w: f32,
    pub name: &'static str,
    pub act: Act,
}

pub fn add(opts: &mut Vec<Opt>, w: f32, name: &'static str, act: Act) {
    opts.push(Opt { w, name, act });
}

pub fn choose(f: &mut Figure, opts: Vec<Opt>) {
    if opts.is_empty() {
        f.start(boxed(a_idle(1.0)), "idle");
        return;
    }
    let ws: Vec<f32> = opts.iter().map(|o| o.w).collect();
    let i = weighted(&ws);
    let o = opts.into_iter().nth(i).unwrap();
    f.start(o.act, o.name);
}

/// Python's `q is p` for platforms (think() works on a copy of the platform).
fn same_plat(a: &Plat, b: &Plat) -> bool {
    a.pid == b.pid && a.x0 == b.x0 && a.x1 == b.x1 && a.y == b.y
}

/// FIGHT_LEVELS.get(level, default)
fn fight_level_or(level: &str, default: f32) -> f32 {
    FIGHT_LEVELS.iter().find(|(n, _)| *n == level).map(|(_, v)| *v).unwrap_or(default)
}

// ------------------------------------------------------------ choosing things
pub fn think(f: &mut Figure, w: &mut World) {
    let h = f.h;
    if f.mode == CLIMB {
        // an activity ended halfway up something
        f.to_air(0.0, 0.0);
    }
    if f.mode == AIR {
        f.start(boxed(a_fall(false)), "fall");
        return;
    }
    if f.burning > 0.0 {
        f.start(boxed(a_burning()), "burning");
        return;
    }
    if f.giant {
        giant_think(f, w);
        return;
    }
    let p = w.find_plat(&f.plat, f.x, h).cloned().unwrap_or_else(|| w.floor.clone());
    let mut opts: Vec<Opt> = Vec::with_capacity(24);

    if p.private.is_some() {
        // inside a building: bed, chair, attic
        add(&mut opts, 1.5, "idle", boxed(a_idle(uni(1.0, 3.0))));
        add(&mut opts, 1.0, "sit", boxed(a_sit(uni(2.0, 5.0))));
        let s = p.sid.as_deref().and_then(|sid| w.structure(sid)).map(|s| (s.id.clone(), s.x));
        if let Some((sid, sx)) = s {
            f.inside = Some(sid.clone());
            add(
                &mut opts,
                2.5,
                "play",
                boxed(async move {
                    crate::play::go_to(sid, sx, "floor".to_string()).await;
                }),
            );
            crate::play::options(f, w, &p, &mut opts);
        }
        choose(f, opts);
        return;
    }
    if f.inside.is_some() && p.is_floor() {
        let keep = f
            .inside
            .as_deref()
            .and_then(|sid| w.structure(sid))
            .map(|s| crate::play::inside_house(f, s))
            .unwrap_or(false);
        if !keep {
            f.inside = None;
        }
    }

    add(&mut opts, 3.0, "idle", boxed(a_idle(uni(1.0, 3.5))));
    let (lo, hi) = (p.x0 + 0.4 * h, p.x1 - 0.4 * h);
    if hi - lo > 2.0 * h {
        add(&mut opts, 4.0, "walk", boxed(a_walk(uni(lo, hi), false, 12.0)));
        if hi - lo > 8.0 * h {
            add(&mut opts, 0.8, "walk", boxed(a_walk(uni(lo, hi), true, 12.0)));
            add(&mut opts, 0.7, "dash", boxed(a_dash(uni(lo, hi))));
        }
    }
    add(&mut opts, 0.5, "wave", boxed(a_hold_pose(P::wave, uni(1.2, 2.2), true)));
    add(&mut opts, 0.4, "stretch", boxed(a_hold_pose(P::stretch, 1.8, false)));
    add(&mut opts, 0.4, "scratch", boxed(a_hold_pose(P::scratch, 1.5, false)));
    add(&mut opts, 0.35, "dance", boxed(a_dance()));
    add(&mut opts, 0.25, "pushups", boxed(a_pushups()));
    add(&mut opts, 0.35, "flip", boxed(a_flip()));
    add(&mut opts, 0.6, "sit", boxed(a_sit(uni(3.0, 8.0))));
    if !p.is_floor() && (p.lreal || p.rreal) {
        add(&mut opts, 1.0, "sit_edge", boxed(a_sit_edge(p.clone())));
        add(&mut opts, 0.8, "drop", boxed(a_drop(p.clone())));
    }
    if let Some((tx, ty)) = pick_jump_target(f, w, &p) {
        add(&mut opts, 2.4, "jump", boxed(a_jump_to(tx, ty)));
    }
    if let Some((pid, side)) = pick_climb_target(f, w, &p) {
        add(&mut opts, 1.8, "climb", boxed(a_climb(pid, side)));
    }
    let fw = crate::world::fight_weight(&w.fight);
    if fw > 0.0 {
        // keener fighters look further for someone, and will interrupt a sit or a dance
        let reach = (if fw < 4.0 { 7.0 } else { 30.0 }) * h;
        if let Some(oid) = find_partner(f, w, &p, reach, fw >= 10.0) {
            // begin_spar's side effects happen when it is chosen (first poll, same frame)
            add(&mut opts, fw, "spar", boxed(begin_spar(oid)));
        }
    }
    let anger = f.anger;
    if w.cursor_fun {
        if let Some((cux, cuy)) = w.cursor {
            let d = hypot(cux - f.x, cuy - (f.gy - 0.7 * h));
            if d < 6.0 * h {
                let wc = if w.cursor_speed < 50.0 { 2.5 } else { 0.8 };
                add(&mut opts, wc * (1.0 - 0.8 * anger), "curious", boxed(a_curious()));
            }
            // a grudge against the mouse: go after it, or at least glare at it
            if anger > 0.25 && d < 8.0 * h * (1.0 + anger) {
                add(&mut opts, 8.0 * anger * anger, "attack", boxed(a_attack_cursor(2 + (anger * 3.0) as i32)));
            }
            if anger > 0.35 && d < 12.0 * h {
                add(&mut opts, 2.5 * anger, "glare", boxed(a_glare()));
            }
        }
    }
    if can_grab_cursor(f, w, false) {
        add(&mut opts, 5.0 * (1.0 + 3.0 * anger), "grab_cursor", boxed(a_grab_cursor()));
    }
    crate::apps::options(f, w, &p, &mut opts);
    crate::play::options(f, w, &p, &mut opts);
    let idle = w.idle_time();
    if idle > 90.0 {
        add(&mut opts, 8.0f32.min((idle - 90.0) / 10.0), "sleep", boxed(a_sleep()));
    }
    choose(f, opts);
}

pub fn pick_jump_target(f: &Figure, w: &World, p: &Plat) -> Option<(f32, f32)> {
    let h = f.h;
    let mut cands = Vec::new();
    for q in w.all_plats() {
        if same_plat(q, p) || !q.jump || q.private.is_some() {
            continue;
        }
        let dy = f.gy - q.y; // positive = target is higher
        if dy > 9.0 * h || dy < -12.0 * h {
            continue;
        }
        let (lo, hi) = (q.x0 + 0.3 * h, q.x1 - 0.3 * h);
        if hi < lo {
            continue;
        }
        let tx = clamp(f.x + uni(-6.0 * h, 6.0 * h), lo, hi);
        if (tx - f.x).abs() > 10.0 * h || ((tx - f.x).abs() < h && dy.abs() < h) {
            continue;
        }
        cands.push((tx, q.y));
    }
    if cands.is_empty() { None } else { Some(pick(&cands)) }
}

/// A higher window whose side edge rises from (near) the ground we stand on.
pub fn pick_climb_target(f: &Figure, w: &World, p: &Plat) -> Option<(String, f32)> {
    let h = f.h;
    let mut cands: Vec<(String, f32)> = Vec::new();
    for q in &w.platforms {
        let Some(g) = w.geo.get(&q.pid) else { continue };
        if q.pid == p.pid || q.y > f.gy - 1.5 * h {
            continue;
        }
        if g.1 + g.3 < f.gy - 3.0 * h {
            // its bottom is too far above us
            continue;
        }
        for (side, real, edge) in [(-1.0, q.lreal, q.x0), (1.0, q.rreal, q.x1)] {
            let stand = edge + side * 0.18 * h;
            if real && p.x0 + 0.3 * h < stand && stand < p.x1 - 0.3 * h {
                cands.push((q.pid.clone(), side));
            }
        }
    }
    if cands.is_empty() { None } else { Some(pick(&cands)) }
}

/// The nearest free figure within reach on our platform. With thousands of
/// figures it looks at a random 512 of them (the same as before up to 512),
/// so choosing what to do stays O(1) instead of O(n) per decision.
pub fn find_partner(f: &Figure, w: &World, p: &Plat, reach: f32, busy_ok: bool) -> Option<FigId> {
    const SAMPLE: usize = 512;
    let (mut best, mut bd) = (None, reach);
    let n = w.figures.len();
    let start = if n > SAMPLE { randint(0, n as i32 - 1) as usize } else { 0 };
    for k in 0..n.min(SAMPLE) {
        let Some(o) = w.figures[(start + k) % n].as_deref() else { continue };
        let d = (o.x - f.x).abs();
        if d >= bd || o.id == f.id || o.giant || o.stowed.is_some() || o.mode != GROUND || o.opponent.is_some() || o.ovr_t > 0.0 || o.sleeping || o.plat != f.plat {
            continue;
        }
        let free = matches!(o.act_name, "idle" | "walk" | "")
            || (busy_ok
                && matches!(o.act_name, "sit" | "dance" | "wave" | "stretch" | "scratch" | "curious" | "pushups" | "sit_edge"));
        if !free {
            continue;
        }
        match w.find_plat(&o.plat, o.x, 0.0) {
            Some(q) if same_plat(q, p) => {}
            _ => continue,
        }
        best = Some(o.id);
        bd = d;
    }
    best
}

/// Pair up with `oid` and start sparring (both of us).
pub async fn begin_spar(oid: FigId) {
    {
        let (f, w) = cx();
        let (h, fid, fx) = (f.h, f.id, f.x);
        let Some(o) = w.fig_mut(oid) else { return };
        let r = (9.0 * h).max((o.x - fx).abs() + 2.0 * h);
        o.opponent = Some(fid);
        o.spar_range = r;
        o.start(boxed(a_spar()), "spar");
        f.opponent = Some(oid);
        f.spar_range = r;
    }
    a_spar().await
}

// ------------------------------------------------------- user interaction
pub fn react_to_cursor(f: &mut Figure, w: &mut World) {
    if f.mode != GROUND
        || f.dodge_cd > 0.0
        || !w.cursor_fun
        || w.cursor_speed < 1800.0
        || w.grabber.is_some()
        || matches!(f.act_name, "knocked" | "spar" | "sleep" | "attack" | "dodge" | "wake")
    {
        return;
    }
    let Some((cux, cuy)) = w.cursor else { return };
    let (mx, my) = f.center();
    if hypot(cux - mx, cuy - my) < 1.0 * f.h {
        f.dodge_cd = 1.2;
        if w.push && chance(0.65) {
            return; // let the push land instead
        }
        if f.anger > 0.4 && chance(f.anger) {
            f.say("#!", 0.6);
            f.start(boxed(a_attack_cursor(2)), "attack");
            return;
        }
        f.start(boxed(a_dodge(cux, cuy)), "dodge");
    }
}

/// The figure's right-click actions (and `act <id> <name>`).
pub fn command(f: &mut Figure, w: &mut World, name: &str) {
    if f.mode != GROUND || f.act_name == "knocked" {
        return;
    }
    let (a, n): (Act, &'static str) = match name {
        "flip" => (boxed(a_flip()), "flip"),
        "wave" => (boxed(a_hold_pose(P::wave, 2.0, true)), "wave"),
        "dance" => (boxed(a_dance()), "dance"),
        "pushups" => (boxed(a_pushups()), "pushups"),
        "sit" => (boxed(a_sit(6.0)), "sit"),
        "stretch" => (boxed(a_hold_pose(P::stretch, 1.8, false)), "stretch"),
        "dash" => (boxed(a_dash(dash_target(f, w))), "dash"),
        "build" => (boxed(crate::play::a_build(None, None)), "build"),
        _ => return,
    };
    f.ovr_t = 0.0;
    f.start(a, n);
}

/// Python `_dash_target`: somewhere far along the platform we stand on.
pub fn dash_target(f: &Figure, w: &World) -> f32 {
    let h = f.h;
    let p = w.find_plat(&f.plat, f.x, h).unwrap_or(&w.floor);
    let (lo, hi) = (p.x0 + 0.4 * h, p.x1 - 0.4 * h);
    let far = if f.x - lo > hi - f.x { lo } else { hi };
    f.x + (far - f.x) * uni(0.6, 1.0)
}

pub fn air_pose(f: &Figure) -> P::Pose {
    let u = clamp((f.vy + 500.0) / 1000.0, 0.0, 1.0); // rising -> falling, blended
    P::mix(&P::air_up(), &P::air_down(f.t), u * u * (3.0 - 2.0 * u))
}

// ------------------------------------------------------------- activities
/// The airborne tail of a jump: air pose until we land.
async fn fly() {
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                return;
            }
            f.target = air_pose(f);
        }
        frame().await;
    }
}

pub async fn a_fall(scared: bool) {
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                return;
            }
            f.target = if f.tumble || scared { P::flail(f.t) } else { air_pose(f) };
        }
        frame().await;
    }
}

pub async fn a_idle(dur: f32) {
    {
        let f = fig();
        f.stand_style = [Style::Relaxed, Style::Hips, Style::Hip][weighted(&[5.0, 2.0, 2.0])];
        f.life_next = f.t + uni(0.3, 1.5);
    }
    let mut turn = if chance(0.5) { uni(0.4, dur) } else { 1e9 };
    let mut t = 0.0f32;
    while t < dur {
        {
            let (f, w) = cx();
            f.target = P::stand(f.t, f.stand_style);
            f.watch_cursor(w, 7.0, true);
            if t >= turn {
                f.facing = -f.facing;
                turn = 1e9;
            }
        }
        frame().await;
        t += fig().dt;
    }
}

pub async fn a_hold_pose(pose: impl Fn(f32) -> Pose + Send, dur: f32, face_cursor: bool) {
    {
        let (f, w) = cx();
        if face_cursor {
            if let Some((cux, _)) = w.cursor {
                f.facing = sgn(cux - f.x);
            }
        }
    }
    hold_k(dur, pose, 12.0).await;
    hold(0.25, P::stand0).await;
}

pub async fn a_walk(tx: f32, run: bool, maxt: f32) {
    let (mut ph, mut t) = (0.0f32, 0.0f32);
    loop {
        {
            let f = fig();
            let h = f.h;
            if f.mode != GROUND || t >= maxt {
                break;
            }
            let d = tx - f.x;
            if d.abs() < 2.0 {
                break;
            }
            let speed = (if run { 4.2 } else { 1.1 }) * h;
            let a = if run { 0.78 } else { 0.40 };
            f.facing = sgn(d);
            let v = speed.min(d.abs() / f.dt.max(1e-3));
            f.vx = f.facing * v;
            ph += f.dt * v / (P::LEG * h * a * f.stride);
            f.target = P::walk(ph, run, f.stride);
            f.k = 24.0;
            f.zeta = 1.0;
        }
        frame().await;
        t += fig().dt;
    }
}

/// Zip to tx: crouch, burst across almost instantly, skid to a stop.
pub async fn a_dash(tx: f32) {
    {
        let f = fig();
        f.facing = sgn(tx - f.x);
    }
    hold_kz(0.12, |_| P::dash_wind(), 40.0, 0.7).await;
    let speed = {
        let (f, w) = cx();
        if f.mode != GROUND {
            return;
        }
        w.effect(EffKind::Dust, f.x, f.gy, 0.8);
        22.0 * f.h
    };
    let mut t = 0.0f32;
    loop {
        {
            let f = fig();
            if !(f.mode == GROUND && (tx - f.x).abs() > speed * f.dt && t < 1.5) {
                break;
            }
            f.vx = f.facing * speed;
            f.target = P::dash();
            f.k = 45.0;
            f.zeta = 0.7;
        }
        frame().await;
        t += fig().dt;
    }
    let v = {
        let (f, w) = cx();
        if f.mode != GROUND {
            return;
        }
        w.effect(EffKind::Dust, f.x, f.gy, 1.0);
        7.0 * f.h
    };
    let mut t = 0.0f32;
    loop {
        {
            let f = fig();
            if !(t < 0.3 && f.mode == GROUND) {
                break;
            }
            f.vx = f.facing * v * (-10.0 * t).exp();
            f.target = P::skid();
            f.k = 40.0;
            f.zeta = 0.5;
        }
        frame().await;
        t += fig().dt;
    }
    hold_k(0.15, P::stand0, 20.0).await;
}

pub async fn a_jump_to(tx: f32, ty: f32) {
    {
        let f = fig();
        f.facing = sgn(tx - f.x);
    }
    hold_k(0.14, |_| P::crouch(0.85), 26.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let (h, y0) = (f.h, f.gy);
        let apex = y0.min(ty) - uni(0.6, 1.5) * h;
        let vy0 = -(2.0 * g() * (y0 - apex)).sqrt();
        let tt = -vy0 / g() + (2.0 * (ty - apex).max(1.0) / g()).sqrt();
        f.launch((tx - f.x) / tt, vy0, ty > y0 + 2.0);
    }
    fly().await;
}

fn real_sides(p: &Plat) -> Vec<f32> {
    [(-1.0, p.lreal), (1.0, p.rreal)].iter().filter(|s| s.1).map(|s| s.0).collect()
}

pub async fn a_drop(p: Plat) {
    let h = fig().h;
    let sides = real_sides(&p);
    if sides.is_empty() {
        return;
    }
    let side = pick(&sides);
    let edge = if side > 0.0 { p.x1 } else { p.x0 };
    a_walk(edge - side * 0.3 * h, false, 12.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        f.facing = side;
    }
    hold(uni(0.3, 0.8), P::look_down).await;
    if fig().mode != GROUND {
        return;
    }
    if chance(0.5) {
        hold_k(0.12, |_| P::crouch(0.8), 26.0).await;
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        f.launch(side * 2.2 * h, -620.0, true);
    } else {
        fig().launch(side * 1.6 * h, -150.0, true);
    }
    fly().await;
}

/// Walk to a window's side edge (side -1 = left, +1 = right), climb it and
/// vault onto its title bar.
pub async fn a_climb(pid: String, side: f32) {
    let (h, wall) = {
        let (f, w) = cx();
        let Some(g) = w.geo.get(&pid) else { return };
        (f.h, if side < 0.0 { g.0 } else { g.0 + g.2 })
    };
    a_walk(wall + side * 0.18 * h, false, 12.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        f.facing = -side;
    }
    hold_k(0.15, |_| P::crouch(0.6), 24.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        f.mode = CLIMB;
        f.plat = String::new();
    }
    let mut ph = 0.0f32;
    loop {
        let fell = {
            let (f, w) = cx();
            if f.mode != CLIMB {
                break;
            }
            match w.geo.get(&pid) {
                None => {
                    f.to_air(0.0, 0.0);
                    f.say("!", 0.7);
                    true
                }
                Some(&g) => {
                    let wall = if side < 0.0 { g.0 } else { g.0 + g.2 };
                    let (top, bottom) = (g.1, g.1 + g.3);
                    f.x = wall + side * 0.14 * h;
                    f.facing = -side;
                    if f.gy > bottom + 0.2 * h {
                        // leap up to grab the edge
                        f.gy -= 9.0 * h * f.dt;
                        f.target = P::air_up();
                        f.k = 20.0;
                    } else {
                        ph += f.dt * 7.0;
                        f.gy -= 1.7 * h * f.dt;
                        f.target = P::climb(ph);
                        f.k = 22.0;
                    }
                    if f.gy <= top + 0.75 * h {
                        break;
                    }
                    false
                }
            }
        };
        if fell {
            a_fall(true).await;
            return;
        }
        frame().await;
    }
    let (x0, y0) = {
        let f = fig();
        if f.mode != CLIMB {
            return;
        }
        (f.x, f.gy)
    };
    // Vault over the top onto the title bar.
    let mut t = 0.0f32;
    loop {
        {
            let (f, w) = cx();
            if !(t < 0.25 && f.mode == CLIMB) {
                break;
            }
            let Some(&g) = w.geo.get(&pid) else { break };
            let wall = if side < 0.0 { g.0 } else { g.0 + g.2 };
            let u = t / 0.25;
            f.x = x0 + (wall - side * 0.3 * h - x0) * u;
            f.gy = y0 + (g.1 - y0) * u - (u * PI).sin() * 0.25 * h;
            f.target = P::tuck();
            f.k = 18.0;
        }
        frame().await;
        t += fig().dt;
    }
    {
        let (f, w) = cx();
        if f.mode != CLIMB {
            return;
        }
        f.mode = GROUND;
        f.plat = pid.clone();
        if w.find_plat(&pid, f.x, 0.1 * h).is_none() {
            f.plat = "floor".to_string(); // top is covered: let go
            f.mode = GROUND;
            f.lose_ground(w, true, None, 0.0, false);
            return;
        }
        f.override_pose(0.2, OvrPose::Fixed(P::crouch(0.7)), 20.0, 0.0, 0.7);
    }
    frame().await;
}

pub async fn a_sit(dur: f32) {
    hold_k(0.35, |_| P::crouch(0.9), 12.0).await;
    hold_opt(dur, P::sit, HoldOpt { k: Some(7.0), watch: true, turn: false, ..HO }).await;
    hold_k(0.3, |_| P::crouch(0.8), 10.0).await;
}

pub async fn a_sit_edge(p: Plat) {
    let (h, x) = {
        let f = fig();
        (f.h, f.x)
    };
    let sides = real_sides(&p);
    if sides.is_empty() {
        return;
    }
    let edge_of = |s: f32| if s > 0.0 { p.x1 } else { p.x0 };
    let mut side = sides[0];
    for &s in &sides[1..] {
        if (edge_of(s) - x).abs() < (edge_of(side) - x).abs() {
            side = s;
        }
    }
    let edge = edge_of(side);
    a_walk(edge - side * 0.1 * h, false, 12.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        f.facing = side;
    }
    hold_opt(uni(4.0, 10.0), P::sit_edge, HoldOpt { k: Some(7.0), anchor_hip: true, watch: true, turn: false, ..HO })
        .await;
    hold_k(0.3, |_| P::crouch(0.6), 10.0).await;
    fig().facing = -side;
}

pub async fn a_dance() {
    let (dur, mut t, mut nxt) = (uni(3.0, 6.0), 0.0f32, 0.5f32);
    while t < dur {
        {
            let f = fig();
            f.target = P::dance(f.t);
            f.k = 18.0;
            if t > nxt {
                f.facing = -f.facing;
                nxt += pick(&[0.5, 1.0]);
            }
        }
        frame().await;
        t += fig().dt;
    }
    hold(0.2, P::stand0).await;
}

pub async fn a_pushups() {
    hold_k(0.3, |_| P::crouch(1.0), 12.0).await;
    hold_k(0.4, P::pushup, 8.0).await;
    hold_k(uni(2.5, 5.0), P::pushup, 16.0).await;
    hold_k(0.3, |_| P::crouch(1.0), 10.0).await;
}

pub async fn a_flip() {
    if fig().mode != GROUND {
        return;
    }
    hold_k(0.15, |_| P::crouch(0.9), 26.0).await;
    let (tt, r0, fc) = {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let h = f.h;
        let vy0 = -(2.0 * g() * 1.7 * h).sqrt();
        let tt = 2.0 * -vy0 / g();
        let vx = if chance(0.6) { 0.0 } else { f.facing * 0.8 * h };
        f.launch(vx, vy0, false);
        f.flipping = true;
        (tt, f.rot, f.facing)
    };
    let mut t = 0.0f32;
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            let u = clamp(t / (tt * 0.85), 0.0, 1.0);
            f.rot = r0 - fc * 2.0 * PI * u * u * (3.0 - 2.0 * u);
            f.target = if u < 0.8 { P::tuck() } else { P::air_down(f.t) };
            f.k = 20.0;
        }
        frame().await;
        t += fig().dt;
    }
    if chance(0.4) {
        hold(0.8, P::victory).await;
    }
}

pub async fn a_knocked(slide: f32) {
    let mut slide = slide;
    {
        fig().dizzy_t = uni(1.8, 2.8);
    }
    let (mut t, dur) = (0.0, uni(1.2, 2.4));
    while t < dur {
        {
            let f = fig();
            slide *= (-9.0 * f.dt).exp();
            f.vx = if slide.abs() > 4.0 { slide } else { 0.0 };
            f.target = P::lie_back(f.t);
            f.k = 9.0;
        }
        frame().await;
        t += fig().dt;
    }
    hold_k(0.4, P::sit, 8.0).await;
    hold_k(0.3, |_| P::crouch(0.8), 10.0).await;
    if chance(0.4) {
        hold_k(0.6, P::shake_off, 16.0).await;
    }
}

pub async fn a_getup(hard: bool) {
    if hard {
        fig().dizzy_t = uni(1.6, 2.6);
    }
    hold_k(if hard { uni(0.9, 1.8) } else { uni(0.25, 0.6) }, P::lie_back, 9.0).await;
    hold_k(0.4, P::sit, 8.0).await;
    hold_k(0.3, |_| P::crouch(0.8), 10.0).await;
    if hard && chance(0.4) {
        hold_k(0.6, P::shake_off, 16.0).await;
    }
}

pub async fn a_startled() {
    {
        let f = fig();
        if f.mode == GROUND {
            f.launch(0.0, -520.0, false);
        }
    }
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            f.target = P::flail(f.t);
        }
        frame().await;
    }
    {
        let (f, w) = cx();
        if let Some((cux, _)) = w.cursor {
            f.facing = sgn(cux - f.x);
        }
    }
    hold_opt(0.7, P::curious, HoldOpt { k: Some(14.0), watch: true, ..HO }).await;
}

pub async fn a_dodge(cux: f32, cuy: f32) {
    let duck = {
        let f = fig();
        f.say("!", 0.6);
        let h = f.h;
        let (_, my) = f.center();
        if cuy < my - 0.1 * h && chance(0.6) {
            true
        } else {
            let away = -sgn(cux - f.x);
            f.facing = -away;
            f.launch(away * 2.6 * h, -700.0, false);
            false
        }
    };
    if duck {
        hold_k(0.6, P::duck, 35.0).await;
        return;
    }
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            f.target = P::air_up();
        }
        frame().await;
    }
}

pub async fn a_curious() {
    fig().say("?", 1.2);
    let (mut t, dur) = (0.0f32, uni(1.5, 3.0));
    while t < dur {
        {
            let (f, w) = cx();
            if let Some((cux, cuy)) = w.cursor {
                if (cux - f.x).abs() > 0.3 * f.h {
                    f.facing = sgn(cux - f.x);
                }
                f.look = Some((cux, cuy));
            }
            f.target = P::curious(f.t);
        }
        frame().await;
        t += fig().dt;
    }
    if act::world().cursor_fun && chance(0.5) {
        a_attack_cursor(3).await;
    }
}

/// Angry at the mouse: square up to it, fists raised, bouncing on its toes.
pub async fn a_glare() {
    let dur = uni(1.2, 2.6);
    let mut t = 0.0;
    {
        let f = fig();
        if chance(0.5 + 0.4 * f.anger) {
            f.say(if f.anger > 0.8 { "@#!" } else { "#!" }, 0.8);
        }
    }
    while t < dur {
        {
            let (f, w) = cx();
            if f.mode != GROUND {
                return;
            }
            if let Some((cux, _)) = w.cursor {
                if (cux - f.x).abs() > 0.3 * f.h {
                    f.facing = sgn(cux - f.x);
                }
            }
            let mut p = P::stance(f.t);
            p.fa += 0.25 * (f.t * 9.0).sin() * f.anger; // shaking a fist
            f.target = p;
            f.k = 22.0;
            f.watch_cursor(w, 14.0, false);
        }
        frame().await;
        t += fig().dt;
    }
}

pub async fn a_attack_cursor(tries: i32) {
    enum Next {
        Punch(f32),
        Jump,
        Shrug,
    }
    for _ in 0..tries {
        let next = {
            let (f, w) = cx();
            let Some((cux, cuy)) = w.cursor else { return };
            if f.mode != GROUND {
                return;
            }
            let h = f.h;
            let (dx, up) = (cux - f.x, f.gy - cuy);
            f.facing = sgn(dx);
            if 0.35 * h < up && up < 1.15 * h && dx.abs() < 4.0 * h {
                let p = w.find_plat(&f.plat, f.x, h).unwrap_or(&w.floor);
                Next::Punch(clamp(cux - f.facing * 0.3 * h, p.x0 + 0.2 * h, p.x1 - 0.2 * h))
            } else if 0.3 * h < up && up < 7.5 * h && dx.abs() < 8.0 * h {
                Next::Jump
            } else {
                Next::Shrug
            }
        };
        match next {
            Next::Punch(tx) => {
                if (tx - fig().x).abs() > 3.0 {
                    a_walk(tx, true, 1.5).await;
                }
                if fig().mode != GROUND {
                    return;
                }
                for i in 0..randint(2, 4) {
                    punch_cursor(i).await;
                }
                hold(0.4, P::stance).await;
                return;
            }
            Next::Jump => {
                jump_attack().await;
                frame().await;
                continue;
            }
            Next::Shrug => {
                hold_k(1.0, P::shrug, 12.0).await;
                return;
            }
        }
    }
}

pub async fn punch_cursor(i: i32) {
    let front = i % 2 == 0;
    hold_k(0.07, P::stance, 30.0).await;
    let (mut t, mut hit) = (0.0f32, false);
    while t < 0.15 {
        {
            let (f, w) = cx();
            let Some((cux, cuy)) = w.cursor else { return };
            if f.mode != GROUND {
                return;
            }
            let (sx, sy) = f.pts[P::SH];
            let mut tg = P::stance(f.t);
            let a = ((cux - sx) * f.facing).atan2(cuy - sy);
            if front {
                tg.fa = a;
                tg.fe = 0.05;
            } else {
                tg.ba = a;
                tg.be = 0.05;
            }
            tg.torso = 0.35;
            f.target = tg;
            f.k = 40.0;
            f.zeta = 0.5;
            if !hit && t > 0.06 {
                let (hx, hy) = f.pts[if front { P::FHAND } else { P::BHAND }];
                if hypot(hx - cux, hy - cuy) < 0.25 * f.h {
                    w.effect(EffKind::Impact, cux, cuy, 0.6);
                    hit = true;
                    f.anger *= 0.85;
                }
            }
        }
        frame().await;
        t += fig().dt;
    }
    hold_k(0.08, P::stance, 25.0).await;
}

pub async fn jump_attack() {
    hold_k(0.12, |_| P::crouch(0.9), 28.0).await;
    {
        let (f, w) = cx();
        if f.mode != GROUND {
            return;
        }
        let Some((cux, cuy)) = w.cursor else { return };
        let (h, y0) = (f.h, f.gy);
        let apex = (cuy + 0.95 * h).min(y0 - 0.4 * h);
        let vy0 = -(2.0 * g() * (y0 - apex)).sqrt();
        f.facing = sgn(cux - f.x);
        let vx = clamp((cux - f.x - f.facing * 0.15 * h) / (-vy0 / g()), -1500.0, 1500.0);
        f.launch(vx, vy0, false);
    }
    let mut hit = false;
    loop {
        {
            let (f, w) = cx();
            if f.mode != AIR {
                break;
            }
            let mut tg = P::air_punch();
            if let Some((cux, cuy)) = w.cursor {
                let (sx, sy) = f.pts[P::SH];
                tg.fa = ((cux - sx) * f.facing).atan2(cuy - sy);
                if !hit {
                    let (hx, hy) = f.pts[P::FHAND];
                    if hypot(hx - cux, hy - cuy) < 0.3 * f.h {
                        hit = true;
                        w.effect(EffKind::Impact, cux, cuy, 1.0);
                        f.anger *= 0.85;
                        f.vx = -f.facing * 300.0;
                        f.vy = f.vy.min(-250.0);
                    }
                }
            }
            f.target = tg;
            f.k = 30.0;
        }
        frame().await;
    }
}

pub async fn a_sleep() {
    hold_k(0.6, P::sit, 6.0).await;
    fig().sleeping = true;
    loop {
        {
            let (f, w) = cx();
            if w.idle_time() <= 1.0 {
                break;
            }
            f.target = P::sleep(f.t);
            f.k = 4.0;
        }
        frame().await;
    }
    a_wake().await;
}

pub async fn a_wake() {
    {
        let f = fig();
        f.sleeping = false;
        f.say("!", 0.6);
    }
    hold_k(0.4, P::sit, 8.0).await;
    hold_k(0.3, |_| P::crouch(0.7), 10.0).await;
    hold_k(1.2, P::stretch, 8.0).await;
}

// ------------------------------------------------- grabbing the real cursor
/// HH:MM:SS local time, like Python's time.strftime("%H:%M:%S").
fn hms() -> String {
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: localtime_r only writes into the struct we hand it.
    let ok = unsafe { !localtime_r(&now, tm.as_mut_ptr()).is_null() };
    if ok {
        let tm = unsafe { tm.assume_init() };
        format!("{:02}:{:02}:{:02}", tm.hour, tm.min, tm.sec)
    } else {
        let s = now.rem_euclid(86400);
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

/// Cursor-grab diagnostics, in the app's log.
fn glog(msg: &str) {
    eprintln!("{} grab: {}", hms(), msg);
}

/// `ctl.move(dx, dy)`: nudge the real pointer (sent to the portal by the app).
fn cursor_move(w: &mut World, dx: f32, dy: f32) {
    if !w.cursor_ready || (dx.abs() < 0.01 && dy.abs() < 0.01) {
        return;
    }
    w.cursor_moves.push((dx, dy));
}

pub fn can_grab_cursor(f: &Figure, w: &World, force: bool) -> bool {
    let h = f.h;
    if !(w.cursor_ready && w.grabber.is_none() && w.cursor.is_some() && f.mode == GROUND) {
        return false;
    }
    // (anger never overrides the user's switch or the portal permission)
    let a = f.anger;
    let idle_need = (w.grab_idle * (1.0 - 0.85 * a)).max(0.25);
    let skip = Duration::try_from_secs_f32(w.grab_gap * 0.8 * a).unwrap_or(Duration::ZERO);
    let rested = Instant::now() + skip >= w.grab_next;
    if !force && (!w.grab_enabled || w.idle_time() < idle_need || !rested) {
        return false;
    }
    let (cux, cuy) = w.cursor.unwrap();
    let up = f.gy - cuy;
    let reach = 1.0 + a;
    (cux - f.x).abs() < 8.0 * h * reach && -0.8 * h < up && up < 7.0 * h * reach // (below 0: down on the taskbar)
}

fn put(why: &Mutex<String>, s: impl Into<String>) {
    *why.lock().unwrap() = s.into();
}

/// Grab the real cursor and drag it around a bit. Only relative pointer
/// motion (no clicks); lets go the moment the user moves the mouse.
pub async fn a_grab_cursor() {
    let why = Arc::new(Mutex::new(String::from("?")));
    let _finally = {
        let (f, w) = cx();
        w.grabber = Some(f.id);
        let (id, name, why) = (f.id, f.name.clone(), why.clone());
        OnDrop::new(move |w: &mut World| {
            if w.grabber == Some(id) {
                w.grabber = None;
            }
            // long rest after a real grab; a missed attempt just tries again soon
            let ok = w.fig_mut(id).map(|f| std::mem::replace(&mut f.grabbed_ok, false)).unwrap_or(false);
            let secs = if ok { uni(w.grab_gap, 2.0 * w.grab_gap) } else { uni(3.0, 6.0) };
            let now = Instant::now();
            let wait = Duration::try_from_secs_f32(secs).unwrap_or(Duration::ZERO);
            w.grab_next = now.checked_add(wait).unwrap_or(now);
            glog(&format!(
                "{name} done ({}): {}; next try in {:.0}s",
                if ok { "held it" } else { "missed" },
                why.lock().unwrap(),
                w.grab_next.saturating_duration_since(now).as_secs_f32()
            ));
        })
    };
    grab_cursor_go(&why).await;
}

async fn grab_cursor_go(why: &Mutex<String>) {
    let (h, p, mut cux, mut cuy) = {
        let (f, w) = cx();
        let Some((cux, cuy)) = w.cursor else { return };
        f.facing = sgn(cux - f.x);
        glog(&format!("{} goes for it: cursor {:.0},{:.0}, me {:.0},{:.0}", f.name, cux, cuy, f.x, f.gy));
        let p = w.find_plat(&f.plat, f.x, f.h).cloned().unwrap_or_else(|| w.floor.clone());
        (f.h, p, cux, cuy)
    };
    let run_to = {
        let f = fig();
        if f.gy - cuy >= 1.1 * h && (cux - f.x).abs() > 2.5 * h {
            // too far to jump at: run underneath first
            Some(clamp(cux - sgn(cux - f.x) * 1.5 * h, p.x0 + 0.2 * h, p.x1 - 0.2 * h))
        } else {
            None
        }
    };
    if let Some(tx) = run_to {
        a_walk(tx, true, 4.0).await;
        let (f, w) = cx();
        match w.cursor {
            Some(c) if f.mode == GROUND => (cux, cuy) = c,
            _ => {
                put(why, "interrupted on the way");
                return;
            }
        }
        f.facing = sgn(cux - f.x);
    }
    let up = fig().gy - cuy;
    let mut caught = false;
    if up < 1.1 * h {
        // within reach: walk over and take it
        let tx = {
            let f = fig();
            clamp(cux - f.facing * 0.3 * h, p.x0 + 0.2 * h, p.x1 - 0.2 * h)
        };
        a_walk(tx, true, 4.0).await;
        {
            let (f, w) = cx();
            match w.cursor {
                Some(c) if f.mode == GROUND => (cux, cuy) = c,
                _ => {
                    put(why, "interrupted on the way");
                    return;
                }
            }
        }
        if cuy > fig().gy - 0.5 * h {
            // low (or on the taskbar): bend down and pick it up
            hold_k(0.18, |_| P::crouch(1.0), 30.0).await;
            let (f, w) = cx();
            match w.cursor {
                Some(c) if f.mode == GROUND => (cux, cuy) = c,
                _ => {
                    put(why, "interrupted");
                    return;
                }
            }
        }
        let (hx, hy) = fig().pts[P::FHAND];
        let d = hypot(hx - cux, hy - cuy);
        caught = d < 1.2 * h;
        put(why, format!("hand {d:.0}px away"));
    } else {
        // jump up and snatch it
        hold_k(0.12, |_| P::crouch(0.9), 28.0).await;
        {
            let f = fig();
            if f.mode != GROUND {
                put(why, "interrupted");
                return;
            }
            let apex = (cuy + 0.95 * h).min(f.gy - 0.4 * h);
            let vy0 = -(2.0 * g() * (f.gy - apex)).sqrt();
            f.launch(clamp((cux - f.x) / (-vy0 / g()), -1500.0, 1500.0), vy0, false);
        }
        let mut best = 1e9f32;
        loop {
            {
                let (f, w) = cx();
                if !(f.mode == AIR && !caught) {
                    break;
                }
                if let Some(c) = w.cursor {
                    (cux, cuy) = c;
                }
                let mut tg = P::air_punch();
                let (sx, sy) = f.pts[P::SH];
                tg.fa = ((cux - sx) * f.facing).atan2(cuy - sy);
                f.target = tg;
                f.k = 30.0;
                let (hx, hy) = f.pts[P::FHAND];
                let d = hypot(hx - cux, hy - cuy);
                best = best.min(d);
                caught = d < 0.45 * h;
            }
            frame().await;
        }
        put(why, format!("jumped, closest {best:.0}px"));
    }
    {
        let f = fig();
        if !caught || f.mode == HELD {
            return;
        }
        f.say("!", 0.7);
        f.grabbed_ok = true;
        f.anger *= 0.7; // got it: that felt good
        glog(&format!("{} caught it (anger {:.2})", f.name, f.anger));
    }
    let r = hold_cursor().await;
    put(why, r);
}

/// Bookkeeping while holding the cursor (Python's closures in _hold_cursor).
struct Held {
    assumed: (f32, f32),
    /// Where we recently put the cursor. The KWin feed reports our own moves a
    /// few frames late, so the old position counts as "ours" for a while too.
    hist: VecDeque<(f32, f32)>,
    off: (i32, f32),
    moved: f32,
    t0: f32,
}

impl Held {
    fn remember(&mut self, p: (f32, f32)) {
        if self.hist.len() >= 48 {
            self.hist.pop_front();
        }
        self.hist.push_back(p);
    }

    fn push_cursor(&mut self, f: &Figure, w: &mut World) {
        let (hx, hy) = f.pts[P::FHAND];
        let (dx, dy) = (hx - self.assumed.0, hy - self.assumed.1);
        cursor_move(w, dx, dy);
        self.moved += hypot(dx, dy);
        self.assumed = (hx, hy);
        self.remember(self.assumed);
    }

    fn user_took_over(&mut self, w: &World) -> bool {
        let Some(fc) = w.cursor else { return false };
        let d = self.hist.iter().map(|&(x, y)| hypot(fc.0 - x, fc.1 - y)).fold(f32::INFINITY, f32::min);
        // must stay off our path for a few frames
        self.off.0 = if d > 70.0 { self.off.0 + 1 } else { 0 };
        self.off.1 = d;
        self.off.0 >= 4
    }

    fn taken(&self, f: &mut Figure, w: &World) -> String {
        yanked(f, w.cursor);
        format!("you took it back after {:.1}s (dragged {:.0}px)", f.t - self.t0, self.moved)
    }
}

/// Returns why it let go.
async fn hold_cursor() -> String {
    let mut st = {
        let (f, w) = cx();
        let start = w.cursor.unwrap_or(f.pts[P::FHAND]);
        let mut hist = VecDeque::with_capacity(48);
        hist.push_back(start);
        Held { assumed: start, hist, off: (0, 0.0), moved: 0.0, t0: f.t }
    };
    // How to mess with it: drag it along behind, or run off holding it up.
    let (drag, mut drag_dir, tt) = {
        let (f, w) = cx();
        let drag = weighted(&[6.0, 4.0]) == 0;
        let mid = (w.left() + w.right()) / 2.0;
        let dd = if chance(0.7) { sgn(mid - f.x) } else { -f.facing };
        let longer = 1.0 + f.anger;
        (drag, dd, longer * if drag { uni(1.6, 3.2) } else { uni(1.0, 1.8) })
    };
    let (mut t, mut ph) = (0.0f32, 0.0f32);
    while t < tt {
        {
            let (f, w) = cx();
            if f.mode == HELD || !w.cursor_ready {
                return "got grabbed / lost permission".into();
            }
            if st.user_took_over(w) {
                return st.taken(f, w);
            }
            if f.mode == AIR {
                // falling while hanging on: it comes down with us
                f.target = P::hold_up(f.t);
                f.k = 20.0;
            } else if f.mode == GROUND {
                let h = f.h;
                f.facing = drag_dir;
                let mut speed = (if drag { 1.6 } else { 3.6 }) * h;
                let p = w.find_plat(&f.plat, f.x, h).unwrap_or(&w.floor);
                let nx = f.x + drag_dir * speed * f.dt;
                if !(p.x0 + 0.6 * h < nx && nx < p.x1 - 0.6 * h) {
                    drag_dir = -drag_dir; // hit the end: turn around and keep going
                    speed = 0.0;
                }
                f.vx = drag_dir * speed;
                if drag {
                    ph += if speed != 0.0 { f.dt * speed / (P::LEG * h * 0.4 * 1.15) } else { 0.0 };
                    f.target = P::drag_walk(ph);
                    f.k = 22.0;
                } else {
                    ph += if speed != 0.0 { f.dt * speed / (P::LEG * h * 0.78) } else { 0.0 };
                    let mut tg = P::walk(ph, true, 1.0);
                    tg.fa = 2.9 + 0.1 * (f.t * 9.0).sin(); // holding it up high
                    tg.fe = 0.05;
                    f.target = tg;
                    f.k = 24.0;
                }
            } else {
                return "knocked loose".into();
            }
        }
        frame().await;
        {
            let (f, w) = cx();
            st.push_cursor(f, w);
            t += f.dt;
        }
    }
    {
        let f = fig();
        if f.mode != GROUND || chance(0.3 * (1.0 - f.anger)) {
            return format!("let go after {:.1}s (dragged {:.0}px)", f.t - st.t0, st.moved);
        }
    }
    // Toss it: swing up, let go, and send it flying a little further.
    let mut t = 0.0f32;
    loop {
        {
            let (f, w) = cx();
            if !(t < 0.22 && f.mode == GROUND) {
                break;
            }
            if st.user_took_over(w) {
                return st.taken(f, w);
            }
            f.target = P::toss();
            f.k = 45.0;
            f.zeta = 0.6;
        }
        frame().await;
        {
            let (f, w) = cx();
            st.push_cursor(f, w);
            t += f.dt;
        }
    }
    if st.hist.len() < 2 {
        return "toss cut short".into();
    }
    let n = st.hist.len();
    let ((x0, y0), (x1, y1)) = (st.hist[n - 2], st.hist[n - 1]);
    let dt = fig().dt.max(1e-3);
    let (vx, mut vy) = ((x1 - x0) / dt, (y1 - y0) / dt);
    let vx = clamp(vx + drag_dir * 300.0, -1100.0, 1100.0);
    vy = clamp(vy - 400.0, -1400.0, 0.0);
    let mut t = 0.0f32;
    while t < 0.4 {
        {
            let (f, w) = cx();
            if st.user_took_over(w) {
                return "you caught it mid-air".into();
            }
            vy += 2500.0 * f.dt;
            let (dx, dy) = (vx * f.dt, vy * f.dt);
            cursor_move(w, dx, dy);
            st.moved += hypot(dx, dy);
            st.assumed = (st.assumed.0 + dx, st.assumed.1 + dy);
            st.remember(st.assumed);
            f.target = if t > 0.15 { P::victory(f.t) } else { P::toss() };
        }
        frame().await;
        t += fig().dt;
    }
    let f = fig();
    format!("tossed it after {:.1}s (moved {:.0}px)", f.t - st.t0, st.moved)
}

/// The user pulled the cursor away: they win, and we go flying after it.
fn yanked(f: &mut Figure, toward: Option<(f32, f32)>) {
    let Some((tx, ty)) = toward else { return };
    if f.mode != GROUND && f.mode != AIR {
        return;
    }
    let (hx, hy) = f.pts[P::FHAND];
    let (dx, dy) = (tx - hx, ty - hy);
    let d = hypot(dx, dy);
    let d = if d == 0.0 { 1.0 } else { d };
    let k = (250.0 + d * 2.5).min(900.0);
    f.say("!!", 0.8);
    f.to_rag(dx / d * k, dy / d * k - 120.0, sgn(dx) * 2.0, false, Some((hx, hy)), 0.4);
}

// ------------------------------------------------------------------ spar
/// A fighting move: wind-up, strike, held extension, recovery.
/// Timing follows the hand-animated rhythm: a readable wind-up, a strike that
/// lands in about two frames (at 24 fps), a held extension that settles, recovery.
#[derive(Clone, Copy)]
pub struct Move {
    pub wind: fn(f32) -> Pose,
    pub wt: f32,
    pub strike: fn(f32) -> Pose,
    pub st: f32,
    pub ht: f32,
    pub rt: f32,
    pub joint: usize,
    pub power: i32,
    pub lunge: f32,
}

pub const MOVES: [(&str, Move); 4] = [
    ("jab", Move { wind: P::jab_wind, wt: 0.10, strike: P::jab, st: 0.06, ht: 0.14, rt: 0.10, joint: P::FHAND, power: 1, lunge: 1.6 }),
    ("cross", Move { wind: P::cross_wind, wt: 0.13, strike: P::cross, st: 0.07, ht: 0.16, rt: 0.12, joint: P::BHAND, power: 1, lunge: 1.8 }),
    ("kick", Move { wind: P::kick_wind, wt: 0.16, strike: P::kick, st: 0.08, ht: 0.20, rt: 0.15, joint: P::FFOOT, power: 2, lunge: 1.0 }),
    ("uppercut", Move { wind: P::upper_wind, wt: 0.18, strike: P::uppercut, st: 0.08, ht: 0.22, rt: 0.18, joint: P::BHAND, power: 2, lunge: 1.4 }),
];

const SPAR_MOVES: [&str; 6] = ["jab", "cross", "kick", "uppercut", "block", "jumpkick"];
const SPAR_WEIGHTS: [f32; 6] = [3.0, 2.0, 2.0, 1.0, 1.5, 0.7];

pub fn spar_ok(f: &Figure, w: &World, oid: Option<FigId>) -> bool {
    let Some(oid) = oid else { return false };
    let Some(o) = w.fig(oid) else { return false };
    !o.removed
        && o.opponent == Some(f.id)
        && f.opponent == Some(oid)
        && o.act_name == "spar"
        && o.mode != HELD
        && (o.mode == AIR || o.plat == f.plat)
        && (o.x - f.x).abs() < f.spar_range
}

pub async fn a_spar() {
    let (oid, end) = {
        let (f, w) = cx();
        let keen = fight_level_or(&w.fight, 1.4);
        let mul = if keen < 4.0 {
            1.0
        } else if keen < 10.0 {
            1.4
        } else {
            1.8
        };
        (f.opponent, f.t + uni(6.0, 12.0) * mul)
    };
    let mut cd = uni(0.4, 1.0);
    let mut fph = 0.0f32;
    loop {
        let mv = {
            let (f, w) = cx();
            if !(f.t < end && spar_ok(f, w, oid)) {
                break;
            }
            let (ox, omode) = {
                let o = w.fig(oid.unwrap()).unwrap();
                (o.x, o.mode)
            };
            let h = f.h;
            let d = ox - f.x;
            let ad = d.abs();
            f.facing = sgn(d);
            let ideal = 0.62 * h;
            let mut vx = 0.0;
            if ad > 3.0 * h {
                vx = f.facing * 3.6 * h; // far: run in with the guard up
            } else if ad > ideal * 1.3 {
                vx = f.facing * 1.8 * h;
            } else if ad < ideal * 0.75 {
                vx = -f.facing * 1.2 * h;
            }
            if let Some(p) = w.find_plat(&f.plat, f.x, 0.0) {
                let nx = f.x + vx * f.dt;
                if !(p.x0 + 0.3 * h < nx && nx < p.x1 - 0.3 * h) {
                    vx = 0.0;
                }
            }
            f.vx = vx;
            // feet actually step with the movement, no gliding in a fixed stance
            if vx.abs() > 2.5 * h {
                fph += f.dt * vx.abs() / (P::LEG * h * 0.78);
                f.target = P::guard_run(fph);
                f.k = 24.0;
            } else if vx != 0.0 {
                fph += f.dt * vx.abs() / (P::LEG * h * 0.22);
                f.target = P::shuffle(fph, f.t);
                f.k = 26.0;
            } else {
                f.target = P::stance(f.t);
                f.k = 20.0;
            }
            cd -= f.dt;
            if cd <= 0.0 && ad < ideal * 1.45 && omode == GROUND {
                Some(SPAR_MOVES[weighted(&SPAR_WEIGHTS)])
            } else {
                None
            }
        };
        if let Some(m) = mv {
            do_move(m, oid.unwrap()).await;
            cd = uni(0.3, 1.1);
            continue;
        }
        frame().await;
    }
    let won = {
        let (f, w) = cx();
        let won = oid.and_then(|o| w.fig(o)).map(|o| matches!(o.act_name, "fall" | "knocked")).unwrap_or(false)
            && f.mode == GROUND;
        f.opponent = None;
        won
    };
    if won {
        hold_k(1.3, P::victory, 14.0).await;
    } else {
        hold(0.3, P::stand0).await;
    }
}

pub async fn do_move(name: &'static str, oid: FigId) {
    if name == "block" {
        fig().blocking = true;
        hold_k(uni(0.35, 0.7), P::block, 30.0).await;
        fig().blocking = false;
        return;
    }
    if name == "jumpkick" {
        hold_k(0.1, |_| P::crouch(0.7), 28.0).await;
        {
            let f = fig();
            if f.mode != GROUND {
                return;
            }
            f.launch(f.facing * 2.8 * f.h, -650.0, false);
        }
        let mut hit = false;
        loop {
            {
                let f = fig();
                if f.mode != AIR {
                    break;
                }
                f.target = P::flying_kick();
                f.k = 30.0;
                if !hit && f.vy > -400.0 {
                    hit = try_hit(oid, P::FFOOT, 2, "kick");
                }
            }
            frame().await;
        }
        return;
    }
    let Some(&(_, m)) = MOVES.iter().find(|(n, _)| *n == name) else { return };
    hold_kz(m.wt, m.wind, 30.0, 0.8).await;
    let (mut t, mut hit) = (0.0f32, false);
    while t < m.st + m.ht {
        {
            let f = fig();
            if f.mode != GROUND {
                return;
            }
            let striking = t < m.st;
            f.target = (m.strike)(f.t);
            (f.k, f.zeta) = if striking { (75.0, 0.5) } else { (32.0, 0.55) };
            if striking {
                f.vx = f.facing * m.lunge * f.h * (0.14 / m.st) * (1.0 - t / m.st) * 0.5;
            }
        }
        if !hit && t > m.st * 0.5 {
            hit = try_hit(oid, m.joint, m.power, name);
        }
        frame().await;
        t += fig().dt;
    }
    hold_k(m.rt, P::stance, 22.0).await;
}

/// Does our `joint` connect with the opponent? (Called from our activity.)
pub fn try_hit(oid: FigId, joint: usize, power: i32, kind: &str) -> bool {
    let (f, w) = cx();
    let (px, py) = f.pts[joint];
    let r = 0.16 * f.h;
    w.with_fig(oid, |o, w| {
        if o.removed || o.mode == HELD {
            return false;
        }
        if o.hit_by(px, py, r) {
            o.take_hit(w, f, power, kind, px, py);
            return true;
        }
        false
    })
    .unwrap_or(false)
}


// ------------------------------------------------------------------ on fire
/// Burning: run back and forth in a panic, arms flailing, until it goes out (or they do).
pub async fn a_burning() {
    let mut ph = 0.0f32;
    loop {
        let (tx, dur) = {
            let (f, w) = cx();
            if f.burning <= 0.0 || f.mode != GROUND {
                return;
            }
            let h = f.h;
            let p = w.find_plat(&f.plat, f.x, h).cloned().unwrap_or_else(|| w.floor.clone());
            let tx = clamp(f.x + pick_sign() * uni(1.5, 5.0) * h, p.x0 + 0.3 * h, p.x1 - 0.3 * h);
            (tx, uni(0.5, 1.4))
        };
        let mut t = 0.0;
        while t < dur {
            {
                let f = fig();
                if f.burning <= 0.0 || f.mode != GROUND {
                    return;
                }
                let h = f.h;
                let d = tx - f.x;
                if d.abs() > 3.0 {
                    f.facing = sgn(d);
                    let v = (3.2 * h).min(d.abs() / f.dt.max(1e-3));
                    f.vx = f.facing * v;
                    ph += f.dt * v / (P::LEG * h * 0.78);
                }
                let mut p = P::walk(ph, true, f.stride);
                let fl = P::flail(f.t);
                p.fa = fl.fa;
                p.fe = fl.fe;
                p.ba = fl.ba;
                p.be = fl.be;
                p.torso = 0.15;
                f.target = p;
                f.k = 24.0;
                if chance(0.01) {
                    f.say(pick(&["!!", "!"]), 0.6);
                }
            }
            frame().await;
            t += fig().dt;
        }
    }
}

// ------------------------------------------------------------------ the giant
fn giant_think(f: &mut Figure, w: &mut World) {
    let mut opts: Vec<Opt> = Vec::with_capacity(6);
    let prey = w.figs().any(|o| !o.giant && o.stowed.is_none() && !o.dead);
    if prey {
        add(&mut opts, 7.0, "rampage", boxed(a_rampage()));
    }
    add(&mut opts, 1.2, "idle", boxed(a_idle(uni(0.8, 2.0))));
    let p = w.floor.clone();
    let h = f.h;
    let (lo, hi) = (p.x0 + 0.4 * h, p.x1 - 0.4 * h);
    if hi > lo {
        add(&mut opts, 1.0, "walk", boxed(giant_walk_to(uni(lo, hi), 6.0)));
    }
    add(&mut opts, 0.5, "roar", boxed(a_roar()));
    choose(f, opts);
}

/// Thump: the ground shakes under nearby small figures.
fn quake(f: &Figure, w: &mut World, x: f32, radius: f32, strength: f32) {
    let ids: Vec<FigId> = w
        .figs()
        .filter(|o| !o.giant && o.stowed.is_none() && o.mode == GROUND && (o.x - x).abs() < radius && (o.gy - f.gy).abs() < 0.3 * f.h)
        .map(|o| o.id)
        .collect();
    for id in ids {
        if let Some(o) = w.fig_mut(id) {
            let k = strength * (1.0 - (o.x - x).abs() / radius);
            if k > 0.55 && chance(k) {
                let away = sgn(o.x - x);
                o.lose_ground_vel(away * 120.0 * k, -260.0 * k);
            } else if o.ovr_t <= 0.0 {
                o.override_pose(0.45, OvrPose::Func(P::balance), 18.0, 0.0, 0.5);
            }
        }
    }
}

/// Heavy steps toward x; every footfall shakes the ground. Returns when there.
async fn giant_walk_to(tx: f32, maxt: f32) {
    let (mut ph, mut t) = (0.0f32, 0.0f32);
    loop {
        {
            let (f, w) = cx();
            if f.mode != GROUND || t >= maxt {
                return;
            }
            let h = f.h;
            let d = tx - f.x;
            if d.abs() < 4.0 {
                return;
            }
            f.facing = sgn(d);
            let v = (0.55 * h).min(d.abs() / f.dt.max(1e-3));
            f.vx = f.facing * v;
            let old = ph;
            ph += f.dt * v / (P::LEG * h * 0.42);
            let mut p = P::walk(ph, false, 1.0);
            p.torso += 0.12;
            f.target = p;
            f.k = 16.0;
            f.zeta = 0.9;
            if (old / std::f32::consts::PI).floor() != (ph / std::f32::consts::PI).floor() {
                let foot = if ((ph / std::f32::consts::PI).floor() as i64) % 2 == 0 { P::FFOOT } else { P::BFOOT };
                let (fx, fy) = f.pts[foot];
                w.effect(EffKind::Dust, fx, fy, 0.6 * f.scale.min(4.0));
                quake(f, w, fx, 1.4 * h, 0.35);
            }
        }
        frame().await;
        t += fig().dt;
    }
}

async fn a_roar() {
    {
        let f = fig();
        f.say("!!", 1.2);
    }
    hold_kz(0.25, |_| P::crouch(0.5), 20.0, 0.7).await;
    {
        let (f, w) = cx();
        let x = f.x;
        quake(f, w, x, 2.5 * f.h, 0.4);
    }
    hold_kz(1.1, P::victory, 14.0, 0.6).await;
}

/// Hunt the nearest little figure and smash it (and anyone next to it).
pub async fn a_rampage() {
    let mut t = 0.0f32;
    let mut ph = 0.0f32;
    while t < 14.0 {
        enum Next {
            Walk,
            Sweep,
            Stomp,
            Done,
        }
        let next = {
            let (f, w) = cx();
            if f.mode != GROUND {
                return;
            }
            let h = f.h;
            let target = w
                .figs()
                .filter(|o| !o.giant && o.stowed.is_none() && !o.dead && o.y.max(o.gy) > f.gy - 1.3 * h)
                .min_by(|a, b| (a.x - f.x).abs().partial_cmp(&(b.x - f.x).abs()).unwrap());
            match target {
                None => Next::Done,
                Some(o) => {
                    let d = o.x - f.x;
                    f.facing = sgn(d);
                    if d.abs() > 0.6 * h {
                        Next::Walk
                    } else if chance(0.3) {
                        Next::Stomp
                    } else {
                        Next::Sweep
                    }
                }
            }
        };
        match next {
            Next::Done => return,
            Next::Walk => {
                let (f, w) = cx();
                let h = f.h;
                let v = 0.6 * h;
                f.vx = f.facing * v;
                let old = ph;
                ph += f.dt * v / (P::LEG * h * 0.42);
                let mut p = P::walk(ph, false, 1.0);
                p.torso += 0.15;
                p.fa = 1.0 - 0.3 * ph.sin();
                p.fe = 1.6;
                f.target = p;
                f.k = 16.0;
                f.zeta = 0.9;
                if (old / std::f32::consts::PI).floor() != (ph / std::f32::consts::PI).floor() {
                    let foot = if ((ph / std::f32::consts::PI).floor() as i64) % 2 == 0 { P::FFOOT } else { P::BFOOT };
                    let (fx, fy) = f.pts[foot];
                    w.effect(EffKind::Dust, fx, fy, 0.6 * f.scale.min(4.0));
                    quake(f, w, fx, 1.4 * h, 0.35);
                }
                frame().await;
                t += fig().dt;
            }
            Next::Sweep => {
                giant_sweep().await;
                t += 0.8;
            }
            Next::Stomp => {
                giant_stomp().await;
                t += 1.0;
            }
        }
    }
}

/// A big swinging kick that clears everything in front.
async fn giant_sweep() {
    let kick = chance(0.6);
    hold_kz(0.28, if kick { P::kick_wind } else { P::upper_wind }, 22.0, 0.8).await;
    let mut t = 0.0;
    let mut hit: Vec<FigId> = Vec::new();
    while t < 0.34 {
        {
            let (f, w) = cx();
            if f.mode != GROUND {
                return;
            }
            let h = f.h;
            f.target = if t < 0.14 { if kick { P::kick(f.t) } else { P::uppercut(f.t) } } else { P::stance(f.t) };
            f.k = if t < 0.14 { 55.0 } else { 26.0 };
            f.zeta = 0.55;
            if t > 0.05 && t < 0.2 {
                let victims: Vec<FigId> = w
                    .figs()
                    .filter(|o| {
                        !o.giant && o.stowed.is_none() && !hit.contains(&o.id) && {
                            let dx = (o.x - f.x) * f.facing;
                            let oy = o.y.max(o.gy);
                            dx > -0.25 * h && dx < 1.05 * h && oy > f.gy - 1.15 * h && oy < f.gy + 0.2 * h
                        }
                    })
                    .map(|o| o.id)
                    .collect();
                for id in victims {
                    hit.push(id);
                    let (px, py) = w.fig(id).map(|o| o.center()).unwrap_or((f.x, f.gy));
                    w.with_fig(id, |o, w| o.take_hit(w, f, 3, "giant", px, py));
                }
            }
        }
        frame().await;
        t += fig().dt;
    }
    hold_k(0.3, P::stance, 20.0).await;
}

/// Jump and land: a shockwave throws everyone nearby into the air.
async fn giant_stomp() {
    hold_kz(0.22, |_| P::crouch(0.9), 22.0, 0.8).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let vy = -(2.0 * g() * 0.25 * f.h).sqrt();
        f.launch(0.0, vy, false);
    }
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            f.target = P::ground_pound();
            f.k = 26.0;
        }
        frame().await;
    }
    {
        let (f, w) = cx();
        if f.mode != GROUND {
            return;
        }
        let (x, h) = (f.x, f.h);
        w.effect(EffKind::Impact, x, f.gy - 0.05 * h, 0.5 * f.scale.min(5.0));
        w.effect(EffKind::Dust, x, f.gy, 0.8 * f.scale.min(5.0));
        let ids: Vec<FigId> = w
            .figs()
            .filter(|o| !o.giant && o.stowed.is_none() && (o.x - x).abs() < 1.8 * h && (o.y.max(o.gy) - f.gy).abs() < 0.5 * h)
            .map(|o| o.id)
            .collect();
        for id in ids {
            w.with_fig(id, |o, _w| {
                let k = 1.0 - (o.x - x).abs() / (1.8 * h);
                let s = (o.h / 72.0).sqrt();
                let away = sgn(o.x - x);
                let (vx, vy) = (away * 600.0 * k * s, -(700.0 + 900.0 * k) * s);
                if o.mode == RAG {
                    o.rag_impulse(vx, vy, None, None);
                } else {
                    o.to_rag(vx, vy, away * uni(2.0, 6.0), true, None, 0.0);
                }
            });
        }
        f.override_pose(0.4, OvrPose::Fixed(P::hero_land()), 26.0, 0.0, 0.7);
    }
    hold_k(0.3, P::stance, 20.0).await;
}
