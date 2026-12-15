"""Building things and playing in them. Activities are generators taking the
figure (one `yield` per frame), like the ones in figure.py."""
import random
from math import sin, cos, atan2, hypot, sqrt, exp, pi

import poses as P
import structures as S
from modes import GROUND, AIR, CLIMB

G = S.G


def sgn(v):
    return 1 if v >= 0 else -1


def clamp(v, a, b):
    return a if v < a else b if v > b else v


def on_floor(f):
    return f.mode == GROUND and f.plat == "floor"


# ------------------------------------------------------------- getting about
def hop(f, tx, ty, h=0.35):
    """A small jump to (tx, ty) peaking h*H above the higher end."""
    H = f.H
    f.facing = sgn(tx - f.x)
    yield from f.hold(0.1, lambda t: P.crouch(0.6), k=26.0)
    if f.mode != GROUND:
        return False
    y0 = f.gy
    apex = min(y0, ty) - h * H
    vy0 = -sqrt(2 * G * max(1.0, y0 - apex))
    T = -vy0 / G + sqrt(2 * max(1.0, ty - apex) / G)
    f.launch((tx - f.x) / T, vy0, ignore=ty > y0 + 2)
    while f.mode == AIR:
        f.target = f.air_pose()
        yield
    return f.mode == GROUND


def climb_up(f, s, key):
    """From the floor, climb the ladder to platform `key` and step onto it."""
    lad = s.ladder(key)
    if lad is None or not on_floor(f):
        return False
    lx, top = lad
    H, w = f.H, f.world
    yield from f.a_walk(lx)
    if not on_floor(f) or abs(f.x - lx) > 3:
        return False
    pid = s.pid(key)
    face = sgn(s.x - lx) if abs(s.x - lx) > 2 else f.facing
    f.facing = face
    yield from f.hold(0.12, lambda t: P.crouch(0.5), k=24.0)
    if f.mode != GROUND:
        return False
    f.mode, f.plat = CLIMB, None
    ph = 0.0
    while f.mode == CLIMB and f.gy > top + 0.02 * H:
        if not s.alive:
            f.to_air(0.0, 0.0)
            return False
        f.x, f.facing = lx, face
        ph += f.dt * 8.0
        f.gy = max(top, f.gy - 1.6 * H * f.dt)
        f.target, f.k = P.climb(ph), 22.0
        yield
    if f.mode != CLIMB:
        return False
    p = next((q for q in w.platforms if q.pid == pid), None)
    if p is None:
        f.to_air(0.0, 0.0)
        return False
    # step off the ladder onto the platform
    tx = clamp(lx, p.x0 + 0.25 * H, p.x1 - 0.25 * H)
    x0, t = f.x, 0.0
    while t < 0.2 and f.mode == CLIMB:
        u = t / 0.2
        f.x = x0 + (tx - x0) * u
        f.gy = top - sin(u * pi) * 0.12 * H
        f.target, f.k = P.crouch(0.6), 20.0
        yield
        t += f.dt
    if f.mode != CLIMB:
        return False
    f.x, f.gy, f.mode, f.plat = tx, top, GROUND, pid
    return True


def climb_down(f, s, key):
    """From platform `key`, climb down its ladder to the floor."""
    lad = s.ladder(key)
    if lad is None or f.mode != GROUND or f.plat != s.pid(key):
        return False
    lx, top = lad
    H, w = f.H, f.world
    p = w.find_plat(f.plat, f.x, 0.1 * H)
    if p is None:
        return False
    yield from f.a_walk(clamp(lx, p.x0 + 0.25 * H, p.x1 - 0.25 * H))
    if f.mode != GROUND:
        return False
    face = sgn(s.x - lx) if abs(s.x - lx) > 2 else f.facing
    x0, t = f.x, 0.0
    f.mode, f.plat = CLIMB, None
    while t < 0.18 and f.mode == CLIMB:
        f.x = x0 + (lx - x0) * t / 0.18
        f.facing = face
        f.target, f.k = P.climb(0.0), 20.0
        yield
        t += f.dt
    ph = 0.0
    floor = w.floor.y
    while f.mode == CLIMB and f.gy < floor - 0.02 * H:
        if not s.alive:
            f.to_air(0.0, 0.0)
            return False
        f.x, f.facing = lx, face
        ph -= f.dt * 9.0
        f.gy = min(floor, f.gy + 2.0 * H * f.dt)
        f.target, f.k = P.climb(ph), 22.0
        yield
    if f.mode != CLIMB:
        return False
    f.gy, f.mode, f.plat = floor, GROUND, "floor"
    f.override(0.12, P.crouch(0.5), k=24.0)
    return True


def go_to(f, s, x, level):
    """Get to x on `level` ("floor" or one of the building's platform keys)."""
    H, w = f.H, f.world
    if level == "floor":
        if not on_floor(f):
            if f.mode == GROUND and f.plat and f.plat.startswith(s.id + ":"):
                key = f.plat.split(":", 1)[1]
                if s.ladder(key) is not None and random.random() < 0.6:
                    ok = yield from climb_down(f, s, key)
                    if not ok:
                        return False
                else:
                    ok = yield from hop(f, x, w.floor.y, 0.3)
                    if not ok or not on_floor(f):
                        return False
            else:
                return False
        yield from f.a_walk(x)
        return on_floor(f) and abs(f.x - x) < 4
    pid = s.pid(level)
    if f.mode == GROUND and f.plat == pid:
        p = w.find_plat(pid, f.x, H)
        if p is None:
            return False
        yield from f.a_walk(clamp(x, p.x0 + 0.2 * H, p.x1 - 0.2 * H))
        return f.mode == GROUND and f.plat == pid
    if not on_floor(f):
        ok = yield from go_to(f, s, f.x, "floor")
        if not ok:
            return False
    if s.ladder(level) is not None:
        ok = yield from climb_up(f, s, level)
    else:
        y = s.plat_y(level)
        if y is None:
            return False
        yield from f.a_walk(clamp(x, *sorted((f.x - 6 * H, f.x + 6 * H))) if abs(x - f.x) > 1.5 * H else f.x)
        ok = yield from hop(f, x, y, 0.4)
    if not ok or f.plat != pid:
        return False
    p = w.find_plat(pid, f.x, H)
    if p is not None:
        yield from f.a_walk(clamp(x, p.x0 + 0.2 * H, p.x1 - 0.2 * H))
    return f.mode == GROUND and f.plat == pid


# ------------------------------------------------------------------ building
def a_build(f, s=None, kind=None):
    """Start something new (or carry on with s) and hammer away at it."""
    w, H = f.world, f.H
    if s is None:
        kinds = [k for k in (kind,) if k] or [k for k in w.build_kinds if k in S.KINDS]
        if not kinds:
            return
        kind = random.choice(kinds)
        site = S.find_site(w, kind, f.x)
        if site is None:
            f.say("?", 0.8)
            return
        x, flip = site
        if not on_floor(f):
            return
        f.say("!", 0.7)
        yield from f.a_walk(x)
        if not on_floor(f):
            return
        site_ok = S.find_site(w, kind, x)            # someone may have built here meanwhile
        if site_ok is None or abs(site_ok[0] - x) > 3 * H:
            return
        s = S.Structure(w, kind, x, f.color, flip)
        w.structures.append(s)
        w.structures_dirty = True
    s.builders.add(f)
    f.inside = s.id
    try:
        while s.alive and not s.done:
            st = s.steps[s.cur]
            idx = s.cur
            ax, level = st.at
            # more than one builder: spread out a little
            jitter = (list(s.builders).index(f) if f in s.builders else 0) * 0.45 * H
            ok = yield from go_to(f, s, s.wx(ax) + jitter * (1 if idx % 2 else -1), level)
            if not ok or not s.alive:
                return
            f.tool = "hammer"
            ph = random.uniform(0.0, 1.0)
            while s.alive and s.cur == idx and f.mode == GROUND:
                tx, ty = s.tip()
                f.facing = sgn(tx - f.x) if abs(tx - f.x) > 0.15 * H else f.facing
                sx, sy = f.pts["sh"]
                aim = atan2((tx - sx) * f.facing, ty - sy)
                aim = clamp(aim, 0.5, 2.7)
                old = ph
                ph = (ph + f.dt * 3.0) % 1.0
                if ph < 0.65:                          # raise the hammer
                    u = ph / 0.65
                    lift = 1.0 * u * u * (3 - 2 * u)
                else:                                  # bring it down, fast
                    lift = max(0.0, 1.0 - (ph - 0.65) / 0.08)
                if old < 0.7 <= ph:                   # tok
                    hx, hy = f.pts["fhand"]
                    w.effect("spark", tx if hypot(tx - hx, ty - hy) < 1.2 * H else hx, ty if hypot(tx - hx, ty - hy) < 1.2 * H else hy, 0.3)
                    f.pose_v["torso"] += 2.0
                f.target = P.hammer(aim, lift, f.t)
                f.k, f.zeta = 34.0, 0.6
                if s.add_work(f.dt):
                    bx, by = s.tip() if not s.done else (s.x, s.base)
                    w.effect("dust", f.x, f.gy, 0.5)
                    break
                yield
            f.tool = None
            if f.mode != GROUND:
                return
        if s.alive and s.done:
            w.effect("poof", s.x, s.base - 0.6 * H, 1.2)
            f.say("!", 0.8)
            yield from f.hold(1.2, P.victory, k=14.0)
            # get down off the roof / out of the attic
            if f.mode == GROUND and f.plat and f.plat.startswith(s.id + ":"):
                yield from go_to(f, s, f.x + random.choice((-3, 3)) * H, "floor")
    finally:
        f.tool = None
        s.builders.discard(f)
        if f.inside == s.id and not (f.plat or "").startswith(s.id + ":"):
            f.inside = None


# --------------------------------------------------------------------- playing
def a_play(f, s):
    if not s.alive or not s.done:
        return
    if s.kind == "house":
        yield from play_house(f, s)
    elif s.kind == "tower":
        yield from play_tower(f, s)
    elif s.kind == "slide":
        yield from play_slide(f, s)
    elif s.kind == "swing":
        yield from play_swing(f, s)


def inside_house(f, s):
    a, b = sorted((s.wx(-1.3), s.wx(1.3)))
    return a < f.x < b


def play_house(f, s):
    w, H = f.world, f.H
    f.inside = s.id
    s.occupants.add(f)
    try:
        if on_floor(f) and not inside_house(f, s):
            side = -1 if f.x < s.x else 1
            yield from f.a_walk(s.x + side * 1.9 * H)            # up to the door
            if not on_floor(f):
                return
            yield from f.a_walk(s.x + side * 0.6 * H)        # in through the door
            if not on_floor(f):
                return
        things = ["bed", "chair", "window", "attic", "dance", "attic"]
        random.shuffle(things)
        for thing in things[:random.randint(2, 3)]:
            if not s.alive:
                return
            if not on_floor(f):
                ok = yield from go_to(f, s, s.x, "floor")
                if not ok:
                    return
            if thing == "bed":
                bx = s.wx(-0.8)
                yield from f.a_walk(bx + sgn(s.x - bx) * 0.75 * H)
                ok = on_floor(f) and (yield from hop(f, bx, s.plat_y("bed"), 0.3))
                if not ok or f.plat != s.pid("bed"):
                    continue
                f.facing = sgn(s.x - bx)
                f.sleeping = True
                yield from f.hold(random.uniform(4.0, 9.0), P.sleep, k=6.0)
                f.sleeping = False
                yield from f.hold(0.5, P.sit, k=8.0)
                yield from f.hold(0.4, P.stretch, k=8.0)
                ok = yield from hop(f, bx + sgn(s.x - bx) * 0.9 * H, w.floor.y, 0.25)
            elif thing == "chair":
                cx = s.wx(0.31)
                tx = s.wx(0.85)
                yield from f.a_walk(cx - sgn(tx - cx) * 0.55 * H)
                ok = on_floor(f) and (yield from hop(f, cx, s.plat_y("chair"), 0.25))
                if not ok or f.plat != s.pid("chair"):
                    continue
                f.facing = sgn(tx - cx)
                t, dur = 0.0, random.uniform(3.0, 7.0)
                while t < dur and f.mode == GROUND:
                    f.target = P.sit_chair(f.t, eat=(t % 2.4) > 1.2)
                    f.anchor, f.k = "hip", 12.0
                    yield
                    t += f.dt
                ok = yield from hop(f, cx - f.facing * 0.7 * H, w.floor.y, 0.2)
            elif thing == "window":
                yield from f.a_walk(s.wx(-0.75))
                if not on_floor(f):
                    continue
                yield from f.hold(random.uniform(1.5, 3.0), lambda t: _look_up(t), k=10.0)
                if random.random() < 0.5:
                    yield from f.a_hold_pose(P.wave, 1.4, face_cursor=True)
            elif thing == "attic":
                ok = yield from go_to(f, s, s.x + random.uniform(-0.4, 0.4) * H, "attic")
                if not ok:
                    continue
                yield from f.a_sit(random.uniform(2.5, 5.0))
                if f.mode != GROUND:
                    return
                if random.random() < 0.45 and s.plat_y("ridge") is not None:
                    # out through the hatch and onto the roof
                    ok = yield from hop(f, s.x, s.plat_y("ridge"), 0.5)
                    if ok and f.plat == s.pid("ridge"):
                        f.inside = None
                        s.occupants.discard(f)
                        f.facing = random.choice((-1, 1))
                        yield from f.hold(random.uniform(1.2, 2.2), P.victory, k=14.0)
                        side = random.choice((-1, 1))
                        land = s.x + side * random.uniform(2.8, 4.0) * H
                        if w.left + H < land < w.right - H:
                            yield from f.a_jump_to(land, w.floor.y)
                        return
                ok = yield from climb_down(f, s, "attic")
            elif thing == "dance":
                yield from f.a_dance()
        if not on_floor(f):
            ok = yield from go_to(f, s, s.x, "floor")
            if not ok:
                return
        side = random.choice((-1, 1))
        yield from f.a_walk(s.x + side * (1.3 * H + 1.0 * H))   # out through a door
    finally:
        s.occupants.discard(f)
        if f.inside == s.id and not (f.plat or "").startswith(s.id + ":"):
            f.inside = None


def _look_up(t):
    p = P.stand(t)
    p["head"] = 0.25 + 0.1 * sin(t * 0.9)
    return p


def play_tower(f, s):
    w, H = f.world, f.H
    ok = yield from climb_up(f, s, "top")
    if not ok:
        return
    for _ in range(random.randint(1, 2)):
        r = random.random()
        if r < 0.35:
            yield from f.hold(random.uniform(1.0, 2.0), P.victory, k=14.0)
        elif r < 0.7:
            f.facing = random.choice((-1, 1))
            yield from f.hold(random.uniform(1.5, 3.0), lambda t: _look_out(t), k=10.0, watch=True)
        else:
            yield from f.a_hold_pose(P.wave, 1.5, face_cursor=True)
        if f.mode != GROUND:
            return
    r = random.random()
    if r < 0.45:                                       # dive off with a flip
        p = w.find_plat(f.plat, f.x, H)
        if p is None:
            return
        side = random.choice((-1, 1))
        yield from f.a_walk(p.x1 - 0.3 * H if side > 0 else p.x0 + 0.3 * H)
        if f.mode != GROUND:
            return
        f.facing = side
        yield from f.hold(0.15, lambda t: P.crouch(0.9), k=26.0)
        if f.mode != GROUND:
            return
        f.launch(side * 2.0 * H, -sqrt(2 * G * 0.9 * H), ignore=True)
        f.flipping = True
        t, r0 = 0.0, f.rot
        while f.mode == AIR:
            u = clamp(t / 0.55, 0.0, 1.0)
            f.rot = r0 - side * 2 * pi * u * u * (3 - 2 * u)
            f.target = P.tuck() if u < 0.85 else P.air_down(f.t)
            yield
            t += f.dt
    elif r < 0.85:
        yield from climb_down(f, s, "top")


def _look_out(t):
    p = P.stand(t, "hips")
    p["head"] = 0.08 + 0.1 * sin(t * 0.7)
    return p


def play_slide(f, s):
    if s.rider is not None:
        return
    ok = yield from climb_up(f, s, "slidetop")
    if ok:
        yield from ride_slide(f, s)


def ride_slide(f, s):
    """From the top platform: sit down and whoosh down the slide."""
    w, H = f.world, f.H
    if s.rider is not None or f.mode != GROUND or f.plat != s.pid("slidetop"):
        return
    s.rider = f
    try:
        x0, x1 = S.SLIDE_X
        p = w.find_plat(f.plat, f.x, H)
        if p is None:
            return
        yield from f.a_walk(clamp(s.wx(x0 - 0.08), p.x0 + 0.05 * H, p.x1 - 0.05 * H))
        if f.mode != GROUND:
            return
        d = s.flip
        f.facing = d
        yield from f.hold(0.35, P.sit, k=12.0, anchor="hip")
        if f.mode != GROUND:
            return
        if random.random() < 0.5:
            f.say("!", 0.6)
        f.mode, f.plat = CLIMB, None
        u, v = x0, 0.0                                 # position along the slide (H units) and speed (px/s)
        while f.mode == CLIMB and u < x1:
            if not s.alive:
                f.to_air(d * v * 0.5, 0.0)
                return
            e = 0.02
            dy = (S.slide_y(min(x1, u + e)) - S.slide_y(max(x0, u - e))) / (2 * e)   # dy/dx, H units
            ang = atan2(dy, 1.0)                        # angle below horizontal
            v += (G * sin(ang) - 0.6 * v) * f.dt
            v = max(v, 0.6 * H)
            u += v * cos(ang) * f.dt / H
            f.x = s.wx(u)
            f.gy = s.wy(S.slide_y(min(u, x1)))
            f.rot = ang * d
            f.anchor = "hip"
            f.target, f.k = P.ride_slide(f.t, ang), 16.0
            yield
        if f.mode != CLIMB:
            return
        # off the end and onto the floor
        f.rot = 0.0
        f.mode, f.plat = GROUND, "floor"
        f.gy = w.floor.y
        f.to_air(d * v * 0.85, -min(500.0, 0.25 * v))
        roll = random.random() < 0.3
        t = 0.0
        while f.mode == AIR:
            if roll:
                f.flipping = True
                f.rot = -d * 2 * pi * min(1.0, t / 0.45)
                f.target = P.tuck()
            else:
                f.target = f.air_pose()
            yield
            t += f.dt
        f.flipping = False
        if f.mode == GROUND and random.random() < 0.5:
            yield from f.hold(0.9, P.victory, k=14.0)
    finally:
        if s.rider is f:
            s.rider = None


def play_swing(f, s):
    w, H = f.world, f.H
    if s.rider is not None or not on_floor(f):
        return
    s.rider = f
    try:
        sx, sy = s.seat_pos()
        yield from f.a_walk(sx)
        if not on_floor(f) or s.rider is not f:
            return
        d = random.choice((-1, 1))
        f.facing = d
        yield from f.hold(0.12, lambda t: P.crouch(0.6), k=26.0)
        if f.mode != GROUND:
            return
        # hop onto the seat
        f.mode, f.plat = CLIMB, None
        y0, t = f.gy, 0.0
        while t < 0.22 and f.mode == CLIMB:
            sx, sy = s.seat_pos()
            u = t / 0.22
            f.x = f.x + (sx - f.x) * u
            f.gy = y0 + (sy - y0) * u - sin(u * pi) * 0.2 * H
            f.anchor = "hip"
            f.target, f.k = P.sit(f.t), 20.0
            yield
            t += f.dt
        dur, t = random.uniform(6.0, 11.0), 0.0
        jump = random.random() < 0.55
        while f.mode == CLIMB:
            if not s.alive:
                f.to_air(0.0, 0.0)
                return
            fwd = s.swing_v * d > 0                    # moving the way we face
            if t < dur:
                # pump: lean back and kick the legs out going forward, tuck going back
                amp = 0.95
                if abs(s.swing_a) < 0.35 and abs(s.swing_v) < 3.6:
                    s.swing_v += sgn(s.swing_v if abs(s.swing_v) > 0.05 else d) * 2.6 * f.dt * (1.0 if abs(s.swing_a) < amp else 0.0)
            else:
                if jump and fwd and s.swing_a * d > 0.45:
                    break                              # let go at the front of the swing
                s.swing_v *= 1.0 - 1.5 * f.dt          # drag the feet to stop
                if abs(s.swing_a) < 0.08 and abs(s.swing_v) < 0.3:
                    break
            sx, sy = s.seat_pos()
            f.x, f.gy = sx, sy
            f.rot = s.swing_a * 0.6
            f.anchor = "hip"
            f.target, f.k = P.swing_ride(1.0 if fwd else -1.0), 10.0
            yield
            t += f.dt
        if f.mode != CLIMB:
            return
        L_ = S.SWING_LEN * H
        vx = s.swing_v * L_ * cos(s.swing_a)
        vy = -abs(s.swing_v) * L_ * sin(abs(s.swing_a)) - 200.0
        f.rot = 0.0
        f.mode, f.plat, f.gy = GROUND, "floor", w.floor.y
        if jump and abs(vx) > 150:
            f.say("!", 0.6)
            f.to_air(vx * 0.9, min(vy, -350.0))
            while f.mode == AIR:
                f.target = f.air_pose() if f.vy > -200 else P.victory(f.t)
                yield
            if f.mode == GROUND and random.random() < 0.6:
                yield from f.hold(0.9, P.victory, k=14.0)
        else:
            f.to_air(0.0, -150.0)
            while f.mode == AIR:
                f.target = f.air_pose()
                yield
    finally:
        if s.rider is f:
            s.rider = None


# ----------------------------------------------------------- deciding to
PLAY_WEIGHT = {"house": 1.0, "tower": 0.7, "slide": 1.0, "swing": 0.9}


def options(f, p, add):
    """Add building / playing choices to a figure's think()."""
    w, H = f.world, f.H
    level = w.build
    bw = S.BUILD_LEVELS.get(level, 0.0)
    alive = [s for s in w.structures if s.alive]
    if p is w.floor:
        if bw > 0:
            todo = [s for s in alive if not s.done and len(s.builders) < 3 and abs(s.x - f.x) < 30 * H]
            if todo:
                s = min(todo, key=lambda s: abs(s.x - f.x))
                add(2.5 if s.builders else 1.5, "build", lambda: a_build(f, s))
            elif len(alive) < w.max_buildings and w.build_kinds:
                add(bw, "build", lambda: a_build(f))
        for s in alive:
            if s.done and abs(s.x - f.x) < 25 * H:
                wgt = PLAY_WEIGHT[s.kind]
                if s.kind in ("slide", "swing") and s.rider is not None:
                    continue
                add(wgt, "play", lambda s=s: a_play(f, s))
    elif p.sid:
        s = w.structure(p.sid)
        if s is None:
            return
        key = p.pid.split(":", 1)[1]
        if key in ("top", "attic", "slidetop") and s.ladder(key) is not None:
            add(1.5, "play", lambda: climb_down(f, s, key))
        if key == "slidetop" and s.rider is None:
            add(4.0, "play", lambda: ride_slide(f, s))
