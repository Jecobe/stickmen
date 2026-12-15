#!/usr/bin/env python3
"""Stickmen: little stick figures that live on your KDE Plasma (Wayland) desktop.

They walk along the panel, hop onto window title bars, ride along when you drag
a window (and fall off when you close it), spar with each other and pick
fights with your cursor. Grab one with the mouse to carry it around or throw it.

  stickmen.py                start (or, if already running, unpause it)
  stickmen.py --add red      add a figure to the running instance
  stickmen.py --quit         quit the running instance
"""
import argparse
import json
import math
import os
import random
import signal
import sys
import time
from pathlib import Path

APP_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(APP_DIR))

from PySide6.QtCore import Qt, QObject, QTimer, QUrl, QRect, QPointF, QSizeF, QSettings, Slot, Signal, ClassInfo
from PySide6.QtGui import QRegion, QIcon, QCursor, QGuiApplication, QActionGroup
from PySide6.QtWidgets import QApplication, QSystemTrayIcon, QMenu
from PySide6.QtQml import QQmlApplicationEngine
from PySide6.QtQuick import QQuickWindow, QQuickPaintedItem, QSGRendererInterface
from PySide6.QtDBus import QDBusConnection, QDBusInterface

import poses as P
import render
from apps import AppBridge, FREQS
from cursor_control import CursorControl
from figure import Figure, GROUND, HELD
from settings_window import SettingsWindow
from world import World, FIGHT_LEVELS
from structures import Structure, BUILD_LEVELS, KINDS as STRUCT_KINDS, NAMES as STRUCT_NAMES
import play

SERVICE = "local.stickmen"
IFACE = "local.stickmen.Feed"
SCRIPT_NAME = "stickmen-feed"
COLORS = {
    "Orange": "#ff8a1f", "Blue": "#2f8cff", "Green": "#2ecc40", "Red": "#ff3b3b",
    "Yellow": "#ffd21f", "Purple": "#a55cff", "Pink": "#ff5fb0", "Cyan": "#22d3ee",
    "White": "#f2f2f2", "Black": "#202020",
}
SIZES = {"Small": 54, "Medium": 72, "Large": 96}
SIZE_RANGE = (40, 140)
MAX_FIGURES = 10000
MAX_BUILDINGS = 1000
DEFAULT_CREW = ["Orange", "Blue", "Green"]
AUTOSTART = Path.home() / ".config" / "autostart" / "stickmen.desktop"


def desktop_entry():
    return (
        "[Desktop Entry]\nType=Application\nName=Stickmen\n"
        "Comment=Stick figures that live on your desktop\n"
        f"Exec={sys.executable} {APP_DIR / 'stickmen.py'}\n"
        "Icon=stickmen\nTerminal=false\nCategories=Game;Amusement;\n"
    )


# ---------------------------------------------------------------- scene items
class FigureItem(QQuickPaintedItem):
    def __init__(self, stage, fig):
        super().__init__(stage.root)
        self.stage, self.fig = stage, fig
        self.setAcceptedMouseButtons(Qt.MouseButton.LeftButton | Qt.MouseButton.RightButton)
        self.setCursor(QCursor(Qt.CursorShape.OpenHandCursor))
        self.setAntialiasing(True)
        self._drawn = None            # what was last painted: joint positions + anything else drawn
        self.region = None            # cached clickable area (see Stage.update_mask)
        self.sync()

    def _looks(self):
        """Everything besides the joints that changes how the figure is drawn."""
        f = self.fig
        return (f.color, f.tool, f.world.blur, f.say_text if f.say_t > 0 else None, len(f.ghosts))

    def sync(self):
        """Redraw only if it would look different: about a third of the time a
        figure moves less than a third of a pixel between frames."""
        f = self.fig
        x0, y0, x1, y1 = f.bbox
        x, y = math.floor(x0), math.floor(y0)
        w = (math.ceil(x1 - x) + 15) // 16 * 16       # quantised so it isn't resized every frame
        h = (math.ceil(y1 - y) + 15) // 16 * 16
        moved = x != self.x() or y != self.y()
        if moved:
            self.setPosition(QPointF(x, y))
        if w != self.width() or h != self.height():
            self.setSize(QSizeF(w, h))
            moved = True
        last = self._drawn
        looks = self._looks()
        animating = f.say_t > 0 or f.sleeping or f.dizzy_t > 0 or (f.shake and f.freeze > 0)
        if (moved or animating or last is None or last[1] != looks
                or any(abs(px - qx) > 0.35 or abs(py - qy) > 0.35
                       for (px, py), (qx, qy) in zip(f.pts.values(), last[0]))):
            self._drawn = (list(f.pts.values()), looks)
            self.region = None
            self.update()

    def paint(self, painter):
        t0 = time.perf_counter()
        render.draw_figure(painter, self.fig, -self.x(), -self.y())
        self.stage.paint_acc += time.perf_counter() - t0

    def mousePressEvent(self, e):
        self.stage.on_press(self, e)

    def mouseMoveEvent(self, e):
        self.stage.on_move(self, e)

    def mouseReleaseEvent(self, e):
        self.stage.on_release(self, e)

    def mouseDoubleClickEvent(self, e):
        self.stage.on_double(self, e)


class EffectItem(QQuickPaintedItem):
    def __init__(self, stage, eff):
        super().__init__(stage.root)
        self.eff = eff
        self.setAntialiasing(True)
        r = math.ceil(render.effect_extent(eff))
        self.setPosition(QPointF(math.floor(eff.x) - r, math.floor(eff.y) - r))
        self.setSize(QSizeF(2 * r, 2 * r))

    def sync(self):
        self.update()

    def paint(self, painter):
        render.draw_effect(painter, self.eff, -self.x(), -self.y())


class StructureItem(QQuickPaintedItem):
    """A building, drawn behind the figures. Never takes clicks."""

    def __init__(self, stage, s):
        super().__init__(stage.root)
        self.s = s
        self.setZ(-1)
        self.setAntialiasing(True)
        self._ver = None
        self.sync()

    def sync(self):
        s = self.s
        if s.version == self._ver and not s.debris:
            return
        self._ver = s.version
        x0, y0, x1, y1 = s.bounds()
        x, y = math.floor(x0), math.floor(y0)
        w = (math.ceil(x1 - x) + 15) // 16 * 16
        h = (math.ceil(y1 - y) + 15) // 16 * 16
        self.setPosition(QPointF(x, y))
        if w != self.width() or h != self.height():
            self.setSize(QSizeF(w, h))
        self.update()

    def paint(self, painter):
        render.draw_structure(painter, self.s, -self.x(), -self.y())


def hit_region(f):
    """Clickable area: a box around each limb and the head, not the whole figure."""
    pts, H = f.pts, f.H
    pad = P.LINE * H * 0.5 + 5
    reg = QRegion()
    for a, b in render.SEGMENTS:
        (x0, y0), (x1, y1) = pts[a], pts[b]
        reg = reg.united(QRect(int(min(x0, x1) - pad), int(min(y0, y1) - pad),
                               int(abs(x1 - x0) + 2 * pad), int(abs(y1 - y0) + 2 * pad)))
    hx, hy = pts["head"]
    r = P.HEAD_R * H + 5
    return reg.united(QRect(int(hx - r), int(hy - r), int(2 * r), int(2 * r)))


# ---------------------------------------------------------------------- stage
class Stage(QObject):
    def __init__(self, app, H, behind=False):
        super().__init__()
        self.app = app
        self.engine = QQmlApplicationEngine()
        self.engine.load(QUrl.fromLocalFile(str(APP_DIR / "overlay.qml")))
        if not self.engine.rootObjects():
            raise SystemExit("Could not create the overlay window (is layer-shell-qt installed?)")
        self.window = self.engine.rootObjects()[0]
        self.root = self.window.contentItem()
        scr = QGuiApplication.primaryScreen()
        g = scr.geometry()
        self.world = World((g.x(), g.y(), g.width(), g.height()), H)
        scr.geometryChanged.connect(
            lambda g: self.world.set_screen((g.x(), g.y(), g.width(), g.height())))
        self.items = {}
        self.sitems = {}
        self._sH = None
        self._mask_n = -1
        self.drag = None
        self.mask = None
        self.clickthrough = False
        self.paused = False
        self.behind = False
        self.pending_poke = None
        self.poke_timer = QTimer(self)
        self.poke_timer.setSingleShot(True)
        self.poke_timer.timeout.connect(self._do_poke)
        self.timer = QTimer(self)
        self.timer.setTimerType(Qt.TimerType.PreciseTimer)
        self.timer.setInterval(16)
        self.timer.timeout.connect(self.tick)
        self.last = time.perf_counter()
        from collections import deque
        self.frame_log = deque(maxlen=600)
        self.work_log = deque(maxlen=600)
        self.window.frameSwapped.connect(lambda: self.swap_log.append(time.perf_counter()))
        self.swap_log = deque(maxlen=600)
        self.split_log = deque(maxlen=600)       # (world step, item sync, mask) per tick
        self.paint_log = deque(maxlen=600)       # figure painting per frame
        self.paint_acc = 0.0
        self.set_behind(behind)               # before the first show, so the surface starts on the right layer
        self.window.show()
        self.update_mask()
        self.timer.start()

    def running(self):
        return self.timer.isActive()

    def set_behind(self, behind):
        """Live in front of windows (layer-shell "top") or behind them, just above
        the wallpaper ("bottom")."""
        self.behind = bool(behind)
        self.window.setProperty("stickLayer", 1 if self.behind else 2)

    def refresh_running(self):
        run = not (self.paused or self.world.fullscreen)
        if run and not self.timer.isActive():
            self.window.show()
            self.mask = None
            self.update_mask()
            self.last = time.perf_counter()
            self.timer.start()
        elif not run and self.timer.isActive():
            self.timer.stop()
            self.drag = None
            self.window.hide()

    def tick(self):
        now = time.perf_counter()
        dt = min(max(now - self.last, 0.001), 0.05)
        self.frame_log.append(now - self.last)
        self.last = now
        w = self.world
        if w.apps is not None:
            w.apps.poll()
        w.step(dt, now)
        t_step = time.perf_counter()
        self.paint_log.append(self.paint_acc)
        self.paint_acc = 0.0
        for f in w.figures:
            it = self.items.get(f)
            if it is None:
                self.items[f] = FigureItem(self, f)
            else:
                it.sync()
        for f in [f for f in self.items if f not in w.figures]:
            self._kill(self.items.pop(f))
        if self._sH != w.H:                        # resized: redraw buildings at the new scale
            self._sH = w.H
            for s in w.structures:
                s.version += 1
        for s in w.structures:
            it = self.sitems.get(s)
            if it is None:
                self.sitems[s] = StructureItem(self, s)
            else:
                it.sync()
        for s in [s for s in self.sitems if s not in w.structures]:
            self._kill(self.sitems.pop(s))
        if w.structures_dirty:
            w.structures_dirty = False
            self.app.save_structures()
        for e in w.new_effects:
            e.item = EffectItem(self, e)
        w.new_effects.clear()
        alive = []
        for e in w.effects:
            if e.t >= e.dur:
                self._kill(e.item)
            else:
                e.item.sync()
                alive.append(e)
        w.effects[:] = alive
        t_sync = time.perf_counter()
        self.update_mask()
        t_end = time.perf_counter()
        self.split_log.append((t_step - now, t_sync - t_step, t_end - t_sync))
        self.work_log.append(t_end - now)

    @staticmethod
    def _kill(item):
        if item is not None:
            item.setVisible(False)
            item.setParentItem(None)
            item.deleteLater()

    def update_mask(self):
        figs = self.world.figures
        if self.clickthrough or not figs:
            reg = QRegion(-4, -4, 1, 1)        # never empty: an empty mask means "everything"
            self._mask_n = -1
        else:
            # each figure's area is cached until it moves (FigureItem.sync clears it)
            regs = []
            stale = False
            for f in figs:
                it = self.items.get(f)
                if it is None or not f.pts:
                    continue
                if it.region is None:
                    it.region = hit_region(f)
                    stale = True
                regs.append(it.region)
            if not stale and self.mask is not None and len(regs) == self._mask_n:
                return
            self._mask_n = len(regs)
            while len(regs) > 1:                    # merge in pairs: cheaper than one long chain
                regs = [regs[i].united(regs[i + 1]) if i + 1 < len(regs) else regs[i]
                        for i in range(0, len(regs), 2)]
            reg = regs[0] if regs else QRegion()
            if reg.isEmpty():
                reg = QRegion(-4, -4, 1, 1)
        if self.mask is None or reg != self.mask:
            self.mask = reg
            self.window.setMask(reg)

    # --- mouse ---------------------------------------------------------------
    def on_press(self, item, e):
        f = item.fig
        if e.button() == Qt.MouseButton.RightButton:
            self.app.figure_menu(f, e.globalPosition().toPoint())
            return
        if e.button() != Qt.MouseButton.LeftButton:
            return
        now = time.perf_counter()
        pos = e.scenePosition()
        self.drag = {"item": item, "fig": f, "start": (pos.x(), pos.y()), "t": now,
                     "grabbed": False, "hist": [(now, pos.x(), pos.y())]}

    def on_move(self, item, e):
        d = self.drag
        if not d or d["item"] is not item:
            return
        now = time.perf_counter()
        x, y = e.scenePosition().x(), e.scenePosition().y()
        d["hist"].append((now, x, y))
        d["hist"] = [h for h in d["hist"] if now - h[0] < 0.15]
        f = d["fig"]
        if not d["grabbed"]:
            sx, sy = d["start"]
            if math.hypot(x - sx, y - sy) > 5 or now - d["t"] > 0.25:
                d["grabbed"] = True
                f.grab(f.nearest_joint(sx, sy), (x, y))
                item.setCursor(QCursor(Qt.CursorShape.ClosedHandCursor))
        if d["grabbed"] and f.mode == HELD:
            f.grip_pos = (x, y)

    def on_release(self, item, e):
        d, self.drag = self.drag, None
        if not d or e.button() != Qt.MouseButton.LeftButton:
            return
        item.setCursor(QCursor(Qt.CursorShape.OpenHandCursor))
        f = d["fig"]
        if d["grabbed"]:
            now = time.perf_counter()
            hist = [h for h in d["hist"] if now - h[0] < 0.08]
            vx = vy = 0.0
            if len(hist) >= 2 and hist[-1][0] - hist[0][0] > 0.004:
                (t0, x0, y0), (t1, x1, y1) = hist[0], hist[-1]
                vx, vy = (x1 - x0) / (t1 - t0), (y1 - y0) / (t1 - t0)
            f.release(vx, vy)
        else:
            self.pending_poke = f
            self.poke_timer.start(QApplication.doubleClickInterval())

    def on_double(self, item, e):
        self.poke_timer.stop()
        self.pending_poke = None
        item.fig.command("flip")

    def _do_poke(self):
        f, self.pending_poke = self.pending_poke, None
        if f is not None and f in self.world.figures:
            f.poke()


# ------------------------------------------------------------------- d-bus
@ClassInfo({"D-Bus Interface": IFACE})
class Feed(QObject):
    def __init__(self, app):
        super().__init__()
        self.app = app

    @Slot(str, result=int)
    def feed(self, payload):
        try:
            msg = json.loads(payload)
        except ValueError:
            return 0
        self.app.on_feed(msg)
        return 1

    @Slot(str, result=str)
    def command(self, cmd):
        return self.app.on_command(cmd)

    @Slot(result=int)
    def pid(self):
        return os.getpid()


# --------------------------------------------------------------------- app
class StickmenApp(QObject):
    changed = Signal()          # anything the settings window shows has changed
    colors = COLORS
    max_figures = MAX_FIGURES
    size_range = SIZE_RANGE
    fight_levels = FIGHT_LEVELS
    build_levels = BUILD_LEVELS
    struct_kinds = STRUCT_KINDS
    struct_names = STRUCT_NAMES
    max_buildings = MAX_BUILDINGS

    def __init__(self, qapp):
        super().__init__()
        self.qapp = qapp
        self.settings = QSettings("stickmen", "stickmen")
        try:
            px = int(self.settings.value("size_px"))
        except (TypeError, ValueError):
            px = SIZES.get(self.settings.value("size", "Medium"), 72)
        self.size_px = max(SIZE_RANGE[0], min(SIZE_RANGE[1], px))
        self.settings_win = None
        self._menu_pending = False
        self.stage = Stage(self, self.size_px, self.settings.value("behind_windows", False, type=bool))
        w = self.stage.world
        fight = self.settings.value("fight_freq", "")
        if fight not in FIGHT_LEVELS:            # older settings only had an on/off switch
            fight = "Sometimes" if self.settings.value("spar", True, type=bool) else "Never"
        w.fight = fight
        w.cursor_fun = self.settings.value("cursor_fun", True, type=bool)
        w.blur = self.settings.value("motion_blur", True, type=bool)
        b = self.settings.value("build_freq", "Sometimes")
        w.build = b if b in BUILD_LEVELS else "Sometimes"
        try:
            w.max_buildings = max(0, min(MAX_BUILDINGS, int(self.settings.value("max_buildings", 3))))
        except (TypeError, ValueError):
            w.max_buildings = 3
        try:
            kinds = json.loads(self.settings.value("build_kinds", "null"))
        except (TypeError, ValueError):
            kinds = None
        if isinstance(kinds, list):
            w.build_kinds = [k for k in kinds if k in STRUCT_KINDS]
        w.push = self.settings.value("push", False, type=bool)
        self.apps = AppBridge(w, QIcon(render.icon_pixmap(COLORS["Orange"], 64)))
        ab = self.apps
        ab.enabled = self.settings.value("apps_enabled", False, type=bool)
        ab.ui = self.settings.value("apps_ui", False, type=bool)
        ab.chat = self.settings.value("apps_chat", False, type=bool)
        freq = self.settings.value("apps_freq", "Sometimes")
        ab.freq = freq if freq in FREQS else "Sometimes"
        ab.mode = "blacklist" if self.settings.value("apps_mode", "whitelist") == "blacklist" else "whitelist"
        for key, attr in (("apps_allow", "allow"), ("apps_block", "block")):
            try:
                lst = json.loads(self.settings.value(key, "null"))
            except (TypeError, ValueError):
                lst = None
            if isinstance(lst, list):
                setattr(ab, attr, [str(x) for x in lst])
        ab.schedule()
        w.apps = ab
        token = self.settings.value("cursor_token", "") or None
        self.cursor_ctl = CursorControl(token, on_token=self._save_cursor_token,
                                        on_state=lambda st: self.changed.emit())
        w.cursor_ctl = self.cursor_ctl
        w.grab_enabled = self.settings.value("cursor_grab", False, type=bool)
        w.grab_idle = max(0.5, min(120.0, self.settings.value("cursor_idle", 2.5, type=float)))
        w.grab_gap = max(5.0, min(600.0, self.settings.value("cursor_gap", 30.0, type=float)))
        if w.grab_enabled:
            w.grab_next = time.monotonic() + 8.0
            self.cursor_ctl.start()
        self.stage.clickthrough = self.settings.value("clickthrough", False, type=bool)
        try:
            crew = json.loads(self.settings.value("crew", "null"))
        except (TypeError, ValueError):
            crew = None
        if not isinstance(crew, list):
            crew = DEFAULT_CREW
        n = max(1, len(crew))
        for i, name in enumerate(crew):
            span = w.right - w.left
            x = w.left + span * (i + 0.5) / n + random.uniform(-0.1, 0.1) * span / n
            self.add_figure(name, x=x, save=False)

        self.load_structures()

        self.tray = QSystemTrayIcon(QIcon(render.icon_pixmap(COLORS["Orange"])), self)
        self.tray.setToolTip("Stickmen")
        self.menu = QMenu()
        self.tray.setContextMenu(self.menu)
        self.tray.activated.connect(self.on_tray)
        self.build_menu()
        self.tray.show()
        self._fig_menu = None

        self.feed = Feed(self)
        QDBusConnection.sessionBus().registerObject(
            "/", self.feed, QDBusConnection.RegisterOption.ExportAllSlots)
        self.load_kwin_script()

    # --- KWin feed --------------------------------------------------------
    def _scripting(self):
        return QDBusInterface("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting",
                              QDBusConnection.sessionBus())

    def load_kwin_script(self):
        s = self._scripting()
        if not s.isValid():
            print("stickmen: KWin scripting not reachable; figures will stay on the floor.",
                  file=sys.stderr)
            return
        s.call("unloadScript", SCRIPT_NAME)
        s.call("loadScript", str(APP_DIR / "kwin" / "feed.js"), SCRIPT_NAME)
        s.call("start")

    def unload_kwin_script(self):
        s = self._scripting()
        if s.isValid():
            s.call("unloadScript", SCRIPT_NAME)

    def on_feed(self, msg):
        self.stage.world.apply_feed(msg, time.perf_counter())
        self.stage.refresh_running()

    def on_command(self, cmd):
        parts = cmd.split(None, 1)
        if not parts:
            return "?"
        if parts[0] in ("show", "settings"):
            self.open_settings()
        elif parts[0] == "add":
            name = parts[1].strip().capitalize() if len(parts) > 1 else random.choice(list(COLORS))
            if name not in COLORS and not name.startswith("#"):
                return "unknown color; try one of: " + ", ".join(COLORS)
            self.add_figure(name)
        elif parts[0] == "build":
            kind = parts[1].strip() if len(parts) > 1 else None
            return self.build_now(kind if kind in STRUCT_KINDS else None)
        elif parts[0] == "count":
            self.set_count(int(parts[1]))
            return str(len(self.stage.world.figures))
        elif parts[0] == "layer":
            if len(parts) > 1:
                self.set_behind(parts[1].strip() in ("back", "behind", "bottom"))
            return "behind" if self.stage.behind else "front"
        elif parts[0] == "demolish":
            self.tear_down()
        elif parts[0] == "quit":
            QTimer.singleShot(0, self.qapp.quit)
        elif parts[0] == "nudge" and len(parts) > 1:       # debug: move the pointer by dx dy
            dx, dy = (float(v) for v in parts[1].split())
            self.cursor_ctl.move(dx, dy)
            return "ok" if self.cursor_ctl.ready() else self.cursor_ctl.state
        elif parts[0] == "grab-cursor":
            return "ok" if self.try_grab_cursor() else f"can't now (permission: {self.cursor_ctl.state})"
        elif parts[0] == "dash-all":              # debug: everyone dashes
            for f in self.stage.world.figures:
                f.command("dash")
            return "ok"
        elif parts[0] == "fling":                 # debug: throw a random figure
            import random as _r
            figs = [f for f in self.stage.world.figures if f.mode != HELD]
            if figs:
                f = _r.choice(figs)
                f.to_rag(_r.choice((-1, 1)) * _r.uniform(900, 2200), -_r.uniform(600, 1400), _r.uniform(-8, 8))
            return "ok"
        elif parts[0] == "try-app" and len(parts) > 1:     # debug: open + use one app now
            self.apps.force_next = parts[1].strip()
            return "ok" if self.try_apps() else "nobody free right now"
        elif parts[0] == "try-apps":
            return "ok" if self.try_apps() else "nobody free right now"
        elif parts[0] == "fps":                   # debug: frame timing
            st = self.stage
            import statistics as S
            fl = sorted(st.frame_log); wl = sorted(st.work_log); sw = list(st.swap_log)
            gaps = sorted(b - a for a, b in zip(sw, sw[1:])) if len(sw) > 2 else [0]
            pct = lambda v, p: 1000 * v[min(len(v) - 1, int(p * len(v)))]
            return json.dumps({"tick_ms_median": round(pct(fl, .5), 2), "tick_ms_p95": round(pct(fl, .95), 2),
                               "tick_ms_max": round(1000 * fl[-1], 1), "work_ms_median": round(pct(wl, .5), 2),
                               "work_ms_p95": round(pct(wl, .95), 2),
                               "presented_fps": round(len(sw) / (sw[-1] - sw[0]), 1) if len(sw) > 2 else 0,
                               "present_gap_p95_ms": round(pct(gaps, .95), 1), "figures": len(self.stage.world.figures),
                               "step_ms": round(1000 * S.median(x[0] for x in st.split_log), 2) if st.split_log else 0,
                               "sync_ms": round(1000 * S.median(x[1] for x in st.split_log), 2) if st.split_log else 0,
                               "mask_ms": round(1000 * S.median(x[2] for x in st.split_log), 2) if st.split_log else 0,
                               "paint_ms": round(1000 * S.median(st.paint_log), 2) if st.paint_log else 0})
        elif parts[0] == "status":
            w = self.stage.world
            return json.dumps({
                "running": self.stage.running(), "feed": w.have_feed, "cursor": w.cursor,
                "area": w.area, "windows": len(w.order), "platforms": len(w.platforms),
                "grab": {"enabled": w.grab_enabled, "permission": self.cursor_ctl.state,
                         "idle_needed": w.grab_idle, "cursor_idle_for": round(w.idle_time(), 1),
                         "cooldown_left": round(max(0.0, w.grab_next - time.monotonic()), 1),
                         "grabber": w.grabber.name if w.grabber else None,
                         "able": [f.name for f in w.figures if f.can_grab_cursor(force=True)]},
                "figures": [{"name": f.name, "mode": f.mode, "act": f.act_name, "plat": f.plat,
                             "x": round(f.x), "gy": round(f.gy)} for f in w.figures]})
        else:
            return "unknown command"
        return "ok"

    def shutdown(self):
        self.cursor_ctl.stop()
        self.unload_kwin_script()
        self.save()
        self.settings.sync()

    def notify(self):
        """Persist, refresh the tray menu (deferred: we may be inside one of its
        actions) and let the settings window update itself."""
        self.save()
        if not self._menu_pending:
            self._menu_pending = True
            QTimer.singleShot(0, self._rebuild_menu)
        self.changed.emit()

    def _rebuild_menu(self):
        self._menu_pending = False
        self.build_menu()

    def open_settings(self):
        if self.settings_win is None:
            self.settings_win = SettingsWindow(self)
        self.settings_win.show()
        self.settings_win.raise_()
        self.settings_win.activateWindow()

    # --- figures ----------------------------------------------------------
    def add_figure(self, name, x=None, save=True):
        if len(self.stage.world.figures) >= MAX_FIGURES:
            return None
        f = Figure(self.stage.world, COLORS.get(name, name), name, x)
        self.stage.world.figures.append(f)
        if save:
            self.notify()
        return f

    def _remove(self, f):
        w = self.stage.world
        if f not in w.figures:
            return
        if f.pts:
            cx, cy = f.center()
            w.effect("poof", cx, cy, 1.2)
        f.removed = True
        if f.opponent is not None:
            f.opponent.opponent = None
        f.start(None, "")              # ends its activity (and frees the app turn if it had it)
        w.figures.remove(f)
        if self.stage.drag and self.stage.drag["fig"] is f:
            self.stage.drag = None

    def remove_figure(self, f):
        self._remove(f)
        self.notify()

    def set_count(self, n):
        """Add or remove figures until there are n (newest ones leave first)."""
        figs = self.stage.world.figures
        n = max(0, min(MAX_FIGURES, int(n)))
        if n == len(figs):
            return
        while len(figs) < n:
            self.add_figure(self.next_color(), save=False)
        while len(figs) > n:
            self._remove(figs[-1])
        self.notify()

    def next_color(self):
        used = {f.name for f in self.stage.world.figures}
        free = [name for name in COLORS if name not in used]
        return free[0] if free else random.choice(list(COLORS))

    def recolor(self, f, name):
        f.color, f.name = COLORS.get(name, name), name
        self.notify()

    def save(self):
        s = self.settings
        s.setValue("crew", json.dumps([f.name for f in self.stage.world.figures]))
        s.setValue("size_px", self.size_px)
        s.setValue("fight_freq", self.stage.world.fight)
        s.setValue("spar", self.stage.world.fight != "Never")
        s.setValue("cursor_fun", self.stage.world.cursor_fun)
        s.setValue("motion_blur", self.stage.world.blur)
        s.setValue("build_freq", self.stage.world.build)
        s.setValue("max_buildings", self.stage.world.max_buildings)
        s.setValue("build_kinds", json.dumps(self.stage.world.build_kinds))
        s.setValue("clickthrough", self.stage.clickthrough)
        s.setValue("behind_windows", self.stage.behind)
        s.setValue("push", self.stage.world.push)
        s.setValue("cursor_grab", self.stage.world.grab_enabled)
        s.setValue("cursor_idle", self.stage.world.grab_idle)
        s.setValue("cursor_gap", self.stage.world.grab_gap)
        ab = self.apps
        s.setValue("apps_enabled", ab.enabled)
        s.setValue("apps_ui", ab.ui)
        s.setValue("apps_chat", ab.chat)
        s.setValue("apps_freq", ab.freq)
        s.setValue("apps_mode", ab.mode)
        s.setValue("apps_allow", json.dumps(ab.allow))
        s.setValue("apps_block", json.dumps(ab.block or []))

    # --- menus --------------------------------------------------------------
    def on_tray(self, reason):
        if reason == QSystemTrayIcon.ActivationReason.Trigger:
            self.open_settings()
        elif reason == QSystemTrayIcon.ActivationReason.MiddleClick:
            self.add_figure(self.next_color())

    def set_paused(self, on):
        self.stage.paused = on
        self.stage.refresh_running()
        self.notify()

    def _toggle(self, menu, label, checked, fn):
        a = menu.addAction(label)
        a.setCheckable(True)
        a.setChecked(checked)
        a.toggled.connect(fn)
        return a

    def build_menu(self):
        m, w = self.menu, self.stage.world
        m.clear()
        m.addAction("Settings…").triggered.connect(self.open_settings)
        m.addSeparator()
        add = m.addMenu("Add a stick figure")
        for name, col in COLORS.items():
            add.addAction(QIcon(render.icon_pixmap(col, 32)), name).triggered.connect(
                lambda _=False, n=name: self.add_figure(n))
        add.addSeparator()
        add.addAction("Random color").triggered.connect(
            lambda: self.add_figure(random.choice(list(COLORS))))
        rem = m.addMenu("Remove")
        rem.setEnabled(bool(w.figures))
        for f in w.figures:
            rem.addAction(QIcon(render.icon_pixmap(f.color, 32)), f.name).triggered.connect(
                lambda _=False, f=f: self.remove_figure(f))
        if w.figures:
            rem.addSeparator()
            rem.addAction("Remove all").triggered.connect(
                lambda: [self.remove_figure(f) for f in list(w.figures)])
        m.addSeparator()
        fm = m.addMenu("Fighting")
        group = QActionGroup(fm)
        for name in FIGHT_LEVELS:
            a = fm.addAction(name)
            a.setCheckable(True)
            a.setChecked(name == w.fight)
            group.addAction(a)
            a.triggered.connect(lambda _=False, n=name: self.set_fight(n))
        bm = m.addMenu("Buildings")
        bm.addAction("Build something now").triggered.connect(lambda: self.build_now())
        bm.addAction("Tear them all down").triggered.connect(lambda: self.tear_down())
        bm.addSeparator()
        group = QActionGroup(bm)
        for name in BUILD_LEVELS:
            a = bm.addAction("Build: " + name)
            a.setCheckable(True)
            a.setChecked(name == w.build)
            group.addAction(a)
            a.triggered.connect(lambda _=False, n=name: self.set_build(n))
        self._toggle(m, "Motion blur", w.blur, self.set_blur)
        self._toggle(m, "Mess with my cursor", w.cursor_fun, self.set_cursor_fun)
        self._toggle(m, "My mouse pushes them", w.push, self.set_push)
        self._toggle(m, "Let them open apps and type", self.apps.enabled, self.set_apps_enabled)
        self._toggle(m, "Click-through (can't grab them)", self.stage.clickthrough, self.set_clickthrough)
        self._toggle(m, "Stay behind windows", self.stage.behind, self.set_behind)
        size = m.addMenu("Size")
        group = QActionGroup(size)
        for name, px in SIZES.items():
            a = size.addAction(name)
            a.setCheckable(True)
            a.setChecked(px == self.size_px)
            group.addAction(a)
            a.triggered.connect(lambda _=False, px=px: self.set_size_px(px))
        m.addSeparator()
        self._toggle(m, "Pause (hide them)", self.stage.paused, self.set_paused)
        self._toggle(m, "Start on login", AUTOSTART.exists(), self.set_autostart)
        m.addSeparator()
        m.addAction("Quit").triggered.connect(self.qapp.quit)

    def figure_menu(self, f, gpos):
        m = QMenu()
        for label, cmd in (("Do a flip", "flip"), ("Wave", "wave"), ("Dance", "dance"),
                           ("Push-ups", "pushups"), ("Sit down", "sit"), ("Stretch", "stretch"),
                           ("Dash", "dash"), ("Build something", "build")):
            m.addAction(label).triggered.connect(lambda _=False, c=cmd: f.command(c))
        col = m.addMenu("Color")
        for name, c in COLORS.items():
            col.addAction(QIcon(render.icon_pixmap(c, 32)), name).triggered.connect(
                lambda _=False, n=name: self.recolor(f, n))
        m.addSeparator()
        m.addAction("Add a friend").triggered.connect(
            lambda: self.add_figure(random.choice([n for n in COLORS if COLORS[n] != f.color])))
        m.addAction("Remove").triggered.connect(lambda: self.remove_figure(f))
        m.addSeparator()
        m.addAction("Settings…").triggered.connect(self.open_settings)
        m.winId()
        if m.windowHandle() is not None:
            m.windowHandle().setTransientParent(self.stage.window)
        self._fig_menu = m
        m.popup(gpos)

    # --- settings ---------------------------------------------------------
    def set_fight(self, level):
        if level in FIGHT_LEVELS:
            self.stage.world.fight = level
            self.notify()

    def set_grab_gap(self, seconds):
        self.stage.world.grab_gap = max(5.0, min(600.0, float(seconds)))
        w = self.stage.world
        w.grab_next = min(w.grab_next, time.monotonic() + w.grab_gap)
        self.notify()

    # --- buildings ------------------------------------------------------------
    def load_structures(self):
        w = self.stage.world
        try:
            lst = json.loads(self.settings.value("structures", "[]"))
        except (TypeError, ValueError):
            lst = []
        for d in lst if isinstance(lst, list) else []:
            try:
                if d["kind"] not in STRUCT_KINDS:
                    continue
                x = max(w.left + 2 * w.H, min(w.right - 2 * w.H, float(d["x"])))
                w.structures.append(Structure(w, d["kind"], x, str(d.get("color", "#ff8a1f")),
                                              int(d.get("flip", 1)), int(d.get("cur", 0)),
                                              float(d.get("prog", 0.0))))
            except (KeyError, TypeError, ValueError):
                continue
        w._rebuild()

    def save_structures(self):
        w = self.stage.world
        self.settings.setValue("structures", json.dumps([s.to_json() for s in w.structures if s.alive]))
        self.changed.emit()

    def set_build(self, level):
        if level in BUILD_LEVELS:
            self.stage.world.build = level
            self.notify()

    def set_max_buildings(self, n):
        self.stage.world.max_buildings = max(0, min(MAX_BUILDINGS, int(n)))
        self.notify()

    def set_build_kind(self, kind, on):
        w = self.stage.world
        kinds = [k for k in w.build_kinds if k != kind]
        if on:
            kinds.append(kind)
        w.build_kinds = [k for k in STRUCT_KINDS if k in kinds]
        self.notify()

    def build_now(self, kind=None):
        """Have the nearest free figure on the floor start building right away."""
        w = self.stage.world
        figs = [f for f in w.figures if f.mode == GROUND and f.plat == "floor"
                and f.act_name not in ("build", "knocked", "spar", "grab_cursor", "app")]
        if not figs:
            return "nobody is free"
        f = random.choice(figs)
        f.ovr_t = 0.0
        f.start(play.a_build(f, kind=kind), "build")
        return f"{f.name} is on it"

    def tear_down(self, s=None):
        w = self.stage.world
        for st in [s] if s is not None else list(w.structures):
            if st.alive:
                st.collapse()
                w.effect("dust", st.x, st.base, 2.0)
        self.save_structures()

    def set_behind(self, on):
        self.stage.set_behind(on)
        self.notify()

    def set_blur(self, on):
        self.stage.world.blur = on
        self.notify()

    def set_cursor_fun(self, on):
        self.stage.world.cursor_fun = on
        self.notify()

    def _save_cursor_token(self, token):
        self.settings.setValue("cursor_token", token)
        self.settings.sync()

    def set_cursor_grab(self, on):
        w = self.stage.world
        w.grab_enabled = on
        if on:
            w.grab_next = time.monotonic() + 5.0
            self.cursor_ctl.start()           # KDE asks for permission the first time
        else:
            self.cursor_ctl.stop()
        self.notify()

    def set_grab_idle(self, seconds):
        self.stage.world.grab_idle = max(0.5, min(120.0, float(seconds)))
        self.notify()

    def try_grab_cursor(self):
        """Make the nearest able figure grab the cursor right now."""
        w = self.stage.world
        if not self.cursor_ctl.ready() or w.cursor is None:
            return False
        figs = [f for f in w.figures if f.can_grab_cursor(force=True)]
        if not figs:
            return False
        f = min(figs, key=lambda f: abs(f.x - w.cursor[0]))
        f.ovr_t = 0.0
        f.start(f.a_grab_cursor(), "grab_cursor")
        return True

    def set_push(self, on):
        self.stage.world.push = on
        self.notify()

    def set_apps_enabled(self, on):
        self.apps.enabled = on
        if on:
            self.apps.schedule(soon=True)      # show it off shortly after switching it on
        self.notify()

    def set_apps_ui(self, on):
        self.apps.ui = on
        self.notify()

    def set_apps_chat(self, on):
        self.apps.chat = on
        self.notify()

    def set_apps_freq(self, name):
        if name in FREQS:
            self.apps.freq = name
            self.apps.schedule()
            self.notify()

    def set_apps_mode(self, mode):
        self.apps.mode = mode
        self.notify()

    def try_apps(self):
        """Make one figure open an app right now (the settings "Try it now" button)."""
        figs = [f for f in self.stage.world.figures if f.mode == GROUND and f.act_name != "knocked"]
        if not figs or self.apps.busy is not None:
            return False
        figs.sort(key=lambda f: f.plat != "floor")
        f = figs[0]
        f.ovr_t = 0.0
        f.start(f.a_open_app(force=True), "app")
        return True

    def set_app_checked(self, app_id, on):
        self.apps.set_checked(app_id, on)
        self.notify()

    def set_clickthrough(self, on):
        self.stage.clickthrough = on
        self.notify()

    def set_size_px(self, px):
        px = max(SIZE_RANGE[0], min(SIZE_RANGE[1], int(px)))
        if px == self.size_px:
            return
        self.size_px = px
        self.stage.world.set_size(px)
        self.notify()

    def autostart_enabled(self):
        return AUTOSTART.exists()

    def set_autostart(self, on):
        if on:
            AUTOSTART.parent.mkdir(parents=True, exist_ok=True)
            AUTOSTART.write_text(desktop_entry())
        elif AUTOSTART.exists():
            AUTOSTART.unlink()
        self.notify()


def main():
    ap = argparse.ArgumentParser(description="Stick figures that live on your desktop.")
    ap.add_argument("--add", metavar="COLOR", help="add a figure (" + ", ".join(COLORS).lower() + ")")
    ap.add_argument("--quit", action="store_true", help="quit the running instance")
    ap.add_argument("--settings", action="store_true", help="open the settings window")
    args = ap.parse_args()

    QQuickWindow.setGraphicsApi(QSGRendererInterface.GraphicsApi.Software)
    QGuiApplication.setDesktopFileName("stickmen")
    qapp = QApplication(sys.argv)
    qapp.setApplicationName("Stickmen")
    qapp.setQuitOnLastWindowClosed(False)

    bus = QDBusConnection.sessionBus()
    if not bus.registerService(SERVICE):
        cmd = "quit" if args.quit else (f"add {args.add}" if args.add else "show")
        reply = QDBusInterface(SERVICE, "/", IFACE, bus).call("command", cmd)
        args_out = reply.arguments()
        print(f"stickmen: {args_out[0] if args_out else reply.errorMessage()}")
        return 0
    if args.quit:
        print("stickmen: not running")
        return 0

    app = StickmenApp(qapp)
    if args.add:
        app.on_command(f"add {args.add}")
    if args.settings:
        app.open_settings()
    qapp.aboutToQuit.connect(app.shutdown)
    signal.signal(signal.SIGINT, lambda *_: qapp.quit())
    signal.signal(signal.SIGTERM, lambda *_: qapp.quit())
    keepalive = QTimer()
    keepalive.timeout.connect(lambda: None)    # lets Python notice signals
    keepalive.start(300)
    return qapp.exec()


if __name__ == "__main__":
    sys.exit(main())
