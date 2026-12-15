"""Stick figure skeleton: proportions, forward kinematics and the pose library.

All angles are radians.
  torso        lean from straight up, positive = leaning forward
  head         extra tilt of the neck on top of the torso
  ft/bt        front/back thigh, measured from straight down, positive = forward
  fk/bk        knee bend, positive bends the shin backward (shin = thigh - knee)
  fa/ba        front/back upper arm, from straight down, positive = forward
  fe/be        elbow bend, positive bends the forearm forward (fore = upper + elbow)

"Front" limbs are the ones nearest the viewer; the back ones are drawn darker.
Every pose function returns a fresh dict so callers may modify it.
"""
from math import sin, cos, pi

THIGH = SHIN = 0.235
TORSO = 0.30
SHOULDER = 0.90          # arms attach this far up the torso
NECK = 0.035
HEAD_R = 0.095
UPPER, FORE = 0.175, 0.165
LINE = 0.075             # stroke width
LEG = THIGH + SHIN

KEYS = ("torso", "head", "ft", "fk", "bt", "bk", "fa", "fe", "ba", "be")


def fk(p, H, f):
    """Joint positions relative to the hip (y points down). f = facing, from -1
    (left) to +1 (right); in between the figure is turning toward the viewer,
    so the limbs spread apart sideways like a front view."""
    t = p["torso"]
    tx, ty = sin(t) * f, -cos(t)
    neck = (tx * TORSO * H, ty * TORSO * H)
    sh = (neck[0] * SHOULDER, neck[1] * SHOULDER)
    h = t + p["head"]
    d = (NECK + HEAD_R) * H
    head = (neck[0] + sin(h) * f * d, neck[1] - cos(h) * d)

    def limb(ox, oy, a1, a2, l1, l2):
        jx, jy = ox + sin(a1) * f * l1 * H, oy + cos(a1) * l1 * H
        return (jx, jy), (jx + sin(a2) * f * l2 * H, jy + cos(a2) * l2 * H)

    fkn, ffo = limb(0.0, 0.0, p["ft"], p["ft"] - p["fk"], THIGH, SHIN)
    bkn, bfo = limb(0.0, 0.0, p["bt"], p["bt"] - p["bk"], THIGH, SHIN)
    fel, fha = limb(sh[0], sh[1], p["fa"], p["fa"] + p["fe"], UPPER, FORE)
    bel, bha = limb(sh[0], sh[1], p["ba"], p["ba"] + p["be"], UPPER, FORE)
    spread = 1.0 - min(1.0, abs(f))
    if spread > 0.01:
        s = spread * H
        fkn, ffo = (fkn[0] + 0.05 * s, fkn[1]), (ffo[0] + 0.08 * s, ffo[1])
        bkn, bfo = (bkn[0] - 0.05 * s, bkn[1]), (bfo[0] - 0.08 * s, bfo[1])
        fel, fha = (fel[0] + 0.09 * s, fel[1]), (fha[0] + 0.14 * s, fha[1])
        bel, bha = (bel[0] - 0.09 * s, bel[1]), (bha[0] - 0.14 * s, bha[1])
    return {"hip": (0.0, 0.0), "neck": neck, "sh": sh, "head": head,
            "fknee": fkn, "ffoot": ffo, "bknee": bkn, "bfoot": bfo,
            "felbow": fel, "fhand": fha, "belbow": bel, "bhand": bha}


def mix(a, b, u):
    return {k: a[k] + (b[k] - a[k]) * u for k in KEYS}


def _p(torso=0.0, head=0.0, ft=0.07, fk=0.05, bt=-0.07, bk=0.05,
       fa=0.10, fe=0.14, ba=-0.12, be=0.16):
    return {"torso": torso, "head": head, "ft": ft, "fk": fk, "bt": bt, "bk": bk,
            "fa": fa, "fe": fe, "ba": ba, "be": be}


# --- standing around ---------------------------------------------------------

def stand(t=0.0, style="relaxed"):
    """Relaxed: feet a little apart, soft knees, loose arms, slow breathing.
    Other styles: hands on hips, one hand on a hip."""
    b = sin(t * 1.7) * 0.012
    p = _p(torso=0.03 + b, head=-0.03 - b * 0.5, ft=0.12, fk=0.10, bt=-0.11, bk=0.08,
           fa=0.08 + b, fe=0.16, ba=-0.14 - b, be=0.22)
    if style == "hips":
        p.update(fa=-0.5, fe=1.9, ba=0.6, be=-1.9, torso=-0.02 + b)
    elif style == "hip":
        p.update(fa=-0.5, fe=1.9)
    return p


def walk(ph, run=False, stride=1.0):
    A = (0.78 if run else 0.40) * stride
    kA = 1.5 if run else 0.68
    arm = 0.95 if run else 0.52
    el = 1.5 if run else 0.15
    lean = 0.6 if run else 0.06       # a real sprint leans hard into it
    s1, c1 = sin(ph), cos(ph)
    # Knees: big bend while swinging forward, a soft give just after heel strike.
    give = 0.36 * max(0.0, s1) * max(0.0, -c1)
    give_b = 0.36 * max(0.0, -s1) * max(0.0, c1)
    bob = sin(2 * ph)
    return _p(torso=lean + 0.03 * abs(s1) + 0.02 * bob, head=-lean * 0.7 - 0.04 * bob,
              ft=A * s1, fk=0.06 + kA * max(0.0, c1) + give,
              bt=-A * s1, bk=0.06 + kA * max(0.0, -c1) + give_b,
              # elbows bend more on the forward swing (follow-through)
              fa=0.08 - arm * s1, fe=el + 0.3 * max(0.0, -s1),
              ba=0.08 + arm * s1, be=el + 0.3 * max(0.0, s1))


def crouch(d=1.0):
    return _p(torso=0.35 * d, head=-0.3 * d, ft=0.95 * d, fk=1.7 * d, bt=0.5 * d, bk=1.5 * d,
              fa=0.55 * d, fe=0.4, ba=-0.4 * d, be=0.5)


def hero_land():
    return _p(torso=0.95, head=-0.7, ft=1.45, fk=1.75, bt=0.05, bk=1.75,
              fa=0.15, fe=0.0, ba=-1.6, be=0.2)


def wave(t):
    return _p(torso=-0.03, head=0.1, fa=2.65, fe=0.45 + 0.45 * sin(t * 11), ba=-0.1, be=0.15)


def stretch(t):
    s = sin(t * 2.0) * 0.06
    return _p(torso=-0.14 + s, head=0.3, fa=3.0, fe=0.1, ba=3.05, be=0.1, ft=0.05, bt=-0.05)


def scratch(t):
    return _p(torso=0.0, head=0.15, fa=2.35, fe=2.05 + 0.3 * sin(t * 15), ba=-0.1, be=0.2)


def curious(t):
    return _p(torso=0.08, head=0.2 + 0.05 * sin(t * 1.7), fa=1.0, fe=2.3, ba=-0.15, be=0.3)


def shrug(t):
    return _p(torso=-0.02, head=0.15, fa=0.9, fe=1.6, ba=-0.9, be=1.6)


def look_down(t):
    return _p(torso=0.25, head=0.4, fa=0.3, fe=0.3, ba=-0.2, be=0.3)


def dance(t):
    b = sin(t * 8.0)
    s = sin(t * 4.0)
    return _p(torso=0.12 * b, head=-0.15 * b,
              ft=0.25 + 0.35 * max(0.0, b), fk=0.2 + 0.9 * max(0.0, b),
              bt=-0.2 + 0.35 * max(0.0, -b), bk=0.2 + 0.9 * max(0.0, -b),
              fa=0.4 + 2.3 * (0.5 + 0.5 * s), fe=0.6, ba=0.4 + 2.3 * (0.5 - 0.5 * s), be=0.6)


def pushup(t):
    u = 0.5 + 0.5 * sin(t * 4.5)
    up = _p(torso=1.10, head=-0.5, ft=-1.10, fk=0.0, bt=-1.10, bk=0.0, fa=0.0, fe=0.0, ba=0.05, be=0.0)
    dn = _p(torso=1.22, head=-0.55, ft=-1.22, fk=0.0, bt=-1.22, bk=0.0, fa=-0.9, fe=0.9, ba=-0.85, be=0.85)
    return mix(up, dn, u)


def sit(t=0.0):
    return _p(torso=-0.08 + 0.012 * sin(t * 2.0), head=0.05, ft=2.2, fk=1.26, bt=2.0, bk=1.1,
              fa=0.95, fe=0.6, ba=0.8, be=0.7)


def sit_edge(t):
    s = sin(t * 3.0)
    return _p(torso=-0.06, head=0.12, ft=1.5, fk=1.45 + 0.35 * s, bt=1.4, bk=1.35 - 0.35 * s,
              fa=-0.55, fe=0.15, ba=-0.7, be=0.1)


def lie_back(t=0.0):
    b = sin(t * 1.6) * 0.03
    return _p(torso=-1.45, head=-0.15, ft=1.45, fk=0.15 + b, bt=1.25, bk=0.45,
              fa=-2.2, fe=0.3, ba=-1.6, be=0.2)


def sleep(t):
    b = sin(t * 1.3) * 0.04
    return _p(torso=-1.47 + b * 0.3, head=-0.25, ft=1.6, fk=0.9, bt=1.35, bk=1.1,
              fa=-0.6 + b, fe=1.9, ba=-1.2, be=1.2)


def shake_off(t):
    s = sin(t * 18) * 0.25
    return _p(torso=0.15, head=0.1, fa=0.6 + s, fe=1.0, ba=0.4 - s, be=1.0)


def victory(t):
    b = abs(sin(t * 7.0))
    return _p(torso=-0.08, head=0.25, fa=2.85 - 0.2 * b, fe=0.15, ba=2.7 - 0.2 * b, be=0.2,
              ft=0.05 + 0.15 * b, fk=0.05 + 0.3 * b, bt=-0.05 + 0.1 * b, bk=0.05 + 0.3 * b)


def duck(t):
    return _p(torso=0.6, head=0.2, ft=1.1, fk=2.0, bt=0.6, bk=1.9, fa=2.3, fe=1.9, ba=2.5, be=1.8)


# --- airborne ----------------------------------------------------------------

def air_up(t=0.0):
    return _p(torso=0.12, head=0.05, ft=0.85, fk=1.3, bt=0.25, bk=0.9, fa=2.5, fe=0.3, ba=2.2, be=0.5)


def air_down(t):
    w = sin(t * 9.0)
    return _p(torso=0.05, head=-0.1, ft=0.35 + 0.1 * w, fk=0.5, bt=-0.15 - 0.1 * w, bk=0.4,
              fa=1.7 + 0.25 * w, fe=0.3, ba=1.4 - 0.25 * w, be=0.4)


def flail(t):
    a, b = sin(t * 17.0), sin(t * 13.0 + 1.0)
    return _p(torso=-0.1 + 0.08 * a, head=0.15, ft=0.6 + 0.5 * a, fk=0.6 + 0.3 * b,
              bt=-0.3 - 0.5 * a, bk=0.8 - 0.3 * b, fa=2.4 + 0.7 * a, fe=0.4 + 0.4 * b,
              ba=1.9 - 0.7 * b, be=0.6 + 0.3 * a)


def tuck(t=0.0):
    return _p(torso=0.5, head=-0.3, ft=1.9, fk=2.3, bt=1.7, bk=2.2, fa=1.2, fe=1.4, ba=1.0, be=1.5)


def dash_wind(t=0.0):
    return _p(torso=0.75, head=-0.6, ft=1.0, fk=1.9, bt=-0.2, bk=1.4, fa=-0.9, fe=0.6, ba=-1.2, be=0.5)


def dash(t=0.0):
    """Zipping along almost horizontally, limbs streaming behind."""
    return _p(torso=1.05, head=-0.85, ft=-0.35, fk=0.9, bt=-0.85, bk=0.5, fa=-1.6, fe=0.2, ba=-1.9, be=0.15)


def skid(t=0.0):
    return _p(torso=-0.35, head=0.2, ft=0.95, fk=0.1, bt=-0.1, bk=0.9, fa=1.3, fe=0.4, ba=-0.6, be=0.6)


def drag_walk(ph):
    """Walking forward, dragging something behind with the front hand."""
    q = walk(ph)
    q.update(torso=0.38, head=-0.25, fa=-1.05, fe=0.1)
    return q


def hold_up(t=0.0):
    """Hanging on to something above with the front hand."""
    return _p(torso=-0.05, head=0.3, ft=0.3 + 0.2 * sin(t * 9), fk=0.6, bt=-0.2 - 0.2 * sin(t * 9), bk=0.7,
              fa=2.95, fe=0.05, ba=0.8 + 0.4 * sin(t * 7), be=0.6)


def toss(t=0.0):
    return _p(torso=-0.25, head=0.3, ft=0.3, fk=0.2, bt=-0.4, bk=0.3, fa=2.5, fe=0.0, ba=-0.6, be=0.4)


def climb(ph):
    """Facing a window edge, hands reaching up it, feet against it."""
    s = sin(ph)
    return _p(torso=0.08, head=-0.25, ft=0.9 + 0.5 * s, fk=1.6 + 0.4 * s, bt=0.9 - 0.5 * s, bk=1.6 - 0.4 * s,
              fa=2.75 + 0.3 * s, fe=0.25 - 0.2 * s, ba=2.75 - 0.3 * s, be=0.25 + 0.2 * s)


def ground_pound(t=0.0):
    return _p(torso=0.0, head=0.25, ft=0.1, fk=0.0, bt=-0.12, bk=0.05, fa=2.9, fe=0.1, ba=2.75, be=0.15)


def kneel_type(t):
    """Kneeling on a title bar, hammering at it like a keyboard."""
    a, b = sin(t * 24.0), sin(t * 24.0 + 2.1)
    return _p(torso=0.85, head=-0.2, ft=1.55, fk=2.25, bt=0.55, bk=2.35,
              fa=0.25 + 0.25 * max(0.0, a), fe=0.5 - 0.3 * a, ba=0.15 + 0.25 * max(0.0, b), be=0.5 - 0.3 * b)


def read_back(t):
    return _p(torso=0.6, head=0.1, ft=1.55, fk=2.25, bt=0.55, bk=2.35, fa=1.0, fe=2.2, ba=0.2, be=0.4)


def balance(t):
    a = sin(t * 14.0)
    return _p(torso=0.1 * a, head=-0.1 * a, ft=0.2, fk=0.25, bt=-0.2, bk=0.25,
              fa=1.6 + 1.2 * a, fe=0.3, ba=1.6 - 1.2 * a, be=0.3)


def dangle(grip, t, kick):
    """Limp pose while held by the cursor. grip is the joint being held."""
    k1, k2 = sin(t * 9.0) * kick, sin(t * 7.0 + 2.0) * kick
    sway = sin(t * 3.0) * 0.08
    if grip in ("ffoot", "bfoot"):
        # Upside down: arms hang toward the head, the free leg flops.
        held = dict(t=0.0, k=0.0)
        free = dict(t=-0.6 + 0.4 * k1, k=0.9 + 0.3 * k2)
        legs = (held, free) if grip == "ffoot" else (free, held)
        return _p(torso=0.0 + 0.1 * k2, head=0.25, ft=legs[0]["t"], fk=legs[0]["k"],
                  bt=legs[1]["t"], bk=legs[1]["k"],
                  fa=pi - 0.25 + 0.5 * k1, fe=0.2, ba=-pi + 0.3 + 0.5 * k2, be=0.2)
    p = _p(torso=0.05 * k1, head=0.3, ft=0.15 + 0.45 * k1, fk=0.25 + 0.5 * max(0.0, k1),
           bt=-0.1 + 0.45 * k2, bk=0.25 + 0.5 * max(0.0, k2),
           fa=0.15 + sway + 0.6 * k2, fe=0.15 + 0.4 * abs(k1), ba=-0.1 - sway + 0.6 * k1, be=0.2)
    if grip == "fhand":
        p["fa"], p["fe"], p["head"] = pi, 0.0, 0.15
    elif grip == "bhand":
        p["ba"], p["be"], p["head"] = pi, 0.0, 0.15
    return p


# --- fighting ------------------------------------------------------------------

def stance(t):
    b = sin(t * 7.0) * 0.06
    return _p(torso=0.18, head=-0.12, ft=0.42 + b, fk=0.45 + 2 * b, bt=-0.42 + b, bk=0.38 + 2 * b,
              fa=1.25, fe=1.95, ba=0.95, be=2.15)


def shuffle(ph, t=0.0):
    """Fighting footwork: guard up, short quick steps that lift the feet."""
    p = stance(t)
    s, c = sin(ph), cos(ph)
    p["ft"] = 0.42 + 0.22 * s
    p["bt"] = -0.42 + 0.22 * s
    p["fk"] = 0.45 + 0.55 * max(0.0, c)
    p["bk"] = 0.38 + 0.55 * max(0.0, -c)
    p["torso"] += 0.03 * sin(2 * ph)
    return p


def guard_run(ph):
    """Running in to fight, fists already up."""
    p = walk(ph, True)
    p.update(fa=1.1 - 0.25 * sin(ph), fe=2.0, ba=0.9 + 0.25 * sin(ph), be=2.15)
    return p


def block(t):
    return _p(torso=0.0, head=-0.25, ft=0.35, fk=0.4, bt=-0.45, bk=0.35, fa=1.0, fe=2.5, ba=1.15, be=2.4)


def hit(t=0.0):
    return _p(torso=-0.5, head=-0.45, ft=0.3, fk=0.3, bt=-0.5, bk=0.2, fa=-0.6, fe=0.6, ba=-1.1, be=0.5)


def jab_wind(t):
    p = stance(t); p.update(fa=1.0, fe=2.3, torso=0.12); return p


def jab(t):
    p = stance(t); p.update(fa=1.57, fe=0.05, torso=0.32); return p


def cross_wind(t):
    p = stance(t); p.update(ba=0.7, be=2.3, torso=0.05); return p


def cross(t):
    p = stance(t); p.update(ba=1.6, be=0.0, fa=1.1, fe=2.1, torso=0.45); return p


def kick_wind(t):
    return _p(torso=0.0, head=-0.1, ft=1.5, fk=1.9, bt=-0.15, bk=0.15, fa=0.9, fe=1.6, ba=-0.6, be=1.0)


def kick(t):
    return _p(torso=-0.25, head=-0.05, ft=1.62, fk=0.05, bt=-0.2, bk=0.1, fa=0.6, fe=1.2, ba=-0.8, be=0.8)


def upper_wind(t):
    return _p(torso=0.45, head=-0.4, ft=0.8, fk=1.3, bt=0.0, bk=1.0, fa=1.2, fe=1.9, ba=0.2, be=1.9)


def uppercut(t):
    return _p(torso=-0.1, head=0.1, ft=0.1, fk=0.05, bt=-0.3, bk=0.1, fa=1.0, fe=2.0, ba=2.75, be=0.4)


def flying_kick(t=0.0):
    return _p(torso=-0.35, head=0.0, ft=1.55, fk=0.05, bt=0.3, bk=1.9, fa=0.4, fe=1.4, ba=-1.2, be=0.5)


def air_punch(t=0.0):
    return _p(torso=0.0, head=0.2, ft=0.4, fk=0.9, bt=-0.2, bk=0.6, fa=2.6, fe=0.0, ba=0.6, be=1.4)


# --- building and playing ----------------------------------------------------

def hammer(aim, lift, t=0.0):
    """Hammering at a point: the front arm points at it (aim, from straight
    down) and lift raises the hammer back over the shoulder."""
    b = sin(t * 1.3) * 0.02
    return _p(torso=0.14 + 0.06 * lift + b, head=-0.12 + 0.05 * lift, ft=0.32, fk=0.32, bt=-0.22, bk=0.22,
              fa=aim + 1.05 * lift, fe=0.15 + 0.75 * lift, ba=0.55, be=1.0)


def sit_chair(t, eat=False):
    """Sitting on a chair at a table (anchor at the hip)."""
    p = _p(torso=0.08, head=0.05, ft=1.5, fk=1.45, bt=1.45, bk=1.5, fa=1.25, fe=0.45, ba=1.1, be=0.5)
    if eat:
        a = 0.5 + 0.5 * sin(t * 6.0)
        p.update(fa=0.9 + 0.6 * a, fe=1.2 + 1.2 * a, head=0.05 - 0.08 * a)
    return p


def ride_slide(t, ang):
    """Sitting on a slide, legs out, arms up; leans back as it gets steep."""
    w = sin(t * 8.0) * 0.08
    return _p(torso=-0.25 - 0.5 * ang, head=0.25, ft=1.45, fk=0.15, bt=1.35, bk=0.25,
              fa=2.6 + w, fe=0.2, ba=2.4 - w, be=0.3)


def swing_ride(u):
    """On a swing holding the ropes. u = +1 swinging forward (legs out, lean
    back), -1 swinging back (legs tucked, lean forward)."""
    k = 0.5 + 0.5 * u
    return _p(torso=0.2 - 0.45 * k, head=0.1 + 0.15 * k, ft=1.25 + 0.3 * k, fk=1.6 - 1.4 * k,
              bt=1.2 + 0.3 * k, bk=1.65 - 1.4 * k, fa=2.75, fe=0.2, ba=2.7, be=0.25)
