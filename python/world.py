"""The world the stick figures live in: floor, walls, window-top platforms,
the cursor (as reported by the KWin script) and short-lived visual effects."""
import time

from structures import KINDS


FIGHT_LEVELS = {"Never": 0.0, "Rarely": 0.4, "Sometimes": 1.4, "Often": 4.5, "All the time": 14.0}


class Plat:
    """A walkable horizontal segment: the visible part of a window's top edge,
    or the floor (top of the panel / bottom of the work area).
    lreal/rreal say whether each end is the window's real edge (you can sit
    on it or drop off it) rather than where another window covers it."""
    __slots__ = ("pid", "y", "x0", "x1", "lreal", "rreal", "jump", "private", "sid")

    def __init__(self, pid, y, x0, x1, lreal=True, rreal=True, jump=True, private=None, sid=None):
        self.pid, self.y, self.x0, self.x1 = pid, y, x0, x1
        self.lreal, self.rreal = lreal, rreal
        self.jump = jump              # somewhere figures may jump to on a whim
        self.private = private        # inside a building: only figures inside it can land here
        self.sid = sid                # the building it belongs to

    @property
    def width(self):
        return self.x1 - self.x0


class Effect:
    __slots__ = ("kind", "x", "y", "t", "dur", "size", "color", "item")

    def __init__(self, kind, x, y, dur, size, color=None):
        self.kind, self.x, self.y, self.dur, self.size = kind, x, y, dur, size
        self.t = 0.0
        self.color = color
        self.item = None


def _subtract(segs, a, b):
    out = []
    for s0, s1, lr, rr in segs:
        if b <= s0 or a >= s1:
            out.append((s0, s1, lr, rr))
            continue
        if a > s0:
            out.append((s0, a, lr, False))
        if b < s1:
            out.append((b, s1, False, rr))
    return out


class World:
    def __init__(self, screen, H=72):
        self.screen = screen              # (x, y, w, h)
        self.area = screen                # work area (screen minus panels)
        self.H = H
        self.figures = []
        self.effects = []
        self.new_effects = []
        self.geo = {}                     # window id -> (x, y, w, h)
        self.tags = {}                    # window id -> caption, for this app's own windows
        self.pids = {}                    # window id -> process id
        self.client = {}                  # window id -> top-left of its content (inside the frame)
        self.extra = {}                   # temporary platforms on app widgets: pid -> (wid, rx, ry, rw)
        self.apps = None                  # AppBridge when apps/typing are available
        self.structures = []              # things they built (structures.Structure)
        self.structures_dirty = False     # something to save
        self.build = "Sometimes"          # how often they start building: a key of BUILD_LEVELS
        self.max_buildings = 3
        self.build_kinds = list(KINDS)
        self.order = []                   # window ids, bottom to top
        self.platforms = []
        self.floor = None
        self.cursor = None                # (x, y) or None if unknown
        self.cursor_v = (0.0, 0.0)
        self.cursor_speed = 0.0
        self._cursor_t = 0.0
        self.last_cursor_move = time.monotonic()
        self.have_feed = False
        self.fullscreen = False
        self.win_t = 0.0
        self.fight = "Sometimes"           # how often they spar: a key of FIGHT_LEVELS
        self.cursor_fun = True
        self.blur = True                  # motion blur: speed streaks, afterimages, stretching
        self.push = False                 # cursor shoves figures without clicking
        self.cursor_ctl = None            # CursorControl when allowed to move the real cursor
        self.grab_enabled = False
        self.grab_idle = 2.5              # seconds the cursor must sit still before a grab
        self.grabber = None               # the figure currently holding the cursor
        self.grab_next = 0.0              # monotonic time before which nobody grabs it
        self.grab_gap = 30.0              # after a grab, wait this long (to twice this) before the next
        self.cursor_seg = None            # cursor movement during the last frame
        self._cursor_prev = None
        self._rebuild()

    # --- geometry ----------------------------------------------------------
    @property
    def left(self):
        return self.screen[0]

    @property
    def right(self):
        return self.screen[0] + self.screen[2]

    @property
    def top(self):
        return self.screen[1]

    def set_screen(self, screen):
        self.screen = screen
        if not self.have_feed:
            self.area = screen
        self._rebuild()

    def set_size(self, H):
        self.H = H
        for f in self.figures:
            f.H = H
        self._rebuild()

    def _rebuild(self):
        ax, ay, aw, ah = self.area
        self.floor = Plat("floor", ay + ah, self.left, self.right)
        H = self.H
        L, R = self.left, self.right
        floor_y = self.floor.y
        plats = []
        for i, wid in enumerate(self.order):
            x, y, w, h = self.geo[wid]
            # Too close to the top of the screen to stand on, or below the floor.
            if y < ay + H * 1.1 or y > floor_y - 8:
                continue
            segs = [(max(x, L), min(x + w, R), x >= L, x + w <= R)]
            for wid2 in self.order[i + 1:]:
                x2, y2, w2, h2 = self.geo[wid2]
                # A window above this one hides the edge (or the space a figure
                # standing on it would occupy).
                if y2 <= y + 2 and y2 + h2 >= y - H * 0.55:
                    segs = _subtract(segs, x2, x2 + w2)
                    if not segs:
                        break
            for s0, s1, lr, rr in segs:
                if s1 - s0 >= H * 0.6:
                    plats.append(Plat(wid, y, s0, s1, lr, rr))
        # Buttons / text boxes a figure is using inside an app window.
        for pid, (wid, rx, ry, rw) in self.extra.items():
            if wid not in self.geo or wid not in self.client:
                continue
            cx, cy = self.client[wid]
            y, x0, x1 = cy + ry, cx + rx, cx + rx + rw
            segs = [(max(x0, L), min(x1, R), True, True)]
            for wid2 in self.order[self.order.index(wid) + 1:]:
                gx, gy, gw, gh = self.geo[wid2]
                if gy <= y + 2 and gy + gh >= y - H * 0.55:
                    segs = _subtract(segs, gx, gx + gw)
            for s0, s1, lr, rr in segs:
                if s1 - s0 >= 10:
                    plats.append(Plat(pid, y, s0, s1, lr, rr))
        for s in self.structures:
            plats += s.make_plats(Plat)
        self.platforms = plats

    def structure(self, sid):
        for s in self.structures:
            if s.id == sid:
                return s
        return None

    def set_extra(self, extra):
        self.extra = dict(extra)
        self._rebuild()

    def tagged(self, prefix):
        for wid, caption in self.tags.items():
            if caption.startswith(prefix) and wid in self.geo:
                return wid
        return None

    def plats_of(self, wid):
        return [p for p in self.platforms if p.pid == wid]

    def find_plat(self, pid, x, tol=0.0):
        if pid == "floor":
            return self.floor
        for p in self.platforms:
            if p.pid == pid and p.x0 - tol <= x <= p.x1 + tol:
                return p
        return None

    def all_plats(self):
        return self.platforms + [self.floor]

    # --- feed from KWin -------------------------------------------------------
    def apply_feed(self, msg, now):
        self.have_feed = True
        if "c" in msg:
            cx, cy = msg["c"]
            moved = self.cursor is None or (cx, cy) != (self.cursor[0], self.cursor[1])
            if self.cursor is not None and moved:
                dt = now - self._cursor_t
                if 0.0 < dt < 0.3:
                    vx = (cx - self.cursor[0]) / dt
                    vy = (cy - self.cursor[1]) / dt
                    a = 0.5
                    self.cursor_v = (self.cursor_v[0] + (vx - self.cursor_v[0]) * a,
                                     self.cursor_v[1] + (vy - self.cursor_v[1]) * a)
            self.cursor = (cx, cy)
            if moved:                      # a re-sent but unchanged position isn't movement
                self._cursor_t = now
                self.last_cursor_move = time.monotonic()
        if "a" in msg:
            area = tuple(msg["a"])
            if area != self.area:
                self.area = area
                self._rebuild()
        if "fs" in msg:
            self.fullscreen = bool(msg["fs"])
        if "w" in msg:
            self.apply_windows(msg["w"], now)

    def apply_windows(self, wins, now):
        new = {w[0]: (w[1], w[2], w[3], w[4]) for w in wins}
        self.tags = {w[0]: w[5] for w in wins if len(w) > 5 and w[5]}
        self.pids = {w[0]: w[6] for w in wins if len(w) > 6}
        self.client = {w[0]: (w[7], w[8]) for w in wins if len(w) > 8}
        dtw = min(max(now - self.win_t, 1 / 120), 0.25)
        self.win_t = now
        for f in self.figures:
            if f.on_window():
                old, g = self.geo.get(f.plat), new.get(f.plat)
                if g is None:
                    f.lose_ground(scared=True)
                elif old is not None and (g[0] != old[0] or g[1] != old[1]):
                    dx, dy = g[0] - old[0], g[1] - old[1]
                    f.carried(dx, dy, dx / dtw, dy / dtw)
        self.geo = new
        self.order = [w[0] for w in wins]
        self._rebuild()
        for f in self.figures:
            if f.on_window():
                f.check_ground()

    # --- per frame -------------------------------------------------------------
    def idle_time(self):
        if not self.have_feed:
            return 0.0
        return time.monotonic() - self.last_cursor_move

    def step(self, dt, now):
        if self.cursor is not None and now - self._cursor_t > 0.08:
            self.cursor_v = (0.0, 0.0)
        self.cursor_speed = (self.cursor_v[0] ** 2 + self.cursor_v[1] ** 2) ** 0.5
        if self.cursor is not None:
            self.cursor_seg = (self._cursor_prev or self.cursor, self.cursor)
            self._cursor_prev = self.cursor
        for s in self.structures:
            s.step(dt, self.figures)
        if any(s.gone for s in self.structures):
            self.structures = [s for s in self.structures if not s.gone]
        for f in list(self.figures):
            f.step(dt)
        for e in self.effects:
            e.t += dt

    def effect(self, kind, x, y, size=1.0, color=None):
        dur = {"impact": 0.30, "spark": 0.2, "dust": 0.45, "poof": 0.55}.get(kind, 0.4)
        e = Effect(kind, x, y, dur, size * self.H, color)
        self.effects.append(e)
        self.new_effects.append(e)
        return e
