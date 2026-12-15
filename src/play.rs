//! Building things and playing in them (ported from play.py). Activities are
//! async fns (one `frame().await` per frame), like the ones in behave.rs.
//!
//! Buildings are referred to by id and looked up again every frame
//! (`w.structure(sid)`); when one is gone the activity stops.
use std::f32::consts::PI;

use crate::act::{HO, HoldOpt, OnDrop, boxed, cx, fig, frame, hold_k, hold_opt, world};
use crate::behave::{self, Opt, a_walk, add, air_pose};
use crate::figure::{Figure, OvrPose};
use crate::modes::*;
use crate::poses::{self as P, Pose, Style};
use crate::structures::{self as S, KINDS, Structure};
use crate::util::*;
use crate::world::{EffKind, Plat, World};

use crate::figure::g;

fn on_floor(f: &Figure) -> bool {
    f.mode == GROUND && f.plat == "floor"
}

fn alive(w: &World, sid: &str) -> bool {
    w.structure(sid).map(|s| s.alive).unwrap_or(false)
}

fn smooth(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// x0, x1 of the platform `pid` near x (tolerance tol).
fn plat_span(w: &World, pid: &str, x: f32, tol: f32) -> Option<(f32, f32)> {
    w.find_plat(pid, x, tol).map(|p| (p.x0, p.x1))
}

// ------------------------------------------------------------- getting about
/// A small jump to (tx, ty) peaking h*H above the higher end.
pub async fn hop(tx: f32, ty: f32, hh: f32) -> bool {
    {
        let f = fig();
        f.facing = sgn(tx - f.x);
    }
    hold_k(0.1, |_| P::crouch(0.6), 26.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return false;
        }
        let h = f.h;
        let y0 = f.gy;
        let apex = y0.min(ty) - hh * h;
        let vy0 = -(2.0 * g() * (y0 - apex).max(1.0)).sqrt();
        let t = -vy0 / g() + (2.0 * (ty - apex).max(1.0) / g()).sqrt();
        f.launch((tx - f.x) / t, vy0, ty > y0 + 2.0);
    }
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            f.target = air_pose(f);
        }
        frame().await;
    }
    fig().mode == GROUND
}

/// From the floor, climb the ladder to platform `key` and step onto it.
pub async fn climb_up(sid: &str, key: &str) -> bool {
    let (lx, top, sx, pid) = {
        let (f, w) = cx();
        let Some(s) = w.structure(sid) else { return false };
        let Some((lx, top)) = s.ladder(key) else { return false };
        if !on_floor(f) {
            return false;
        }
        (lx, top, s.x, s.pid(key))
    };
    a_walk(lx, false, 12.0).await;
    let face = {
        let f = fig();
        if !on_floor(f) || (f.x - lx).abs() > 3.0 {
            return false;
        }
        let face = if (sx - lx).abs() > 2.0 { sgn(sx - lx) } else { f.facing };
        f.facing = face;
        face
    };
    hold_k(0.12, |_| P::crouch(0.5), 24.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return false;
        }
        f.mode = CLIMB;
        f.plat.clear();
    }
    let mut ph = 0.0;
    loop {
        {
            let (f, w) = cx();
            let h = f.h;
            if !(f.mode == CLIMB && f.gy > top + 0.02 * h) {
                break;
            }
            if !alive(w, sid) {
                f.to_air(0.0, 0.0);
                return false;
            }
            f.x = lx;
            f.facing = face;
            ph += f.dt * 8.0;
            f.gy = top.max(f.gy - 1.6 * h * f.dt);
            f.target = P::climb(ph);
            f.k = 22.0;
        }
        frame().await;
    }
    let (tx, x0) = {
        let (f, w) = cx();
        if f.mode != CLIMB {
            return false;
        }
        let Some((p0, p1)) = w.platforms.iter().find(|q| q.pid == pid).map(|q| (q.x0, q.x1)) else {
            f.to_air(0.0, 0.0);
            return false;
        };
        // step off the ladder onto the platform
        let h = f.h;
        (clamp(lx, p0 + 0.25 * h, p1 - 0.25 * h), f.x)
    };
    let mut t = 0.0;
    loop {
        {
            let f = fig();
            if !(t < 0.2 && f.mode == CLIMB) {
                break;
            }
            let u = t / 0.2;
            f.x = x0 + (tx - x0) * u;
            f.gy = top - (u * PI).sin() * 0.12 * f.h;
            f.target = P::crouch(0.6);
            f.k = 20.0;
        }
        frame().await;
        t += fig().dt;
    }
    let f = fig();
    if f.mode != CLIMB {
        return false;
    }
    f.x = tx;
    f.gy = top;
    f.mode = GROUND;
    f.plat = pid;
    true
}

/// From platform `key`, climb down its ladder to the floor.
pub async fn climb_down(sid: &str, key: &str) -> bool {
    let (lx, sx, span) = {
        let (f, w) = cx();
        let Some(s) = w.structure(sid) else { return false };
        let Some((lx, _top)) = s.ladder(key) else { return false };
        if f.mode != GROUND || f.plat != s.pid(key) {
            return false;
        }
        let Some(span) = plat_span(w, &f.plat, f.x, 0.1 * f.h) else { return false };
        (lx, s.x, span)
    };
    let h = fig().h;
    a_walk(clamp(lx, span.0 + 0.25 * h, span.1 - 0.25 * h), false, 12.0).await;
    let (face, x0) = {
        let f = fig();
        if f.mode != GROUND {
            return false;
        }
        let face = if (sx - lx).abs() > 2.0 { sgn(sx - lx) } else { f.facing };
        f.mode = CLIMB;
        f.plat.clear();
        (face, f.x)
    };
    let mut t = 0.0;
    loop {
        {
            let f = fig();
            if !(t < 0.18 && f.mode == CLIMB) {
                break;
            }
            f.x = x0 + (lx - x0) * t / 0.18;
            f.facing = face;
            f.target = P::climb(0.0);
            f.k = 20.0;
        }
        frame().await;
        t += fig().dt;
    }
    let mut ph = 0.0;
    loop {
        {
            let (f, w) = cx();
            let floor = w.floor.y;
            if !(f.mode == CLIMB && f.gy < floor - 0.02 * h) {
                break;
            }
            if !alive(w, sid) {
                f.to_air(0.0, 0.0);
                return false;
            }
            f.x = lx;
            f.facing = face;
            ph -= f.dt * 9.0;
            f.gy = floor.min(f.gy + 2.0 * h * f.dt);
            f.target = P::climb(ph);
            f.k = 22.0;
        }
        frame().await;
    }
    let (f, w) = cx();
    if f.mode != CLIMB {
        return false;
    }
    f.gy = w.floor.y;
    f.mode = GROUND;
    f.plat = "floor".into();
    f.override_pose(0.12, OvrPose::Fixed(P::crouch(0.5)), 24.0, 0.0, 0.7);
    true
}

/// go_to(..., "floor"): get down off the building if we're on it, then walk.
async fn go_to_floor(sid: &str, x: f32) -> bool {
    enum Down {
        Ladder(String),
        Hop(f32),
    }
    let down = {
        let (f, w) = cx();
        if on_floor(f) {
            None
        } else {
            let pre = format!("{sid}:");
            let Some(s) = w.structure(sid) else { return false };
            if f.mode == GROUND && f.plat.starts_with(&pre) {
                let key = f.plat[pre.len()..].to_string();
                if s.ladder(&key).is_some() && chance(0.6) { Some(Down::Ladder(key)) } else { Some(Down::Hop(w.floor.y)) }
            } else {
                return false;
            }
        }
    };
    match down {
        Some(Down::Ladder(key)) => {
            if !climb_down(sid, &key).await {
                return false;
            }
        }
        Some(Down::Hop(fy)) => {
            let ok = hop(x, fy, 0.3).await;
            if !ok || !on_floor(fig()) {
                return false;
            }
        }
        None => {}
    }
    a_walk(x, false, 12.0).await;
    let f = fig();
    on_floor(f) && (f.x - x).abs() < 4.0
}

/// Get to x on `level` ("floor" or one of the building's platform keys).
pub async fn go_to(sid: String, x: f32, level: String) -> bool {
    if level == "floor" {
        return go_to_floor(&sid, x).await;
    }
    let (pid, h) = {
        let (f, w) = cx();
        let Some(s) = w.structure(&sid) else { return false };
        (s.pid(&level), f.h)
    };
    // already up there: just walk along
    let here = {
        let (f, w) = cx();
        if f.mode == GROUND && f.plat == pid { Some(plat_span(w, &pid, f.x, h)) } else { None }
    };
    if let Some(span) = here {
        let Some((x0, x1)) = span else { return false };
        a_walk(clamp(x, x0 + 0.2 * h, x1 - 0.2 * h), false, 12.0).await;
        let f = fig();
        return f.mode == GROUND && f.plat == pid;
    }
    if !on_floor(fig()) {
        let fx = fig().x;
        if !go_to_floor(&sid, fx).await {
            return false;
        }
    }
    let (ladder, py) = {
        let w = world();
        let Some(s) = w.structure(&sid) else { return false };
        (s.ladder(&level).is_some(), s.plat_y(&level))
    };
    let ok = if ladder {
        climb_up(&sid, &level).await
    } else {
        let Some(y) = py else { return false };
        let fx = fig().x;
        let tx = if (x - fx).abs() > 1.5 * h { clamp(x, fx - 6.0 * h, fx + 6.0 * h) } else { fx };
        a_walk(tx, false, 12.0).await;
        hop(x, y, 0.4).await
    };
    if !ok || fig().plat != pid {
        return false;
    }
    let span = {
        let (f, w) = cx();
        plat_span(w, &pid, f.x, h)
    };
    if let Some((x0, x1)) = span {
        a_walk(clamp(x, x0 + 0.2 * h, x1 - 0.2 * h), false, 12.0).await;
    }
    let f = fig();
    f.mode == GROUND && f.plat == pid
}

// ------------------------------------------------------------------ building
/// Start something new (sid None; kind None = any allowed kind) or carry on
/// with building `sid`, and hammer away at it.
pub async fn a_build(sid: Option<String>, kind: Option<String>) {
    let sid = match sid {
        Some(s) => s,
        None => {
            let (x, flip, kind) = {
                let (f, w) = cx();
                let kinds: Vec<String> = match kind.filter(|k| !k.is_empty()) {
                    Some(k) => vec![k],
                    None => w.build_kinds.iter().filter(|k| KINDS.contains(&k.as_str())).cloned().collect(),
                };
                if kinds.is_empty() {
                    return;
                }
                let kind = pick(&kinds);
                if !KINDS.contains(&kind.as_str()) {
                    return;
                }
                let Some((x, flip)) = S::find_site(w, &kind, f.x) else {
                    f.say("?", 0.8);
                    return;
                };
                if !on_floor(f) {
                    return;
                }
                f.say("!", 0.7);
                (x, flip, kind)
            };
            a_walk(x, false, 12.0).await;
            let (f, w) = cx();
            if !on_floor(f) {
                return;
            }
            // someone may have built here meanwhile
            match S::find_site(w, &kind, x) {
                Some((sx, _)) if (sx - x).abs() <= 3.0 * w.h => {}
                _ => return,
            }
            let Some(s) = Structure::new(&kind, x, &f.color, flip, 0, 0.0, w.h, w.floor.y) else { return };
            let id = s.id.clone();
            w.structures.push(s);
            w.structures_dirty = true;
            id
        }
    };
    let fid = {
        let (f, w) = cx();
        let Some(s) = w.structure_mut(&sid) else { return };
        s.builders.insert(f.id);
        f.inside = Some(sid.clone());
        f.id
    };
    let _finally = OnDrop::new({
        let sid = sid.clone();
        move |w: &mut World| {
            let pre = format!("{sid}:");
            if let Some(f) = w.fig_mut(fid) {
                f.tool = None;
                if f.inside.as_deref() == Some(sid.as_str()) && !f.plat.starts_with(&pre) {
                    f.inside = None;
                }
            }
            if let Some(s) = w.structure_mut(&sid) {
                s.builders.remove(&fid);
            }
        }
    });
    loop {
        let (idx, x, level) = {
            let (f, w) = cx();
            let Some(s) = w.structure(&sid) else { return };
            if !s.alive || s.done() {
                break;
            }
            let idx = s.cur;
            let (ax, level) = s.steps[idx].at;
            // more than one builder: spread out a little
            let n = s.builders.iter().position(|&b| b == f.id).unwrap_or(0);
            let jitter = n as f32 * 0.45 * f.h;
            (idx, s.wx(ax) + jitter * if idx % 2 == 1 { 1.0 } else { -1.0 }, level)
        };
        let ok = go_to(sid.clone(), x, level.to_string()).await;
        if !ok || !alive(world(), &sid) {
            return;
        }
        fig().tool = Some("hammer");
        let mut ph = uni(0.0, 1.0);
        loop {
            {
                let (f, w) = cx();
                let h = f.h;
                let Some(s) = w.structure(&sid) else { break };
                if !(s.alive && s.cur == idx && f.mode == GROUND) {
                    break;
                }
                let (tx, ty) = s.tip();
                if (tx - f.x).abs() > 0.15 * h {
                    f.facing = sgn(tx - f.x);
                }
                let (sx, sy) = f.pts[P::SH];
                let aim = clamp(((tx - sx) * f.facing).atan2(ty - sy), 0.5, 2.7);
                let old = ph;
                ph = (ph + f.dt * 3.0) % 1.0;
                let lift = if ph < 0.65 {
                    smooth(ph / 0.65) // raise the hammer
                } else {
                    (1.0 - (ph - 0.65) / 0.08).max(0.0) // bring it down, fast
                };
                if old < 0.7 && 0.7 <= ph {
                    // tok
                    let (hx, hy) = f.pts[P::FHAND];
                    let near = hypot(tx - hx, ty - hy) < 1.2 * h;
                    w.effect(EffKind::Spark, if near { tx } else { hx }, if near { ty } else { hy }, 0.3);
                    f.pose_v.torso += 2.0;
                }
                f.target = P::hammer(aim, lift, f.t);
                f.k = 34.0;
                f.zeta = 0.6;
                if S::add_work_in(w, &sid, f.dt) {
                    w.effect(EffKind::Dust, f.x, f.gy, 0.5);
                    break;
                }
            }
            frame().await;
        }
        let f = fig();
        f.tool = None;
        if f.mode != GROUND {
            return;
        }
    }
    let finished = {
        let (f, w) = cx();
        match w.structure(&sid) {
            Some(s) if s.alive && s.done() => {
                let (sx, base) = (s.x, s.base);
                w.effect(EffKind::Poof, sx, base - 0.6 * w.h, 1.2);
                f.say("!", 0.8);
                true
            }
            _ => false,
        }
    };
    if finished {
        hold_k(1.2, P::victory, 14.0).await;
        // get down off the roof / out of the attic
        let (up, tx) = {
            let f = fig();
            (f.mode == GROUND && f.plat.starts_with(&format!("{sid}:")), f.x + pick_sign() * 3.0 * f.h)
        };
        if up {
            go_to(sid.clone(), tx, "floor".into()).await;
        }
    }
}

// --------------------------------------------------------------------- playing
pub async fn a_play(sid: String) {
    let kind = {
        let w = world();
        match w.structure(&sid) {
            Some(s) if s.alive && s.done() => s.kind,
            _ => return,
        }
    };
    match kind {
        "house" => play_house(&sid).await,
        "tower" => play_tower(&sid).await,
        "slide" => play_slide(&sid).await,
        "swing" => play_swing(&sid).await,
        _ => {}
    }
}

pub fn inside_house(f: &Figure, s: &Structure) -> bool {
    let (a, b) = (s.wx(-1.3), s.wx(1.3));
    a.min(b) < f.x && f.x < a.max(b)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Thing {
    Bed,
    Chair,
    Window,
    Attic,
    Dance,
}

pub async fn play_house(sid: &str) {
    let (fid, sx, h) = {
        let (f, w) = cx();
        let Some(s) = w.structure_mut(sid) else { return };
        f.inside = Some(sid.to_string());
        s.occupants.insert(f.id);
        (f.id, s.x, f.h)
    };
    let _finally = OnDrop::new({
        let sid = sid.to_string();
        move |w: &mut World| {
            if let Some(s) = w.structure_mut(&sid) {
                s.occupants.remove(&fid);
            }
            let pre = format!("{sid}:");
            if let Some(f) = w.fig_mut(fid)
                && f.inside.as_deref() == Some(sid.as_str())
                && !f.plat.starts_with(&pre)
            {
                f.inside = None;
            }
        }
    });
    let outside = {
        let (f, w) = cx();
        let Some(s) = w.structure(sid) else { return };
        on_floor(f) && !inside_house(f, s)
    };
    if outside {
        let side = if fig().x < sx { -1.0 } else { 1.0 };
        a_walk(sx + side * 1.9 * h, false, 12.0).await; // up to the door
        if !on_floor(fig()) {
            return;
        }
        a_walk(sx + side * 0.6 * h, false, 12.0).await; // in through the door
        if !on_floor(fig()) {
            return;
        }
    }
    let mut things = [Thing::Bed, Thing::Chair, Thing::Window, Thing::Attic, Thing::Dance, Thing::Attic];
    shuffle(&mut things);
    let n = randint(2, 3) as usize;
    for &thing in &things[..n] {
        if !alive(world(), sid) {
            return;
        }
        if !on_floor(fig()) && !go_to(sid.to_string(), sx, "floor".into()).await {
            return;
        }
        // geometry of this house, looked up again (it can't move, but it can go)
        let (g, bed_y, chair_y, ridge_y, bed_pid, chair_pid, ridge_pid) = {
            let w = world();
            let Some(s) = w.structure(sid) else { return };
            (s.geo(), s.plat_y("bed"), s.plat_y("chair"), s.plat_y("ridge"), s.pid("bed"), s.pid("chair"), s.pid("ridge"))
        };
        let floor_y = world().floor.y;
        match thing {
            Thing::Bed => {
                let bx = g.wx(-0.8);
                let to_mid = sgn(sx - bx);
                a_walk(bx + to_mid * 0.75 * h, false, 12.0).await;
                let Some(by) = bed_y else { continue };
                let ok = on_floor(fig()) && hop(bx, by, 0.3).await;
                if !ok || fig().plat != bed_pid {
                    continue;
                }
                {
                    let f = fig();
                    f.facing = to_mid;
                    f.sleeping = true;
                }
                hold_k(uni(4.0, 9.0), P::sleep, 6.0).await;
                fig().sleeping = false;
                hold_k(0.5, P::sit, 8.0).await;
                hold_k(0.4, P::stretch, 8.0).await;
                hop(bx + to_mid * 0.9 * h, floor_y, 0.25).await;
            }
            Thing::Chair => {
                let cx_ = g.wx(0.31);
                let tx = g.wx(0.85);
                a_walk(cx_ - sgn(tx - cx_) * 0.55 * h, false, 12.0).await;
                let Some(cy) = chair_y else { continue };
                let ok = on_floor(fig()) && hop(cx_, cy, 0.25).await;
                if !ok || fig().plat != chair_pid {
                    continue;
                }
                fig().facing = sgn(tx - cx_);
                let (mut t, dur) = (0.0, uni(3.0, 7.0));
                loop {
                    {
                        let f = fig();
                        if !(t < dur && f.mode == GROUND) {
                            break;
                        }
                        f.target = P::sit_chair(f.t, (t % 2.4) > 1.2);
                        f.anchor_hip = true;
                        f.k = 12.0;
                    }
                    frame().await;
                    t += fig().dt;
                }
                let back = cx_ - fig().facing * 0.7 * h;
                hop(back, floor_y, 0.2).await;
            }
            Thing::Window => {
                a_walk(g.wx(-0.75), false, 12.0).await;
                if !on_floor(fig()) {
                    continue;
                }
                hold_k(uni(1.5, 3.0), look_up, 10.0).await;
                if chance(0.5) {
                    behave::a_hold_pose(P::wave, 1.4, true).await;
                }
            }
            Thing::Attic => {
                if !go_to(sid.to_string(), sx + uni(-0.4, 0.4) * h, "attic".into()).await {
                    continue;
                }
                behave::a_sit(uni(2.5, 5.0)).await;
                if fig().mode != GROUND {
                    return;
                }
                if let (true, Some(ry)) = (chance(0.45), ridge_y) {
                    // out through the hatch and onto the roof
                    let ok = hop(sx, ry, 0.5).await;
                    if ok && fig().plat == ridge_pid {
                        {
                            let (f, w) = cx();
                            f.inside = None;
                            if let Some(s) = w.structure_mut(sid) {
                                s.occupants.remove(&fid);
                            }
                            f.facing = pick_sign();
                        }
                        hold_k(uni(1.2, 2.2), P::victory, 14.0).await;
                        let side = pick_sign();
                        let land = sx + side * uni(2.8, 4.0) * h;
                        let (lo, hi) = {
                            let w = world();
                            (w.left() + h, w.right() - h)
                        };
                        if lo < land && land < hi {
                            behave::a_jump_to(land, world().floor.y).await;
                        }
                        return;
                    }
                }
                climb_down(sid, "attic").await;
            }
            Thing::Dance => behave::a_dance().await,
        }
    }
    if !on_floor(fig()) && !go_to(sid.to_string(), sx, "floor".into()).await {
        return;
    }
    let side = pick_sign();
    a_walk(sx + side * (1.3 * h + 1.0 * h), false, 12.0).await; // out through a door
}

fn look_up(t: f32) -> Pose {
    let mut p = P::stand(t, Style::Relaxed);
    p.head = 0.25 + 0.1 * (t * 0.9).sin();
    p
}

pub async fn play_tower(sid: &str) {
    if !climb_up(sid, "top").await {
        return;
    }
    for _ in 0..randint(1, 2) {
        let r = rnd();
        if r < 0.35 {
            hold_k(uni(1.0, 2.0), P::victory, 14.0).await;
        } else if r < 0.7 {
            fig().facing = pick_sign();
            hold_opt(uni(1.5, 3.0), look_out, HoldOpt { k: Some(10.0), watch: true, ..HO }).await;
        } else {
            behave::a_hold_pose(P::wave, 1.5, true).await;
        }
        if fig().mode != GROUND {
            return;
        }
    }
    let r = rnd();
    if r < 0.45 {
        // dive off with a flip
        let (span, h) = {
            let (f, w) = cx();
            (plat_span(w, &f.plat, f.x, f.h), f.h)
        };
        let Some((x0, x1)) = span else { return };
        let side = pick_sign();
        a_walk(if side > 0.0 { x1 - 0.3 * h } else { x0 + 0.3 * h }, false, 12.0).await;
        if fig().mode != GROUND {
            return;
        }
        fig().facing = side;
        hold_k(0.15, |_| P::crouch(0.9), 26.0).await;
        let r0 = {
            let f = fig();
            if f.mode != GROUND {
                return;
            }
            f.launch(side * 2.0 * h, -(2.0 * g() * 0.9 * h).sqrt(), true);
            f.flipping = true;
            f.rot
        };
        let mut t = 0.0;
        loop {
            {
                let f = fig();
                if f.mode != AIR {
                    break;
                }
                let u = clamp(t / 0.55, 0.0, 1.0);
                f.rot = r0 - side * 2.0 * PI * smooth(u);
                f.target = if u < 0.85 { P::tuck() } else { P::air_down(f.t) };
            }
            frame().await;
            t += fig().dt;
        }
    } else if r < 0.85 {
        climb_down(sid, "top").await;
    }
}

fn look_out(t: f32) -> Pose {
    let mut p = P::stand(t, Style::Hips);
    p.head = 0.08 + 0.1 * (t * 0.7).sin();
    p
}

pub async fn play_slide(sid: &str) {
    if world().structure(sid).map(|s| s.rider.is_some()).unwrap_or(true) {
        return;
    }
    if climb_up(sid, "slidetop").await {
        ride_slide(sid).await;
    }
}

/// From the top platform: sit down and whoosh down the slide.
pub async fn ride_slide(sid: &str) {
    let (fid, span) = {
        let (f, w) = cx();
        let Some(s) = w.structure(sid) else { return };
        if s.rider.is_some() || f.mode != GROUND || f.plat != s.pid("slidetop") {
            return;
        }
        let span = plat_span(w, &f.plat, f.x, f.h);
        if let Some(s) = w.structure_mut(sid) {
            s.rider = Some(f.id);
        }
        (f.id, span)
    };
    let _finally = OnDrop::new({
        let sid = sid.to_string();
        move |w: &mut World| {
            if let Some(s) = w.structure_mut(&sid)
                && s.rider == Some(fid)
            {
                s.rider = None;
            }
        }
    });
    let (x0, x1) = S::SLIDE_X;
    let Some((p0, p1)) = span else { return };
    let (g, h) = {
        let (f, w) = cx();
        let Some(s) = w.structure(sid) else { return };
        (s.geo(), f.h)
    };
    a_walk(clamp(g.wx(x0 - 0.08), p0 + 0.05 * h, p1 - 0.05 * h), false, 12.0).await;
    if fig().mode != GROUND {
        return;
    }
    let d = g.flip;
    fig().facing = d;
    hold_opt(0.35, P::sit, HoldOpt { k: Some(12.0), anchor_hip: true, ..HO }).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        if chance(0.5) {
            f.say("!", 0.6);
        }
        f.mode = CLIMB;
        f.plat.clear();
    }
    // position along the slide (H units) and speed (px/s)
    let (mut u, mut v) = (x0, 0.0f32);
    loop {
        {
            let (f, w) = cx();
            if !(f.mode == CLIMB && u < x1) {
                break;
            }
            if !alive(w, sid) {
                f.to_air(d * v * 0.5, 0.0);
                return;
            }
            let e = 0.02;
            let dy = (S::slide_y((u + e).min(x1)) - S::slide_y((u - e).max(x0))) / (2.0 * e); // dy/dx, H units
            let ang = dy.atan2(1.0); // angle below horizontal
            v += (crate::figure::g() * ang.sin() - 0.6 * v) * f.dt;
            v = v.max(0.6 * h);
            u += v * ang.cos() * f.dt / h;
            f.x = g.wx(u);
            f.gy = g.wy(S::slide_y(u.min(x1)));
            f.rot = ang * d;
            f.anchor_hip = true;
            f.target = P::ride_slide(f.t, ang);
            f.k = 16.0;
        }
        frame().await;
    }
    let roll = {
        let (f, w) = cx();
        if f.mode != CLIMB {
            return;
        }
        // off the end and onto the floor
        f.rot = 0.0;
        f.mode = GROUND;
        f.plat = "floor".into();
        f.gy = w.floor.y;
        f.to_air(d * v * 0.85, -(500.0f32.min(0.25 * v)));
        chance(0.3)
    };
    let mut t = 0.0f32;
    loop {
        {
            let f = fig();
            if f.mode != AIR {
                break;
            }
            if roll {
                f.flipping = true;
                f.rot = -d * 2.0 * PI * (t / 0.45).min(1.0);
                f.target = P::tuck();
            } else {
                f.target = air_pose(f);
            }
        }
        frame().await;
        t += fig().dt;
    }
    let cheer = {
        let f = fig();
        f.flipping = false;
        f.mode == GROUND && chance(0.5)
    };
    if cheer {
        hold_k(0.9, P::victory, 14.0).await;
    }
}

pub async fn play_swing(sid: &str) {
    let fid = {
        let (f, w) = cx();
        let Some(s) = w.structure_mut(sid) else { return };
        if s.rider.is_some() || !on_floor(f) {
            return;
        }
        s.rider = Some(f.id);
        f.id
    };
    let _finally = OnDrop::new({
        let sid = sid.to_string();
        move |w: &mut World| {
            if let Some(s) = w.structure_mut(&sid)
                && s.rider == Some(fid)
            {
                s.rider = None;
            }
        }
    });
    let seat = |w: &World| w.structure(sid).map(|s| s.seat_pos());
    let Some((sx, _)) = seat(world()) else { return };
    a_walk(sx, false, 12.0).await;
    {
        let (f, w) = cx();
        if !on_floor(f) || w.structure(sid).and_then(|s| s.rider) != Some(fid) {
            return;
        }
    }
    let d = pick_sign();
    fig().facing = d;
    hold_k(0.12, |_| P::crouch(0.6), 26.0).await;
    let y0 = {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        // hop onto the seat
        f.mode = CLIMB;
        f.plat.clear();
        f.gy
    };
    let mut t = 0.0;
    loop {
        {
            let (f, w) = cx();
            if !(t < 0.22 && f.mode == CLIMB) {
                break;
            }
            let Some((sx, sy)) = seat(w) else { break };
            let u = t / 0.22;
            f.x += (sx - f.x) * u;
            f.gy = y0 + (sy - y0) * u - (u * PI).sin() * 0.2 * f.h;
            f.anchor_hip = true;
            f.target = P::sit(f.t);
            f.k = 20.0;
        }
        frame().await;
        t += fig().dt;
    }
    let (dur, jump) = (uni(6.0, 11.0), chance(0.55));
    let mut t = 0.0;
    loop {
        {
            let (f, w) = cx();
            if f.mode != CLIMB {
                break;
            }
            let Some(s) = w.structure_mut(sid) else {
                f.to_air(0.0, 0.0);
                return;
            };
            if !s.alive {
                f.to_air(0.0, 0.0);
                return;
            }
            let fwd = s.swing_v * d > 0.0; // moving the way we face
            if t < dur {
                // pump: lean back and kick the legs out going forward, tuck going back
                let amp = 0.95;
                if s.swing_a.abs() < 0.35 && s.swing_v.abs() < 3.6 {
                    let dir = sgn(if s.swing_v.abs() > 0.05 { s.swing_v } else { d });
                    s.swing_v += dir * 2.6 * f.dt * if s.swing_a.abs() < amp { 1.0 } else { 0.0 };
                }
            } else {
                if jump && fwd && s.swing_a * d > 0.45 {
                    break; // let go at the front of the swing
                }
                s.swing_v *= 1.0 - 1.5 * f.dt; // drag the feet to stop
                if s.swing_a.abs() < 0.08 && s.swing_v.abs() < 0.3 {
                    break;
                }
            }
            let (sx, sy) = s.seat_pos();
            f.x = sx;
            f.gy = sy;
            f.rot = s.swing_a * 0.6;
            f.anchor_hip = true;
            f.target = P::swing_ride(if fwd { 1.0 } else { -1.0 });
            f.k = 10.0;
        }
        frame().await;
        t += fig().dt;
    }
    let (vx, vy) = {
        let (f, w) = cx();
        if f.mode != CLIMB {
            return;
        }
        let Some(s) = w.structure(sid) else { return };
        let l = S::SWING_LEN * f.h;
        let vx = s.swing_v * l * s.swing_a.cos();
        let vy = -s.swing_v.abs() * l * s.swing_a.abs().sin() - 200.0;
        f.rot = 0.0;
        f.mode = GROUND;
        f.plat = "floor".into();
        f.gy = w.floor.y;
        (vx, vy)
    };
    if jump && vx.abs() > 150.0 {
        {
            let f = fig();
            f.say("!", 0.6);
            f.to_air(vx * 0.9, vy.min(-350.0));
        }
        loop {
            {
                let f = fig();
                if f.mode != AIR {
                    break;
                }
                f.target = if f.vy > -200.0 { air_pose(f) } else { P::victory(f.t) };
            }
            frame().await;
        }
        if fig().mode == GROUND && chance(0.6) {
            hold_k(0.9, P::victory, 14.0).await;
        }
    } else {
        fig().to_air(0.0, -150.0);
        loop {
            {
                let f = fig();
                if f.mode != AIR {
                    break;
                }
                f.target = air_pose(f);
            }
            frame().await;
        }
    }
}

// ----------------------------------------------------------- deciding to
pub const PLAY_WEIGHT: [(&str, f32); 4] = [("house", 1.0), ("tower", 0.7), ("slide", 1.0), ("swing", 0.9)];

pub fn play_weight(kind: &str) -> f32 {
    PLAY_WEIGHT.iter().find(|(k, _)| *k == kind).map(|(_, w)| *w).unwrap_or(0.0)
}

/// Add building / playing choices to a figure's think(). `p` is the platform
/// the figure stands on.
pub fn options(f: &mut Figure, w: &mut World, p: &Plat, opts: &mut Vec<Opt>) {
    let h = f.h;
    let bw = S::build_weight(&w.build);
    if p.is_floor() {
        if bw > 0.0 {
            let todo = w
                .structures
                .iter()
                .filter(|s| s.alive && !s.done() && s.builders.len() < 3 && (s.x - f.x).abs() < 30.0 * h)
                .min_by(|a, b| (a.x - f.x).abs().total_cmp(&(b.x - f.x).abs()));
            if let Some(s) = todo {
                add(opts, if s.builders.is_empty() { 1.5 } else { 2.5 }, "build", boxed(a_build(Some(s.id.clone()), None)));
            } else if w.structures.iter().filter(|s| s.alive).count() < w.max_buildings && !w.build_kinds.is_empty() {
                add(opts, bw, "build", boxed(a_build(None, None)));
            }
        }
        for s in w.structures.iter().filter(|s| s.alive) {
            if s.done() && (s.x - f.x).abs() < 25.0 * h {
                if (s.kind == "slide" || s.kind == "swing") && s.rider.is_some() {
                    continue;
                }
                add(opts, play_weight(s.kind), "play", boxed(a_play(s.id.clone())));
            }
        }
    } else if let Some(sid) = &p.sid {
        let Some(s) = w.structure(sid) else { return };
        let key = p.pid.split_once(':').map(|(_, k)| k).unwrap_or("");
        if matches!(key, "top" | "attic" | "slidetop") && s.ladder(key).is_some() {
            let (sid, key) = (sid.clone(), key.to_string());
            add(
                opts,
                1.5,
                "play",
                boxed(async move {
                    climb_down(&sid, &key).await;
                }),
            );
        }
        if key == "slidetop" && s.rider.is_none() {
            let sid = sid.clone();
            add(opts, 4.0, "play", boxed(async move { ride_slide(&sid).await }));
        }
    }
}

#[allow(dead_code)]
fn _act_is_send() {
    fn ok<T: Send>(_: &T) {}
    ok(&a_build(None, None));
    ok(&a_play(String::new()));
    ok(&go_to(String::new(), 0.0, String::new()));
}
