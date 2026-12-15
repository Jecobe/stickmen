"""One stick figure: physics, posing and behaviour.

Behaviour is written as generator "activities". The active one is advanced one
step per frame (each `yield` is one frame) and when it finishes, think() picks
something new. Events such as landing hard, being hit or being grabbed simply
replace the current activity.
"""
import random
import time
from collections import deque
from math import sin, cos, pi, atan2, hypot, sqrt, exp

import play
import poses as P
from world import FIGHT_LEVELS

G = 2700.0                 # gravity, px/s^2 (snappy, not floaty)
from modes import GROUND, AIR, HELD, CLIMB, RAG
PIV_Y = -0.2               # airborne rotation pivot (units of H, relative to the hip)
TRAIL_JOINTS = ("fhand", "bhand", "ffoot", "bfoot", "head", "hip")
SEG_BEND = (("hip", "neck", "torso"), ("hip", "fknee", "fknee"), ("fknee", "ffoot", "ffoot"),
            ("hip", "bknee", "bknee"), ("bknee", "bfoot", "bfoot"), ("sh", "felbow", "felbow"),
            ("felbow", "fhand", "fhand"), ("sh", "belbow", "belbow"), ("belbow", "bhand", "bhand"))
BODY_SEGS = (("hip", "neck"), ("hip", "fknee"), ("fknee", "ffoot"), ("hip", "bknee"), ("bknee", "bfoot"),
             ("sh", "felbow"), ("felbow", "fhand"), ("sh", "belbow"), ("belbow", "bhand"))


# Ragdoll: every joint is a Verlet particle; bones are distance constraints and
# weak "muscles" pull the limbs toward a pose, so thrown/held/hit figures flop
# around physically instead of spinning as one stiff shape.
RAG_H = 1 / 120.0
RAG_J = ("hip", "sh", "neck", "head", "fknee", "ffoot", "bknee", "bfoot", "felbow", "fhand", "belbow", "bhand")
MUSCLE_J = ("head", "fknee", "ffoot", "bknee", "bfoot", "felbow", "fhand", "belbow", "bhand")
INV_MASS = {"hip": 0.5, "sh": 0.7, "neck": 0.7, "head": 0.9, "fknee": 1.0, "ffoot": 1.2, "bknee": 1.0,
            "bfoot": 1.2, "felbow": 1.0, "fhand": 1.3, "belbow": 1.0, "bhand": 1.3}

TOTAL_MASS = sum(1.0 / m for m in INV_MASS.values())


def rag_bones(H):
    T = P.TORSO * H
    return (("hip", "neck", T), ("hip", "sh", T * P.SHOULDER), ("sh", "neck", T * (1 - P.SHOULDER)),
            ("neck", "head", (P.NECK + P.HEAD_R) * H),
            ("hip", "fknee", P.THIGH * H), ("fknee", "ffoot", P.SHIN * H),
            ("hip", "bknee", P.THIGH * H), ("bknee", "bfoot", P.SHIN * H),
            ("sh", "felbow", P.UPPER * H), ("felbow", "fhand", P.FORE * H),
            ("sh", "belbow", P.UPPER * H), ("belbow", "bhand", P.FORE * H))


def rag_mins(H):
    """Minimum distances, so heads don't fold into hips and limbs don't collapse."""
    return (("head", "hip", 0.85 * (P.TORSO + P.NECK + P.HEAD_R) * H), ("ffoot", "hip", 0.3 * P.LEG * H),
            ("bfoot", "hip", 0.3 * P.LEG * H), ("fhand", "sh", 0.12 * H), ("bhand", "sh", 0.12 * H))


# How much idle "life" (sway, glances, weight shifts) each activity gets.
LIFE = {"idle": 1.0, "": 0.8, "watch": 1.0, "curious": 0.7, "wave": 0.5, "stretch": 0.3, "scratch": 0.5,
        "sit": 0.7, "sit_edge": 0.8, "walk": 0.35, "spar": 0.35, "sleep": 0.25, "knocked": 0.2,
        "startled": 0.4, "app": 0.4, "grab_cursor": 0.2, "build": 0.1, "play": 0.4}


def glog(msg):
    """Cursor-grab diagnostics, in the app's log."""
    print(time.strftime("%H:%M:%S"), "grab:", msg, flush=True)


def wrap(a):
    return (a + pi) % (2 * pi) - pi


def sgn(v):
    return 1 if v >= 0 else -1


def clamp(v, a, b):
    return a if v < a else b if v > b else v


def seg_dist(px, py, a, b):
    ax, ay = a
    bx, by = b
    dx, dy = bx - ax, by - ay
    L = dx * dx + dy * dy
    u = 0.0 if L == 0 else clamp(((px - ax) * dx + (py - ay) * dy) / L, 0.0, 1.0)
    return hypot(px - (ax + u * dx), py - (ay + u * dy))


# Timing follows the hand-animated rhythm: a readable wind-up, a strike that
# lands in about two frames (at 24 fps), a held extension that settles, recovery.
MOVES = {
    # name: (wind pose, wind, strike pose, strike, hold, recover, striking joint, power, lunge)
    "jab": (P.jab_wind, 0.10, P.jab, 0.06, 0.14, 0.10, "fhand", 1, 1.6),
    "cross": (P.cross_wind, 0.13, P.cross, 0.07, 0.16, 0.12, "bhand", 1, 1.8),
    "kick": (P.kick_wind, 0.16, P.kick, 0.08, 0.20, 0.15, "ffoot", 2, 1.0),
    "uppercut": (P.upper_wind, 0.18, P.uppercut, 0.08, 0.22, 0.18, "bhand", 2, 1.4),
}


class Figure:
    def __init__(self, world, color, name="", x=None):
        self.world = world
        self.color = color
        self.name = name
        self.H = world.H
        H = self.H
        self.mode = AIR
        self.x = x if x is not None else random.uniform(world.left + 2 * H, world.right - 2 * H)
        self.y = world.top - 0.6 * H
        self.gy = 0.0
        self.vx = self.vy = 0.0
        self.facing = random.choice((-1, 1))
        self.face_vis = float(self.facing)   # drawn facing: swings smoothly through a front view
        self._face_v = 0.0
        # per-figure personality for the idle "life" layer and gait
        self._nz = [(random.uniform(0.25, 0.6), random.uniform(0.8, 1.6), random.uniform(0, 6.3),
                     random.uniform(0, 6.3)) for _ in range(7)]
        self.stride = random.uniform(0.9, 1.1)
        self._life_next = 0.0                  # idle rhythm: shift weight / glance, then hold
        self._life_w = 0.0
        self._life_look = 0.0
        self.stand_style = "relaxed"
        self._hoff = [0.0, 0.0]               # head lag (secondary motion), px
        self._hvel = [0.0, 0.0]
        self._neck_v = None
        self.rot = self.spin = 0.0
        self.tumble = False
        self.flipping = False
        self.bounces = 0
        self.plat = None
        self.ignore_plat = None
        self.ignore_y = 0.0
        self.pose = P.stand()
        self.pose_v = {k: 0.0 for k in P.KEYS}
        self.target = P.stand()
        self.k = 14.0
        self.zeta = 0.7              # pose spring damping (<1 overshoots = follow-through)
        self.ovr_zeta = 0.7
        self.rp = {}                 # ragdoll particles: name -> [x, y, prev_x, prev_y]
        self.rag_acc = self.rag_still = self.rag_t = 0.0
        self.rag_muscle = 0.0
        self.rag_hard = False
        self.rag_damp = 0.998
        self.contacts = {}
        self._mloc = None
        self._grip_from = None
        self.blend_from = None       # snapshot to cross-fade from after leaving the ragdoll
        self.blend_t = self.blend_dur = 0.0
        self.prev_pts = {}
        self._last_vx = 0.0
        self.stretch = 1.0
        self._sdir = (1.0, 0.0)
        self.bvel = (0.0, 0.0)
        self.jvel = {}
        self.bends = {}
        self.freeze = 0.0            # hit-stop
        self.shake = False
        self.trail = deque(maxlen=6) # recent hand/foot/head positions, for smears
        self.ghosts = deque(maxlen=4)
        self.speed = 0.0
        self.anchor = "lowest"
        self._last_anchor = "lowest"
        self._anchor_blend = 0.0
        self.off = None
        self.t = random.uniform(0.0, 100.0)
        self.dt = 1 / 60
        self.act = None
        self.act_name = ""
        self.ovr_t = 0.0
        self.ovr_pose = None
        self.ovr_k = 20.0
        self.ovr_vx = 0.0
        self.look = None
        self.opponent = None
        self.spar_range = 9 * H
        self.blocking = False
        self.say_text = None
        self.say_t = 0.0
        self.dizzy_t = 0.0
        self.sleeping = False
        self.dodge_cd = 0.0
        self.push_cd = 0.0
        self.pokes = []
        self.grip = None
        self.grip_pos = (0.0, 0.0)
        self.grip_base = 0.0
        self.swing = self.swing_v = 0.0
        self._gp = None
        self._gv = 0.0
        self.pts = {}
        self.xf = ((0.0, 0.0), (self.x, self.y))
        self.bottom = 0.0
        self._prev_bottom = 0.0
        self.bbox = (0.0, 0.0, 1.0, 1.0)
        self.removed = False
        self.tool = None             # "hammer" while building
        self.inside = None           # id of the building whose inside platforms we may stand on
        self.compute_points()
        self._prev_bottom = self.bottom
        self.start(self.a_fall(False), "fall")

    # ------------------------------------------------------------------ basics
    def start(self, gen, name):
        self.act = gen
        self.act_name = name
        self.blocking = False
        if name != "spar":
            self.opponent = None
        if name != "sleep":
            self.sleeping = False

    def override(self, t, pose, k=20.0, vx=0.0, zeta=0.7):
        self.ovr_t, self.ovr_pose, self.ovr_k, self.ovr_vx, self.ovr_zeta = t, pose, k, vx, zeta

    def say(self, text, t=0.8):
        self.say_text, self.say_t = text, t

    def on_window(self):
        """Standing on a window's title bar (not the floor, a widget or a building)."""
        return self.mode == GROUND and self.plat in self.world.geo

    def center(self):
        (hx, hy), (nx, ny) = self.pts["hip"], self.pts["neck"]
        return (hx + nx) * 0.5, (hy + ny) * 0.5

    def to_world(self, lp):
        (lx, ly), (wx, wy) = self.xf
        c, s = cos(self.rot), sin(self.rot)
        x, y = lp[0] - lx, lp[1] - ly
        return wx + x * c - y * s, wy + x * s + y * c

    # -------------------------------------------------------------------- frame
    def step(self, dt):
        if self.freeze > 0:
            self.freeze -= dt
            if self.freeze <= 0:
                self.shake = False
            return
        self.dt = dt
        self.t += dt
        self.k = 14.0
        self.zeta = 0.7
        self.anchor = "lowest"
        self.look = None
        self.say_t = max(0.0, self.say_t - dt)
        self.dizzy_t = max(0.0, self.dizzy_t - dt)
        self.dodge_cd = max(0.0, self.dodge_cd - dt)
        self.push_cd = max(0.0, self.push_cd - dt)
        if self.mode == HELD:
            self.step_held(dt)
        elif self.ovr_t > 0:
            self.ovr_t -= dt
            po = self.ovr_pose
            self.target = po(self.t) if callable(po) else dict(po)
            self.k = self.ovr_k
            self.zeta = self.ovr_zeta
            if self.mode == GROUND:
                self.vx = self.ovr_vx
                self.ovr_vx *= exp(-5.0 * dt)
        else:
            if self.mode == GROUND:
                self.vx = 0.0
            if self.act is None:
                self.think()
            act = self.act
            try:
                next(act)
            except StopIteration:
                if self.act is act:      # it may have handed over to a new activity
                    self.act = None
                    self.act_name = ""
            self.react_to_cursor()
        if self.mode != HELD:
            self.check_push()
        if self.mode == GROUND:
            # Inertia: speeding up makes them lean back, stopping pitches them forward.
            acc = clamp((self.vx - self._last_vx) / dt, -6000.0, 6000.0)
            lean = acc * self.facing * 0.0022
            self.pose_v["torso"] -= lean
            self.pose_v["head"] += lean * 0.7
            self.pose_v["fa"] += lean * 0.8
            self.pose_v["ba"] += lean * 0.8
        self._last_vx = self.vx if self.mode == GROUND else 0.0
        self.apply_look()
        self.apply_life()
        # Each joint is a damped spring chasing its target angle; light damping
        # gives overshoot and settle (follow-through) instead of a soft ease.
        w0 = self.k * 1.1
        z2 = 2.0 * self.zeta * w0
        w2 = w0 * w0
        n = int(dt * w0 / 0.35) + 1
        h = dt / n
        pose, tgt, pv = self.pose, self.target, self.pose_v
        for _ in range(n):
            for key in P.KEYS:
                v = pv[key] + (w2 * (tgt[key] - pose[key]) - z2 * pv[key]) * h
                pv[key] = v
                pose[key] += v * h
        # Turning around: swing the drawn facing through a front view (~0.15 s).
        fw = 30.0
        self._face_v += (fw * fw * (self.facing - self.face_vis) - 2.0 * fw * self._face_v) * dt
        self.face_vis = clamp(self.face_vis + self._face_v * dt, -1.0, 1.0)
        if self.mode == GROUND:
            self.step_ground(dt)
        elif self.mode == AIR:
            self.step_air(dt)
        elif self.mode in (RAG, HELD):
            self.step_particles(dt)
        self.compute_points()
        if self.mode == AIR:
            self.check_landing()

    def noise(self, i, t):
        f1, f2, p1, p2 = self._nz[i]
        return 0.6 * sin(f1 * t + p1) + 0.4 * sin(f2 * t + p2)

    def apply_life(self):
        """An additive layer of small, never-repeating motion: sway, glances,
        weight shifts, restless arms. Big actions get none of it."""
        amt = LIFE.get(self.act_name, 0.0) if self.ovr_t <= 0 else 0.0
        if amt <= 0 or self.mode != GROUND:
            return
        t, n, tg = self.t, self.noise, self.target
        if t >= self._life_next:                  # every few seconds: shift, glance, then hold
            self._life_next = t + random.uniform(1.8, 4.5)
            self._life_w = random.choice((-1.0, 1.0)) * random.uniform(0.4, 1.0)
            self._life_look = random.uniform(-1.0, 1.0)
        tg["torso"] += 0.03 * amt * n(0, t)
        tg["head"] += amt * (0.05 * n(1, t) + 0.12 * self._life_look + 0.02 * sin(t * 1.9))
        tg["fa"] += 0.08 * amt * n(2, t)
        tg["ba"] += 0.08 * amt * n(3, t)
        tg["fe"] += 0.06 * amt * n(4, t * 1.3)
        if self.act_name not in ("walk", "spar"):
            w = self._life_w + 0.25 * n(5, t)       # weight on one foot, then the other
            tg["ft"] += 0.09 * amt * w
            tg["bt"] -= 0.09 * amt * w
            tg["fk"] += 0.22 * amt * max(0.0, w)
            tg["bk"] += 0.22 * amt * max(0.0, -w)
            tg["torso"] += 0.04 * amt * w        # the body leans over the loaded leg

    def apply_look(self):
        if self.look is None or self.mode != GROUND or "neck" not in self.pts:
            return
        nx, ny = self.pts["neck"]
        lx, ly = self.look
        if (lx - nx) * self.facing < -0.3 * self.H:
            return
        el = atan2(ny - ly, max(abs(lx - nx), 1.0))   # elevation, positive = above
        self.target["head"] += clamp(-el * 0.4, -0.4, 0.35)

    def step_ground(self, dt):
        H, w = self.H, self.world
        self.x += self.vx * dt
        lo, hi = w.left + 0.2 * H, w.right - 0.2 * H
        if self.x < lo:
            self.x = lo
        elif self.x > hi:
            self.x = hi
        self.rot = wrap(self.rot) * exp(-10.0 * dt)
        p = w.find_plat(self.plat, self.x, 0.1 * H)
        if p is None:
            self.lose_ground(scared=True)
            return
        self.gy = p.y

    def check_ground(self):
        if self.mode != GROUND:
            return
        p = self.world.find_plat(self.plat, self.x, 0.1 * self.H)
        if p is None:
            self.lose_ground(scared=True)
        else:
            self.gy = p.y

    def step_air(self, dt):
        H, w = self.H, self.world
        self._prev_bottom = self.bottom
        self.vy = min(self.vy + G * dt, 3200.0)
        if self.tumble:
            self.vx *= exp(-0.3 * dt)
        self.x += self.vx * dt
        self.y += self.vy * dt
        if self.flipping:
            pass                                   # the flip activity drives rot
        elif self.tumble:
            self.rot += self.spin * dt
            self.spin *= exp(-0.4 * dt)
        else:
            self.rot = wrap(self.rot) * exp(-7.0 * dt)
            self.spin = 0.0
        lo, hi = w.left + 0.25 * H, w.right - 0.25 * H
        if self.x < lo or self.x > hi:
            wall = w.left if self.x < lo else w.right
            self.x = clamp(self.x, lo, hi)
            if abs(self.vx) > 900:
                w.effect("impact", wall, self.y, 0.8)
            self.vx = -self.vx * 0.25
            self.spin = -self.spin * 0.4
        top = w.top + 0.75 * H
        if self.y < top and self.vy < 0:
            self.y = top
            if self.vy < -1000:
                w.effect("impact", self.x, w.top + 4, 0.7)
            self.vy = -self.vy * 0.3

    def compute_points(self):
        H = self.H
        loc = P.fk(self.pose, H, self.face_vis if self.mode in (GROUND, AIR, CLIMB) else self.facing)
        c, s = cos(self.rot), sin(self.rot)
        half = P.LINE * H * 0.5
        hr = P.HEAD_R * H
        if self.mode in (GROUND, CLIMB):
            rp = {k: (x * c - y * s, x * s + y * c) for k, (x, y) in loc.items()}
            if self.anchor == "hip":
                want = half
            else:
                want = max(max(y for _, y in rp.values()) + half, rp["head"][1] + hr)
            if self.anchor != self._last_anchor:
                self._last_anchor = self.anchor
                self._anchor_blend = 0.4
            if self.off is None:
                self.off = want
            else:
                kk = 7.0 if self._anchor_blend > 0 else 40.0
                self.off += (want - self.off) * (1.0 - exp(-kk * self.dt))
            self._anchor_blend = max(0.0, self._anchor_blend - self.dt)
            hx, hy = self.x, self.gy - self.off
            pts = {k: (x + hx, y + hy) for k, (x, y) in rp.items()}
            self.xf = ((0.0, 0.0), (hx, hy))
        elif self.mode in (RAG, HELD):
            pts = {k: (p[0], p[1]) for k, p in self.rp.items()}
            hx, hy = pts["hip"]
            self.x, self.xf = hx, ((0.0, 0.0), (hx, hy))
        else:
            pl, pw = (0.0, PIV_Y * H), (self.x, self.y)
            lx, ly = pl
            wx, wy = pw
            pts = {k: (wx + (x - lx) * c - (y - ly) * s, wy + (x - lx) * s + (y - ly) * c)
                   for k, (x, y) in loc.items()}
            self.xf = (pl, pw)
        self.bottom = max(max(p[1] for p in pts.values()) + half, pts["head"][1] + hr)
        if self.mode in (GROUND, AIR, CLIMB):
            # Head lag: the head is a little weight on the neck, so it trails the
            # body's accelerations and settles (bobs on steps, nods on landings).
            nx, ny = pts["neck"]
            fdt = max(self.dt, 1e-3)
            if self._neck_v is None:
                self._neck_v, self._neck_p = (0.0, 0.0), (nx, ny)
            vx, vy = (nx - self._neck_p[0]) / fdt, (ny - self._neck_p[1]) / fdt
            ax = clamp((vx - self._neck_v[0]) / fdt, -8000.0, 8000.0)
            ay = clamp((vy - self._neck_v[1]) / fdt, -8000.0, 8000.0)
            self._neck_v, self._neck_p = (vx, vy), (nx, ny)
            om, ze = 20.0, 0.45
            lim = 0.07 * H
            for i, a in ((0, ax), (1, ay)):
                self._hvel[i] += (-om * om * self._hoff[i] - 2 * ze * om * self._hvel[i] - a) * fdt
                self._hoff[i] = clamp(self._hoff[i] + self._hvel[i] * fdt, -lim, lim)
            hx, hy = pts["head"]
            pts["head"] = (hx + self._hoff[0], hy + self._hoff[1])
        else:
            self._neck_v = None
            self._hoff, self._hvel = [0.0, 0.0], [0.0, 0.0]
        if self.blend_t > 0 and self.blend_from:
            # Cross-fade from where the ragdoll left the body to the animated pose.
            u = 1.0 - self.blend_t / self.blend_dur
            e = u * u * (3 - 2 * u)
            bf = self.blend_from
            pts = {k: (bf[k][0] + (x - bf[k][0]) * e, bf[k][1] + (y - bf[k][1]) * e) if k in bf else (x, y)
                   for k, (x, y) in pts.items()}
            self.blend_t -= self.dt
        # Squash & stretch: fast bodies stretch along their motion (thin across it).
        if self.mode == RAG:
            hp = self.rp["hip"]
            bvx, bvy = (hp[0] - hp[2]) / RAG_H, (hp[1] - hp[3]) / RAG_H
        elif self.mode == AIR:
            bvx, bvy = self.vx, self.vy
        elif self.mode == GROUND:
            bvx, bvy = self.vx, 0.0
        else:
            bvx = bvy = 0.0
        sp = hypot(bvx, bvy) if self.world.blur else 0.0
        self.stretch += ((1.0 + min(0.35, (sp - 900.0) / 3000.0) if sp > 900.0 else 1.0) - self.stretch) * 0.5
        if sp > 1.0:
            self._sdir = (bvx / sp, bvy / sp)
        if self.stretch > 1.02:
            ux, uy = self._sdir
            (hx, hy), (nx, ny) = pts["hip"], pts["neck"]
            cx, cy = (hx + nx) * 0.5, (hy + ny) * 0.5
            a, b = self.stretch, 1.0 / sqrt(self.stretch)
            out = {}
            for k, (x, y) in pts.items():
                dx, dy = x - cx, y - cy
                al = dx * ux + dy * uy
                px, py = dx - al * ux, dy - al * uy
                out[k] = (cx + al * ux * a + px * b, cy + al * uy * a + py * b)
            pts = out
        prev = self.pts
        if prev:
            ox, oy = prev["hip"]
            nx, ny = pts["hip"]
            fdt = max(self.dt, 1e-3)
            self.speed += (hypot(nx - ox, ny - oy) / fdt - self.speed) * 0.5
            # how fast each joint moves relative to the body (for bendy limbs)
            bx, by = (nx - ox) / fdt, (ny - oy) / fdt
            self.bvel = (clamp(bx, -4000.0, 4000.0), clamp(by, -4000.0, 4000.0))
            jv = {}
            for j in ("neck", "fknee", "ffoot", "bknee", "bfoot", "felbow", "fhand", "belbow", "bhand"):
                (jx, jy), (px_, py_) = pts[j], prev[j]
                jv[j] = (clamp((jx - px_) / fdt - bx, -3000.0, 3000.0),
                         clamp((jy - py_) / fdt - by, -3000.0, 3000.0))
            self.jvel = jv
            # Bones bow against their motion and spines bend on follow-through,
            # like the curved limbs of hand-drawn fast motion.
            bends = {}
            for a, b, src in SEG_BEND:
                (ax, ay), (ex, ey) = pts[a], pts[b]
                dx, dy = ex - ax, ey - ay
                L = hypot(dx, dy) or 1.0
                nxv, nyv = -dy / L, dx / L
                if src == "torso":
                    vx_, vy_ = self.bvel
                    off = -(vx_ * nxv + vy_ * nyv) * 0.006 - self.pose_v["torso"] * self.facing * L * 0.012
                else:
                    vx_, vy_ = jv[src]
                    off = -(vx_ * nxv + vy_ * nyv) * 0.010
                off = clamp(off, -0.3 * L, 0.3 * L)
                old = self.bends.get((a, b), 0.0)
                bends[(a, b)] = old + (off - old) * 0.5
            self.bends = bends
        self.prev_pts = prev
        self.pts = pts
        self.trail.append({j: pts[j] for j in TRAIL_JOINTS})
        if self.world.blur and self.speed > 1100 and (self.mode == RAG or (self.mode == AIR and self.tumble)):
            if int(self.t * 60) % 2 == 0:
                self.ghosts.append(dict(pts))
        elif self.ghosts:
            self.ghosts.popleft()
        xs = [p[0] for p in pts.values()] + [q[0] for fr in self.trail for q in fr.values()]
        ys = [p[1] for p in pts.values()] + [q[1] for fr in self.trail for q in fr.values()]
        for g in self.ghosts:
            xs += [g["hip"][0], g["head"][0]]
            ys += [g["hip"][1], g["head"][1]]
            xs += [q[0] for q in g.values()]
            ys += [q[1] for q in g.values()]
        pad = hr + half + 2
        x0, x1, y0, y1 = min(xs) - pad, max(xs) + pad, min(ys) - pad, max(ys) + pad
        if self.say_t > 0 or self.sleeping or self.dizzy_t > 0:
            hx, hy = pts["head"]
            x0, x1 = min(x0, hx - 0.6 * H), max(x1, hx + 0.7 * H)
            y0 = min(y0, hy - 1.05 * H)
        self.bbox = (x0, y0, x1, y1)

    def check_landing(self):
        if self.vy <= 0:
            return
        w = self.world
        if self.ignore_plat is not None and self.bottom > self.ignore_y + 6:
            self.ignore_plat = None
        pb, nb = self._prev_bottom, self.bottom
        best = None
        for p in w.platforms:
            if p.pid == self.ignore_plat or (p.private and p.private != self.inside):
                continue
            if p.x0 <= self.x <= p.x1 and pb <= p.y + 1 and nb >= p.y:
                if best is None or p.y < best.y:
                    best = p
        if best is None and nb >= w.floor.y:
            best = w.floor
        if best is not None:
            self.land(best)

    def land(self, p):
        w, H = self.world, self.H
        impact = self.vy
        hx, _ = self.to_world((0.0, 0.0))
        if self.tumble and impact > 1100 and self.bounces < 2:
            self.bounces += 1
            self.y -= self.bottom - p.y
            self.vy = -impact * 0.2
            self.vx *= 0.7
            self.spin *= 0.7
            w.effect("dust", hx, p.y, 0.8)
            if impact > 1700:
                w.effect("impact", hx, p.y - 0.15 * H, 0.7)
            return
        crash = (self.tumble and (impact > 450 or abs(wrap(self.rot)) > 1.0)) or impact > 2600
        self.mode = GROUND
        self.plat = p.pid
        self.gy = p.y
        self.x = hx
        self.off = None
        self.vy = 0.0
        self.spin = 0.0
        self.ignore_plat = None
        self.tumble = self.flipping = False
        self.bounces = 0
        if crash:
            w.effect("impact", hx, p.y - 0.2 * H, 0.9)
            w.effect("dust", hx, p.y, 1.0)
            slide = self.vx * 0.55
            self.vx = 0.0
            self.start(self.a_knocked(slide), "knocked")
            return
        self.vx = 0.0
        k = min(1.0, impact / 2000.0)               # knees and arms absorb the landing
        pv = self.pose_v
        pv["fk"] += 16 * k
        pv["bk"] += 16 * k
        pv["torso"] += 7 * k
        pv["head"] -= 6 * k
        pv["fa"] -= 9 * k
        pv["ba"] -= 9 * k
        if impact > 1500:
            w.effect("dust", hx, p.y, 1.0)
            self.override(0.45, P.hero_land(), k=30.0)
        elif impact > 600:
            self.override(0.16, P.crouch(0.75), k=30.0)
        elif impact > 150:
            self.override(0.08, P.crouch(0.35), k=30.0)

    def to_air(self, vx, vy):
        px, py = self.to_world((0.0, PIV_Y * self.H))
        self.mode = AIR
        self.x, self.y = px, py
        self.vx, self.vy = vx, vy
        self.ignore_plat = None
        self.bounces = 0
        self._prev_bottom = self.bottom

    def launch(self, vx, vy, ignore=False):
        plat, gy = self.plat, self.gy
        self.to_air(vx, vy)
        self.tumble = self.flipping = False
        if ignore:
            self.ignore_plat, self.ignore_y = plat, gy

    def lose_ground(self, scared=False, vx=None, vy=0.0, tumble=False):
        if self.mode != GROUND:
            return
        if tumble:
            vx = self.vx if vx is None else vx
            self.to_rag(vx, vy, sgn(vx) * random.uniform(2.0, 4.0))
            if scared and random.random() < 0.6:
                self.say("!", 0.7)
            return
        self.to_air(self.vx if vx is None else vx, vy)
        self.tumble = False
        if scared and random.random() < 0.6:
            self.say("!", 0.7)
        self.start(self.a_fall(scared), "fall")

    def carried(self, dx, dy, vxw, vyw):
        """The window we're standing on moved by (dx, dy) at (vxw, vyw) px/s."""
        if vyw > 1100:
            # It dropped away faster than we can fall: we're airborne where we were.
            self.lose_ground(scared=True)
            return
        if abs(vxw) > 2600 or vyw < -2600:
            self.lose_ground(scared=True, vx=vxw * 0.45, vy=min(vyw * 0.35, -250.0), tumble=True)
            for p in self.rp.values():
                p[0] += dx
                p[1] += dy
                p[2] += dx
                p[3] += dy
            return
        self.x += dx
        self.gy += dy
        if ((abs(vxw) > 350 or abs(vyw) > 350) and self.act_name not in ("knocked", "sleep")
                and self.ovr_t <= 0.05):
            self.override(0.4, P.balance, k=18.0, zeta=0.5)
            k = clamp(vxw / 1500.0, -1.0, 1.0) * self.facing
            self.pose_v["torso"] -= 6 * k               # the window yanks their feet; the body lags

    # ---------------------------------------------------------- held by mouse
    def nearest_joint(self, x, y):
        best, bd = "neck", 1e9
        for j in ("head", "fhand", "bhand", "ffoot", "bfoot"):
            jx, jy = self.pts[j]
            d = hypot(jx - x, jy - y)
            if d < bd:
                best, bd = j, d
        if seg_dist(x, y, self.pts["hip"], self.pts["neck"]) < bd - 2:
            best = "neck"
        return best

    def grab(self, joint, pos):
        if self.mode != RAG:
            self.to_rag()
        self.mode = HELD
        self.inside = None
        self.tool = None
        self.start(None, "held")
        self.ovr_t = 0.0
        self.grip = joint
        self.grip_pos = pos
        self._grip_from = pos
        self._gp = None
        self._gv = 0.0
        self.tumble = self.flipping = False
        if random.random() < 0.4:
            self.say("!", 0.5)

    def step_held(self, dt):
        gx, gy = self.grip_pos
        if self._gp is None:
            self._gp = (gx, gy)
        v = hypot(gx - self._gp[0], gy - self._gp[1]) / dt
        self._gp = (gx, gy)
        self._gv += (v - self._gv) * min(1.0, 12.0 * dt)
        kick = min(1.0, self._gv / 1500.0 + 0.2)
        self.target = P.dangle(self.grip, self.t, kick)
        self.k, self.zeta = 16.0, 0.6
        self.rag_muscle = 7.0 - 4.0 * kick          # held tight when still, floppy when shaken

    def release(self, vx, vy):
        if self.mode != HELD:
            return
        sp = hypot(vx, vy)
        if sp > 3400:
            vx, vy, sp = vx * 3400 / sp, vy * 3400 / sp, 3400.0
        hx, hy = self.pts["hip"]
        nx, ny = self.pts["neck"]
        upright = ny < hy - 0.15 * self.H
        grip = self.grip
        self.grip = None
        if sp < 450 and upright:
            # Let go gently: they get their feet under them and land normally.
            rot = atan2(nx - hx, -(ny - hy))
            self.blend_from, self.blend_t = dict(self.pts), 0.25
            self.blend_dur = 0.25
            self.mode = AIR
            self.rot = rot
            self.x = hx - sin(rot) * PIV_Y * self.H
            self.y = hy + cos(rot) * PIV_Y * self.H
            self.vx, self.vy = vx, vy
            self.tumble = False
            self._prev_bottom = self.bottom
            self.start(self.a_fall(False), "fall")
            return
        # Thrown: keep the ragdoll going; the held point gets the full throw.
        h = RAG_H
        for name, p in self.rp.items():
            f = 1.0 if name == grip else 0.55
            p[2] -= vx * f * h
            p[3] -= vy * f * h
        self.mode = RAG
        self.rag_hard = sp > 1300
        self.rag_still = self.rag_t = 0.0
        if sp > 1400 and random.random() < 0.5:
            self.say("!", 0.8)
        self.start(self.a_rag(), "fall")

    # ------------------------------------------------------------- ragdoll
    def to_rag(self, vx=0.0, vy=0.0, spin=0.0, hard=True, at=None, punch=0.0):
        """Go limp from the current pose, keeping its motion plus an impulse.
        at/punch: an extra kick to the body parts near a point (a hit)."""
        if not self.pts:
            return
        h = RAG_H
        fdt = max(self.dt, 1e-3)
        prev = self.prev_pts or self.pts
        cx, cy = self.center()
        rp = {}
        for n in RAG_J:
            x, y = self.pts[n]
            ox, oy = prev.get(n, (x, y))
            ovx = clamp((x - ox) / fdt, -1500.0, 1500.0) * 0.6
            ovy = clamp((y - oy) / fdt, -1500.0, 1500.0) * 0.6
            tvx = vx + ovx - spin * (y - cy)
            tvy = vy + ovy + spin * (x - cx)
            if at is not None and punch:
                d = hypot(x - at[0], y - at[1])
                f = punch * max(0.0, 1.0 - d / (0.6 * self.H))
                tvx += vx * f
                tvy += vy * f
            rp[n] = [x, y, x - tvx * h, y - tvy * h]
        self.rp = rp
        self.mode = RAG
        self.inside = None
        self.tool = None
        self.blend_t = 0.0
        self.rag_acc = self.rag_still = self.rag_t = 0.0
        self.rag_hard = hard
        self.contacts = {}
        self.ovr_t = 0.0
        self.tumble = self.flipping = False
        self.start(self.a_rag(), "fall")

    def rag_impulse(self, vx, vy, at=None, radius=None):
        h = RAG_H
        radius = radius or 0.7 * self.H
        for name, p in self.rp.items():
            f = 1.0
            if at is not None:
                f = 0.35 + 0.65 * max(0.0, 1.0 - hypot(p[0] - at[0], p[1] - at[1]) / radius)
            p[2] -= vx * f * h
            p[3] -= vy * f * h
        self.rag_still = 0.0

    def step_particles(self, dt):
        H = self.H
        loc_pose = dict(self.pose)
        loc_pose["torso"] = 0.0
        self._mloc = P.fk(loc_pose, H, self.facing)
        self.rag_acc = min(self.rag_acc + dt, 0.06)
        n = int(self.rag_acc / RAG_H)
        self.rag_acc -= n * RAG_H
        g_from = self._grip_from or self.grip_pos
        for i in range(n):
            pin = None
            if self.mode == HELD:
                u = (i + 1) / n
                pin = (g_from[0] + (self.grip_pos[0] - g_from[0]) * u,
                       g_from[1] + (self.grip_pos[1] - g_from[1]) * u)
            self._rag_substep(RAG_H, pin)
        self._grip_from = self.grip_pos
        if self.mode != RAG:
            return
        self.rag_t += dt
        fastest = max(hypot(p[0] - p[2], p[1] - p[3]) for p in self.rp.values()) / RAG_H
        hp = self.rp["hip"]
        hip_v = hypot(hp[0] - hp[2], hp[1] - hp[3]) / RAG_H
        body_down = sum(1 for n in ("hip", "sh", "neck", "head") if n in self.contacts) >= 1
        if len(self.contacts) >= 2 and ((fastest < 90.0) or (body_down and hip_v < 50.0 and fastest < 260.0)):
            self.rag_still += dt
        else:
            self.rag_still = 0.0
        if self.rag_still > 0.25 or (self.rag_t > 4.0 and self.contacts):
            self.rag_settle()

    def _rag_substep(self, h, pin):
        rp, H = self.rp, self.H
        g = G * h * h
        damp = self.rag_damp if self.mode == RAG else 0.998
        for p in rp.values():
            x, y = p[0], p[1]
            vx, vy = (x - p[2]) * damp, (y - p[3]) * damp
            p[2], p[3] = x, y
            p[0], p[1] = x + vx, y + vy + g
        grip = self.grip if pin is not None else None
        if grip:
            rp[grip][0], rp[grip][1] = pin
        # muscles: pull limbs toward the current pose, in the torso's frame
        m = 1.0 - exp(-self.rag_muscle * h)
        if m > 0 and self._mloc is not None:
            hx, hy = rp["hip"][0], rp["hip"][1]
            ang = atan2(rp["neck"][0] - hx, -(rp["neck"][1] - hy))
            c, s = cos(ang), sin(ang)
            loc = self._mloc
            # Muscles are internal forces: whatever they push one way, the rest of
            # the body is pushed back, so a lying body can't scoot itself along the floor.
            sx = sy = sm = 0.0
            for name in MUSCLE_J:
                if name == grip:
                    continue
                lx, ly = loc[name]
                p = rp[name]
                dx = (hx + lx * c - ly * s - p[0]) * m
                dy = (hy + lx * s + ly * c - p[1]) * m
                p[0] += dx
                p[1] += dy
                mass = 1.0 / INV_MASS[name]
                sx += dx * mass
                sy += dy * mass
            if grip is None:
                tm = TOTAL_MASS
                sx, sy = sx / tm, sy / tm
                for p in rp.values():
                    p[0] -= sx
                    p[1] -= sy
        bones, mins = rag_bones(H), rag_mins(H)
        for it in range(5):
            for a, b, L in bones:
                self._satisfy(rp[a], rp[b], L, a, b, grip, False)
            for a, b, L in mins:
                self._satisfy(rp[a], rp[b], L, a, b, grip, True)
            if grip:
                rp[grip][0], rp[grip][1] = pin
            if it < 4:
                self._rag_project()     # keep collisions and bones solved together
        self._rag_collide()

    def _rag_project(self):
        w, H = self.world, self.H
        half, hr = P.LINE * H * 0.5, P.HEAD_R * H
        L, R = w.left, w.right
        fy0 = w.floor.y
        for name, p in self.rp.items():
            r = hr if name == "head" else half
            if p[0] < L + r:
                p[0] = L + r
            elif p[0] > R - r:
                p[0] = R - r
            if p[1] > fy0 - r:
                p[1] = fy0 - r
                continue
            for q in w.platforms:
                qy = q.y - r
                if q.private is None and q.x0 <= p[0] <= q.x1 and p[3] <= qy + 2 and p[1] > qy:
                    p[1] = qy
                    break

    @staticmethod
    def _satisfy(pa, pb, L, a, b, grip, min_only):
        dx, dy = pb[0] - pa[0], pb[1] - pa[1]
        d = sqrt(dx * dx + dy * dy) or 1e-6
        if min_only and d >= L:
            return
        wa = 0.0 if a == grip else INV_MASS[a]
        wb = 0.0 if b == grip else INV_MASS[b]
        sw = wa + wb
        if sw == 0:
            return
        corr = (d - L) / (d * sw)
        pa[0] += dx * corr * wa
        pa[1] += dy * corr * wa
        pb[0] -= dx * corr * wb
        pb[1] -= dy * corr * wb

    def _rag_collide(self):
        w, H = self.world, self.H
        half, hr = P.LINE * H * 0.5, P.HEAD_R * H
        L, R, T = w.left, w.right, w.top
        floor = w.floor
        contacts = {}
        for name, p in self.rp.items():
            r = hr if name == "head" else half
            x, y, px, py = p
            if x < L + r or x > R - r:
                p[0] = clamp(x, L + r, R - r)
                p[2] = p[0] + (p[0] - px) * 0.2 if abs(x - px) > 0 else p[0]
                if abs(x - px) / RAG_H > 1100 and name == "hip":
                    w.effect("impact", p[0], y, 0.8)
            if y < T + r:
                p[1] = T + r
                p[3] = p[1] + (p[1] - py) * 0.3
            hit, hy = None, 0.0
            fy = floor.y - r
            if p[1] > fy:
                hit, hy = floor, fy
            else:
                for q in w.platforms:
                    qy = q.y - r
                    if (q.private is None and q.x0 <= p[0] <= q.x1 and py <= qy + 2 and p[1] > qy
                            and (hit is None or qy < hy)):
                        hit, hy = q, qy
            if hit is not None:
                vy = p[1] - py
                if name in ("hip", "head") and vy / RAG_H > 1300:
                    if vy / RAG_H > 1800:
                        w.effect("impact", p[0], hit.y - 0.1 * H, 0.7)
                    w.effect("dust", p[0], hit.y, 0.8)
                p[1] = hy
                p[3] = hy + vy * 0.08                 # bodies thud, they don't bounce
                p[2] = p[0] - (p[0] - px) * 0.9       # friction
                contacts[name] = hit.pid
        self.contacts = contacts

    def rag_settle(self):
        """The ragdoll has come to rest: hand back to the animated body (lying down)."""
        w, H = self.world, self.H
        votes = {}
        for name, pid in self.contacts.items():
            votes[pid] = votes.get(pid, 0) + (3 if name in ("hip", "sh", "neck") else 1)
        pid = max(votes, key=votes.get)
        hx, _ = self.pts["hip"]
        p = w.floor if pid == "floor" else w.find_plat(pid, hx, 0.3 * H)
        if p is None:
            self.rag_still = 0.0
            return
        headx = self.pts["head"][0]
        if abs(hx - headx) > 2:
            self.facing = sgn(hx - headx)
        self.blend_from, self.blend_t, self.blend_dur = dict(self.pts), 0.4, 0.4
        self.mode = GROUND
        self.plat, self.gy, self.x = pid, p.y, hx
        self.rot = 0.0
        self.off = None
        self.vx = 0.0
        self.pose = P.lie_back(self.t)
        self.pose_v = {k: 0.0 for k in P.KEYS}
        self.target = dict(self.pose)
        self.start(self.a_getup(self.rag_hard), "knocked")

    def a_rag(self):
        air, landed = 0.0, False
        while self.mode == RAG:
            # Once down, stay limp until really airborne again: flailing limbs
            # against the floor would make the body hop and cartwheel along it.
            if self.contacts:
                air, landed = 0.0, True
            else:
                air += self.dt
            if landed and air < 0.3:
                self.target, self.rag_muscle, self.rag_damp = P.lie_back(self.t), 0.6, 0.985
            else:
                landed = False
                self.target = P.flail(self.t)
                self.rag_muscle = 5.0 if self.rag_hard else 8.0
                self.rag_damp = 0.998
            self.k, self.zeta = 18.0, 0.6
            yield

    def a_getup(self, hard):
        if hard:
            self.dizzy_t = random.uniform(1.6, 2.6)
        yield from self.hold(random.uniform(0.9, 1.8) if hard else random.uniform(0.25, 0.6),
                             P.lie_back, k=9.0)
        yield from self.hold(0.4, P.sit, k=8.0)
        yield from self.hold(0.3, lambda t: P.crouch(0.8), k=10.0)
        if hard and random.random() < 0.4:
            yield from self.hold(0.6, P.shake_off, k=16.0)

    # ------------------------------------------------------- user interaction
    def poke(self):
        if self.mode == HELD:
            return
        self.pokes = [p for p in self.pokes if self.t - p < 4.0] + [self.t]
        if self.sleeping:
            self.start(self.a_wake(), "wake")
            return
        if len(self.pokes) >= 3 and self.world.cursor_fun and self.mode == GROUND:
            self.pokes = []
            self.say("#!", 1.0)
            self.start(self.a_attack_cursor(4), "attack")
            return
        self.say("!", 0.6)
        if self.mode == GROUND:
            self.start(self.a_startled(), "startled")

    def command(self, name):
        if self.mode != GROUND or self.act_name == "knocked":
            return
        acts = {
            "flip": self.a_flip,
            "wave": lambda: self.a_hold_pose(P.wave, 2.0, face_cursor=True),
            "dance": self.a_dance,
            "pushups": self.a_pushups,
            "sit": lambda: self.a_sit(6.0),
            "stretch": lambda: self.a_hold_pose(P.stretch, 1.8),
            "dash": lambda: self.a_dash(self._dash_target()),
            "build": lambda: play.a_build(self),
        }
        if name in acts:
            self.ovr_t = 0.0
            self.start(acts[name](), name)

    def _dash_target(self):
        p = self.world.find_plat(self.plat, self.x, self.H) or self.world.floor
        lo, hi = p.x0 + 0.4 * self.H, p.x1 - 0.4 * self.H
        far = lo if self.x - lo > hi - self.x else hi
        return self.x + (far - self.x) * random.uniform(0.6, 1.0)

    def react_to_cursor(self):
        w = self.world
        if (self.mode != GROUND or self.dodge_cd > 0 or not w.cursor_fun or w.cursor is None
                or w.cursor_speed < 1800 or w.grabber is not None
                or self.act_name in ("knocked", "spar", "sleep", "attack", "dodge", "wake")):
            return
        cx, cy = w.cursor
        mx, my = self.center()
        if hypot(cx - mx, cy - my) < 1.0 * self.H:
            self.dodge_cd = 1.2
            if w.push and random.random() < 0.65:
                return                           # let the push land instead
            self.start(self.a_dodge(cx, cy), "dodge")

    def watch_cursor(self, radius=7.0, turn=True):
        w = self.world
        if w.cursor is None:
            return
        cx, cy = w.cursor
        if hypot(cx - self.x, cy - self.gy) > radius * self.H:
            return
        self.look = (cx, cy)
        if (turn and abs(cx - self.x) > 0.8 * self.H and sgn(cx - self.x) != self.facing
                and random.random() < 0.03):
            self.facing = -self.facing

    # -------------------------------------------------------- choosing things
    def think(self):
        w, H = self.world, self.H
        if self.mode == CLIMB:                      # an activity ended halfway up something
            self.to_air(0.0, 0.0)
        if self.mode == AIR:
            self.start(self.a_fall(False), "fall")
            return
        p = w.find_plat(self.plat, self.x, H) or w.floor
        opts = []

        def add(weight, name, fn):
            opts.append((weight, name, fn))

        if p.private:                               # inside a building: bed, chair, attic
            s = w.structure(p.sid)
            add(1.5, "idle", lambda: self.a_idle(random.uniform(1.0, 3.0)))
            add(1.0, "sit", lambda: self.a_sit(random.uniform(2.0, 5.0)))
            if s is not None:
                self.inside = s.id
                add(2.5, "play", lambda: play.go_to(self, s, s.x, "floor"))
                play.options(self, p, add)
            self._choose(opts)
            return
        if self.inside and p is w.floor:
            s = w.structure(self.inside)
            if s is None or not play.inside_house(self, s):
                self.inside = None

        add(3.0, "idle", lambda: self.a_idle(random.uniform(1.0, 3.5)))
        lo, hi = p.x0 + 0.4 * H, p.x1 - 0.4 * H
        if hi - lo > 2 * H:
            add(4.0, "walk", lambda: self.a_walk(random.uniform(lo, hi)))
            if hi - lo > 8 * H:
                add(0.8, "walk", lambda: self.a_walk(random.uniform(lo, hi), run=True))
                add(0.7, "dash", lambda: self.a_dash(random.uniform(lo, hi)))
        add(0.5, "wave", lambda: self.a_hold_pose(P.wave, random.uniform(1.2, 2.2), face_cursor=True))
        add(0.4, "stretch", lambda: self.a_hold_pose(P.stretch, 1.8))
        add(0.4, "scratch", lambda: self.a_hold_pose(P.scratch, 1.5))
        add(0.35, "dance", self.a_dance)
        add(0.25, "pushups", self.a_pushups)
        add(0.35, "flip", self.a_flip)
        add(0.6, "sit", lambda: self.a_sit(random.uniform(3.0, 8.0)))
        if p.pid != "floor" and (p.lreal or p.rreal):
            add(1.0, "sit_edge", lambda: self.a_sit_edge(p))
            add(0.8, "drop", lambda: self.a_drop(p))
        tgt = self.pick_jump_target(p)
        if tgt is not None:
            add(2.4, "jump", lambda: self.a_jump_to(*tgt))
        ctgt = self.pick_climb_target(p)
        if ctgt is not None:
            add(1.8, "climb", lambda: self.a_climb(*ctgt))
        fw = FIGHT_LEVELS.get(w.fight, 0.0)
        if fw > 0:
            # keener fighters look further for someone, and will interrupt a sit or a dance
            other = self.find_partner(p, (7 if fw < 4 else 30) * H, fw >= 10)
            if other is not None:
                add(fw, "spar", lambda: self.begin_spar(other))
        if w.cursor_fun and w.cursor is not None:
            cx, cy = w.cursor
            if hypot(cx - self.x, cy - (self.gy - 0.7 * H)) < 6 * H:
                add(2.5 if w.cursor_speed < 50 else 0.8, "curious", self.a_curious)
        if self.can_grab_cursor():
            add(5.0, "grab_cursor", self.a_grab_cursor)
        ab = w.apps
        if ab is not None and p.pid == "floor" and ab.ready():
            add(8.0, "app", self.a_open_app)
        play.options(self, p, add)
        idle = w.idle_time()
        if idle > 90:
            add(min(8.0, (idle - 90.0) / 10.0), "sleep", self.a_sleep)
        self._choose(opts)

    def _choose(self, opts):
        r = random.uniform(0.0, sum(o[0] for o in opts))
        for weight, name, fn in opts:
            r -= weight
            if r <= 0:
                break
        self.start(fn(), name)

    def pick_jump_target(self, p):
        H = self.H
        cands = []
        for q in self.world.all_plats():
            if q is p or not q.jump or q.private:
                continue
            dy = self.gy - q.y            # positive = target is higher
            if dy > 9 * H or dy < -12 * H:
                continue
            lo, hi = q.x0 + 0.3 * H, q.x1 - 0.3 * H
            if hi < lo:
                continue
            tx = clamp(self.x + random.uniform(-6 * H, 6 * H), lo, hi)
            if abs(tx - self.x) > 10 * H or (abs(tx - self.x) < H and abs(dy) < H):
                continue
            cands.append((tx, q.y))
        return random.choice(cands) if cands else None

    def pick_climb_target(self, p):
        """A higher window whose side edge rises from (near) the ground we stand on."""
        w, H = self.world, self.H
        cands = []
        for q in w.platforms:
            g = w.geo.get(q.pid)
            if g is None or q.pid == p.pid or q.y > self.gy - 1.5 * H:
                continue
            if g[1] + g[3] < self.gy - 3 * H:          # its bottom is too far above us
                continue
            for side, real, edge in ((-1, q.lreal, q.x0), (1, q.rreal, q.x1)):
                stand = edge + side * 0.18 * H
                if real and p.x0 + 0.3 * H < stand < p.x1 - 0.3 * H:
                    cands.append((q.pid, side))
        return random.choice(cands) if cands else None

    def find_partner(self, p, reach, busy_ok=False):
        best, bd = None, reach
        free = ("idle", "walk", "") + (("sit", "dance", "wave", "stretch", "scratch", "curious",
                                        "pushups", "sit_edge") if busy_ok else ())
        for o in self.world.figures:
            if (o is self or o.mode != GROUND or o.plat != self.plat or o.opponent is not None
                    or o.act_name not in free or o.ovr_t > 0 or o.sleeping):
                continue
            if self.world.find_plat(o.plat, o.x) is not p:
                continue
            d = abs(o.x - self.x)
            if d < bd:
                best, bd = o, d
        return best

    def begin_spar(self, o):
        self.opponent, o.opponent = o, self
        self.spar_range = o.spar_range = max(9 * self.H, abs(o.x - self.x) + 2 * self.H)
        o.start(o.a_spar(), "spar")
        return self.a_spar()

    # ------------------------------------------------------------- activities
    def hold(self, dur, fn, k=None, vx=0.0, anchor=None, watch=False, turn=True, zeta=None):
        t = 0.0
        while t < dur:
            self.target = fn(self.t)
            if k is not None:
                self.k = k
            if zeta is not None:
                self.zeta = zeta
            if anchor:
                self.anchor = anchor
            if watch:
                self.watch_cursor(turn=turn)
            if self.mode == GROUND:
                self.vx = vx
            yield
            t += self.dt

    def air_pose(self):
        u = clamp((self.vy + 500.0) / 1000.0, 0.0, 1.0)     # rising -> falling, blended
        return P.mix(P.air_up(), P.air_down(self.t), u * u * (3 - 2 * u))

    def a_fall(self, scared):
        while self.mode == AIR:
            if self.tumble or scared:
                self.target = P.flail(self.t)
            else:
                self.target = self.air_pose()
            yield

    def a_idle(self, dur):
        t = 0.0
        self.stand_style = random.choices(("relaxed", "hips", "hip"), (5, 2, 2))[0]
        self._life_next = self.t + random.uniform(0.3, 1.5)
        turn = random.uniform(0.4, dur) if random.random() < 0.5 else 1e9
        while t < dur:
            self.target = P.stand(self.t, self.stand_style)
            self.watch_cursor()
            if t >= turn:
                self.facing = -self.facing
                turn = 1e9
            yield
            t += self.dt

    def a_hold_pose(self, fn, dur, face_cursor=False):
        if face_cursor and self.world.cursor is not None:
            self.facing = sgn(self.world.cursor[0] - self.x)
        yield from self.hold(dur, fn, k=12.0)
        yield from self.hold(0.25, P.stand)

    def a_walk(self, tx, run=False, maxt=12.0):
        H = self.H
        speed = (4.2 if run else 1.1) * H
        A = 0.78 if run else 0.40
        ph, t = 0.0, 0.0
        while self.mode == GROUND and t < maxt:
            d = tx - self.x
            if abs(d) < 2.0:
                break
            self.facing = sgn(d)
            v = min(speed, abs(d) / max(self.dt, 1e-3))
            self.vx = self.facing * v
            ph += self.dt * v / (P.LEG * H * A * self.stride)
            self.target = P.walk(ph, run, self.stride)
            self.k, self.zeta = 24.0, 1.0
            yield
            t += self.dt

    def a_dash(self, tx):
        """Zip to tx: crouch, burst across almost instantly, skid to a stop."""
        w, H = self.world, self.H
        self.facing = sgn(tx - self.x)
        yield from self.hold(0.12, P.dash_wind, k=40.0, zeta=0.7)
        if self.mode != GROUND:
            return
        w.effect("dust", self.x, self.gy, 0.8)
        speed = 22.0 * H
        t = 0.0
        while self.mode == GROUND and abs(tx - self.x) > speed * self.dt and t < 1.5:
            self.vx = self.facing * speed
            self.target, self.k, self.zeta = P.dash(), 45.0, 0.7
            yield
            t += self.dt
        if self.mode != GROUND:
            return
        w.effect("dust", self.x, self.gy, 1.0)
        v, t = 7.0 * H, 0.0
        while t < 0.3 and self.mode == GROUND:
            self.vx = self.facing * v * exp(-10.0 * t)
            self.target, self.k, self.zeta = P.skid(), 40.0, 0.5
            yield
            t += self.dt
        yield from self.hold(0.15, P.stand, k=20.0)

    def a_jump_to(self, tx, ty):
        self.facing = sgn(tx - self.x)
        yield from self.hold(0.14, lambda t: P.crouch(0.85), k=26.0)
        if self.mode != GROUND:
            return
        H, y0 = self.H, self.gy
        apex = min(y0, ty) - random.uniform(0.6, 1.5) * H
        vy0 = -sqrt(2 * G * (y0 - apex))
        T = -vy0 / G + sqrt(2 * max(1.0, ty - apex) / G)
        self.launch((tx - self.x) / T, vy0, ignore=ty > y0 + 2)
        while self.mode == AIR:
            self.target = self.air_pose()
            yield

    def a_drop(self, p):
        H = self.H
        side = random.choice([s for s, ok in ((-1, p.lreal), (1, p.rreal)) if ok])
        edge = p.x1 if side > 0 else p.x0
        yield from self.a_walk(edge - side * 0.3 * H)
        if self.mode != GROUND:
            return
        self.facing = side
        yield from self.hold(random.uniform(0.3, 0.8), P.look_down)
        if self.mode != GROUND:
            return
        if random.random() < 0.5:
            yield from self.hold(0.12, lambda t: P.crouch(0.8), k=26.0)
            if self.mode != GROUND:
                return
            self.launch(side * 2.2 * H, -620.0, ignore=True)
        else:
            self.launch(side * 1.6 * H, -150.0, ignore=True)
        while self.mode == AIR:
            self.target = self.air_pose()
            yield

    def a_climb(self, pid, side):
        """Walk to a window's side edge (side -1 = left, +1 = right), climb it and
        vault onto its title bar."""
        w, H = self.world, self.H
        g = w.geo.get(pid)
        if g is None:
            return
        wall = g[0] if side < 0 else g[0] + g[2]
        yield from self.a_walk(wall + side * 0.18 * H)
        if self.mode != GROUND:
            return
        self.facing = -side
        yield from self.hold(0.15, lambda t: P.crouch(0.6), k=24.0)
        if self.mode != GROUND:
            return
        self.mode = CLIMB
        self.plat = None
        ph = 0.0
        while self.mode == CLIMB:
            g = w.geo.get(pid)
            if g is None:
                self.to_air(0.0, 0.0)
                self.say("!", 0.7)
                yield from self.a_fall(True)
                return
            wall = g[0] if side < 0 else g[0] + g[2]
            top, bottom = g[1], g[1] + g[3]
            self.x = wall + side * 0.14 * H
            self.facing = -side
            if self.gy > bottom + 0.2 * H:              # leap up to grab the edge
                self.gy -= 9.0 * H * self.dt
                self.target, self.k = P.air_up(), 20.0
            else:
                ph += self.dt * 7.0
                self.gy -= 1.7 * H * self.dt
                self.target, self.k = P.climb(ph), 22.0
            if self.gy <= top + 0.75 * H:
                break
            yield
        if self.mode != CLIMB:
            return
        # Vault over the top onto the title bar.
        x0, y0, t = self.x, self.gy, 0.0
        while t < 0.25 and self.mode == CLIMB:
            g = w.geo.get(pid)
            if g is None:
                break
            wall = g[0] if side < 0 else g[0] + g[2]
            u = t / 0.25
            self.x = x0 + (wall - side * 0.3 * H - x0) * u
            self.gy = y0 + (g[1] - y0) * u - sin(u * pi) * 0.25 * H
            self.target, self.k = P.tuck(), 18.0
            yield
            t += self.dt
        if self.mode != CLIMB:
            return
        self.mode = GROUND
        self.plat = pid
        if w.find_plat(pid, self.x, 0.1 * H) is None:
            self.plat = "floor"                 # top is covered: let go
            self.mode = GROUND
            self.lose_ground(scared=True)
            return
        self.override(0.2, P.crouch(0.7), k=20.0)
        yield

    def a_sit(self, dur):
        yield from self.hold(0.35, lambda t: P.crouch(0.9), k=12.0)
        yield from self.hold(dur, P.sit, k=7.0, watch=True, turn=False)
        yield from self.hold(0.3, lambda t: P.crouch(0.8), k=10.0)

    def a_sit_edge(self, p):
        H = self.H
        sides = [s for s, ok in ((-1, p.lreal), (1, p.rreal)) if ok]
        side = min(sides, key=lambda s: abs((p.x1 if s > 0 else p.x0) - self.x))
        edge = p.x1 if side > 0 else p.x0
        yield from self.a_walk(edge - side * 0.1 * H)
        if self.mode != GROUND:
            return
        self.facing = side
        yield from self.hold(random.uniform(4.0, 10.0), P.sit_edge, k=7.0, anchor="hip",
                             watch=True, turn=False)
        yield from self.hold(0.3, lambda t: P.crouch(0.6), k=10.0)
        self.facing = -side

    def a_dance(self):
        dur, t, nxt = random.uniform(3.0, 6.0), 0.0, 0.5
        while t < dur:
            self.target = P.dance(self.t)
            self.k = 18.0
            if t > nxt:
                self.facing = -self.facing
                nxt += random.choice((0.5, 1.0))
            yield
            t += self.dt
        yield from self.hold(0.2, P.stand)

    def a_pushups(self):
        yield from self.hold(0.3, lambda t: P.crouch(1.0), k=12.0)
        yield from self.hold(0.4, P.pushup, k=8.0)
        yield from self.hold(random.uniform(2.5, 5.0), P.pushup, k=16.0)
        yield from self.hold(0.3, lambda t: P.crouch(1.0), k=10.0)

    def a_flip(self):
        if self.mode != GROUND:
            return
        H = self.H
        yield from self.hold(0.15, lambda t: P.crouch(0.9), k=26.0)
        if self.mode != GROUND:
            return
        vy0 = -sqrt(2 * G * 1.7 * H)
        T = 2 * -vy0 / G
        self.launch(0.0 if random.random() < 0.6 else self.facing * 0.8 * H, vy0)
        self.flipping = True
        t, r0, f = 0.0, self.rot, self.facing
        while self.mode == AIR:
            u = clamp(t / (T * 0.85), 0.0, 1.0)
            self.rot = r0 - f * 2 * pi * u * u * (3 - 2 * u)
            self.target = P.tuck() if u < 0.8 else P.air_down(self.t)
            self.k = 20.0
            yield
            t += self.dt
        if random.random() < 0.4:
            yield from self.hold(0.8, P.victory)

    def a_knocked(self, slide):
        self.dizzy_t = random.uniform(1.8, 2.8)
        t, dur = 0.0, random.uniform(1.2, 2.4)
        while t < dur:
            slide *= exp(-9.0 * self.dt)
            self.vx = slide if abs(slide) > 4 else 0.0
            self.target = P.lie_back(self.t)
            self.k = 9.0
            yield
            t += self.dt
        yield from self.hold(0.4, P.sit, k=8.0)
        yield from self.hold(0.3, lambda t: P.crouch(0.8), k=10.0)
        if random.random() < 0.4:
            yield from self.hold(0.6, P.shake_off, k=16.0)

    def a_startled(self):
        if self.mode == GROUND:
            self.launch(0.0, -520.0)
        while self.mode == AIR:
            self.target = P.flail(self.t)
            yield
        if self.world.cursor is not None:
            self.facing = sgn(self.world.cursor[0] - self.x)
        yield from self.hold(0.7, P.curious, k=14.0, watch=True)

    def a_dodge(self, cx, cy):
        self.say("!", 0.6)
        H = self.H
        _, my = self.center()
        if cy < my - 0.1 * H and random.random() < 0.6:
            yield from self.hold(0.6, P.duck, k=35.0)
            return
        away = -sgn(cx - self.x)
        self.facing = -away
        self.launch(away * 2.6 * H, -700.0)
        while self.mode == AIR:
            self.target = P.air_up()
            yield

    def a_curious(self):
        w = self.world
        self.say("?", 1.2)
        t, dur = 0.0, random.uniform(1.5, 3.0)
        while t < dur:
            if w.cursor is not None:
                cx, cy = w.cursor
                if abs(cx - self.x) > 0.3 * self.H:
                    self.facing = sgn(cx - self.x)
                self.look = (cx, cy)
            self.target = P.curious(self.t)
            yield
            t += self.dt
        if w.cursor_fun and random.random() < 0.5:
            yield from self.a_attack_cursor()

    def a_attack_cursor(self, tries=3):
        w, H = self.world, self.H
        for _ in range(tries):
            if self.mode != GROUND or w.cursor is None:
                return
            cx, cy = w.cursor
            dx, up = cx - self.x, self.gy - cy
            self.facing = sgn(dx)
            if 0.35 * H < up < 1.15 * H and abs(dx) < 4 * H:
                p = w.find_plat(self.plat, self.x, H) or w.floor
                tx = clamp(cx - self.facing * 0.3 * H, p.x0 + 0.2 * H, p.x1 - 0.2 * H)
                if abs(tx - self.x) > 3:
                    yield from self.a_walk(tx, run=True, maxt=1.5)
                if self.mode != GROUND:
                    return
                for i in range(random.randint(2, 4)):
                    yield from self.punch_cursor(i)
                yield from self.hold(0.4, P.stance)
                return
            if 0.3 * H < up < 7.5 * H and abs(dx) < 8 * H:
                yield from self.jump_attack()
                yield
                continue
            yield from self.hold(1.0, P.shrug, k=12.0)
            return

    def punch_cursor(self, i):
        w, H = self.world, self.H
        arm = "f" if i % 2 == 0 else "b"
        yield from self.hold(0.07, P.stance, k=30.0)
        t, hit = 0.0, False
        while t < 0.15:
            if w.cursor is None or self.mode != GROUND:
                return
            cx, cy = w.cursor
            sx, sy = self.pts["sh"]
            tg = P.stance(self.t)
            tg[arm + "a"] = atan2((cx - sx) * self.facing, cy - sy)
            tg[arm + "e"] = 0.05
            tg["torso"] = 0.35
            self.target, self.k, self.zeta = tg, 40.0, 0.5
            if not hit and t > 0.06:
                hx, hy = self.pts[arm + "hand"]
                if hypot(hx - cx, hy - cy) < 0.25 * H:
                    w.effect("impact", cx, cy, 0.6)
                    hit = True
            yield
            t += self.dt
        yield from self.hold(0.08, P.stance, k=25.0)

    def jump_attack(self):
        w, H = self.world, self.H
        yield from self.hold(0.12, lambda t: P.crouch(0.9), k=28.0)
        if self.mode != GROUND or w.cursor is None:
            return
        cx, cy = w.cursor
        y0 = self.gy
        apex = min(cy + 0.95 * H, y0 - 0.4 * H)
        vy0 = -sqrt(2 * G * (y0 - apex))
        self.facing = sgn(cx - self.x)
        vx = clamp((cx - self.x - self.facing * 0.15 * H) / (-vy0 / G), -1500.0, 1500.0)
        self.launch(vx, vy0)
        hit = False
        while self.mode == AIR:
            tg = P.air_punch()
            if w.cursor is not None:
                cx, cy = w.cursor
                sx, sy = self.pts["sh"]
                tg["fa"] = atan2((cx - sx) * self.facing, cy - sy)
                if not hit:
                    hx, hy = self.pts["fhand"]
                    if hypot(hx - cx, hy - cy) < 0.3 * H:
                        hit = True
                        w.effect("impact", cx, cy, 1.0)
                        self.vx = -self.facing * 300.0
                        self.vy = min(self.vy, -250.0)
            self.target, self.k = tg, 30.0
            yield

    def a_sleep(self):
        w = self.world
        yield from self.hold(0.6, P.sit, k=6.0)
        self.sleeping = True
        while w.idle_time() > 1.0:
            self.target, self.k = P.sleep(self.t), 4.0
            yield
        yield from self.a_wake()

    def a_wake(self):
        self.sleeping = False
        self.say("!", 0.6)
        yield from self.hold(0.4, P.sit, k=8.0)
        yield from self.hold(0.3, lambda t: P.crouch(0.7), k=10.0)
        yield from self.hold(1.2, P.stretch, k=8.0)

    # ------------------------------------------------- grabbing the real cursor
    def can_grab_cursor(self, force=False):
        w, H = self.world, self.H
        ctl = w.cursor_ctl
        if not (ctl and ctl.ready() and w.grabber is None and w.cursor is not None and self.mode == GROUND):
            return False
        if not force and (not w.grab_enabled or w.idle_time() < w.grab_idle or time.monotonic() < w.grab_next):
            return False
        cx, cy = w.cursor
        up = self.gy - cy
        return abs(cx - self.x) < 8 * H and -0.8 * H < up < 7 * H    # (below 0: down on the taskbar)

    def a_grab_cursor(self):
        """Grab the real cursor and drag it around a bit. Only relative pointer
        motion (no clicks); lets go the moment the user moves the mouse."""
        w, H = self.world, self.H
        ctl = w.cursor_ctl
        w.grabber = self
        why = "?"
        try:
            cx, cy = w.cursor
            self.facing = sgn(cx - self.x)
            glog(f"{self.name} goes for it: cursor {cx:.0f},{cy:.0f}, me {self.x:.0f},{self.gy:.0f}")
            p = w.find_plat(self.plat, self.x, H) or w.floor
            if self.gy - cy >= 1.1 * H and abs(cx - self.x) > 2.5 * H:
                # too far to jump at: run underneath first
                tx = clamp(cx - sgn(cx - self.x) * 1.5 * H, p.x0 + 0.2 * H, p.x1 - 0.2 * H)
                yield from self.a_walk(tx, run=True, maxt=4.0)
                if self.mode != GROUND or w.cursor is None:
                    why = "interrupted on the way"
                    return
                cx, cy = w.cursor
                self.facing = sgn(cx - self.x)
            up = self.gy - cy
            caught = False
            if up < 1.1 * H:                       # within reach: walk over and take it
                tx = clamp(cx - self.facing * 0.3 * H, p.x0 + 0.2 * H, p.x1 - 0.2 * H)
                yield from self.a_walk(tx, run=True, maxt=4.0)
                if self.mode != GROUND or w.cursor is None:
                    why = "interrupted on the way"
                    return
                cx, cy = w.cursor
                if cy > self.gy - 0.5 * H:        # low (or on the taskbar): bend down and pick it up
                    yield from self.hold(0.18, lambda t: P.crouch(1.0), k=30.0)
                    if self.mode != GROUND or w.cursor is None:
                        why = "interrupted"
                        return
                    cx, cy = w.cursor
                hx, hy = self.pts["fhand"]
                caught = hypot(hx - cx, hy - cy) < 1.2 * H
                why = f"hand {hypot(hx - cx, hy - cy):.0f}px away"
            else:                                  # jump up and snatch it
                yield from self.hold(0.12, lambda t: P.crouch(0.9), k=28.0)
                if self.mode != GROUND:
                    why = "interrupted"
                    return
                apex = min(cy + 0.95 * H, self.gy - 0.4 * H)
                vy0 = -sqrt(2 * G * (self.gy - apex))
                self.launch(clamp((cx - self.x) / (-vy0 / G), -1500.0, 1500.0), vy0)
                best = 1e9
                while self.mode == AIR and not caught:
                    if w.cursor is not None:
                        cx, cy = w.cursor
                    tg = P.air_punch()
                    sx, sy = self.pts["sh"]
                    tg["fa"] = atan2((cx - sx) * self.facing, cy - sy)
                    self.target, self.k = tg, 30.0
                    hx, hy = self.pts["fhand"]
                    d = hypot(hx - cx, hy - cy)
                    best = min(best, d)
                    caught = d < 0.45 * H
                    yield
                why = f"jumped, closest {best:.0f}px"
            if not caught or self.mode == HELD:
                return
            self.say("!", 0.7)
            self._grabbed_ok = True
            glog(f"{self.name} caught it")
            why = yield from self._hold_cursor(ctl)
        finally:
            w.grabber = None
            # long rest after a real grab; a missed attempt just tries again soon
            ok = getattr(self, "_grabbed_ok", False)
            self._grabbed_ok = False
            w.grab_next = time.monotonic() + (random.uniform(w.grab_gap, 2.0 * w.grab_gap) if ok else random.uniform(3.0, 6.0))
            glog(f"{self.name} done ({'held it' if ok else 'missed'}): {why}; next try in "
                 f"{w.grab_next - time.monotonic():.0f}s")

    def _hold_cursor(self, ctl):
        """Returns why it let go."""
        w, H = self.world, self.H
        start = w.cursor or self.pts["fhand"]
        assumed = start
        # Where we recently put the cursor. The KWin feed reports our own moves a
        # few frames late, so the old position counts as "ours" for a while too.
        hist = deque(maxlen=48)
        hist.append(start)
        off = [0, 0.0]
        moved = [0.0]
        t0 = self.t

        def push_cursor():
            nonlocal assumed
            hx, hy = self.pts["fhand"]
            ctl.move(hx - assumed[0], hy - assumed[1])
            moved[0] += hypot(hx - assumed[0], hy - assumed[1])
            assumed = (hx, hy)
            hist.append(assumed)

        def user_took_over():
            fc = w.cursor
            if fc is None:
                return False
            d = min(hypot(fc[0] - x, fc[1] - y) for x, y in hist)
            off[0] = off[0] + 1 if d > 70.0 else 0     # must stay off our path for a few frames
            off[1] = d
            return off[0] >= 4

        def taken():
            self._yanked(w.cursor)
            return f"you took it back after {self.t - t0:.1f}s (dragged {moved[0]:.0f}px)"

        # How to mess with it: drag it along behind, or run off holding it up.
        style = random.choices(("drag", "run"), (6, 4))[0]
        mid = (w.left + w.right) / 2
        drag_dir = sgn(mid - self.x) if random.random() < 0.7 else -self.facing
        t, T, ph = 0.0, random.uniform(1.6, 3.2) if style == "drag" else random.uniform(1.0, 1.8), 0.0
        while t < T:
            if self.mode == HELD or not ctl.ready():
                return "got grabbed / lost permission"
            if user_took_over():
                return taken()
            if self.mode == AIR:                  # falling while hanging on: it comes down with us
                self.target, self.k = P.hold_up(self.t), 20.0
            elif self.mode == GROUND:
                self.facing = drag_dir
                speed = (1.6 if style == "drag" else 3.6) * H
                p = w.find_plat(self.plat, self.x, H) or w.floor
                if not (p.x0 + 0.6 * H < self.x + drag_dir * speed * self.dt < p.x1 - 0.6 * H):
                    drag_dir = -drag_dir            # hit the end: turn around and keep going
                    speed = 0.0
                self.vx = drag_dir * speed
                if style == "drag":
                    ph += self.dt * speed / (P.LEG * H * 0.4 * 1.15) if speed else 0.0
                    self.target, self.k = P.drag_walk(ph), 22.0
                else:
                    ph += self.dt * speed / (P.LEG * H * 0.78) if speed else 0.0
                    tg = P.walk(ph, True)
                    tg.update(fa=2.9 + 0.1 * sin(self.t * 9), fe=0.05)     # holding it up high
                    self.target, self.k = tg, 24.0
            else:
                return "knocked loose"
            yield
            push_cursor()
            t += self.dt
        if self.mode != GROUND or random.random() < 0.3:
            return f"let go after {self.t - t0:.1f}s (dragged {moved[0]:.0f}px)"
        # Toss it: swing up, let go, and send it flying a little further.
        t = 0.0
        while t < 0.22 and self.mode == GROUND:
            if user_took_over():
                return taken()
            self.target, self.k, self.zeta = P.toss(), 45.0, 0.6
            yield
            push_cursor()
            t += self.dt
        if len(hist) < 2:
            return "toss cut short"
        (x0, y0), (x1, y1) = hist[-2], hist[-1]
        vx, vy = (x1 - x0) / max(self.dt, 1e-3), (y1 - y0) / max(self.dt, 1e-3)
        vx, vy = clamp(vx + drag_dir * 300.0, -1100.0, 1100.0), clamp(vy - 400.0, -1400.0, 0.0)
        t = 0.0
        while t < 0.4:
            if user_took_over():
                return "you caught it mid-air"
            vy += 2500.0 * self.dt
            dx, dy = vx * self.dt, vy * self.dt
            ctl.move(dx, dy)
            moved[0] += hypot(dx, dy)
            assumed = (assumed[0] + dx, assumed[1] + dy)
            hist.append(assumed)
            self.target = P.victory(self.t) if t > 0.15 else P.toss()
            yield
            t += self.dt
        return f"tossed it after {self.t - t0:.1f}s (moved {moved[0]:.0f}px)"

    def _yanked(self, toward):
        """The user pulled the cursor away: they win, and we go flying after it."""
        if toward is None or self.mode not in (GROUND, AIR):
            return
        hx, hy = self.pts["fhand"]
        dx, dy = toward[0] - hx, toward[1] - hy
        d = hypot(dx, dy) or 1.0
        k = min(900.0, 250.0 + d * 2.5)
        self.say("!!", 0.8)
        self.to_rag(dx / d * k, dy / d * k - 120.0, sgn(dx) * 2.0, hard=False, at=(hx, hy), punch=0.4)

    # --------------------------------------------------------- mouse pushing
    def check_push(self):
        """With push mode on, the cursor shoves figures it runs into; no click needed."""
        w = self.world
        if not w.push or w.cursor_seg is None or self.push_cd > 0 or not self.pts or w.grabber is not None:
            return                                   # (while a figure moves the cursor, it isn't a push)
        (ax, ay), (bx, by) = w.cursor_seg
        if ax == bx and ay == by:
            return
        x0, y0, x1, y1 = self.bbox
        if max(ax, bx) < x0 or min(ax, bx) > x1 or max(ay, by) < y0 or min(ay, by) > y1:
            return
        H, pts = self.H, self.pts
        r = P.LINE * H * 0.5 + 4
        hx, hy = pts["head"]
        for i in range(6):
            u = i / 5.0
            px, py = ax + (bx - ax) * u, ay + (by - ay) * u
            if (hypot(px - hx, py - hy) < P.HEAD_R * H + 4
                    or any(seg_dist(px, py, pts[a], pts[b]) < r for a, b in BODY_SEGS)):
                vx, vy = w.cursor_v
                if hypot(vx, vy) < 30:
                    vx, vy = (bx - ax) / max(self.dt, 1e-3), (by - ay) / max(self.dt, 1e-3)
                self.pushed(vx, vy, px, py)
                return

    def pushed(self, vx, vy, px, py):
        w, H = self.world, self.H
        s = hypot(vx, vy)
        self.push_cd = 0.15
        if s < 40:
            return
        if self.sleeping:
            self.say("!", 0.6)
        if self.mode == RAG:                          # bat it around
            self.rag_impulse(vx * 0.7, vy * 0.7, at=(px, py))
            if s > 1500:
                w.effect("impact", px, py, 0.7)
            return
        if self.mode in (AIR, CLIMB) or s > 900 or vy < -500:
            spin = sgn(vx) * min(9.0, s / 300.0) * random.uniform(0.6, 1.0)
            lift = 250.0 if self.mode == GROUND else 0.0
            self.to_rag(clamp(vx * 0.55, -2600.0, 2600.0), clamp(vy * 0.55, -2600.0, 2600.0) - lift,
                        spin, hard=s > 1300, at=(px, py), punch=0.6)
            if s > 1500:
                w.effect("impact", px, py, 0.8)
                self.freeze, self.shake = 0.06, True
            if random.random() < 0.5:
                self.say(random.choice(("!", "!!")), 0.6)
            return
        k = min(1.0, s / 900.0)
        front = sgn(vx) != self.facing                # shoved from the front: bends backward
        d = -1.0 if front else 1.0
        pv = self.pose_v
        pv["torso"] += d * 14 * k
        pv["head"] += d * 18 * k
        pv["fa"] -= d * 12 * k
        pv["ba"] -= d * 10 * k
        pv["fk"] += 6 * k
        pv["bk"] += 6 * k
        if vy > 500 and py < self.pts["neck"][1]:     # bonked on the head from above
            self.dizzy_t = 1.2
            w.effect("spark", px, py, 0.5)
            self.override(0.5, P.duck, k=35.0, zeta=0.45)
        elif self.act_name == "knocked":              # slide them along the floor
            self.override(0.3, P.lie_back, k=9.0, vx=clamp(vx * 0.8, -600.0, 600.0))
        else:                                         # stagger along
            if self.sleeping:
                self.start(None, "")
            lim = 700.0 * sqrt(H / 72.0)
            self.override(0.25 + 0.25 * k, P.hit if front else P.balance, k=16.0,
                          vx=clamp(vx * 0.9, -lim, lim), zeta=0.45)

    # ------------------------------------------------------- apps and typing
    def a_open_app(self, force=False):
        """Run to the start button, stomp it, and an app opens. If it's their
        notepad, go and type in it. force=True is the "Try it now" button."""
        w, H = self.world, self.H
        ab = w.apps
        if ab is None or ab.busy is not None or not (force or ab.ready()):
            return
        app_id = ab.pick_app() or ("notepad" if force else None)
        if app_id is None:
            return
        ab.claim(self)
        try:
            self.say("!", 0.6)
            if self.mode == GROUND and self.plat != "floor":
                yield from self.a_jump_to(self.x, w.floor.y)
                yield
            yield from self.a_walk(w.floor.x0 + 0.7 * H, run=True)
            if self.mode != GROUND or self.plat != "floor":
                return
            yield from self.hold(0.15, lambda t: P.crouch(1.0), k=26.0)
            if self.mode != GROUND:
                return
            self.launch(0.0, -sqrt(2 * G * 2.2 * H))
            while self.mode == AIR and self.vy < 0:
                self.target = P.tuck()
                yield
            if self.mode != AIR:
                return
            self.vy = max(self.vy, 1900.0)
            fired = False
            while self.mode == AIR:
                self.target, self.k = P.ground_pound(), 30.0
                if not fired and self.bottom + self.vy * self.dt * 1.5 >= w.floor.y:
                    fired = True
                    w.effect("impact", self.x, w.floor.y + 0.22 * H, 1.1)
                    ab.launch(app_id)
                yield
            if not fired:
                return
            if app_id == "notepad":
                yield from self.go_type(ab)
            elif ab.ui or (ab.session is not None and ab.session.force_ui):
                yield from self.use_app(ab)
            else:
                yield from self.hold(1.0, P.victory, k=14.0)
        finally:
            ab.release(self)

    def go_type(self, ab):
        w, H = self.world, self.H
        wid, t = None, 0.0
        while wid is None and t < 4.0:
            wid = ab.notepad_window()
            self.target = P.stand(self.t)
            yield
            t += self.dt
        if wid is None:
            return
        for _ in range(4):                            # get onto its title bar
            if self.mode == GROUND and self.plat == wid:
                break
            if self.mode != GROUND:
                return
            segs = w.plats_of(wid)
            if not segs:
                yield from self.hold(1.0, P.shrug, k=12.0)
                return
            seg = max(segs, key=lambda q: q.width)
            lo, hi = seg.x0 + 0.4 * H, seg.x1 - 0.4 * H
            tx = clamp(self.x, lo, hi) if hi > lo else (seg.x0 + seg.x1) / 2
            yield from self.a_jump_to(tx, seg.y)
            yield
        if not (self.mode == GROUND and self.plat == wid):
            return
        p = w.find_plat(wid, self.x, H)
        if p is None:
            return
        yield from self.a_walk(clamp(p.x0 + 0.35 * p.width, p.x0 + 0.5 * H, p.x1 - 0.5 * H))
        for ch in ab.message():
            if self.mode != GROUND or self.plat != wid or ab.notepad_window() != wid:
                return
            if ch.isalpha() and random.random() < 0.04:   # typo, notice, fix
                ab.type_char(random.choice("qwertyuiopasdfghjklzxcvbnm"))
                yield from self.hold(random.uniform(0.25, 0.5), P.kneel_type, k=30.0)
                ab.type_char("\b")
                yield from self.hold(0.12, P.kneel_type, k=30.0)
            ab.type_char(ch)
            pause = random.uniform(0.05, 0.13)
            if ch in " .,\n" and random.random() < 0.4:
                pause += random.uniform(0.1, 0.35)
            yield from self.hold(pause, P.kneel_type, k=30.0)
        ab.type_char("\n")
        yield from self.hold(1.2, P.read_back, k=10.0)
        if random.random() < 0.5 and ab.can_close_notepad():
            yield from self.stomp_close(ab, wid)

    def use_app(self, ab):
        """Look inside the app that just opened (its buttons and text boxes, via
        accessibility), then go stand on them: stomp buttons, type into boxes."""
        w, H = self.world, self.H
        sess = ab.session
        t = 0.0
        while sess is not None and sess.state in ("waiting", "scanning") and t < 12.0:
            self.target = P.curious(self.t)
            if sess.wid in w.geo:
                gx, gy, gw, gh = w.geo[sess.wid]
                self.look = (gx + gw / 2, gy + gh / 2)
                self.facing = sgn(gx + gw / 2 - self.x)
            yield
            t += self.dt
        steps = ab.plan(sess) if sess is not None and sess.state == "ready" else []
        if not steps:
            self.say("?", 1.0)
            yield from self.hold(1.2, P.shrug, k=12.0)
            return
        ab.show_widgets(sess, steps)
        try:
            for step in steps:
                kind, wd = step[0], step[1]
                pid = f"ui{wd['i']}"
                for _ in range(3):
                    if self.mode != GROUND or self.plat == pid:
                        break
                    segs = w.plats_of(pid)
                    if not segs:
                        break
                    seg = max(segs, key=lambda q: q.width)
                    yield from self.a_jump_to((seg.x0 + seg.x1) / 2, seg.y)
                    yield
                if self.mode != GROUND:
                    return
                if self.plat != pid:
                    continue                    # couldn't get there (covered?): skip it
                if kind == "press":
                    yield from self.stomp(lambda: (ab.press(sess, wd),
                                                   w.effect("impact", self.x, self.gy + 8, 0.55)))
                    yield from self.hold(0.2, P.stand)
                else:
                    for ch in step[2]:
                        if self.mode != GROUND or self.plat != pid:
                            break
                        ab.type_into(sess, wd, ch)
                        yield from self.hold(random.uniform(0.05, 0.13), P.kneel_type, k=30.0)
            if self.mode == GROUND:
                yield from self.hold(0.9, P.victory, k=14.0)
        finally:
            ab.hide_widgets()
        if self.mode == GROUND and self.plat != "floor":
            yield from self.a_jump_to(self.x, w.floor.y)

    def stomp(self, on_impact):
        """Small hop and a ground-pound on whatever we're standing on."""
        H = self.H
        yield from self.hold(0.1, lambda t: P.crouch(0.8), k=26.0)
        if self.mode != GROUND:
            return
        ground = self.gy
        self.launch(0.0, -sqrt(2 * G * 0.9 * H))
        while self.mode == AIR and self.vy < 0:
            self.target = P.tuck()
            yield
        fired = False
        while self.mode == AIR:
            self.target, self.k = P.ground_pound(), 30.0
            if not fired and self.bottom + self.vy * self.dt * 1.5 >= ground:
                fired = True
                on_impact()
            yield

    def stomp_close(self, ab, wid):
        """Walk to the window's close button and stomp on it."""
        w, H = self.world, self.H
        g = w.geo.get(wid)
        p = w.find_plat(wid, self.x, H)
        if g is None or p is None or not p.rreal:
            return
        bx = g[0] + g[2] - 16
        yield from self.a_walk(min(bx, p.x1 - 0.1 * H))
        if self.mode != GROUND or self.plat != wid:
            return
        self.facing = 1
        yield from self.hold(0.4, P.look_down)
        yield from self.hold(0.12, lambda t: P.crouch(0.8), k=26.0)
        if self.mode != GROUND:
            return
        self.launch(0.0, -sqrt(2 * G * 1.2 * H))
        while self.mode == AIR and self.vy < 0:
            self.target = P.tuck()
            yield
        fired = False
        while self.mode == AIR:
            self.target, self.k = P.ground_pound(), 30.0
            if not fired and self.bottom + self.vy * self.dt * 1.5 >= g[1]:
                fired = True
                w.effect("impact", bx, g[1] + 14, 0.8)
                ab.close_notepad()
            yield

    # ------------------------------------------------------------------ spar
    def spar_ok(self, o):
        return (o is not None and not o.removed and o.opponent is self and self.opponent is o
                and o.act_name == "spar" and o.mode != HELD
                and (o.mode == AIR or o.plat == self.plat) and abs(o.x - self.x) < self.spar_range)

    def a_spar(self):
        o, H, w = self.opponent, self.H, self.world
        keen = FIGHT_LEVELS.get(w.fight, 1.4)
        end = self.t + random.uniform(6.0, 12.0) * (1.0 if keen < 4 else 1.4 if keen < 10 else 1.8)
        cd = random.uniform(0.4, 1.0)
        fph = 0.0
        while self.t < end and self.spar_ok(o):
            d = o.x - self.x
            ad = abs(d)
            self.facing = sgn(d)
            ideal = 0.62 * H
            vx = 0.0
            if ad > 3.0 * H:                       # far: run in with the guard up
                vx = self.facing * 3.6 * H
            elif ad > ideal * 1.3:
                vx = self.facing * 1.8 * H
            elif ad < ideal * 0.75:
                vx = -self.facing * 1.2 * H
            p = w.find_plat(self.plat, self.x)
            if p is not None and not (p.x0 + 0.3 * H < self.x + vx * self.dt < p.x1 - 0.3 * H):
                vx = 0.0
            self.vx = vx
            # feet actually step with the movement, no gliding in a fixed stance
            if abs(vx) > 2.5 * H:
                fph += self.dt * abs(vx) / (P.LEG * H * 0.78)
                self.target, self.k = P.guard_run(fph), 24.0
            elif vx:
                fph += self.dt * abs(vx) / (P.LEG * H * 0.22)
                self.target, self.k = P.shuffle(fph, self.t), 26.0
            else:
                self.target, self.k = P.stance(self.t), 20.0
            cd -= self.dt
            if cd <= 0 and ad < ideal * 1.45 and o.mode == GROUND:
                move = random.choices(("jab", "cross", "kick", "uppercut", "block", "jumpkick"),
                                      (3, 2, 2, 1, 1.5, 0.7))[0]
                yield from self.do_move(move, o)
                cd = random.uniform(0.3, 1.1)
                continue
            yield
        won = o is not None and o.act_name in ("fall", "knocked") and self.mode == GROUND
        self.opponent = None
        if won:
            yield from self.hold(1.3, P.victory, k=14.0)
        else:
            yield from self.hold(0.3, P.stand)

    def do_move(self, name, o):
        H = self.H
        if name == "block":
            self.blocking = True
            yield from self.hold(random.uniform(0.35, 0.7), P.block, k=30.0)
            self.blocking = False
            return
        if name == "jumpkick":
            yield from self.hold(0.1, lambda t: P.crouch(0.7), k=28.0)
            if self.mode != GROUND:
                return
            self.launch(self.facing * 2.8 * H, -650.0)
            hit = False
            while self.mode == AIR:
                self.target, self.k = P.flying_kick(), 30.0
                if not hit and self.vy > -400:
                    hit = self.try_hit(o, "ffoot", 2, "kick")
                yield
            return
        wind, wt, strike, st, ht, rt, joint, power, lunge = MOVES[name]
        yield from self.hold(wt, wind, k=30.0, zeta=0.8)
        t, hit = 0.0, False
        while t < st + ht:
            if self.mode != GROUND:
                return
            striking = t < st
            self.target = strike(self.t)
            self.k, self.zeta = (75.0, 0.5) if striking else (32.0, 0.55)
            if striking:
                self.vx = self.facing * lunge * H * (0.14 / st) * (1 - t / st) * 0.5
            if not hit and t > st * 0.5:
                hit = self.try_hit(o, joint, power, name)
            yield
            t += self.dt
        yield from self.hold(rt, P.stance, k=22.0)

    def try_hit(self, o, joint, power, kind):
        if o is None or o.removed or o.mode == HELD:
            return False
        px, py = self.pts[joint]
        if o.hit_by(px, py, 0.16 * self.H):
            o.take_hit(self, power, kind, px, py)
            return True
        return False

    def hit_by(self, px, py, r):
        hx, hy = self.pts["head"]
        if hypot(px - hx, py - hy) < P.HEAD_R * self.H + r:
            return True
        return seg_dist(px, py, self.pts["hip"], self.pts["neck"]) < r + P.LINE * self.H

    def take_hit(self, att, power, kind, px, py):
        w, H = self.world, self.H
        if self.mode == HELD:
            return
        if self.blocking and sgn(att.x - self.x) == self.facing and kind != "uppercut":
            w.effect("spark", px, py, 0.6)
            self.override(0.12, P.block(self.t), k=30.0, vx=-self.facing * 1.6 * H)
            att.freeze = self.freeze = 0.04
            return
        w.effect("impact", px, py, 0.9 if power >= 2 else 0.6)
        att.freeze = self.freeze = 0.11 if power >= 2 else 0.065
        self.shake = True
        away = sgn(self.x - att.x)
        big = (kind == "uppercut" and random.random() < 0.55) or (power >= 2 and random.random() < 0.22)
        if not big:
            pv = self.pose_v                          # head snaps back, body rocks
            pv["torso"] -= 9 * power
            pv["head"] -= 16 * power
            pv["fa"] += 6
            pv["ba"] += 6
            self.override(0.24, P.hit(), k=60.0, vx=away * 1.6 * H, zeta=0.45)
            return
        s = sqrt(H / 72.0)            # heights go with v^2: keep flights in body lengths
        if kind == "uppercut":
            vx, vy = away * 180.0 * s, -760.0 * s
        else:
            vx, vy = away * random.uniform(340.0, 480.0) * s, -random.uniform(330.0, 450.0) * s
        self.facing = -away
        if self.mode == RAG:
            self.rag_impulse(vx, vy, at=(px, py))
        else:
            self.to_rag(vx, vy, away * random.uniform(1.5, 3.0), hard=True, at=(px, py), punch=0.3)
        if random.random() < 0.4:
            self.say(random.choice(("!", "!!", "@#!")), 0.7)
