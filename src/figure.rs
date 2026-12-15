//! One stick figure: physics, posing and the interactions that change them
//! (being hit, pushed, grabbed, thrown, landing). What it decides to do lives in
//! behave.rs (activities).
use std::collections::VecDeque;

use crate::act::{self, Act, ActCell};
use crate::modes::*;
use crate::poses::{self as P, Pose, Pts, P2, NJ};
use crate::util::*;
use crate::world::{EffKind, FigId, World};

/// Normal gravity, px/s^2 (snappy, not floaty). The live value is `g()`.
pub const G0: f32 = 2700.0;
static GRAVITY_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0

/// Gravity right now (px/s^2): normal gravity times the user's gravity setting.
#[inline]
pub fn g() -> f32 {
    G0 * f32::from_bits(GRAVITY_BITS.load(std::sync::atomic::Ordering::Relaxed))
}

pub fn set_gravity(mult: f32) {
    GRAVITY_BITS.store(mult.clamp(0.05, 10.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
}
pub const PIV_Y: f32 = -0.2;
/// joints recorded for speed smears
pub const TRAIL_J: [usize; 6] = [P::FHAND, P::BHAND, P::FFOOT, P::BFOOT, P::HEAD, P::HIP];
/// bones that bow with motion: (a, b, source joint for its velocity; usize::MAX = torso)
pub const SEG_BEND: [(usize, usize, usize); 9] = [
    (P::HIP, P::NECKJ, usize::MAX),
    (P::HIP, P::FKNEE, P::FKNEE),
    (P::FKNEE, P::FFOOT, P::FFOOT),
    (P::HIP, P::BKNEE, P::BKNEE),
    (P::BKNEE, P::BFOOT, P::BFOOT),
    (P::SH, P::FELBOW, P::FELBOW),
    (P::FELBOW, P::FHAND, P::FHAND),
    (P::SH, P::BELBOW, P::BELBOW),
    (P::BELBOW, P::BHAND, P::BHAND),
];
pub const BODY_SEGS: [(usize, usize); 9] = [
    (P::HIP, P::NECKJ),
    (P::HIP, P::FKNEE),
    (P::FKNEE, P::FFOOT),
    (P::HIP, P::BKNEE),
    (P::BKNEE, P::BFOOT),
    (P::SH, P::FELBOW),
    (P::FELBOW, P::FHAND),
    (P::SH, P::BELBOW),
    (P::BELBOW, P::BHAND),
];

// Ragdoll: every joint is a Verlet particle; bones are distance constraints and
// weak "muscles" pull the limbs toward a pose.
pub const RAG_H: f32 = 1.0 / 120.0;
const MUSCLE_J: [usize; 9] = [P::HEAD, P::FKNEE, P::FFOOT, P::BKNEE, P::BFOOT, P::FELBOW, P::FHAND, P::BELBOW, P::BHAND];
// hip, neck, sh, head, fknee, ffoot, bknee, bfoot, felbow, fhand, belbow, bhand
const INV_MASS: [f32; NJ] = [0.5, 0.7, 0.7, 0.9, 1.0, 1.2, 1.0, 1.2, 1.0, 1.3, 1.0, 1.3];

fn total_mass() -> f32 {
    INV_MASS.iter().map(|m| 1.0 / m).sum()
}

fn rag_bones(h: f32) -> [(usize, usize, f32); 12] {
    let t = P::TORSO * h;
    [
        (P::HIP, P::NECKJ, t),
        (P::HIP, P::SH, t * P::SHOULDER),
        (P::SH, P::NECKJ, t * (1.0 - P::SHOULDER)),
        (P::NECKJ, P::HEAD, (P::NECK + P::HEAD_R) * h),
        (P::HIP, P::FKNEE, P::THIGH * h),
        (P::FKNEE, P::FFOOT, P::SHIN * h),
        (P::HIP, P::BKNEE, P::THIGH * h),
        (P::BKNEE, P::BFOOT, P::SHIN * h),
        (P::SH, P::FELBOW, P::UPPER * h),
        (P::FELBOW, P::FHAND, P::FORE * h),
        (P::SH, P::BELBOW, P::UPPER * h),
        (P::BELBOW, P::BHAND, P::FORE * h),
    ]
}

fn rag_mins(h: f32) -> [(usize, usize, f32); 5] {
    [
        (P::HEAD, P::HIP, 0.85 * (P::TORSO + P::NECK + P::HEAD_R) * h),
        (P::FFOOT, P::HIP, 0.3 * P::LEG * h),
        (P::BFOOT, P::HIP, 0.3 * P::LEG * h),
        (P::FHAND, P::SH, 0.12 * h),
        (P::BHAND, P::SH, 0.12 * h),
    ]
}

/// How hard the mouse hits them: pushes, throws and thrown toys (1.0 = full strength).
pub const MOUSE_FORCE: f32 = 0.65;

/// How much idle "life" (sway, glances, weight shifts) each activity gets.
pub fn life_amount(act: &str) -> f32 {
    match act {
        "idle" | "watch" => 1.0,
        "" => 0.8,
        "curious" | "sit" => 0.7,
        "wave" | "scratch" => 0.5,
        "stretch" => 0.3,
        "sit_edge" => 0.8,
        "walk" | "spar" => 0.35,
        "sleep" => 0.25,
        "knocked" | "grab_cursor" => 0.2,
        "startled" | "app" | "play" => 0.4,
        "build" => 0.1,
        _ => 0.0,
    }
}

#[derive(Clone, Copy)]
pub enum OvrPose {
    Fixed(Pose),
    Func(fn(f32) -> Pose),
}

pub type Fx = (EffKind, f32, f32, f32);

pub struct Figure {
    pub id: FigId,
    pub color: String,
    pub name: String,
    pub h: f32,
    pub mode: Mode,
    pub x: f32,
    pub y: f32,
    pub gy: f32,
    pub vx: f32,
    pub vy: f32,
    pub facing: f32,
    /// drawn facing: swings smoothly through a front view
    pub face_vis: f32,
    face_v: f32,
    nz: [(f32, f32, f32, f32); 7],
    pub stride: f32,
    pub life_next: f32,
    life_w: f32,
    life_look: f32,
    pub stand_style: P::Style,
    hoff: [f32; 2],
    hvel: [f32; 2],
    neck_v: Option<(f32, f32)>,
    neck_p: (f32, f32),
    pub rot: f32,
    pub spin: f32,
    pub tumble: bool,
    pub flipping: bool,
    pub bounces: u32,
    /// platform id we stand on ("" = none)
    pub plat: String,
    pub ignore_plat: Option<String>,
    pub ignore_y: f32,
    pub pose: Pose,
    pub pose_v: Pose,
    pub target: Pose,
    pub k: f32,
    pub zeta: f32,
    pub rp: [[f32; 4]; NJ],
    pub rag_acc: f32,
    pub rag_still: f32,
    pub rag_t: f32,
    pub rag_muscle: f32,
    pub rag_hard: bool,
    pub rag_damp: f32,
    /// ragdoll joints touching a platform: (joint, platform id)
    pub contacts: Vec<(usize, String)>,
    mloc: Option<Pts>,
    grip_from: Option<P2>,
    pub blend_from: Option<Pts>,
    pub blend_t: f32,
    pub blend_dur: f32,
    pub prev_pts: Option<Pts>,
    last_vx: f32,
    pub stretch: f32,
    sdir: (f32, f32),
    pub bvel: (f32, f32),
    jvel: [(f32, f32); NJ],
    /// how far each SEG_BEND bone bows sideways (px)
    pub bends: [f32; 9],
    pub freeze: f32,
    pub shake: bool,
    pub trail: VecDeque<[P2; 6]>,
    pub ghosts: VecDeque<Pts>,
    pub speed: f32,
    /// anchor the body at the hip this frame (sitting) instead of the lowest point
    pub anchor_hip: bool,
    last_anchor_hip: bool,
    anchor_blend: f32,
    off: Option<f32>,
    pub t: f32,
    pub dt: f32,
    pub act: Option<ActCell>,
    pub act_name: &'static str,
    pub act_gen: u64,
    pub ovr_t: f32,
    pub ovr_pose: OvrPose,
    pub ovr_k: f32,
    pub ovr_vx: f32,
    pub ovr_zeta: f32,
    pub look: Option<P2>,
    pub opponent: Option<FigId>,
    pub spar_range: f32,
    pub blocking: bool,
    pub say_text: Option<&'static str>,
    pub say_t: f32,
    pub dizzy_t: f32,
    pub sleeping: bool,
    pub dodge_cd: f32,
    pub push_cd: f32,
    pub pokes: Vec<f32>,
    pub grip: Option<usize>,
    pub grip_pos: P2,
    gp: Option<P2>,
    gv: f32,
    pub pts: Pts,
    pub has_pts: bool,
    pub xf: (P2, P2),
    pub bottom: f32,
    prev_bottom: f32,
    pub bbox: (f32, f32, f32, f32),
    pub removed: bool,
    /// "hammer" while building
    pub tool: Option<&'static str>,
    /// id of the building whose inside platforms we may stand on
    pub inside: Option<String>,
    pub grabbed_ok: bool,
    /// effects made during the parallel physics pass, added to the world after
    pub fx: Vec<Fx>,
    frozen: bool,
    /// copy of the world's motion-blur setting (physics runs without the world)
    pub blur: bool,
    /// hidden grudge against the mouse, 0 (calm) .. 1 (furious): poking, pushing,
    /// grabbing, swinging and throwing raise it; it fades over a minute or so
    pub anger: f32,
    /// seconds during which hitting things counts as the user's doing (just thrown)
    pub user_hurt_t: f32,
    /// size relative to everyone else (the giant is 10)
    pub scale: f32,
    /// the giant: huge, hits like a truck, barely flinches
    pub giant: bool,
    /// seconds on fire (0 = not burning)
    pub burning: f32,
    /// how burnt, 0..1; at 1 they're ash
    pub burn_dose: f32,
    /// standing in lava this frame (burns much faster)
    pub in_lava: bool,
    /// loaded into this cannon (hidden, frozen) until it fires
    pub stowed: Option<u32>,
    /// to be removed (burnt up)
    pub dead: bool,
    /// cooldown so one flying toy doesn't hit the same figure every frame
    pub hit_cd: f32,
}

impl Figure {
    pub fn new(world: &World, id: FigId, color: &str, name: &str, x: Option<f32>) -> Figure {
        let h = world.h;
        let mut f = Figure {
            id,
            color: color.to_string(),
            name: name.to_string(),
            h,
            mode: AIR,
            x: x.unwrap_or_else(|| uni(world.left() + 2.0 * h, world.right() - 2.0 * h)),
            y: world.top() - 0.6 * h,
            gy: 0.0,
            vx: 0.0,
            vy: 0.0,
            facing: pick_sign(),
            face_vis: 1.0,
            face_v: 0.0,
            nz: std::array::from_fn(|_| (uni(0.25, 0.6), uni(0.8, 1.6), uni(0.0, 6.3), uni(0.0, 6.3))),
            stride: uni(0.9, 1.1),
            life_next: 0.0,
            life_w: 0.0,
            life_look: 0.0,
            stand_style: P::Style::Relaxed,
            hoff: [0.0; 2],
            hvel: [0.0; 2],
            neck_v: None,
            neck_p: (0.0, 0.0),
            rot: 0.0,
            spin: 0.0,
            tumble: false,
            flipping: false,
            bounces: 0,
            plat: String::new(),
            ignore_plat: None,
            ignore_y: 0.0,
            pose: P::stand0(0.0),
            pose_v: Pose::zero(),
            target: P::stand0(0.0),
            k: 14.0,
            zeta: 0.7,
            rp: [[0.0; 4]; NJ],
            rag_acc: 0.0,
            rag_still: 0.0,
            rag_t: 0.0,
            rag_muscle: 0.0,
            rag_hard: false,
            rag_damp: 0.998,
            contacts: Vec::new(),
            mloc: None,
            grip_from: None,
            blend_from: None,
            blend_t: 0.0,
            blend_dur: 0.0,
            prev_pts: None,
            last_vx: 0.0,
            stretch: 1.0,
            sdir: (1.0, 0.0),
            bvel: (0.0, 0.0),
            jvel: [(0.0, 0.0); NJ],
            bends: [0.0; 9],
            freeze: 0.0,
            shake: false,
            trail: VecDeque::with_capacity(7),
            ghosts: VecDeque::with_capacity(5),
            speed: 0.0,
            anchor_hip: false,
            last_anchor_hip: false,
            anchor_blend: 0.0,
            off: None,
            t: uni(0.0, 100.0),
            dt: 1.0 / 60.0,
            act: None,
            act_name: "",
            act_gen: 0,
            ovr_t: 0.0,
            ovr_pose: OvrPose::Fixed(P::stand0(0.0)),
            ovr_k: 20.0,
            ovr_vx: 0.0,
            ovr_zeta: 0.7,
            look: None,
            opponent: None,
            spar_range: 9.0 * h,
            blocking: false,
            say_text: None,
            say_t: 0.0,
            dizzy_t: 0.0,
            sleeping: false,
            dodge_cd: 0.0,
            push_cd: 0.0,
            pokes: Vec::new(),
            grip: None,
            grip_pos: (0.0, 0.0),
            gp: None,
            gv: 0.0,
            pts: [(0.0, 0.0); NJ],
            has_pts: false,
            xf: ((0.0, 0.0), (0.0, 0.0)),
            bottom: 0.0,
            prev_bottom: 0.0,
            bbox: (0.0, 0.0, 1.0, 1.0),
            removed: false,
            tool: None,
            inside: None,
            grabbed_ok: false,
            fx: Vec::new(),
            frozen: false,
            blur: world.blur,
            anger: 0.0,
            user_hurt_t: 0.0,
            scale: 1.0,
            giant: false,
            burning: 0.0,
            burn_dose: 0.0,
            in_lava: false,
            stowed: None,
            dead: false,
            hit_cd: 0.0,
        };
        f.face_vis = f.facing;
        f.xf = ((0.0, 0.0), (f.x, f.y));
        f.compute_points();
        f.prev_bottom = f.bottom;
        f.start(act::boxed(crate::behave::a_fall(false)), "fall");
        f
    }

    // ------------------------------------------------------------------ basics
    pub fn start(&mut self, a: Act, name: &'static str) {
        self.act = Some(ActCell(a));
        self.act_gen += 1;
        self.act_name = name;
        self.blocking = false;
        if name != "spar" {
            self.opponent = None;
        }
        if name != "sleep" {
            self.sleeping = false;
        }
    }

    /// End the current activity without starting another.
    pub fn stop(&mut self, name: &'static str) {
        self.act = None;
        self.act_gen += 1;
        self.act_name = name;
        self.blocking = false;
        self.opponent = None;
        self.sleeping = false;
    }

    pub fn override_pose(&mut self, t: f32, pose: OvrPose, k: f32, vx: f32, zeta: f32) {
        self.ovr_t = t;
        self.ovr_pose = pose;
        self.ovr_k = k;
        self.ovr_vx = vx;
        self.ovr_zeta = zeta;
    }

    /// Catch fire (no effect if already burning).
    pub fn ignite(&mut self) {
        if self.burning <= 0.0 && !self.dead {
            self.burning = 0.001;
            self.say("!!", 1.0);
            if matches!(self.mode, GROUND | AIR) {
                self.start(act::boxed(crate::behave::a_burning()), "burning");
            }
        }
    }

    /// Water: the fire goes out (the burns stay).
    pub fn extinguish(&mut self) {
        if self.burning > 0.0 {
            self.burning = 0.0;
            self.say("!", 0.8);
            if self.act_name == "burning" {
                self.stop("");
            }
        }
    }

    /// The mouse did something to us. Gets harder to raise near the top, and
    /// says so (without showing a number) when it crosses into angry/furious.
    pub fn annoy(&mut self, amount: f32) {
        let before = self.anger;
        self.anger = (self.anger + amount * (1.0 - 0.35 * self.anger)).min(1.0);
        if (before < 0.5 && self.anger >= 0.5) || (before < 0.85 && self.anger >= 0.85) {
            self.say(if self.anger >= 0.85 { "@#!" } else { "#!" }, 0.9);
        }
    }

    pub fn say(&mut self, text: &'static str, t: f32) {
        self.say_text = Some(text);
        self.say_t = t;
    }

    /// Standing on a window's title bar (not the floor, a widget or a building).
    pub fn on_window(&self, w: &World) -> bool {
        self.mode == GROUND && w.geo.contains_key(&self.plat)
    }

    pub fn center(&self) -> P2 {
        let (h, n) = (self.pts[P::HIP], self.pts[P::NECKJ]);
        ((h.0 + n.0) * 0.5, (h.1 + n.1) * 0.5)
    }

    pub fn to_world(&self, lp: P2) -> P2 {
        let ((lx, ly), (wx, wy)) = self.xf;
        let (c, s) = (self.rot.cos(), self.rot.sin());
        let (x, y) = (lp.0 - lx, lp.1 - ly);
        (wx + x * c - y * s, wy + x * s + y * c)
    }

    pub fn emit(&mut self, k: EffKind, x: f32, y: f32, s: f32) {
        self.fx.push((k, x, y, s));
    }

    // -------------------------------------------------------------------- frame
    /// The serial half of a frame: timers, activity, reactions. Returns after
    /// setting `frozen` if a hit-stop is running.
    pub fn behave(&mut self, dt: f32, w: &mut World) {
        if self.stowed.is_some() {
            self.frozen = true;
            return;
        }
        if self.burning > 0.0 {
            self.burning += dt;
            let life = if self.giant { 14.0 } else { 4.0 }; // seconds of fire until ash
            self.burn_dose += dt * if self.in_lava { 3.0 } else { 1.0 } / life;
            if self.burn_dose >= 1.0 {
                self.dead = true;
            }
        }
        self.in_lava = false;
        self.hit_cd = (self.hit_cd - dt).max(0.0);
        if self.freeze > 0.0 {
            self.freeze -= dt;
            if self.freeze <= 0.0 {
                self.shake = false;
            }
            self.frozen = true;
            return;
        }
        self.frozen = false;
        self.blur = w.blur;
        self.dt = dt;
        self.t += dt;
        self.k = 14.0;
        self.zeta = 0.7;
        self.anchor_hip = false;
        self.look = None;
        self.say_t = (self.say_t - dt).max(0.0);
        self.dizzy_t = (self.dizzy_t - dt).max(0.0);
        self.dodge_cd = (self.dodge_cd - dt).max(0.0);
        self.push_cd = (self.push_cd - dt).max(0.0);
        self.user_hurt_t = (self.user_hurt_t - dt).max(0.0);
        // grudges fade: about a minute, faster while asleep
        self.anger -= self.anger * dt / if self.sleeping { 25.0 } else { 70.0 };
        if self.mode == HELD {
            self.step_held(dt);
        } else if self.ovr_t > 0.0 {
            self.ovr_t -= dt;
            self.target = match self.ovr_pose {
                OvrPose::Fixed(p) => p,
                OvrPose::Func(f) => f(self.t),
            };
            self.k = self.ovr_k;
            self.zeta = self.ovr_zeta;
            if self.mode == GROUND {
                self.vx = self.ovr_vx;
                self.ovr_vx *= (-5.0 * dt).exp();
            }
        } else {
            if self.mode == GROUND {
                self.vx = 0.0;
            }
            if self.act.is_none() {
                crate::behave::think(self, w);
            }
            act::poll_act(self, w);
            // don't walk into lava you can see (burning ones are past caring)
            if self.mode == GROUND && self.burning <= 0.0 && !self.giant && crate::toys::lava_ahead(&w.toys, self.x, self.gy, self.vx, self.h) {
                self.vx = 0.0;
                if matches!(self.act_name, "walk" | "play" | "build" | "spar" | "") {
                    self.facing = -self.facing;
                    self.say("!", 0.6);
                    self.start(act::boxed(crate::behave::a_idle(uni(0.6, 1.2))), "idle");
                }
            }
            crate::behave::react_to_cursor(self, w);
        }
        if self.mode != HELD {
            self.check_push(w);
        }
    }

    /// The parallel half: springs, physics, joint positions, landing.
    pub fn physics(&mut self, dt: f32, w: &World) {
        if self.frozen {
            return;
        }
        if self.mode == GROUND {
            // Inertia: speeding up makes them lean back, stopping pitches them forward.
            let acc = clamp((self.vx - self.last_vx) / dt, -6000.0, 6000.0);
            let lean = acc * self.facing * 0.0022;
            self.pose_v.torso -= lean;
            self.pose_v.head += lean * 0.7;
            self.pose_v.fa += lean * 0.8;
            self.pose_v.ba += lean * 0.8;
        }
        self.last_vx = if self.mode == GROUND { self.vx } else { 0.0 };
        self.apply_look();
        self.apply_life();
        // Each joint is a damped spring chasing its target angle.
        let w0 = self.k * 1.1;
        let z2 = 2.0 * self.zeta * w0;
        let w2 = w0 * w0;
        let n = (dt * w0 / 0.35) as usize + 1;
        let h = dt / n as f32;
        let mut pose = self.pose.arr();
        let tgt = self.target.arr();
        let mut pv = self.pose_v.arr();
        for _ in 0..n {
            for i in 0..10 {
                let v = pv[i] + (w2 * (tgt[i] - pose[i]) - z2 * pv[i]) * h;
                pv[i] = v;
                pose[i] += v * h;
            }
        }
        self.pose = Pose::from_arr(pose);
        self.pose_v = Pose::from_arr(pv);
        // Turning around: swing the drawn facing through a front view (~0.15 s).
        let fw = 30.0;
        self.face_v += (fw * fw * (self.facing - self.face_vis) - 2.0 * fw * self.face_v) * dt;
        self.face_vis = clamp(self.face_vis + self.face_v * dt, -1.0, 1.0);
        match self.mode {
            GROUND => self.step_ground(dt, w),
            AIR => self.step_air(dt, w),
            RAG | HELD => self.step_particles(dt, w),
            _ => {}
        }
        self.compute_points();
        if self.mode == AIR {
            self.check_landing(w);
        }
    }

    fn noise(&self, i: usize, t: f32) -> f32 {
        let (f1, f2, p1, p2) = self.nz[i];
        0.6 * (f1 * t + p1).sin() + 0.4 * (f2 * t + p2).sin()
    }

    fn apply_life(&mut self) {
        let amt = if self.ovr_t <= 0.0 { life_amount(self.act_name) } else { 0.0 };
        if amt <= 0.0 || self.mode != GROUND {
            return;
        }
        let t = self.t;
        if t >= self.life_next {
            self.life_next = t + uni(1.8, 4.5);
            self.life_w = pick_sign() * uni(0.4, 1.0);
            self.life_look = uni(-1.0, 1.0);
        }
        let n: Vec<f32> = (0..7).map(|i| self.noise(i, if i == 4 { t * 1.3 } else { t })).collect();
        let tg = &mut self.target;
        tg.torso += 0.03 * amt * n[0];
        tg.head += amt * (0.05 * n[1] + 0.12 * self.life_look + 0.02 * (t * 1.9).sin());
        tg.fa += 0.08 * amt * n[2];
        tg.ba += 0.08 * amt * n[3];
        tg.fe += 0.06 * amt * n[4];
        if self.act_name != "walk" && self.act_name != "spar" {
            let wv = self.life_w + 0.25 * n[5];
            tg.ft += 0.09 * amt * wv;
            tg.bt -= 0.09 * amt * wv;
            tg.fk += 0.22 * amt * wv.max(0.0);
            tg.bk += 0.22 * amt * (-wv).max(0.0);
            tg.torso += 0.04 * amt * wv;
        }
    }

    fn apply_look(&mut self) {
        let Some((lx, ly)) = self.look else { return };
        if self.mode != GROUND || !self.has_pts {
            return;
        }
        let (nx, ny) = self.pts[P::NECKJ];
        if (lx - nx) * self.facing < -0.3 * self.h {
            return;
        }
        let el = (ny - ly).atan2((lx - nx).abs().max(1.0));
        self.target.head += clamp(-el * 0.4, -0.4, 0.35);
    }

    pub fn watch_cursor(&mut self, w: &World, radius: f32, turn: bool) {
        let Some((cx, cy)) = w.cursor else { return };
        if hypot(cx - self.x, cy - self.gy) > radius * self.h {
            return;
        }
        self.look = Some((cx, cy));
        if turn && (cx - self.x).abs() > 0.8 * self.h && sgn(cx - self.x) != self.facing && chance(0.03) {
            self.facing = -self.facing;
        }
    }

    fn step_ground(&mut self, dt: f32, w: &World) {
        let h = self.h;
        self.x += self.vx * dt;
        self.x = clamp(self.x, w.left() + 0.2 * h, w.right() - 0.2 * h);
        self.rot = wrap(self.rot) * (-10.0 * dt).exp();
        match w.find_plat(&self.plat, self.x, 0.1 * h) {
            None => self.lose_ground_ro(true),
            Some(p) => self.gy = p.y,
        }
    }

    pub fn check_ground(&mut self, w: &mut World) {
        if self.mode != GROUND {
            return;
        }
        match w.find_plat(&self.plat, self.x, 0.1 * self.h).map(|p| p.y) {
            None => self.lose_ground(w, true, None, 0.0, false),
            Some(y) => self.gy = y,
        }
    }

    fn step_air(&mut self, dt: f32, w: &World) {
        let h = self.h;
        self.prev_bottom = self.bottom;
        self.vy = (self.vy + g() * dt).min(3200.0);
        if self.tumble {
            self.vx *= (-0.3 * dt).exp();
        }
        self.x += self.vx * dt;
        self.y += self.vy * dt;
        if self.flipping {
        } else if self.tumble {
            self.rot += self.spin * dt;
            self.spin *= (-0.4 * dt).exp();
        } else {
            self.rot = wrap(self.rot) * (-7.0 * dt).exp();
            self.spin = 0.0;
        }
        let (lo, hi) = (w.left() + 0.25 * h, w.right() - 0.25 * h);
        if self.x < lo || self.x > hi {
            let wall = if self.x < lo { w.left() } else { w.right() };
            self.x = clamp(self.x, lo, hi);
            if self.vx.abs() > 900.0 {
                self.emit(EffKind::Impact, wall, self.y, 0.8);
            }
            self.vx = -self.vx * 0.25;
            self.spin = -self.spin * 0.4;
        }
        let top = w.top() + 0.75 * h;
        if self.y < top && self.vy < 0.0 {
            self.y = top;
            if self.vy < -1000.0 {
                self.emit(EffKind::Impact, self.x, w.top() + 4.0, 0.7);
            }
            self.vy = -self.vy * 0.3;
        }
    }

    pub fn compute_points(&mut self) {
        let h = self.h;
        let facing = if matches!(self.mode, GROUND | AIR | CLIMB) { self.face_vis } else { self.facing };
        let loc = P::fk(&self.pose, h, facing);
        let (c, s) = (self.rot.cos(), self.rot.sin());
        let half = P::LINE * h * 0.5;
        let hr = P::HEAD_R * h;
        let mut pts: Pts;
        if self.mode == GROUND || self.mode == CLIMB {
            let rp: Pts = loc.map(|(x, y)| (x * c - y * s, x * s + y * c));
            let want = if self.anchor_hip {
                half
            } else {
                (rp.iter().map(|p| p.1).fold(f32::MIN, f32::max) + half).max(rp[P::HEAD].1 + hr)
            };
            if self.anchor_hip != self.last_anchor_hip {
                self.last_anchor_hip = self.anchor_hip;
                self.anchor_blend = 0.4;
            }
            match self.off {
                None => self.off = Some(want),
                Some(o) => {
                    let kk = if self.anchor_blend > 0.0 { 7.0 } else { 40.0 };
                    self.off = Some(o + (want - o) * (1.0 - (-kk * self.dt).exp()));
                }
            }
            self.anchor_blend = (self.anchor_blend - self.dt).max(0.0);
            let (hx, hy) = (self.x, self.gy - self.off.unwrap());
            pts = rp.map(|(x, y)| (x + hx, y + hy));
            self.xf = ((0.0, 0.0), (hx, hy));
        } else if self.mode == RAG || self.mode == HELD {
            pts = self.rp.map(|p| (p[0], p[1]));
            let (hx, hy) = pts[P::HIP];
            self.x = hx;
            self.xf = ((0.0, 0.0), (hx, hy));
        } else {
            let (lx, ly) = (0.0, PIV_Y * h);
            let (wx, wy) = (self.x, self.y);
            pts = loc.map(|(x, y)| (wx + (x - lx) * c - (y - ly) * s, wy + (x - lx) * s + (y - ly) * c));
            self.xf = ((lx, ly), (wx, wy));
        }
        self.bottom = (pts.iter().map(|p| p.1).fold(f32::MIN, f32::max) + half).max(pts[P::HEAD].1 + hr);
        if matches!(self.mode, GROUND | AIR | CLIMB) {
            // Head lag: the head trails the body's accelerations and settles.
            let (nx, ny) = pts[P::NECKJ];
            let fdt = self.dt.max(1e-3);
            if self.neck_v.is_none() {
                self.neck_v = Some((0.0, 0.0));
                self.neck_p = (nx, ny);
            }
            let nv = self.neck_v.unwrap();
            let (vx, vy) = ((nx - self.neck_p.0) / fdt, (ny - self.neck_p.1) / fdt);
            let ax = clamp((vx - nv.0) / fdt, -8000.0, 8000.0);
            let ay = clamp((vy - nv.1) / fdt, -8000.0, 8000.0);
            self.neck_v = Some((vx, vy));
            self.neck_p = (nx, ny);
            let (om, ze) = (20.0, 0.45);
            let lim = 0.07 * h;
            for (i, a) in [(0, ax), (1, ay)] {
                self.hvel[i] += (-om * om * self.hoff[i] - 2.0 * ze * om * self.hvel[i] - a) * fdt;
                self.hoff[i] = clamp(self.hoff[i] + self.hvel[i] * fdt, -lim, lim);
            }
            pts[P::HEAD].0 += self.hoff[0];
            pts[P::HEAD].1 += self.hoff[1];
        } else {
            self.neck_v = None;
            self.hoff = [0.0; 2];
            self.hvel = [0.0; 2];
        }
        if self.blend_t > 0.0 {
            if let Some(bf) = self.blend_from {
                let u = 1.0 - self.blend_t / self.blend_dur;
                let e = u * u * (3.0 - 2.0 * u);
                for i in 0..NJ {
                    pts[i] = (bf[i].0 + (pts[i].0 - bf[i].0) * e, bf[i].1 + (pts[i].1 - bf[i].1) * e);
                }
                self.blend_t -= self.dt;
            }
        }
        // Squash & stretch: fast bodies stretch along their motion.
        let (bvx, bvy) = match self.mode {
            RAG => {
                let hp = self.rp[P::HIP];
                ((hp[0] - hp[2]) / RAG_H, (hp[1] - hp[3]) / RAG_H)
            }
            AIR => (self.vx, self.vy),
            GROUND => (self.vx, 0.0),
            _ => (0.0, 0.0),
        };
        let sp = if self.blur { hypot(bvx, bvy) } else { 0.0 };
        let want = if sp > 900.0 { 1.0 + ((sp - 900.0) / 3000.0).min(0.35) } else { 1.0 };
        self.stretch += (want - self.stretch) * 0.5;
        if sp > 1.0 {
            self.sdir = (bvx / sp, bvy / sp);
        }
        if self.stretch > 1.02 {
            let (ux, uy) = self.sdir;
            let (hx, hy) = pts[P::HIP];
            let (nx, ny) = pts[P::NECKJ];
            let (cx, cy) = ((hx + nx) * 0.5, (hy + ny) * 0.5);
            let (a, b) = (self.stretch, 1.0 / self.stretch.sqrt());
            for p in pts.iter_mut() {
                let (dx, dy) = (p.0 - cx, p.1 - cy);
                let al = dx * ux + dy * uy;
                let (px, py) = (dx - al * ux, dy - al * uy);
                *p = (cx + al * ux * a + px * b, cy + al * uy * a + py * b);
            }
        }
        if self.has_pts {
            let prev = self.pts;
            let (ox, oy) = prev[P::HIP];
            let (nx, ny) = pts[P::HIP];
            let fdt = self.dt.max(1e-3);
            self.speed += (hypot(nx - ox, ny - oy) / fdt - self.speed) * 0.5;
            let (bx, by) = ((nx - ox) / fdt, (ny - oy) / fdt);
            self.bvel = (clamp(bx, -4000.0, 4000.0), clamp(by, -4000.0, 4000.0));
            for j in [P::NECKJ, P::FKNEE, P::FFOOT, P::BKNEE, P::BFOOT, P::FELBOW, P::FHAND, P::BELBOW, P::BHAND] {
                let ((jx, jy), (px, py)) = (pts[j], prev[j]);
                self.jvel[j] = (clamp((jx - px) / fdt - bx, -3000.0, 3000.0), clamp((jy - py) / fdt - by, -3000.0, 3000.0));
            }
            // Bones bow against their motion, like curved hand-drawn limbs.
            for (i, &(a, b, src)) in SEG_BEND.iter().enumerate() {
                let ((ax, ay), (ex, ey)) = (pts[a], pts[b]);
                let (dx, dy) = (ex - ax, ey - ay);
                let l = hypot(dx, dy).max(1e-3);
                let (nxv, nyv) = (-dy / l, dx / l);
                let off = if src == usize::MAX {
                    let (vx, vy) = self.bvel;
                    -(vx * nxv + vy * nyv) * 0.006 - self.pose_v.torso * self.facing * l * 0.012
                } else {
                    let (vx, vy) = self.jvel[src];
                    -(vx * nxv + vy * nyv) * 0.010
                };
                let off = clamp(off, -0.3 * l, 0.3 * l);
                self.bends[i] += (off - self.bends[i]) * 0.5;
            }
            self.prev_pts = Some(prev);
        } else {
            self.prev_pts = None;
        }
        self.pts = pts;
        self.has_pts = true;
        if self.trail.len() >= 6 {
            self.trail.pop_front();
        }
        self.trail.push_back(TRAIL_J.map(|j| pts[j]));
        if self.blur && self.speed > 1100.0 && (self.mode == RAG || (self.mode == AIR && self.tumble)) {
            if ((self.t * 60.0) as i64) % 2 == 0 {
                if self.ghosts.len() >= 4 {
                    self.ghosts.pop_front();
                }
                self.ghosts.push_back(pts);
            }
        } else {
            self.ghosts.pop_front();
        }
        let pad = hr + half + 2.0;
        let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        let mut grow = |p: &P2| {
            x0 = x0.min(p.0);
            x1 = x1.max(p.0);
            y0 = y0.min(p.1);
            y1 = y1.max(p.1);
        };
        pts.iter().for_each(&mut grow);
        self.trail.iter().for_each(|fr| fr.iter().for_each(&mut grow));
        self.ghosts.iter().for_each(|g| g.iter().for_each(&mut grow));
        let (mut x0, mut x1, mut y0, y1) = (x0 - pad, x1 + pad, y0 - pad, y1 + pad);
        if self.say_t > 0.0 || self.sleeping || self.dizzy_t > 0.0 {
            let (hx, hy) = pts[P::HEAD];
            x0 = x0.min(hx - 0.6 * h);
            x1 = x1.max(hx + 0.7 * h);
            y0 = y0.min(hy - 1.05 * h);
        }
        if self.burning > 0.0 {
            let f = (0.45 * h).max(10.0);
            x0 -= f * 0.5;
            x1 += f * 0.5;
            y0 -= f;
        }
        if self.tool.is_some() {
            let (hx, hy) = pts[P::FHAND];
            x0 = x0.min(hx - 0.35 * h);
            x1 = x1.max(hx + 0.35 * h);
            y0 = y0.min(hy - 0.35 * h);
        }
        self.bbox = (x0, y0, x1, y1);
    }

    fn check_landing(&mut self, w: &World) {
        if self.vy <= 0.0 {
            return;
        }
        // stop ignoring the platform we jumped down from only once we are fully past it
        if self.ignore_plat.is_some() && self.prev_bottom > self.ignore_y + 6.0 {
            self.ignore_plat = None;
        }
        let (pb, nb) = (self.prev_bottom, self.bottom);
        let mut best: Option<&crate::world::Plat> = None;
        for p in &w.platforms {
            if Some(&p.pid) == self.ignore_plat.as_ref() {
                continue;
            }
            if let Some(pr) = &p.private {
                if Some(pr) != self.inside.as_ref() {
                    continue;
                }
            }
            if p.x0 <= self.x && self.x <= p.x1 && pb <= p.y + 1.0 && nb >= p.y && best.map(|b| p.y < b.y).unwrap_or(true) {
                best = Some(p);
            }
        }
        if best.is_none() && nb >= w.floor.y {
            best = Some(&w.floor);
        }
        if let Some(p) = best {
            let (pid, py) = (p.pid.clone(), p.y);
            self.land(&pid, py);
        }
    }

    fn land(&mut self, pid: &str, py: f32) {
        let h = self.h;
        let impact = self.vy;
        let (hx, _) = self.to_world((0.0, 0.0));
        if self.tumble && impact > 1100.0 && self.bounces < 2 {
            self.bounces += 1;
            self.y -= self.bottom - py;
            self.vy = -impact * 0.2;
            self.vx *= 0.7;
            self.spin *= 0.7;
            self.emit(EffKind::Dust, hx, py, 0.8);
            if impact > 1700.0 {
                self.emit(EffKind::Impact, hx, py - 0.15 * h, 0.7);
            }
            return;
        }
        let crash = (self.tumble && (impact > 450.0 || wrap(self.rot).abs() > 1.0)) || impact > 2600.0;
        self.mode = GROUND;
        self.plat = pid.to_string();
        self.gy = py;
        self.x = hx;
        self.off = None;
        self.vy = 0.0;
        self.spin = 0.0;
        self.ignore_plat = None;
        self.tumble = false;
        self.flipping = false;
        self.bounces = 0;
        if crash {
            self.emit(EffKind::Impact, hx, py - 0.2 * h, 0.9);
            self.emit(EffKind::Dust, hx, py, 1.0);
            let slide = self.vx * 0.55;
            self.vx = 0.0;
            self.start(act::boxed(crate::behave::a_knocked(slide)), "knocked");
            return;
        }
        self.vx = 0.0;
        let k = (impact / 2000.0).min(1.0);
        self.pose_v.fk += 16.0 * k;
        self.pose_v.bk += 16.0 * k;
        self.pose_v.torso += 7.0 * k;
        self.pose_v.head -= 6.0 * k;
        self.pose_v.fa -= 9.0 * k;
        self.pose_v.ba -= 9.0 * k;
        if impact > 1500.0 {
            self.emit(EffKind::Dust, hx, py, 1.0);
            self.override_pose(0.45, OvrPose::Fixed(P::hero_land()), 30.0, 0.0, 0.7);
        } else if impact > 600.0 {
            self.override_pose(0.16, OvrPose::Fixed(P::crouch(0.75)), 30.0, 0.0, 0.7);
        } else if impact > 150.0 {
            self.override_pose(0.08, OvrPose::Fixed(P::crouch(0.35)), 30.0, 0.0, 0.7);
        }
    }

    pub fn to_air(&mut self, vx: f32, vy: f32) {
        let (px, py) = self.to_world((0.0, PIV_Y * self.h));
        self.mode = AIR;
        self.x = px;
        self.y = py;
        self.vx = vx;
        self.vy = vy;
        self.ignore_plat = None;
        self.bounces = 0;
        self.prev_bottom = self.bottom;
    }

    pub fn launch(&mut self, vx: f32, vy: f32, ignore: bool) {
        let (plat, gy) = (self.plat.clone(), self.gy);
        self.to_air(vx, vy);
        self.tumble = false;
        self.flipping = false;
        if ignore {
            self.ignore_plat = Some(plat);
            self.ignore_y = gy;
        }
    }

    /// Knocked off our feet with a velocity (e.g. the ground shook).
    pub fn lose_ground_vel(&mut self, vx: f32, vy: f32) {
        if self.mode != GROUND {
            return;
        }
        self.to_air(vx, vy);
        self.tumble = false;
        self.start(act::boxed(crate::behave::a_fall(true)), "fall");
    }

    /// Lost our footing during the physics pass (no world writes needed).
    fn lose_ground_ro(&mut self, scared: bool) {
        if self.mode != GROUND {
            return;
        }
        self.to_air(self.vx, 0.0);
        self.tumble = false;
        if scared && chance(0.6) {
            self.say("!", 0.7);
        }
        self.start(act::boxed(crate::behave::a_fall(scared)), "fall");
    }

    pub fn lose_ground(&mut self, _w: &mut World, scared: bool, vx: Option<f32>, vy: f32, tumble: bool) {
        if self.mode != GROUND {
            return;
        }
        if tumble {
            let vx = vx.unwrap_or(self.vx);
            self.to_rag(vx, vy, sgn(vx) * uni(2.0, 4.0), true, None, 0.0);
            if scared && chance(0.6) {
                self.say("!", 0.7);
            }
            return;
        }
        self.to_air(vx.unwrap_or(self.vx), vy);
        self.tumble = false;
        if scared && chance(0.6) {
            self.say("!", 0.7);
        }
        self.start(act::boxed(crate::behave::a_fall(scared)), "fall");
    }

    /// The window we're standing on moved by (dx, dy) at (vxw, vyw) px/s.
    pub fn carried(&mut self, w: &mut World, dx: f32, dy: f32, vxw: f32, vyw: f32) {
        if vyw > 1100.0 {
            self.lose_ground(w, true, None, 0.0, false);
            return;
        }
        if vxw.abs() > 2600.0 || vyw < -2600.0 {
            self.lose_ground(w, true, Some(vxw * 0.45), (vyw * 0.35).min(-250.0), true);
            for p in self.rp.iter_mut() {
                p[0] += dx;
                p[1] += dy;
                p[2] += dx;
                p[3] += dy;
            }
            return;
        }
        self.x += dx;
        self.gy += dy;
        if (vxw.abs() > 350.0 || vyw.abs() > 350.0) && self.act_name != "knocked" && self.act_name != "sleep" && self.ovr_t <= 0.05 {
            self.override_pose(0.4, OvrPose::Func(P::balance), 18.0, 0.0, 0.5);
            let k = clamp(vxw / 1500.0, -1.0, 1.0) * self.facing;
            self.pose_v.torso -= 6.0 * k;
        }
    }

    // ---------------------------------------------------------- held by mouse
    pub fn nearest_joint(&self, x: f32, y: f32) -> usize {
        let (mut best, mut bd) = (P::NECKJ, 1e9);
        for j in [P::HEAD, P::FHAND, P::BHAND, P::FFOOT, P::BFOOT] {
            let (jx, jy) = self.pts[j];
            let d = hypot(jx - x, jy - y);
            if d < bd {
                best = j;
                bd = d;
            }
        }
        if seg_dist(x, y, self.pts[P::HIP], self.pts[P::NECKJ]) < bd - 2.0 {
            best = P::NECKJ;
        }
        best
    }

    pub fn grab(&mut self, joint: usize, pos: P2) {
        if self.mode != RAG {
            self.to_rag(0.0, 0.0, 0.0, true, None, 0.0);
        }
        self.mode = HELD;
        self.inside = None;
        self.tool = None;
        self.annoy(0.06);
        self.stop("held");
        self.ovr_t = 0.0;
        self.grip = Some(joint);
        self.grip_pos = pos;
        self.grip_from = Some(pos);
        self.gp = None;
        self.gv = 0.0;
        self.tumble = false;
        self.flipping = false;
        if chance(0.4) {
            self.say("!", 0.5);
        }
    }

    fn step_held(&mut self, dt: f32) {
        let (gx, gy) = self.grip_pos;
        let gp = self.gp.unwrap_or((gx, gy));
        let v = hypot(gx - gp.0, gy - gp.1) / dt;
        self.gp = Some((gx, gy));
        self.gv += (v - self.gv) * (12.0 * dt).min(1.0);
        let kick = (self.gv / 1500.0 + 0.2).min(1.0);
        // being swung around makes it worse the harder you swing
        self.annoy(dt * clamp((self.gv - 600.0) / 3000.0, 0.0, 0.5));
        self.target = P::dangle(self.grip.unwrap_or(P::NECKJ), self.t, kick);
        self.k = 16.0;
        self.zeta = 0.6;
        self.rag_muscle = 7.0 - 4.0 * kick;
    }

    pub fn release(&mut self, vx: f32, vy: f32) {
        if self.mode != HELD {
            return;
        }
        let (mut vx, mut vy) = (vx * MOUSE_FORCE, vy * MOUSE_FORCE);
        let mut sp = hypot(vx, vy);
        if sp > 3400.0 {
            vx *= 3400.0 / sp;
            vy *= 3400.0 / sp;
            sp = 3400.0;
        }
        let (hx, hy) = self.pts[P::HIP];
        let (nx, ny) = self.pts[P::NECKJ];
        let upright = ny < hy - 0.15 * self.h;
        let grip = self.grip.take();
        if sp > 450.0 {
            self.annoy(clamp(sp / 5000.0, 0.0, 0.35));
            self.user_hurt_t = 3.0; // whatever they crash into next is your fault
        }
        if sp < 450.0 && upright {
            let rot = (nx - hx).atan2(-(ny - hy));
            self.blend_from = Some(self.pts);
            self.blend_t = 0.25;
            self.blend_dur = 0.25;
            self.mode = AIR;
            self.rot = rot;
            self.x = hx - rot.sin() * PIV_Y * self.h;
            self.y = hy + rot.cos() * PIV_Y * self.h;
            self.vx = vx;
            self.vy = vy;
            self.tumble = false;
            self.prev_bottom = self.bottom;
            self.start(act::boxed(crate::behave::a_fall(false)), "fall");
            return;
        }
        let h = RAG_H;
        for (i, p) in self.rp.iter_mut().enumerate() {
            let f = if Some(i) == grip { 1.0 } else { 0.55 };
            p[2] -= vx * f * h;
            p[3] -= vy * f * h;
        }
        self.mode = RAG;
        self.rag_hard = sp > 1300.0;
        self.rag_still = 0.0;
        self.rag_t = 0.0;
        if sp > 1400.0 && chance(0.5) {
            self.say("!", 0.8);
        }
        self.start(act::boxed(a_rag()), "fall");
    }

    // ------------------------------------------------------------- ragdoll
    /// Go limp from the current pose, keeping its motion plus an impulse.
    /// at/punch: an extra kick to the body parts near a point (a hit).
    pub fn to_rag(&mut self, vx: f32, vy: f32, spin: f32, hard: bool, at: Option<P2>, punch: f32) {
        if !self.has_pts {
            return;
        }
        let h = RAG_H;
        let fdt = self.dt.max(1e-3);
        let prev = self.prev_pts.unwrap_or(self.pts);
        let (cx, cy) = self.center();
        for i in 0..NJ {
            let (x, y) = self.pts[i];
            let (ox, oy) = prev[i];
            let ovx = clamp((x - ox) / fdt, -1500.0, 1500.0) * 0.6;
            let ovy = clamp((y - oy) / fdt, -1500.0, 1500.0) * 0.6;
            let mut tvx = vx + ovx - spin * (y - cy);
            let mut tvy = vy + ovy + spin * (x - cx);
            if let (Some(a), true) = (at, punch != 0.0) {
                let d = hypot(x - a.0, y - a.1);
                let f = punch * (1.0 - d / (0.6 * self.h)).max(0.0);
                tvx += vx * f;
                tvy += vy * f;
            }
            self.rp[i] = [x, y, x - tvx * h, y - tvy * h];
        }
        self.mode = RAG;
        self.inside = None;
        self.tool = None;
        self.blend_t = 0.0;
        self.rag_acc = 0.0;
        self.rag_still = 0.0;
        self.rag_t = 0.0;
        self.rag_hard = hard;
        self.contacts.clear();
        self.ovr_t = 0.0;
        self.tumble = false;
        self.flipping = false;
        self.start(act::boxed(a_rag()), "fall");
    }

    pub fn rag_impulse(&mut self, vx: f32, vy: f32, at: Option<P2>, radius: Option<f32>) {
        let h = RAG_H;
        let radius = radius.unwrap_or(0.7 * self.h);
        for p in self.rp.iter_mut() {
            let f = match at {
                Some(a) => 0.35 + 0.65 * (1.0 - hypot(p[0] - a.0, p[1] - a.1) / radius).max(0.0),
                None => 1.0,
            };
            p[2] -= vx * f * h;
            p[3] -= vy * f * h;
        }
        self.rag_still = 0.0;
    }

    fn step_particles(&mut self, dt: f32, w: &World) {
        let mut loc_pose = self.pose;
        loc_pose.torso = 0.0;
        self.mloc = Some(P::fk(&loc_pose, self.h, self.facing));
        self.rag_acc = (self.rag_acc + dt).min(0.06);
        let n = (self.rag_acc / RAG_H) as usize;
        self.rag_acc -= n as f32 * RAG_H;
        let g_from = self.grip_from.unwrap_or(self.grip_pos);
        for i in 0..n {
            let pin = if self.mode == HELD {
                let u = (i + 1) as f32 / n as f32;
                Some((g_from.0 + (self.grip_pos.0 - g_from.0) * u, g_from.1 + (self.grip_pos.1 - g_from.1) * u))
            } else {
                None
            };
            self.rag_substep(RAG_H, pin, w);
        }
        self.grip_from = Some(self.grip_pos);
        if self.mode != RAG {
            return;
        }
        self.rag_t += dt;
        let fastest = self.rp.iter().map(|p| hypot(p[0] - p[2], p[1] - p[3])).fold(0.0, f32::max) / RAG_H;
        let hp = self.rp[P::HIP];
        let hip_v = hypot(hp[0] - hp[2], hp[1] - hp[3]) / RAG_H;
        let body_down = self.contacts.iter().any(|(j, _)| matches!(*j, P::HIP | P::SH | P::NECKJ | P::HEAD));
        if self.contacts.len() >= 2 && (fastest < 90.0 || (body_down && hip_v < 50.0 && fastest < 260.0)) {
            self.rag_still += dt;
        } else {
            self.rag_still = 0.0;
        }
        if self.rag_still > 0.25 || (self.rag_t > 4.0 && !self.contacts.is_empty()) {
            self.rag_settle(w);
        }
    }

    fn rag_substep(&mut self, h: f32, pin: Option<P2>, w: &World) {
        let hh = self.h;
        let g = g() * h * h;
        let damp = if self.mode == RAG { self.rag_damp } else { 0.998 };
        for p in self.rp.iter_mut() {
            let (x, y) = (p[0], p[1]);
            let (vx, vy) = ((x - p[2]) * damp, (y - p[3]) * damp);
            p[2] = x;
            p[3] = y;
            p[0] = x + vx;
            p[1] = y + vy + g;
        }
        let grip = if pin.is_some() { self.grip } else { None };
        if let (Some(gj), Some(pn)) = (grip, pin) {
            self.rp[gj][0] = pn.0;
            self.rp[gj][1] = pn.1;
        }
        // Muscles pull limbs toward the pose in the torso's frame. They're
        // internal forces, so the body as a whole is pushed back the other way.
        let m = 1.0 - (-self.rag_muscle * h).exp();
        if m > 0.0 {
            if let Some(loc) = self.mloc {
                let (hx, hy) = (self.rp[P::HIP][0], self.rp[P::HIP][1]);
                let ang = (self.rp[P::NECKJ][0] - hx).atan2(-(self.rp[P::NECKJ][1] - hy));
                let (c, s) = (ang.cos(), ang.sin());
                let (mut sx, mut sy) = (0.0, 0.0);
                for &j in MUSCLE_J.iter() {
                    if Some(j) == grip {
                        continue;
                    }
                    let (lx, ly) = loc[j];
                    let p = &mut self.rp[j];
                    let dx = (hx + lx * c - ly * s - p[0]) * m;
                    let dy = (hy + lx * s + ly * c - p[1]) * m;
                    p[0] += dx;
                    p[1] += dy;
                    let mass = 1.0 / INV_MASS[j];
                    sx += dx * mass;
                    sy += dy * mass;
                }
                if grip.is_none() {
                    let tm = total_mass();
                    let (sx, sy) = (sx / tm, sy / tm);
                    for p in self.rp.iter_mut() {
                        p[0] -= sx;
                        p[1] -= sy;
                    }
                }
            }
        }
        let bones = rag_bones(hh);
        let mins = rag_mins(hh);
        for it in 0..5 {
            for &(a, b, l) in bones.iter() {
                satisfy(&mut self.rp, a, b, l, grip, false);
            }
            for &(a, b, l) in mins.iter() {
                satisfy(&mut self.rp, a, b, l, grip, true);
            }
            if let (Some(gj), Some(pn)) = (grip, pin) {
                self.rp[gj][0] = pn.0;
                self.rp[gj][1] = pn.1;
            }
            if it < 4 {
                self.rag_project(w);
            }
        }
        self.rag_collide(w);
    }

    fn rag_project(&mut self, w: &World) {
        let hh = self.h;
        let (half, hr) = (P::LINE * hh * 0.5, P::HEAD_R * hh);
        let (l, r) = (w.left(), w.right());
        let fy0 = w.floor.y;
        for (j, p) in self.rp.iter_mut().enumerate() {
            let rad = if j == P::HEAD { hr } else { half };
            p[0] = clamp(p[0], l + rad, r - rad);
            if p[1] > fy0 - rad {
                p[1] = fy0 - rad;
                continue;
            }
            for q in &w.platforms {
                let qy = q.y - rad;
                if q.private.is_none() && q.x0 <= p[0] && p[0] <= q.x1 && p[3] <= qy + 2.0 && p[1] > qy {
                    p[1] = qy;
                    break;
                }
            }
        }
    }

    fn rag_collide(&mut self, w: &World) {
        let hh = self.h;
        let (half, hr) = (P::LINE * hh * 0.5, P::HEAD_R * hh);
        let (l, r, t) = (w.left(), w.right(), w.top());
        let mut contacts = Vec::new();
        let mut fx = Vec::new();
        let mut hurt = 0.0f32;
        for (j, p) in self.rp.iter_mut().enumerate() {
            let rad = if j == P::HEAD { hr } else { half };
            let (x, y, px, py) = (p[0], p[1], p[2], p[3]);
            if x < l + rad || x > r - rad {
                p[0] = clamp(x, l + rad, r - rad);
                p[2] = if (x - px).abs() > 0.0 { p[0] + (p[0] - px) * 0.2 } else { p[0] };
                if (x - px).abs() / RAG_H > 1100.0 && j == P::HIP {
                    fx.push((EffKind::Impact, p[0], y, 0.8));
                    hurt += 0.12;
                }
            }
            if y < t + rad {
                p[1] = t + rad;
                p[3] = p[1] + (p[1] - py) * 0.3;
            }
            let mut hit: Option<(&str, f32, f32)> = None;
            let fyl = w.floor.y - rad;
            if p[1] > fyl {
                hit = Some(("floor", fyl, w.floor.y));
            } else {
                for q in &w.platforms {
                    let qy = q.y - rad;
                    if q.private.is_none() && q.x0 <= p[0] && p[0] <= q.x1 && py <= qy + 2.0 && p[1] > qy && hit.map(|hh| qy < hh.1).unwrap_or(true) {
                        hit = Some((q.pid.as_str(), qy, q.y));
                    }
                }
            }
            if let Some((pid, hy, py_plat)) = hit {
                let vy = p[1] - py;
                if (j == P::HIP || j == P::HEAD) && vy / RAG_H > 1300.0 {
                    hurt += 0.08;
                    if vy / RAG_H > 1800.0 {
                        fx.push((EffKind::Impact, p[0], py_plat - 0.1 * hh, 0.7));
                        hurt += 0.08;
                    }
                    fx.push((EffKind::Dust, p[0], py_plat, 0.8));
                }
                p[1] = hy;
                p[3] = hy + vy * 0.08;
                p[2] = p[0] - (p[0] - px) * 0.9;
                contacts.push((j, pid.to_string()));
            }
        }
        self.contacts = contacts;
        self.fx.extend(fx);
        // slammed into the floor or a wall by the mouse (while held, or just thrown): that's worse
        if hurt > 0.0 && (self.mode == HELD || self.user_hurt_t > 0.0) {
            self.annoy(hurt.min(0.25));
        }
    }

    /// The ragdoll has come to rest: hand back to the animated body (lying down).
    fn rag_settle(&mut self, w: &World) {
        let mut votes: Vec<(String, i32)> = Vec::new();
        for (j, pid) in &self.contacts {
            let v = if matches!(*j, P::HIP | P::SH | P::NECKJ) { 3 } else { 1 };
            match votes.iter_mut().find(|(p, _)| p == pid) {
                Some(e) => e.1 += v,
                None => votes.push((pid.clone(), v)),
            }
        }
        let Some((pid, _)) = votes.into_iter().max_by_key(|(_, v)| *v) else { return };
        let (hx, _) = self.pts[P::HIP];
        let py = if pid == "floor" { Some(w.floor.y) } else { w.find_plat(&pid, hx, 0.3 * self.h).map(|p| p.y) };
        let Some(py) = py else {
            self.rag_still = 0.0;
            return;
        };
        let headx = self.pts[P::HEAD].0;
        if (hx - headx).abs() > 2.0 {
            self.facing = sgn(hx - headx);
        }
        self.blend_from = Some(self.pts);
        self.blend_t = 0.4;
        self.blend_dur = 0.4;
        self.mode = GROUND;
        self.plat = pid;
        self.gy = py;
        self.x = hx;
        self.rot = 0.0;
        self.off = None;
        self.vx = 0.0;
        self.pose = P::lie_back(self.t);
        self.pose_v = Pose::zero();
        self.target = self.pose;
        let hard = self.rag_hard;
        self.start(act::boxed(crate::behave::a_getup(hard)), "knocked");
    }

    // ------------------------------------------------------- user interaction
    pub fn poke(&mut self, w: &mut World) {
        if self.mode == HELD {
            return;
        }
        let t = self.t;
        self.pokes.retain(|p| t - p < 4.0);
        self.pokes.push(t);
        self.annoy(0.1);
        if self.sleeping {
            self.start(act::boxed(crate::behave::a_wake()), "wake");
            return;
        }
        // the angrier, the fewer pokes it takes before they go for the cursor
        let limit = if self.anger > 0.75 { 1 } else if self.anger > 0.45 { 2 } else { 3 };
        if self.pokes.len() >= limit && w.cursor_fun && self.mode == GROUND {
            self.pokes.clear();
            self.say("#!", 1.0);
            self.start(act::boxed(crate::behave::a_attack_cursor(4)), "attack");
            return;
        }
        self.say("!", 0.6);
        if self.mode == GROUND {
            self.start(act::boxed(crate::behave::a_startled()), "startled");
        }
    }

    // --------------------------------------------------------- mouse pushing
    /// With push mode on, the cursor shoves figures it runs into; no click needed.
    pub fn check_push(&mut self, w: &mut World) {
        if !w.push || self.push_cd > 0.0 || !self.has_pts || w.grabber.is_some() {
            return;
        }
        let Some(((ax, ay), (bx, by))) = w.cursor_seg else { return };
        if ax == bx && ay == by {
            return;
        }
        let (x0, y0, x1, y1) = self.bbox;
        if ax.max(bx) < x0 || ax.min(bx) > x1 || ay.max(by) < y0 || ay.min(by) > y1 {
            return;
        }
        let r = P::LINE * self.h * 0.5 + 4.0;
        let (hx, hy) = self.pts[P::HEAD];
        for i in 0..6 {
            let u = i as f32 / 5.0;
            let (px, py) = (ax + (bx - ax) * u, ay + (by - ay) * u);
            if hypot(px - hx, py - hy) < P::HEAD_R * self.h + 4.0
                || BODY_SEGS.iter().any(|&(a, b)| seg_dist(px, py, self.pts[a], self.pts[b]) < r)
            {
                let (mut vx, mut vy) = w.cursor_v;
                if hypot(vx, vy) < 30.0 {
                    vx = (bx - ax) / self.dt.max(1e-3);
                    vy = (by - ay) / self.dt.max(1e-3);
                }
                self.pushed(w, vx, vy, px, py);
                return;
            }
        }
    }

    pub fn pushed(&mut self, w: &mut World, vx: f32, vy: f32, px: f32, py: f32) {
        let h = self.h;
        let heavy = if self.giant { 0.15 } else { 1.0 };
        let (vx, vy) = (vx * MOUSE_FORCE * heavy, vy * MOUSE_FORCE * heavy);
        let s = hypot(vx, vy);
        self.push_cd = 0.15;
        if s < 40.0 {
            return;
        }
        self.annoy(clamp(s / 6000.0, 0.02, 0.15));
        if self.sleeping {
            self.say("!", 0.6);
        }
        if self.mode == RAG {
            self.rag_impulse(vx * 0.7, vy * 0.7, Some((px, py)), None);
            if s > 1500.0 {
                w.effect(EffKind::Impact, px, py, 0.7);
            }
            return;
        }
        if self.mode == AIR || self.mode == CLIMB || s > 900.0 || vy < -500.0 {
            let spin = sgn(vx) * (s / 300.0).min(9.0) * uni(0.6, 1.0);
            let lift = if self.mode == GROUND { 250.0 } else { 0.0 };
            self.to_rag(clamp(vx * 0.55, -2600.0, 2600.0), clamp(vy * 0.55, -2600.0, 2600.0) - lift, spin, s > 1300.0, Some((px, py)), 0.6);
            if s > 1500.0 {
                w.effect(EffKind::Impact, px, py, 0.8);
                self.freeze = 0.06;
                self.shake = true;
            }
            if chance(0.5) {
                self.say(pick(&["!", "!!"]), 0.6);
            }
            return;
        }
        let k = (s / 900.0).min(1.0);
        let front = sgn(vx) != self.facing;
        let d = if front { -1.0 } else { 1.0 };
        self.pose_v.torso += d * 14.0 * k;
        self.pose_v.head += d * 18.0 * k;
        self.pose_v.fa -= d * 12.0 * k;
        self.pose_v.ba -= d * 10.0 * k;
        self.pose_v.fk += 6.0 * k;
        self.pose_v.bk += 6.0 * k;
        if vy > 500.0 && py < self.pts[P::NECKJ].1 {
            self.dizzy_t = 1.2;
            w.effect(EffKind::Spark, px, py, 0.5);
            self.override_pose(0.5, OvrPose::Func(P::duck), 35.0, 0.0, 0.45);
        } else if self.act_name == "knocked" {
            self.override_pose(0.3, OvrPose::Func(P::lie_back), 9.0, clamp(vx * 0.8, -600.0, 600.0), 0.7);
        } else {
            if self.sleeping {
                self.stop("");
            }
            let lim = 700.0 * (h / 72.0).sqrt();
            let pose = if front { OvrPose::Fixed(P::hit()) } else { OvrPose::Func(P::balance) };
            self.override_pose(0.25 + 0.25 * k, pose, 16.0, clamp(vx * 0.9, -lim, lim), 0.45);
        }
    }

    // ------------------------------------------------------------- fighting
    pub fn hit_by(&self, px: f32, py: f32, r: f32) -> bool {
        let (hx, hy) = self.pts[P::HEAD];
        if hypot(px - hx, py - hy) < P::HEAD_R * self.h + r {
            return true;
        }
        seg_dist(px, py, self.pts[P::HIP], self.pts[P::NECKJ]) < r + P::LINE * self.h
    }

    /// Hit by `att` (taken out of the world while it attacks).
    pub fn take_hit(&mut self, w: &mut World, att: &mut Figure, power: i32, kind: &str, px: f32, py: f32) {
        let h = self.h;
        if self.mode == HELD {
            return;
        }
        if self.giant && !att.giant {
            // a mosquito bite: a small flinch, no knockback
            w.effect(EffKind::Spark, px, py, 0.3);
            self.pose_v.head -= 3.0;
            self.pose_v.torso -= 1.5;
            att.freeze = 0.03;
            return;
        }
        if att.giant && !self.giant {
            w.effect(EffKind::Impact, px, py, 1.6);
            w.effect(EffKind::Dust, px, py, 1.2);
            att.freeze = 0.05;
            self.freeze = 0.09;
            self.shake = true;
            let away = sgn(self.x - att.x);
            let s = (h / 72.0).sqrt();
            self.facing = -away;
            let (vx, vy) = (away * uni(1300.0, 2100.0) * s, -uni(900.0, 1500.0) * s);
            if self.mode == RAG {
                self.rag_impulse(vx, vy, Some((px, py)), None);
            } else {
                self.to_rag(vx, vy, away * uni(4.0, 8.0), true, Some((px, py)), 0.5);
            }
            if chance(0.5) {
                self.say(pick(&["!!", "@#!"]), 0.8);
            }
            return;
        }
        if self.blocking && sgn(att.x - self.x) == self.facing && kind != "uppercut" {
            w.effect(EffKind::Spark, px, py, 0.6);
            self.override_pose(0.12, OvrPose::Fixed(P::block(self.t)), 30.0, -self.facing * 1.6 * h, 0.7);
            att.freeze = 0.04;
            self.freeze = 0.04;
            return;
        }
        w.effect(EffKind::Impact, px, py, if power >= 2 { 0.9 } else { 0.6 });
        let fr = if power >= 2 { 0.11 } else { 0.065 };
        att.freeze = fr;
        self.freeze = fr;
        self.shake = true;
        let away = sgn(self.x - att.x);
        let big = (kind == "uppercut" && chance(0.55)) || (power >= 2 && chance(0.22));
        if !big {
            let p = power as f32;
            self.pose_v.torso -= 9.0 * p;
            self.pose_v.head -= 16.0 * p;
            self.pose_v.fa += 6.0;
            self.pose_v.ba += 6.0;
            self.override_pose(0.24, OvrPose::Fixed(P::hit()), 60.0, away * 1.6 * h, 0.45);
            return;
        }
        let s = (h / 72.0).sqrt();
        let (vx, vy) = if kind == "uppercut" {
            (away * 180.0 * s, -760.0 * s)
        } else {
            (away * uni(340.0, 480.0) * s, -uni(330.0, 450.0) * s)
        };
        self.facing = -away;
        if self.mode == RAG {
            self.rag_impulse(vx, vy, Some((px, py)), None);
        } else {
            self.to_rag(vx, vy, away * uni(1.5, 3.0), true, Some((px, py)), 0.3);
        }
        if chance(0.4) {
            self.say(pick(&["!", "!!", "@#!"]), 0.7);
        }
    }
}

fn satisfy(rp: &mut [[f32; 4]; NJ], a: usize, b: usize, l: f32, grip: Option<usize>, min_only: bool) {
    let (dx, dy) = (rp[b][0] - rp[a][0], rp[b][1] - rp[a][1]);
    let d = (dx * dx + dy * dy).sqrt().max(1e-6);
    if min_only && d >= l {
        return;
    }
    let wa = if Some(a) == grip { 0.0 } else { INV_MASS[a] };
    let wb = if Some(b) == grip { 0.0 } else { INV_MASS[b] };
    let sw = wa + wb;
    if sw == 0.0 {
        return;
    }
    let corr = (d - l) / (d * sw);
    rp[a][0] += dx * corr * wa;
    rp[a][1] += dy * corr * wa;
    rp[b][0] -= dx * corr * wb;
    rp[b][1] -= dy * corr * wb;
}

/// While limp: flail in the air, lie still once down (with hysteresis, so
/// flailing limbs against the floor can't make the body hop along it).
pub async fn a_rag() {
    let (mut air, mut landed) = (0.0f32, false);
    loop {
        {
            let f = act::fig();
            if f.mode != RAG {
                return;
            }
            if !f.contacts.is_empty() {
                air = 0.0;
                landed = true;
            } else {
                air += f.dt;
            }
            if landed && air < 0.3 {
                f.target = P::lie_back(f.t);
                f.rag_muscle = 0.6;
                f.rag_damp = 0.985;
            } else {
                landed = false;
                f.target = P::flail(f.t);
                f.rag_muscle = if f.rag_hard { 5.0 } else { 8.0 };
                f.rag_damp = 0.998;
            }
            f.k = 18.0;
            f.zeta = 0.6;
        }
        act::frame().await;
    }
}

