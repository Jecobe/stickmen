"""QPainter drawing for figures, speech marks and effects."""
import random
from math import sin, cos, pi

from PySide6.QtCore import Qt, QPointF
from PySide6.QtGui import QColor, QPen, QPainter, QPainterPath, QPolygonF, QFont, QPixmap

import poses as P

BACK = (("hip", "bknee", "bfoot"), ("sh", "belbow", "bhand"))
FRONT = (("hip", "neck"), ("hip", "fknee", "ffoot"), ("sh", "felbow", "fhand"))
SEGMENTS = (("hip", "neck"), ("hip", "fknee"), ("fknee", "ffoot"), ("hip", "bknee"), ("bknee", "bfoot"),
            ("sh", "felbow"), ("felbow", "fhand"), ("sh", "belbow"), ("belbow", "bhand"))


def _pen(color, width):
    pen = QPen(color, width)
    pen.setCapStyle(Qt.PenCapStyle.RoundCap)
    pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
    return pen


def outline_for(col):
    return QColor(0, 0, 0, 120) if col.lightness() > 80 else QColor(255, 255, 255, 150)


def _chain_path(path, pts, chain, bends, ox, oy):
    """A limb as connected curves: each bone is a quadratic bowed sideways by
    bends[(a, b)] pixels (0 = straight)."""
    x0, y0 = pts[chain[0]]
    path.moveTo(x0 + ox, y0 + oy)
    for a, b in zip(chain, chain[1:]):
        (ax, ay), (bx, by) = pts[a], pts[b]
        off = bends.get((a, b), 0.0) if bends else 0.0
        if abs(off) < 0.3:
            path.lineTo(bx + ox, by + oy)
            continue
        dx, dy = bx - ax, by - ay
        L = (dx * dx + dy * dy) ** 0.5 or 1.0
        # control point = midpoint pushed out twice the offset (the curve peaks at the offset)
        cx = (ax + bx) * 0.5 - dy / L * off * 2 + ox
        cy = (ay + by) * 0.5 + dx / L * off * 2 + oy
        path.quadTo(cx, cy, bx + ox, by + oy)


def draw_body(p, pts, H, color, ox=0.0, oy=0.0, bends=None):
    lw = P.LINE * H
    col = QColor(color)
    back = col.darker(135)
    outl = outline_for(col)
    head = QPointF(pts["head"][0] + ox, pts["head"][1] + oy)
    hr = P.HEAD_R * H
    # One path for the outline so overlapping strokes don't darken twice.
    path = QPainterPath()
    for ch in BACK + FRONT:
        _chain_path(path, pts, ch, bends, ox, oy)
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.setPen(_pen(outl, lw + 2.6))
    p.drawPath(path)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(outl)
    p.drawEllipse(head, hr + 1.3, hr + 1.3)
    p.setBrush(Qt.BrushStyle.NoBrush)
    for chains, c in ((BACK, back), (FRONT, col)):
        path = QPainterPath()
        for ch in chains:
            _chain_path(path, pts, ch, bends, ox, oy)
        p.setPen(_pen(c, lw))
        p.drawPath(path)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(col)
    p.drawEllipse(head, hr, hr)


def _star(cx, cy, r_out, r_in, n, rot=0.0):
    pts = []
    for i in range(n * 2):
        r = r_out if i % 2 == 0 else r_in
        a = rot + i * pi / n
        pts.append(QPointF(cx + cos(a) * r, cy + sin(a) * r))
    return QPolygonF(pts)


def _text(p, text, x, y, px, fill, alpha=255, anchor_center=True):
    font = QFont()
    font.setBold(True)
    font.setPixelSize(max(6, int(px)))
    path = QPainterPath()
    path.addText(0, 0, font, text)
    br = path.boundingRect()
    dx = x - br.center().x() if anchor_center else x
    path.translate(dx, y - br.bottom())
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.setPen(_pen(QColor(20, 20, 20, alpha), max(2.0, px * 0.14)))
    p.drawPath(path)
    c = QColor(fill)
    c.setAlpha(alpha)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(c)
    p.drawPath(path)


def draw_trails(p, f, ox, oy):
    """Smears behind fast-moving fists, feet and heads (like hand-drawn speed streaks)."""
    H = f.H
    frames = list(f.trail)
    if len(frames) < 3:
        return
    col = QColor(f.color)
    lw = P.LINE * H
    hips = [fr["hip"] for fr in frames]
    for j in ("fhand", "bhand", "ffoot", "bfoot", "head"):
        path = [fr[j] for fr in frames]
        # Only motion relative to the body counts: a plain fall shouldn't smear.
        rel = [(q[0] - h[0], q[1] - h[1]) for q, h in zip(path, hips)]
        dist = sum(((rel[i + 1][0] - rel[i][0]) ** 2 + (rel[i + 1][1] - rel[i][1]) ** 2) ** 0.5
                   for i in range(len(rel) - 1))
        if dist < 0.45 * H:
            continue
        n = len(path) - 1
        for i in range(n):
            u = (i + 1) / n
            c = QColor(col)
            c.setAlpha(int(110 * u * min(1.0, (dist - 0.45 * H) / (0.6 * H))))
            w = lw * (0.35 + 0.65 * u) * (1.6 if j == "head" else 1.0)
            p.setPen(_pen(c, w))
            p.drawLine(QPointF(path[i][0] + ox, path[i][1] + oy), QPointF(path[i + 1][0] + ox, path[i + 1][1] + oy))


def draw_figure(p, f, ox, oy):
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    if not f.pts:
        return
    H = f.H
    if f.world.blur:
        for i, g in enumerate(f.ghosts):       # after-images when flying fast
            p.setOpacity(0.18 + 0.1 * i)
            draw_body(p, g, H, f.color, ox, oy)
        p.setOpacity(1.0)
        draw_trails(p, f, ox, oy)
    if f.shake and f.freeze > 0:                # hit-stop jitter on the one who got hit
        ox += random.uniform(-0.05, 0.05) * H
        oy += random.uniform(-0.03, 0.03) * H
    draw_body(p, f.pts, H, f.color, ox, oy, f.bends)
    draw_tool(p, f, ox, oy)
    hx, hy = f.pts["head"][0] + ox, f.pts["head"][1] + oy
    if f.dizzy_t > 0:
        p.setPen(_pen(QColor(90, 60, 0, 200), 1.0))
        p.setBrush(QColor(255, 215, 40))
        for i in range(3):
            a = f.t * 5.0 + i * 2 * pi / 3
            p.drawPolygon(_star(hx + cos(a) * 0.26 * H, hy - 0.2 * H + sin(a) * 0.07 * H,
                                0.06 * H, 0.025 * H, 5, a))
    if f.sleeping:
        for i in range(3):
            u = (f.t * 0.45 + i / 3.0) % 1.0
            _text(p, "z", hx + (0.15 + 0.3 * u) * H, hy - (0.12 + 0.6 * u) * H,
                  (0.16 + 0.14 * u) * H, "#ffffff", int(255 * sin(u * pi)))
    if f.say_t > 0 and f.say_text:
        alpha = int(255 * min(1.0, f.say_t / 0.2))
        fill = {"?": "#ffffff", "#!": "#ff5a4a", "@#!": "#ff5a4a"}.get(f.say_text, "#ffe14a")
        _text(p, f.say_text, hx, hy - 0.2 * H, 0.42 * H, fill, alpha)


def draw_effect(p, e, ox, oy):
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    u = min(1.0, e.t / e.dur)
    x, y, s = e.x + ox, e.y + oy, e.size
    if e.color is None:
        e.color = random.uniform(0, pi)      # used as a fixed per-effect angle
    if e.kind == "impact":
        r = s * (0.22 + 0.38 * (1 - (1 - u) ** 3))
        a = int(255 * (1 - u) ** 0.6)
        p.setPen(_pen(QColor(255, 120, 20, a), max(1.5, s * 0.03)))
        p.setBrush(QColor(255, 255, 255, a))
        p.drawPolygon(_star(x, y, r, r * 0.42, 8, e.color))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(255, 230, 80, a))
        p.drawPolygon(_star(x, y, r * 0.55, r * 0.25, 8, e.color + 0.2))
    elif e.kind == "spark":
        a = int(255 * (1 - u))
        p.setPen(_pen(QColor(220, 240, 255, a), max(1.5, s * 0.035)))
        for i in range(6):
            ang = e.color + i * pi / 3
            r0, r1 = s * (0.08 + 0.2 * u), s * (0.18 + 0.32 * u)
            p.drawLine(QPointF(x + cos(ang) * r0, y + sin(ang) * r0),
                       QPointF(x + cos(ang) * r1, y + sin(ang) * r1))
    elif e.kind in ("dust", "poof"):
        a = int(170 * (1 - u))
        p.setPen(Qt.PenStyle.NoPen)
        if e.kind == "dust":
            p.setBrush(QColor(200, 200, 200, a))
            for i in (-2, -1, 1, 2):
                cx = x + i * s * 0.16 * (0.4 + u)
                cy = y - s * 0.05 - u * s * 0.08
                r = s * 0.05 * (1 + u * 1.6) * (1.2 if abs(i) == 1 else 0.9)
                p.drawEllipse(QPointF(cx, cy), r, r)
        else:
            p.setBrush(QColor(240, 240, 240, a))
            for i in range(9):
                ang = e.color + i * 2 * pi / 9
                d = s * (0.1 + 0.35 * u)
                r = s * (0.12 + 0.1 * u)
                p.drawEllipse(QPointF(x + cos(ang) * d, y + sin(ang) * d * 0.8), r, r)


def effect_extent(e):
    return e.size * 0.9


def icon_pixmap(color, size=64):
    """A little waving stick figure for the tray / menus."""
    H = size * 0.86
    pts = P.fk(P.wave(0.6), H, 1)
    xs = [q[0] for q in pts.values()]
    ys = [q[1] for q in pts.values()]
    ox = size / 2 - (min(xs) + max(xs)) / 2
    oy = size / 2 - (min(ys) - P.HEAD_R * H + max(ys) + P.LINE * H / 2) / 2
    pm = QPixmap(size, size)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    draw_body(p, pts, H, color, ox, oy)
    p.end()
    return pm


# ------------------------------------------------------------------ buildings
def _poly(pts):
    return QPolygonF([QPointF(x, y) for x, y in pts])


def _partial(pts, u):
    """The first fraction u of a polyline."""
    if u >= 1.0:
        return pts
    segs = [((a, b), ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2) ** 0.5) for a, b in zip(pts, pts[1:])]
    d = u * sum(l for _, l in segs)
    out = [pts[0]]
    for (a, b), l in segs:
        if d >= l:
            out.append(b)
            d -= l
        else:
            k = d / l if l else 0.0
            out.append((a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k))
            break
    return out


def _stroke(p, pts, col, outl, lw):
    if len(pts) < 2:
        return
    path = QPainterPath()
    path.moveTo(*pts[0])
    for q in pts[1:]:
        path.lineTo(*q)
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.setPen(_pen(outl, lw + 2.2))
    p.drawPath(path)
    p.setPen(_pen(col, lw))
    p.drawPath(path)


def draw_tool(p, f, ox, oy):
    """A little hammer in the front hand, along the forearm."""
    if f.tool != "hammer" or not f.pts:
        return
    H = f.H
    (ex, ey), (hx, hy) = f.pts["felbow"], f.pts["fhand"]
    dx, dy = hx - ex, hy - ey
    L = (dx * dx + dy * dy) ** 0.5 or 1.0
    ux, uy = dx / L, dy / L
    ax, ay = hx + ox, hy + oy
    bx, by = ax + ux * 0.2 * H, ay + uy * 0.2 * H          # handle end = hammer head
    nx, ny = -uy, ux
    p.setPen(_pen(QColor(30, 20, 10, 170), P.LINE * H * 0.45 + 2))
    p.drawLine(QPointF(ax, ay), QPointF(bx, by))
    p.setPen(_pen(QColor(150, 105, 60), P.LINE * H * 0.45))
    p.drawLine(QPointF(ax, ay), QPointF(bx, by))
    hw = 0.075 * H
    p.setPen(_pen(QColor(30, 30, 30, 190), P.LINE * H * 0.9 + 2))
    p.drawLine(QPointF(bx - nx * hw, by - ny * hw), QPointF(bx + nx * hw * 0.6, by + ny * hw * 0.6))
    p.setPen(_pen(QColor(150, 155, 165), P.LINE * H * 0.9))
    p.drawLine(QPointF(bx - nx * hw, by - ny * hw), QPointF(bx + nx * hw * 0.6, by + ny * hw * 0.6))


def draw_structure(p, s, ox, oy):
    import structures as S
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    H = s.H
    col = QColor(s.color)
    outl = outline_for(col)
    lw = P.LINE * H * 0.55

    if s.debris is not None:
        a = max(0.0, 1.0 - max(0.0, s.debris_t - 1.0) / 0.8)
        p.setOpacity(a)
        for d in s.debris:
            c, sn = cos(d.a) * d.hl, sin(d.a) * d.hl
            _stroke(p, [(d.x - c + ox, d.y - sn + oy), (d.x + c + ox, d.y + sn + oy)], col, outl, lw)
        p.setOpacity(1.0)
        return

    def W(pt):
        x, y = s.w(pt)
        return x + ox, y + oy

    # unbuilt parts show as a faint dashed blueprint while it's going up
    if not s.done:
        ghost = QColor(col)
        ghost.setAlpha(90)
        pen = QPen(ghost, max(1.5, lw * 0.25))
        pen.setStyle(Qt.PenStyle.DashLine)
        p.setPen(pen)
        p.setBrush(Qt.BrushStyle.NoBrush)
        for st in s.steps[s.cur:]:
            for part in st.parts:
                for a, b in S.part_segments(part):
                    p.drawLine(QPointF(*W(a)), QPointF(*W(b)))

    for i, st in enumerate(s.steps):
        if i > s.cur or (i == s.cur and (s.done or s.prog <= 0)):
            break
        u = 1.0 if i < s.cur else min(1.0, s.prog / st.work)
        for part in st.parts:
            _draw_part(p, s, part, u, W, col, outl, lw, H)


def _draw_part(p, s, part, u, W, col, outl, lw, H):
    import structures as S
    k, pts = part.kind, part.pts
    if k == "line":
        _stroke(p, [W(q) for q in _partial(pts, u)], col, outl, lw)
    elif k == "plank":
        _stroke(p, [W(q) for q in _partial(pts, u)], col.darker(115), outl, lw * 1.6)
    elif k == "fill":
        c = QColor(col)
        c.setAlpha(int(part.extra.get("alpha", 40) * u))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(c)
        p.drawPolygon(_poly([W(q) for q in pts]))
    elif k == "poly":
        c = QColor(col.darker(140))
        c.setAlpha(int(part.extra.get("alpha", 140) * u))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(c)
        p.drawPolygon(_poly([W(q) for q in pts]))
        _stroke(p, [W(q) for q in _partial(pts + [pts[0]], u)], col, outl, lw)
        if part.extra.get("chimney") and u >= 1.0 and s.occupants:
            x0, y0 = W(((pts[1][0] + pts[2][0]) / 2, pts[1][1]))
            for i in range(3):
                v = (s.t * 0.35 + i / 3.0) % 1.0
                c = QColor(235, 235, 235, int(150 * sin(v * pi)))
                p.setPen(Qt.PenStyle.NoPen)
                p.setBrush(c)
                r = (0.06 + 0.12 * v) * H
                p.drawEllipse(QPointF(x0 + sin(v * 5 + i) * 0.1 * H + v * 0.2 * H, y0 - v * 1.1 * H), r, r)
    elif k == "hatch":
        if u >= 1.0:
            _stroke(p, [W(pts[0]), W(pts[1])], col.lighter(130), outl, lw * 0.8)
    elif k == "ladder":
        (x, y0), (_, y1) = pts
        y1u = y0 + (y1 - y0) * u
        for dx in (-0.12, 0.12):
            _stroke(p, [W((x + dx, y0)), W((x + dx, y1u))], col.lighter(115), outl, lw * 0.7)
        n = max(1, int(abs(y1 - y0) / 0.3))
        for i in range(1, n + 1):
            y = y0 + (y1 - y0) * i / n
            if (y - y1u) * (y1 - y0) > 0.001:
                break
            _stroke(p, [W((x - 0.12, y)), W((x + 0.12, y))], col.lighter(115), outl, lw * 0.6)
    elif k == "door":
        x, y = pts[0]
        side = part.extra["side"]
        open_ = s.doors.get(side, 0.0)
        c = QColor(col.darker(160))
        c.setAlpha(int(220 * u))
        if open_ < 0.05:
            _stroke(p, [W((x, y)), W((x, y - 1.0 * u))], c, outl, lw * 1.8)
        else:
            wd = 0.55 * sin(open_ * pi / 2) * side
            quad = [W((x, y)), W((x, y - 1.0)), W((x + wd, y - 1.05)), W((x + wd, y + 0.05))]
            p.setPen(_pen(outl, 2.0))
            p.setBrush(c)
            p.drawPolygon(_poly(quad))
            kx, ky = W((x + wd * 0.8, y - 0.5))
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(QColor(255, 210, 60))
            p.drawEllipse(QPointF(kx, ky), 0.035 * H, 0.035 * H)
    elif k == "window":
        (x, y), r = pts[0], part.extra["size"] / 2
        sky = QColor(150, 205, 255, int(120 * u))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(sky)
        p.drawPolygon(_poly([W((x - r, y - r)), W((x + r, y - r)), W((x + r, y + r)), W((x - r, y + r))]))
        box = [(x - r, y - r), (x + r, y - r), (x + r, y + r), (x - r, y + r), (x - r, y - r)]
        _stroke(p, [W(q) for q in _partial(box, u)], col, outl, lw * 0.7)
        if u >= 1.0:
            _stroke(p, [W((x, y - r)), W((x, y + r))], col, outl, lw * 0.5)
            _stroke(p, [W((x - r, y)), W((x + r, y))], col, outl, lw * 0.5)
    elif k == "picture":
        (x, y), r = pts[0], part.extra["size"] / 2
        box = [(x - r, y - r * 0.8), (x + r, y - r * 0.8), (x + r, y + r * 0.8), (x - r, y + r * 0.8),
               (x - r, y - r * 0.8)]
        _stroke(p, [W(q) for q in _partial(box, u)], col.darker(130), outl, lw * 0.6)
        if u >= 1.0:
            m = [(x - r * 0.7, y + r * 0.5), (x - r * 0.2, y - r * 0.3), (x + r * 0.15, y + r * 0.2),
                 (x + r * 0.45, y - r * 0.1), (x + r * 0.7, y + r * 0.5)]
            _stroke(p, [W(q) for q in m], QColor(90, 180, 90), outl, lw * 0.35)
    elif k == "bed":
        (x0, y0), (x1, y1) = pts
        c = QColor(col)
        c.setAlpha(int(110 * u))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(c)
        p.drawPolygon(_poly([W((x0, y0)), W((x1, y0)), W((x1, y0 + 0.12)), W((x0, y0 + 0.12))]))
        _stroke(p, [W((x0, y1)), W((x0, y0 - 0.15 * u))], col.darker(130), outl, lw)
        _stroke(p, [W((x1, y1)), W((x1, y0 + 0.1))], col.darker(130), outl, lw)
        _stroke(p, [W(q) for q in _partial([(x0, y0), (x1, y0)], u)], col.darker(130), outl, lw)
        if u >= 1.0:
            p.setBrush(QColor(245, 245, 245, 230))
            p.setPen(_pen(outl, 1.5))
            cx, cy = W((x0 + 0.17 * (1 if x1 > x0 else -1), y0 - 0.05))
            p.drawEllipse(QPointF(cx, cy), 0.13 * H, 0.06 * H)
    elif k == "table":
        (x0, y0), (x1, y1) = pts
        _stroke(p, [W(q) for q in _partial([(x0, y0), (x1, y0)], u)], col.darker(120), outl, lw * 1.2)
        _stroke(p, [W((x0 + 0.08, y0)), W((x0 + 0.08, y0 + (y1 - y0) * u))], col.darker(120), outl, lw * 0.8)
        _stroke(p, [W((x1 - 0.08, y0)), W((x1 - 0.08, y0 + (y1 - y0) * u))], col.darker(120), outl, lw * 0.8)
        if u >= 1.0:
            mx, my = W(((x0 + x1) / 2 + 0.1, y0 - 0.08))
            p.setPen(_pen(outl, 1.5))
            p.setBrush(QColor(255, 255, 255, 230))
            p.drawRect(int(mx - 0.04 * H), int(my - 0.03 * H), int(0.08 * H), int(0.1 * H))
    elif k == "chair":
        x, y = pts[0]
        _stroke(p, [W((x - 0.12, y)), W((x + 0.12, y))], col.darker(120), outl, lw)
        _stroke(p, [W((x - 0.1, y)), W((x - 0.1, y + 0.3 * u))], col.darker(120), outl, lw * 0.7)
        _stroke(p, [W((x + 0.1, y)), W((x + 0.1, y + 0.3 * u))], col.darker(120), outl, lw * 0.7)
        _stroke(p, [W((x - 0.12, y)), W((x - 0.12, y - 0.35 * u))], col.darker(120), outl, lw * 0.7)
    elif k == "flag":
        x, y = pts[0]
        pole_top = W((x, y))
        n = 8
        top, bot = [], []
        for i in range(n + 1):
            v = i / n
            wave = sin(s.t * 6.0 - v * 4.0) * 0.06 * v
            top.append(W((x + 0.55 * v * u, y + wave)))
            bot.append(W((x + 0.55 * v * u * (1 - 0.0), y + 0.32 * (1 - v) + wave)))
        poly = top + bot[::-1]
        c = QColor(col.lighter(110))
        p.setPen(_pen(outl, 1.5))
        p.setBrush(c)
        p.drawPolygon(_poly(poly))
    elif k == "bolt":
        p.setPen(_pen(outl, 1.5))
        p.setBrush(col.lighter(120))
        x, y = W(pts[0])
        p.drawEllipse(QPointF(x, y), 0.06 * H * u, 0.06 * H * u)
    elif k == "swing":
        px, py = pts[0]
        Lr = S.SWING_LEN * u
        a = s.swing_a
        sx, sy = px + sin(a) * Lr * s.flip, py + cos(a) * Lr
        ropes = QColor(60, 50, 40, 220)
        _stroke(p, [W((px, py)), W((sx, sy))], ropes, outl, lw * 0.35)
        if u >= 1.0:
            ca, sa = cos(a), sin(a)
            hw = 0.2
            _stroke(p, [W((sx - ca * hw * s.flip, sy + sa * hw)), W((sx + ca * hw * s.flip, sy - sa * hw))],
                    col.darker(120), outl, lw * 1.4)
    elif k == "slide":
        q = [W(t) for t in _partial(pts, u)]
        if len(q) >= 2:
            path = QPainterPath()
            path.moveTo(*q[0])
            for t in q[1:]:
                path.lineTo(*t)
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.setPen(_pen(outl, lw * 2.6 + 2.2))
            p.drawPath(path)
            p.setPen(_pen(col.lighter(115), lw * 2.6))
            p.drawPath(path)
            p.setPen(_pen(QColor(255, 255, 255, 90), lw * 0.6))
            p.drawPath(path)
