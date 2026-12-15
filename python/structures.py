"""Things the stick figures build on the floor and play in: a house, a lookout
tower, a slide and a swing.

Pure logic, no Qt. A blueprint is a list of build steps; each step has parts
to draw, the spot the builder works from, and maybe platforms or a ladder it
adds when finished. Blueprint coordinates are in units of H (figure size):
x to the right, y up is negative, origin in the middle of the base on the floor.
"""
import random
from math import sin, cos, pi, hypot, atan2

from modes import GROUND

KINDS = ("house", "tower", "slide", "swing")
NAMES = {"house": "House", "tower": "Lookout tower", "slide": "Slide", "swing": "Swing"}
BUILD_LEVELS = {"Never": 0.0, "Rarely": 0.12, "Sometimes": 0.45, "Often": 1.5}
G = 2700.0


class Part:
    """Something drawn: kind + geometry (H units)."""
    __slots__ = ("kind", "pts", "extra")

    def __init__(self, kind, pts, **extra):
        self.kind, self.pts, self.extra = kind, pts, extra


class Step:
    __slots__ = ("name", "parts", "work", "at", "plats", "ladder")

    def __init__(self, name, parts, work, at, plats=(), ladder=None):
        self.name = name
        self.parts = parts
        self.work = work            # seconds of hammering by one figure
        self.at = at                # (x, level) where the builder works from; level = "floor" or a plat key
        self.plats = plats          # (key, x0, x1, y, jump, private, lreal, rreal)
        self.ladder = ladder        # (key of the platform it leads to, x, y_top)


def L(*pts):
    return Part("line", list(pts))


def slide_y(x):
    """The slide's surface (H units) for x in [-0.7, 2.0]."""
    u = min(1.0, max(0.0, (x + 0.7) / 2.45))
    return -1.8 + 1.6 * u * u * (3 - 2 * u)


SLIDE_X = (-0.7, 2.05)


def house():
    return [
        Step("floor", [L((-1.3, 0.0), (1.3, 0.0))], 1.5, (-0.6, "floor")),
        Step("left wall", [L((-1.3, 0.0), (-1.3, -1.4))], 2.5, (-0.95, "floor")),
        Step("right wall", [L((1.3, 0.0), (1.3, -1.4))], 2.5, (0.95, "floor")),
        Step("back wall", [Part("fill", [(-1.3, 0.0), (-1.3, -1.4), (1.3, -1.4), (1.3, 0.0)], alpha=34)],
             2.0, (0.0, "floor")),
        Step("ceiling", [L((-1.3, -1.4), (1.3, -1.4))], 2.5, (0.0, "floor"),
             plats=(("attic", -0.8, 0.8, -1.4, False, True, False, False),)),
        Step("ladder", [Part("ladder", [(0.2, 0.0), (0.2, -1.4)])], 2.0, (0.5, "floor"),
             ladder=("attic", 0.2, -1.4)),
        Step("roof", [Part("poly", [(-1.55, -1.35), (-0.4, -2.6), (0.4, -2.6), (1.55, -1.35)], alpha=150),
                      Part("hatch", [(-0.25, -2.6), (0.25, -2.6)])], 4.0, (0.0, "attic"),
             plats=(("ridge", -0.4, 0.4, -2.6, True, False, False, False),)),
        Step("doors", [Part("door", [(-1.3, 0.0)], side=-1), Part("door", [(1.3, 0.0)], side=1)],
             1.5, (-0.9, "floor")),
        Step("window", [Part("window", [(-0.75, -0.95)], size=0.42),
                        Part("picture", [(0.8, -1.0)], size=0.26)], 1.5, (-0.4, "floor")),
        Step("bed", [Part("bed", [(-1.2, -0.3), (-0.4, 0.0)])], 2.0, (-0.1, "floor"),
             plats=(("bed", -1.2, -0.4, -0.3, False, True, False, False),)),
        Step("table", [Part("table", [(0.6, -0.42), (1.15, 0.0)]), Part("chair", [(0.3, -0.3)])],
             2.0, (0.0, "floor"),
             plats=(("chair", 0.2, 0.42, -0.3, False, True, False, False),)),
        Step("chimney", [Part("poly", [(0.75, -2.22), (0.75, -2.75), (1.05, -2.75), (1.05, -1.89)], alpha=170,
                              chimney=True)], 1.0, (0.3, "attic")),
    ]


def tower():
    return [
        Step("posts", [L((-0.6, 0.0), (-0.6, -2.9)), L((0.6, 0.0), (0.6, -2.9))], 4.0, (0.0, "floor")),
        Step("braces", [L((-0.6, 0.0), (0.6, -1.45)), L((0.6, 0.0), (-0.6, -1.45))], 2.0, (0.0, "floor")),
        Step("deck", [Part("plank", [(-0.8, -1.45), (0.8, -1.45)])], 2.5, (0.0, "floor"),
             plats=(("deck", -0.8, 0.8, -1.45, True, False, True, True),)),
        Step("ladder", [Part("ladder", [(0.95, 0.0), (0.95, -2.9)])], 3.0, (1.25, "floor"),
             ladder=("top", 0.95, -2.9)),
        Step("upper braces", [L((-0.6, -1.45), (0.6, -2.9)), L((0.6, -1.45), (-0.6, -2.9))], 2.0, (0.0, "deck")),
        Step("top", [Part("plank", [(-0.85, -2.9), (0.85, -2.9)])], 2.5, (-0.2, "deck"),
             plats=(("top", -0.85, 0.85, -2.9, True, False, True, True),)),
        Step("flag", [L((-0.7, -2.9), (-0.7, -3.85)), Part("flag", [(-0.7, -3.85)])], 1.5, (0.0, "top")),
    ]


def slide():
    xs = [SLIDE_X[0] + (SLIDE_X[1] - SLIDE_X[0]) * i / 24 for i in range(25)]
    return [
        Step("ladder", [Part("ladder", [(-1.25, 0.0), (-1.25, -1.8)])], 2.5, (-1.6, "floor"),
             ladder=("slidetop", -1.25, -1.8)),
        Step("platform", [Part("plank", [(-1.4, -1.8), (-0.7, -1.8)]), L((-0.72, 0.0), (-0.72, -1.8))],
             2.0, (-0.95, "floor"),
             plats=(("slidetop", -1.4, -0.7, -1.8, False, False, False, False),)),
        Step("slide", [Part("slide", [(x, slide_y(x)) for x in xs])], 3.5, (0.6, "floor")),
        Step("legs", [L((0.35, 0.0), (0.35, slide_y(0.35))), L((1.3, 0.0), (1.3, slide_y(1.3))),
                      L((-1.4, -1.8), (-1.4, -2.15)), L((-1.4, -2.15), (-0.75, -2.15))],
             1.5, (0.9, "floor")),
    ]


SWING_PIVOT = (0.0, -2.05)
SWING_LEN = 1.45


def swing():
    px, py = SWING_PIVOT
    return [
        Step("legs", [L((-0.9, 0.0), (px, py)), L((0.9, 0.0), (px, py))], 3.0, (0.0, "floor")),
        Step("brace", [L((-0.55, -0.8), (0.55, -0.8)), Part("bolt", [(px, py)])], 1.0, (0.0, "floor")),
        Step("swing", [Part("swing", [(px, py)])], 2.0, (0.7, "floor")),
    ]


BLUEPRINTS = {"house": house, "tower": tower, "slide": slide, "swing": swing}
# extra room each kind needs beyond its drawing (doors swinging open, the swing's arc)
EXTENT = {}
for _k, _fn in BLUEPRINTS.items():
    _xs = [p[0] for s in _fn() for part in s.parts for p in part.pts]
    _x0, _x1 = min(_xs), max(_xs)
    if _k == "house":
        _x0, _x1 = _x0 - 0.6, _x1 + 0.6
    if _k == "swing":
        _x0, _x1 = -1.6, 1.6
    EXTENT[_k] = (_x0, _x1)


class Debris:
    __slots__ = ("x", "y", "vx", "vy", "a", "va", "hl", "t")

    def __init__(self, x, y, vx, vy, a, va, hl):
        self.x, self.y, self.vx, self.vy, self.a, self.va, self.hl = x, y, vx, vy, a, va, hl
        self.t = 0.0


class Structure:
    _ids = 0

    def __init__(self, world, kind, x, color, flip=1, cur=0, prog=0.0):
        Structure._ids += 1
        self.id = f"b{Structure._ids}"
        self.world = world
        self.kind = kind
        self.x = float(x)
        self.color = color
        self.flip = 1 if flip >= 0 else -1
        self.steps = BLUEPRINTS[kind]()
        self.cur = min(int(cur), len(self.steps))     # steps finished
        self.prog = float(prog)                       # work done on the current step
        self.alive = True
        self.version = 0
        self.t = 0.0
        self.doors = {-1: 0.0, 1: 0.0}               # how far each door is open, 0..1
        self.swing_a = 0.0                            # swing angle (rad, + = toward +x)
        self.swing_v = 0.0
        self.rider = None                             # figure on the swing / slide
        self.occupants = set()                        # figures playing inside the house
        self.builders = set()
        self.debris = None
        self._flag_t = 0.0

    # --- geometry ----------------------------------------------------------
    @property
    def H(self):
        return self.world.H

    @property
    def base(self):
        return self.world.floor.y

    @property
    def done(self):
        return self.cur >= len(self.steps)

    def wx(self, x):
        return self.x + x * self.flip * self.H

    def wy(self, y):
        return self.base + y * self.H

    def w(self, p):
        return self.wx(p[0]), self.wy(p[1])

    def extent(self):
        a, b = EXTENT[self.kind]
        x0, x1 = self.wx(a), self.wx(b)
        return min(x0, x1), max(x0, x1)

    def pid(self, key):
        return f"{self.id}:{key}"

    def plat_specs(self):
        for i, st in enumerate(self.steps[:self.cur]):
            for spec in st.plats:
                yield spec

    def make_plats(self, Plat):
        out = []
        if not self.alive:
            return out
        for key, x0, x1, y, jump, private, lr, rr in self.plat_specs():
            a, b = sorted((self.wx(x0), self.wx(x1)))
            out.append(Plat(self.pid(key), self.wy(y), a, b, lr, rr, jump=jump,
                            private=self.id if private else None, sid=self.id))
        return out

    def ladder(self, key):
        """(x, y_top) of a finished ladder leading to platform `key`."""
        for st in self.steps[:self.cur]:
            if st.ladder and st.ladder[0] == key:
                return self.wx(st.ladder[1]), self.wy(st.ladder[2])
        return None

    def has(self, step_name):
        return any(st.name == step_name for st in self.steps[:self.cur])

    def plat_y(self, key):
        for k, x0, x1, y, *_ in self.plat_specs():
            if k == key:
                return self.wy(y)
        return None

    def door_x(self, side):
        return self.wx(1.3 * side)

    def seat_pos(self):
        px, py = SWING_PIVOT
        a = self.swing_a
        L_ = SWING_LEN * self.H
        return self.wx(px) + sin(a) * L_, self.wy(py) + cos(a) * L_

    # --- building ----------------------------------------------------------
    def tip(self):
        """Where the part being built is growing right now (world px)."""
        if self.done:
            return self.x, self.base
        st = self.steps[self.cur]
        u = min(1.0, self.prog / st.work)
        part = st.parts[0]
        pts = part.pts
        if part.kind in ("line", "plank", "slide", "ladder") and len(pts) >= 2:
            x, y = along(pts, u)
        elif part.kind in ("poly", "fill"):
            x, y = along(pts + [pts[0]], u)
        else:
            x, y = pts[0]
            if part.kind == "swing":
                y += SWING_LEN * u
        return self.w((x, y))

    def add_work(self, dt):
        """Returns True when it finished a step."""
        if self.done or not self.alive:
            return False
        self.prog += dt
        self.version += 1
        st = self.steps[self.cur]
        if self.prog >= st.work:
            self.cur += 1
            self.prog = 0.0
            w = self.world
            if st.plats or st.ladder:
                w._rebuild()
            w.structures_dirty = True
            return True
        return False

    def fraction(self):
        total = sum(s.work for s in self.steps)
        done = sum(s.work for s in self.steps[:self.cur]) + (self.prog if not self.done else 0.0)
        return done / total

    # --- per frame -----------------------------------------------------------
    def step(self, dt, figures):
        self.t += dt
        if self.debris is not None:
            self._step_debris(dt)
            self.version += 1
            return
        H = self.H
        changed = False
        if self.kind == "house" and self.has("doors"):
            for side in (-1, 1):
                dx = self.door_x(side)
                near = any(f.mode == GROUND and f.plat == "floor" and abs(f.x - dx) < 0.55 * H for f in figures)
                tgt = 1.0 if near else 0.0
                d = self.doors[side]
                nd = d + (tgt - d) * min(1.0, dt * (14.0 if near else 6.0))
                if abs(nd - d) > 0.002:
                    self.doors[side] = nd
                    changed = True
            if self.occupants and self.has("chimney"):
                changed = True                      # smoke
        if self.kind == "swing" and self.has("swing"):
            L_ = SWING_LEN * H
            # pendulum; the rider (if any) pumps it, see play.py
            self.swing_v += -G / L_ * sin(self.swing_a) * dt
            self.swing_v *= 1.0 - (0.25 if self.rider is not None else 0.6) * dt
            self.swing_a += self.swing_v * dt
            if abs(self.swing_v) > 1e-3 or abs(self.swing_a) > 1e-3:
                changed = True
        if self.kind == "tower" and self.has("flag"):
            self._flag_t += dt
            if self._flag_t > 1 / 15:               # the flag waves at 15 fps, enough
                self._flag_t = 0.0
                changed = True
        if changed:
            self.version += 1

    # --- tearing down --------------------------------------------------------
    def collapse(self):
        if not self.alive:
            return
        self.alive = False
        H = self.H
        segs = []
        for st in self.steps[:self.cur]:
            for part in st.parts:
                segs += part_segments(part)
        rnd = random.uniform
        deb = []
        for (x0, y0), (x1, y1) in segs:
            a0, b0 = self.w((x0, y0)), self.w((x1, y1))
            cx, cy = (a0[0] + b0[0]) / 2, (a0[1] + b0[1]) / 2
            hl = hypot(b0[0] - a0[0], b0[1] - a0[1]) / 2
            if hl < 1:
                continue
            ang = atan2(b0[1] - a0[1], b0[0] - a0[0])
            out = (cx - self.x) / max(1.0, H)
            deb.append(Debris(cx, cy, out * rnd(60, 160) + rnd(-80, 80), rnd(-380, -80), ang,
                              rnd(-6.0, 6.0), hl))
        self.debris = deb
        self.debris_t = 0.0
        self.world._rebuild()
        self.world.structures_dirty = True

    def _step_debris(self, dt):
        self.debris_t += dt
        fy = self.base
        for d in self.debris:
            d.vy += G * dt
            d.x += d.vx * dt
            d.y += d.vy * dt
            d.a += d.va * dt
            low = d.y + abs(sin(d.a)) * d.hl
            if low > fy:
                d.y -= low - fy
                d.vy *= -0.2
                d.vx *= 0.6
                d.va *= 0.5

    @property
    def gone(self):
        return self.debris is not None and self.debris_t > 1.8

    def bounds(self):
        """Drawing box in world px."""
        H = self.H
        if self.debris is not None:
            xs = [d.x for d in self.debris] or [self.x]
            ys = [d.y for d in self.debris] or [self.base]
            m = max([d.hl for d in self.debris] or [0]) + 0.3 * H
            return min(xs) - m, min(ys) - m, max(xs) + m, max(max(ys), self.base) + m
        a, b = self.extent()
        ys = [p[1] for s in self.steps for part in s.parts for p in part.pts]
        top = min(ys) - (1.4 if self.kind == "house" else 0.6)    # smoke / flag
        return a - 0.3 * H, self.wy(top), b + 0.3 * H, self.base + 0.3 * H

    # --- saving --------------------------------------------------------------
    def to_json(self):
        return {"kind": self.kind, "x": round(self.x, 1), "color": self.color, "flip": self.flip,
                "cur": self.cur, "prog": round(self.prog, 2)}


def along(pts, u):
    """The point a fraction u along a polyline."""
    segs = [(a, b, hypot(b[0] - a[0], b[1] - a[1])) for a, b in zip(pts, pts[1:])]
    total = sum(s[2] for s in segs) or 1.0
    d = u * total
    for a, b, l in segs:
        if d <= l or l == 0:
            k = d / l if l else 0.0
            return a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k
        d -= l
    return pts[-1]


def part_segments(part):
    """Line segments (H units) a part breaks into when it collapses."""
    k, p = part.kind, part.pts
    if k in ("line", "plank", "slide"):
        step = 1 if k != "slide" else 4
        idx = list(range(0, len(p), step))
        if idx[-1] != len(p) - 1:
            idx.append(len(p) - 1)
        return [(p[i], p[j]) for i, j in zip(idx, idx[1:])]
    if k in ("poly", "fill"):
        q = p + [p[0]]
        return list(zip(q, q[1:])) if k == "poly" else []
    if k == "ladder":
        (x, y0), (_, y1) = p
        n = max(1, int(abs(y1 - y0) / 0.3))
        segs = [((x - 0.12, y0), (x - 0.12, y1)), ((x + 0.12, y0), (x + 0.12, y1))]
        for i in range(1, n):
            y = y0 + (y1 - y0) * i / n
            segs.append(((x - 0.12, y), (x + 0.12, y)))
        return segs
    if k == "door":
        x, y = p[0]
        return [((x, y), (x, y - 1.0))]
    if k == "window":
        (x, y), s = p[0], part.extra["size"] / 2
        return [((x - s, y - s), (x + s, y - s)), ((x - s, y + s), (x + s, y + s)),
                ((x - s, y - s), (x - s, y + s)), ((x + s, y - s), (x + s, y + s))]
    if k == "bed":
        (x0, y0), (x1, y1) = p
        return [((x0, y0), (x1, y0)), ((x0, y0), (x0, y1)), ((x1, y0 + 0.1), (x1, y1))]
    if k == "table":
        (x0, y0), (x1, y1) = p
        return [((x0, y0), (x1, y0)), ((x0 + 0.08, y0), (x0 + 0.08, y1)), ((x1 - 0.08, y0), (x1 - 0.08, y1))]
    if k == "chair":
        x, y = p[0]
        return [((x - 0.12, y), (x + 0.12, y)), ((x - 0.12, y), (x - 0.12, y - 0.35))]
    if k == "swing":
        px, py = p[0]
        return [((px, py), (px, py + SWING_LEN)), ((px - 0.18, py + SWING_LEN), (px + 0.18, py + SWING_LEN))]
    if k == "flag":
        x, y = p[0]
        return [((x, y), (x + 0.5, y + 0.15))]
    return []


def find_site(world, kind, near_x):
    """Somewhere on the floor with room for `kind`, preferring near near_x.
    Returns (x, flip) or None."""
    H = world.H
    a, b = EXTENT[kind]
    taken = [s.extent() for s in world.structures if s.alive]
    lo = world.left + 4.5 * H                        # keep clear of the start button
    hi = world.right - 1.5 * H
    best = None
    for _ in range(40):
        flip = random.choice((-1, 1))
        x = near_x + random.uniform(-12, 12) * H
        x0, x1 = sorted((x + a * flip * H, x + b * flip * H))
        if x0 < lo or x1 > hi:
            continue
        if any(x0 < t1 + 0.6 * H and x1 > t0 - 0.6 * H for t0, t1 in taken):
            continue
        d = abs(x - near_x)
        if best is None or d < best[0]:
            best = (d, x, flip)
    return None if best is None else (best[1], best[2])
