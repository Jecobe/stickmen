"""Letting the figures open apps and type.

Typing only ever goes into their own notepad window (a window of this app),
never into other programs: injecting keystrokes into whatever has focus could
land in a terminal or a chat.

Which apps they may open is either a whitelist (only the checked apps) or a
blacklist (anything installed except the checked apps). Entries that could
shut down / log out / ask for a password are never offered at all.

With "use apps" on, a figure can look inside an app IT launched (through the
accessibility tree, AT-SPI): find its buttons and text boxes, stand on them,
stomp buttons (an accessibility "press") and type into text boxes. Never in
apps the user already had open, never buttons that could send, delete, buy,
save, log in/out etc., never in chat/mail/browser/system apps, never Enter.
"""
import os
import queue
import random
import re
import shlex
import threading
import time
from pathlib import Path

from PySide6.QtCore import QProcess, QProcessEnvironment
from PySide6.QtGui import QFont, QTextCursor
from PySide6.QtWidgets import QWidget, QVBoxLayout, QPlainTextEdit

NOTEPAD = "notepad"
NOTEPAD_TITLE = "Stickmen Notepad"
FREQS = {"Rarely": (480.0, 900.0), "Sometimes": (120.0, 300.0), "Often": (40.0, 90.0)}
DEFAULT_ALLOW = [NOTEPAD, "org.kde.kcalc", "org.kde.dolphin"]
# Pre-checked in blacklist mode the first time (the user can change them).
RISKY_CATEGORIES = {"Game", "System", "Settings", "PackageManager", "TerminalEmulator", "Security"}
# Never offered, in either mode.
NEVER = re.compile(r"\b(shutdown|reboot|poweroff|halt|logout|systemctl|loginctl|qdbus\w*|dbus-send|"
                   r"sudo|pkexec|kdesu|su|rm|dd|mkfs\w*)\b")

# Buttons whose label matches this are never pressed.
DANGER = re.compile(
    r"(delet|remov|eras|trash|format|uninstall|install|updat|upgrad|send|post|publish|submit|share|upload|"
    r"download|buy|purchas|pay|checkout|order|confirm|apply|accept|\bok\b|\byes\b|save|overwrit|replac|"
    r"shut|restart|reboot|log ?out|log ?in|sign ?(in|out|up)|quit|exit|close|discard|reset|kill|terminat|"
    r"stop|eject|mount|burn|call|join|leave|invite|block|report|subscrib|follow|like|run|execut|terminal|"
    r"empty|wipe|revert|commit|push|merge|print|mail|message|reply|forward|connect|pair|record|camera|"
    r"microphone|admin|password|setting|preference|configur|new window|new tab|open)", re.I)
# Apps they may open but must not touch inside.
NO_TOUCH = {"Chat", "InstantMessaging", "Email", "Telephony", "VideoConference", "WebBrowser", "Network",
            "Finance", "PackageManager", "System", "Settings", "TerminalEmulator", "Security"}
# Chat apps: only touchable when the user turns on "Allow chat apps", and even
# then only to type a DRAFT into the message box. Never Enter, never Send, no
# buttons (reactions, calls, mute...). Automated sending from a personal account
# is "self-botting" (against e.g. Discord's terms) and would reach real people.
CHAT_CATEGORIES = {"Chat", "InstantMessaging", "Email", "VideoConference", "Telephony"}
CHAT_NAMES = re.compile(r"discord|vesktop|vencord|slack|signal|telegram|element|whatsapp|teams|zoom|"
                        r"matrix|messenger|thunderbird|skype|nheko|fractal", re.I)
FIELD_CODES = {"%f", "%F", "%u", "%U", "%d", "%D", "%n", "%N", "%k", "%v", "%m", "%i"}

LINES = [
    "hello? is this thing on",
    "dear diary, the cursor chased me again today",
    "note to self: the X button is not a trampoline",
    "i am not a pixel. i am a stick figure.",
    "asdfghjkl",
    "brb, climbing a window",
    "if you can read this, you are taller than me",
    "\\o/  \\o/  \\o/",
    "todo:\n 1. walk\n 2. walk more\n 3. nap",
    "testing testing 1 2 3",
    "i type 40 words per minute. per week.",
    "do not close this window. i live here now.",
    "ok who threw me",
    "the floor is a taskbar. the taskbar is the floor.",
    "typing with no fingers is harder than it looks",
    "{windows} windows open. respectfully, why",
    "it is {time} and i am typing. why are you awake",
    "PSA: the mouse is not to be trusted",
]


class AppInfo:
    __slots__ = ("id", "name", "icon", "categories", "exec", "terminal")

    def __init__(self, app_id, name, icon="", categories=(), exe="", terminal=False):
        self.id, self.name, self.icon = app_id, name, icon
        self.categories, self.exec, self.terminal = set(categories), exe, terminal

    @property
    def is_chat(self):
        return bool(self.categories & CHAT_CATEGORIES) or bool(CHAT_NAMES.search(self.id + " " + self.name))

    @property
    def risky(self):
        return bool(self.categories & RISKY_CATEGORIES) or self.terminal or "steam" in self.exec.lower()


NOTEPAD_INFO = AppInfo(NOTEPAD, "Stickmen Notepad (they type in it)", "accessories-text-editor")


def _parse_desktop(path):
    entry, in_section = {}, False
    try:
        text = path.read_text(errors="replace")
    except OSError:
        return None
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("["):
            if in_section:
                break
            in_section = line == "[Desktop Entry]"
            continue
        if in_section and "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            entry.setdefault(k.strip(), v.strip())
    return entry


def scan_apps():
    """Installed launchable apps, like the app menu shows them."""
    data_home = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share"))
    data_dirs = [Path(d) for d in os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share").split(":") if d]
    seen = {}
    for base in [data_home] + data_dirs:
        appdir = base / "applications"
        if not appdir.is_dir():
            continue
        for f in sorted(appdir.rglob("*.desktop")):
            app_id = str(f.relative_to(appdir))[:-len(".desktop")].replace("/", "-")
            if app_id in seen:
                continue                       # earlier directories win, like the menu
            e = _parse_desktop(f)
            ok = (e and e.get("Type") == "Application" and e.get("Exec")
                  and e.get("NoDisplay", "").lower() != "true" and e.get("Hidden", "").lower() != "true")
            if ok:
                only = [s for s in e.get("OnlyShowIn", "").split(";") if s]
                notin = [s for s in e.get("NotShowIn", "").split(";") if s]
                ok = (not only or "KDE" in only) and "KDE" not in notin
            if ok and (NEVER.search(e["Exec"]) or app_id == "stickmen"):
                ok = False
            seen[app_id] = AppInfo(app_id, e.get("Name", app_id), e.get("Icon", ""),
                                   [c for c in e.get("Categories", "").split(";") if c], e["Exec"],
                                   e.get("Terminal", "").lower() == "true") if ok else None
    apps = sorted((a for a in seen.values() if a), key=lambda a: a.name.lower())
    return [NOTEPAD_INFO] + apps


def exec_argv(info):
    """The command line from a .desktop Exec= value, without % field codes."""
    try:
        parts = shlex.split(info.exec)
    except ValueError:
        return None
    out = []
    for p in parts:
        if p in FIELD_CODES:
            continue
        out.append(info.name if p == "%c" else p.replace("%%", "%"))
    return out or None


def _descends_from(pid, root):
    """Is process pid the process root, or started (directly or not) by it?"""
    for _ in range(32):
        if pid == root:
            return True
        if pid <= 1:
            return False
        try:
            with open(f"/proc/{pid}/stat") as fh:
                pid = int(fh.read().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            return False
    return False


def _ancestors_cmdlines(pid, depth=12):
    out = []
    for _ in range(depth):
        if pid <= 1:
            break
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as fh:
                out.append(fh.read().replace(b"\0", b" ").decode(errors="replace"))
            with open(f"/proc/{pid}/stat") as fh:
                pid = int(fh.read().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            break
    return out


def _belongs_to(pid, info):
    """Is this (already running) process an instance of the app? Matches the
    flatpak app id or the program name from its Exec line."""
    argv = exec_argv(info) or []
    keys = []
    if argv and os.path.basename(argv[0]) == "flatpak":
        keys += [a for a in argv[1:] if "." in a and not a.startswith("-") and "@@" not in a][-1:]
    elif argv:
        keys.append(os.path.basename(argv[0]))
    keys = [k.lower() for k in keys if k]
    return bool(keys) and any(k in c.lower() for c in _ancestors_cmdlines(pid) for k in keys)


def _detached(program, args, env=None):
    """Start a program detached, with its output going nowhere (not into ours)."""
    p = QProcess()
    if env is not None:
        p.setProcessEnvironment(env)
    p.setProgram(program)
    p.setArguments(args)
    p.setStandardInputFile(QProcess.nullDevice())
    p.setStandardOutputFile(QProcess.nullDevice())
    p.setStandardErrorFile(QProcess.nullDevice())
    r = p.startDetached()
    return r if isinstance(r, tuple) else (bool(r), 0)


def _clean(name):
    return re.sub(r"<[^>]+>", "", name or "").strip()


class Session:
    """An app a figure launched and is (maybe) using."""

    def __init__(self, app_id, info, known):
        self.app_id, self.info = app_id, info
        self.known = set(known)      # window ids that existed before the launch
        self.t0 = time.monotonic()
        self.wid = self.pid = None
        self.launch_pid = 0          # the process we started; its window must descend from it
        self.state = "waiting"       # waiting -> scanning -> ready | failed
        self.widgets = []
        self.force_ui = False


class A11yWorker(threading.Thread):
    """All AT-SPI calls happen on this thread so the animation never stalls."""

    def __init__(self):
        super().__init__(daemon=True, name="stickmen-a11y")
        self.jobs = queue.Queue()
        self.results = queue.Queue()
        self.objs = {}
        self.A = None

    def submit(self, *job):
        self.jobs.put(job)

    def run(self):
        try:
            import gi
            gi.require_version("Atspi", "2.0")
            from gi.repository import Atspi
            self.A = Atspi
        except (ImportError, ValueError):
            self.A = None
        while True:
            job = self.jobs.get()
            try:
                self.handle(job)
            except Exception:                  # an app vanished mid-call, etc.
                if job[0] == "scan":
                    self.results.put(("scan", job[1], None))

    def _find(self, pid):
        d = self.A.get_desktop(0)
        for i in range(d.get_child_count()):
            a = d.get_child_at_index(i)
            if a is not None and a.get_process_id() == pid:
                return a
        return None

    def handle(self, job):
        kind, sess = job[0], job[1]
        if kind == "scan":
            app = None
            if self.A is not None:
                deadline = time.monotonic() + 6.0
                while time.monotonic() < deadline:
                    app = self._find(sess.pid)
                    if app is not None and app.get_child_count() > 0:
                        break
                    time.sleep(0.4)
            if app is None:
                self.results.put(("scan", sess, None))
                return
            time.sleep(0.5)                    # let it finish laying out
            widgets, objs = self._walk(app, chat=sess.info is not None and sess.info.is_chat)
            self.objs[id(sess)] = objs
            self.results.put(("scan", sess, widgets))
        elif kind == "press":
            o = self.objs.get(id(sess), [])[job[2]]
            o.get_action_iface().do_action(0)
        elif kind == "type":
            o = self.objs.get(id(sess), [])[job[2]]
            text = job[3].replace("\n", " ").replace("\r", " ")      # never Enter
            n = o.get_text_iface().get_character_count()
            ok = False
            try:
                ok = o.get_editable_text_iface().insert_text(n, text, len(text))
            except Exception:
                ok = False
            if not ok:        # some apps only support replacing the whole contents
                cur = o.get_text_iface().get_text(0, n) if n else ""
                o.get_editable_text_iface().set_text_contents(cur + text)

    def _chat_fields(self, win):
        """Chromium apps have huge trees: ask the app for editable, visible
        fields directly (AT-SPI Collection) instead of walking everything."""
        A = self.A
        try:
            states = A.StateSet.new([A.StateType.EDITABLE, A.StateType.SHOWING])
            rule = A.MatchRule.new(states, A.CollectionMatchType.ALL, {}, A.CollectionMatchType.ALL,
                                   [], A.CollectionMatchType.ALL, [], A.CollectionMatchType.ALL, False)
            return list(win.get_collection_iface().get_matches(rule, A.CollectionSortOrder.CANONICAL, 50, True))
        except Exception:
            return None

    def _walk(self, app, chat=False):
        A = self.A
        widgets, objs, count = [], [], [0]
        limit, max_depth = (20000, 150) if chat else (2000, 40)
        if chat:
            for i in range(app.get_child_count()):
                win = app.get_child_at_index(i)
                if win is None or not win.get_state_set().contains(A.StateType.SHOWING):
                    continue
                found = self._chat_fields(win)
                if found:
                    for o in found:
                        if o.get_role_name() in ("password text",):
                            continue
                        e = o.get_extents(A.CoordType.WINDOW)
                        if e.width >= 40 and e.height >= 8:
                            widgets.append({"i": len(objs), "kind": "text", "name": _clean(o.get_name()),
                                            "rect": (e.x, e.y, e.width, e.height)})
                            objs.append(o)
                    return widgets, objs

        def visit(o, depth):
            if o is None or depth > max_depth or count[0] > limit:
                return
            count[0] += 1
            st = o.get_state_set()
            if depth > 0 and not st.contains(A.StateType.SHOWING):
                return                          # hidden panel / closed menu: skip its subtree
            rn = o.get_role_name()
            kind = None
            if rn in ("push button", "button", "toggle button") and st.contains(A.StateType.ENABLED):
                kind = "button"
            elif rn in ("text", "entry", "section", "paragraph") and st.contains(A.StateType.EDITABLE):
                kind = "text"
            if kind:
                e = o.get_extents(A.CoordType.WINDOW)
                if e.width >= 8 and e.height >= 8:
                    widgets.append({"i": len(objs), "kind": kind, "name": _clean(o.get_name()),
                                    "rect": (e.x, e.y, e.width, e.height)})
                    objs.append(o)
            for i in range(o.get_child_count()):
                visit(o.get_child_at_index(i), depth + 1)

        for i in range(app.get_child_count()):
            win = app.get_child_at_index(i)
            if win is not None and win.get_state_set().contains(A.StateType.SHOWING):
                visit(win, 0)
                break                           # the main window is enough
        return widgets, objs


class Notepad(QWidget):
    def __init__(self, icon):
        super().__init__()
        self.setWindowTitle(NOTEPAD_TITLE)
        self.setWindowIcon(icon)
        self.resize(540, 340)
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        self.edit = QPlainTextEdit()
        font = QFont("monospace")
        font.setStyleHint(QFont.StyleHint.Monospace)
        font.setPointSize(13)
        self.edit.setFont(font)
        self.edit.setPlaceholderText("(the stick figures write here)")
        lay.addWidget(self.edit)
        self.user_edited = False
        self._typing = False
        self.edit.textChanged.connect(self._changed)

    def _changed(self):
        if not self._typing:
            self.user_edited = True

    def type_char(self, ch):
        self._typing = True
        c = self.edit.textCursor()
        c.movePosition(QTextCursor.MoveOperation.End)
        if ch == "\b":
            c.deletePreviousChar()
        else:
            c.insertText(ch)
        self.edit.setTextCursor(c)
        self.edit.ensureCursorVisible()
        self._typing = False

    def clear_page(self):
        self._typing = True
        self.edit.clear()
        self._typing = False
        self.user_edited = False


class AppBridge:
    """What the figures are allowed to do with apps; figure.py calls into this."""

    def __init__(self, world, icon):
        self.world = world
        self.icon = icon
        self.enabled = False
        self.freq = "Sometimes"
        self.mode = "whitelist"
        self.allow = list(DEFAULT_ALLOW)
        self.block = None                      # filled with the risky apps on first use
        self.apps = []
        self.ui = False                        # may they press buttons / type inside apps?
        self.chat = False                      # ...including chat apps (drafts only)?
        self.notepad = None
        self.busy = None
        self.next_time = 0.0
        self.session = None
        self.force_next = None                 # debug/demo: next app to open, touching allowed
        self.worker = A11yWorker()
        self.worker.start()
        self.rescan()

    def rescan(self):
        self.apps = scan_apps()
        if self.block is None:
            self.block = [a.id for a in self.apps if a.risky]

    # --- which apps -------------------------------------------------------
    def candidates(self):
        if self.mode == "blacklist":
            blocked = set(self.block or ())
            return [a.id for a in self.apps if a.id not in blocked]
        have = {a.id for a in self.apps}
        return [i for i in self.allow if i in have]

    def is_checked(self, app_id):
        return app_id in (self.block if self.mode == "blacklist" else self.allow)

    def set_checked(self, app_id, on):
        lst = self.block if self.mode == "blacklist" else self.allow
        if on and app_id not in lst:
            lst.append(app_id)
        elif not on and app_id in lst:
            lst.remove(app_id)

    # --- scheduling -------------------------------------------------------
    def schedule(self, soon=False):
        lo, hi = (8.0, 15.0) if soon else FREQS.get(self.freq, FREQS["Sometimes"])
        self.next_time = time.monotonic() + random.uniform(lo, hi)

    def ready(self):
        return (self.enabled and self.busy is None and time.monotonic() >= self.next_time
                and bool(self.candidates()))

    def claim(self, fig):
        self.busy = fig

    def release(self, fig):
        if self.busy is fig:
            self.busy = None
            self.schedule()

    def pick_app(self):
        if self.force_next:
            return self.force_next
        c = self.candidates()
        if not c:
            return None
        # Their own notepad is the fun one; favour it when it's allowed.
        if NOTEPAD in c and random.random() < 0.5:
            return NOTEPAD
        return random.choice(c)

    # --- launching --------------------------------------------------------
    def launch(self, app_id):
        if app_id == NOTEPAD:
            if self.notepad is None:
                self.notepad = Notepad(self.icon)
            if not self.notepad.isVisible():
                if not self.notepad.user_edited:
                    self.notepad.clear_page()
                self.notepad.show()
            return
        w = self.world
        s = self.session
        if s is not None and s.app_id == app_id and s.wid in w.geo:
            s.force_ui = s.force_ui or self.force_next == app_id
            self.force_next = None
            s.state = "scanning"               # still open from last time: use that one again
            self.worker.submit("scan", s)
            return
        info = self.info(app_id)
        argv = exec_argv(info) if info is not None else None
        ok, pid = False, 0
        if argv:
            env = QProcessEnvironment.systemEnvironment()
            env.insert("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1")   # Qt apps then expose their widgets
            env.insert("QT_ACCESSIBILITY", "1")
            env.insert("ACCESSIBILITY_ENABLED", "1")                # Chromium / Electron apps
            ok, pid = _detached(argv[0], argv[1:], env)
        if not ok:
            _detached("gtk-launch", [app_id])
            pid = 0
        self.session = Session(app_id, info, w.geo)
        self.session.launch_pid = pid
        if self.force_next == app_id:
            self.session.force_ui = True
            self.force_next = None

    def info(self, app_id):
        for a in self.apps:
            if a.id == app_id:
                return a
        return None

    # --- looking inside the app the figure opened ---------------------------
    def poll(self):
        """Called every frame: spot the launched app's window, collect scan results."""
        s, w = self.session, self.world
        if s is not None and s.state == "waiting":
            age = time.monotonic() - s.t0
            if age > 10.0:
                s.state = "failed"
            elif (age > 2.5 and self.chat and s.info is not None and s.info.is_chat
                  and self.may_touch(s)):
                # Chat apps are usually already open: "opening" one just focuses
                # it. With chat allowed, use the user's existing window of it.
                for wid in reversed(w.order):
                    pid = w.pids.get(wid)
                    if pid and not w.tags.get(wid) and _belongs_to(pid, s.info):
                        s.wid, s.pid, s.state = wid, pid, "scanning"
                        self.worker.submit("scan", s)
                        break
            if s.state == "waiting" and age <= 10.0:
                for wid in w.order:
                    if wid not in s.known and not w.tags.get(wid) and w.pids.get(wid):
                        s.known.add(wid)
                        if not (s.launch_pid and _descends_from(w.pids[wid], s.launch_pid)):
                            continue            # someone else's new window: never touch it
                        s.wid, s.pid, s.state = wid, w.pids[wid], "scanning"
                        self.worker.submit("scan", s)
                        break
        while True:
            try:
                kind, sess, data = self.worker.results.get_nowait()
            except queue.Empty:
                break
            if kind == "scan":
                sess.widgets = data or []
                sess.state = "ready" if data else "failed"

    def may_touch(self, sess):
        info = sess.info
        if info is None or not (self.ui or sess.force_ui):
            return False
        if info.is_chat:
            return self.chat
        return not (info.categories & NO_TOUCH)

    def plan(self, sess):
        """A few things to do in the app: a sum on a calculator, otherwise type
        into a text box and press a couple of harmless buttons."""
        if not self.may_touch(sess):
            return []
        if sess.info.is_chat:
            # Only a draft in the message box: no buttons, no Enter.
            boxes = [x for x in sess.widgets if x["kind"] == "text" and x["rect"][2] >= 80]
            if not boxes:
                return []
            msg = [x for x in boxes if "message" in x["name"].lower()]
            box = msg[0] if msg else max(boxes, key=lambda x: x["rect"][1])   # lowest box = composer
            draft = random.choice([l for l in LINES[:15] if "\n" not in l])
            return [("type", box, draft)]
        buttons = [x for x in sess.widgets if x["kind"] == "button" and x["name"]
                   and not DANGER.search(x["name"])]
        texts = [x for x in sess.widgets if x["kind"] == "text" and x["rect"][2] >= 40]
        named = {x["name"].lower(): x for x in buttons}
        words = ("zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine")
        digits = [named.get(str(n)) or named.get(word) for n, word in enumerate(words)]
        digits = [d for d in digits if d is not None]
        plus = next((named[k] for k in ("+", "plus", "add") if k in named), None)
        equals = next((named[k] for k in ("=", "equals", "equal", "result") if k in named), None)
        clear = next((named[k] for k in ("all clear", "ac", "clear all", "c") if k in named), None)
        if len(digits) >= 4 and plus and equals:
            a, b = random.sample(digits, 2)
            steps = [("press", clear)] if clear else []
            steps.append(("press", a))
            if random.random() < 0.4:
                steps.append(("press", random.choice(digits)))
            return steps + [("press", plus), ("press", b), ("press", equals)]
        steps = []
        if texts and random.random() < 0.7:
            steps.append(("type", random.choice(texts), random.choice(LINES[:15])))
        if buttons:
            for b in random.sample(buttons, min(len(buttons), random.randint(1, 3))):
                steps.append(("press", b))
        return steps

    def show_widgets(self, sess, steps):
        """Make the widgets in the plan standable for the figure."""
        extra = {}
        for st in steps:
            x, y, wd, _h = st[1]["rect"]
            extra[f"ui{st[1]['i']}"] = (sess.wid, x, y, wd)
        self.world.set_extra(extra)

    def hide_widgets(self):
        self.world.set_extra({})

    def press(self, sess, widget):
        if self.may_touch(sess) and not sess.info.is_chat and not DANGER.search(widget["name"]):
            self.worker.submit("press", sess, widget["i"])

    def type_into(self, sess, widget, text):
        if self.may_touch(sess):
            self.worker.submit("type", sess, widget["i"], text.replace("\n", " "))

    # --- the notepad --------------------------------------------------------
    def notepad_open(self):
        return self.notepad is not None and self.notepad.isVisible()

    def notepad_window(self):
        """KWin's id for the notepad window, once the feed has reported it."""
        return self.world.tagged(NOTEPAD_TITLE) if self.notepad_open() else None

    def type_char(self, ch):
        if self.notepad_open():
            self.notepad.type_char(ch)

    def can_close_notepad(self):
        return self.notepad_open() and not self.notepad.user_edited

    def close_notepad(self):
        if self.can_close_notepad():
            self.notepad.hide()

    def message(self):
        line = random.choice(LINES)
        return line.format(windows=len(self.world.order), time=time.strftime("%H:%M"))
