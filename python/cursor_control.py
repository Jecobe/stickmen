"""Moving the real cursor through the XDG RemoteDesktop portal.

KDE asks the user for permission (once; it can be remembered with a restore
token). Only relative pointer motion is ever sent: no clicks, no keys.
GDBus callbacks run inside Qt's event loop (Qt drives the GLib main context).
"""
import random

from gi.repository import Gio, GLib

PORTAL = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
RD = "org.freedesktop.portal.RemoteDesktop"
POINTER = 2


def _s(v):
    return GLib.Variant("s", v)


def _u(v):
    return GLib.Variant("u", v)


class CursorControl:
    """state: off -> asking -> ready, or denied / error."""

    def __init__(self, restore_token=None, on_token=None, on_state=None):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        self.restore_token = restore_token or None
        self.on_token = on_token
        self.on_state = on_state
        self.session = None
        self.state = "off"
        self._closed_sub = None
        try:
            # Tell the portal which app this is, so its dialog says "Stickmen".
            self.bus.call_sync(PORTAL, PATH, "org.freedesktop.host.portal.Registry", "Register",
                               GLib.Variant("(sa{sv})", ("stickmen", {})), None,
                               Gio.DBusCallFlags.NONE, 2000, None)
        except GLib.Error:
            pass

    def ready(self):
        return self.state == "ready"

    def _set(self, state):
        self.state = state
        if self.on_state:
            self.on_state(state)

    def _request(self, method, make_params, on_done):
        token = "stickmen%d" % random.randrange(1 << 30)
        sender = self.bus.get_unique_name()[1:].replace(".", "_")
        path = f"/org/freedesktop/portal/desktop/request/{sender}/{token}"
        sub = [None]

        def on_response(_conn, _sender, _path, _iface, _signal, params):
            self.bus.signal_unsubscribe(sub[0])
            code, results = params.unpack()
            on_done(code, results)

        sub[0] = self.bus.signal_subscribe(PORTAL, "org.freedesktop.portal.Request", "Response", path,
                                           None, Gio.DBusSignalFlags.NONE, on_response)

        def on_called(bus, res):
            try:
                bus.call_finish(res)
            except GLib.Error:
                self.bus.signal_unsubscribe(sub[0])
                self._set("error")

        self.bus.call(PORTAL, PATH, RD, method, make_params(token), None, Gio.DBusCallFlags.NONE, -1,
                      None, on_called)

    # --- session setup (KDE shows its permission dialog during Start) --------
    def start(self):
        if self.state in ("asking", "ready"):
            return
        self._set("asking")
        stoken = "stickmen_s%d" % random.randrange(1 << 30)
        self._request("CreateSession",
                      lambda t: GLib.Variant("(a{sv})", ({"handle_token": _s(t),
                                                          "session_handle_token": _s(stoken)},)),
                      self._created)

    def _created(self, code, results):
        if code != 0:
            return self._set("denied" if code == 1 else "error")
        self.session = results["session_handle"]
        self._closed_sub = self.bus.signal_subscribe(
            PORTAL, "org.freedesktop.portal.Session", "Closed", self.session, None,
            Gio.DBusSignalFlags.NONE, lambda *a: self._lost())

        def params(t):
            opts = {"handle_token": _s(t), "types": _u(POINTER), "persist_mode": _u(2)}
            if self.restore_token:
                opts["restore_token"] = _s(self.restore_token)
            return GLib.Variant("(oa{sv})", (self.session, opts))
        self._request("SelectDevices", params, self._selected)

    def _selected(self, code, results):
        if code != 0:
            return self._set("denied" if code == 1 else "error")
        self._request("Start", lambda t: GLib.Variant("(osa{sv})", (self.session, "", {"handle_token": _s(t)})),
                      self._started)

    def _started(self, code, results):
        if code != 0 or not (results.get("devices", 0) & POINTER):
            self.session = None
            return self._set("denied" if code == 1 else "error")
        token = results.get("restore_token")
        if token:
            self.restore_token = token
            if self.on_token:
                self.on_token(token)
        self._set("ready")

    def _lost(self):
        self.session = None
        self._set("off")

    def stop(self):
        if self.session:
            try:
                self.bus.call(PORTAL, self.session, "org.freedesktop.portal.Session", "Close", None, None,
                              Gio.DBusCallFlags.NONE, -1, None, None)
            except GLib.Error:
                pass
        if self._closed_sub is not None:
            self.bus.signal_unsubscribe(self._closed_sub)
            self._closed_sub = None
        self.session = None
        self._set("off")

    # --- the only thing it can do -------------------------------------------
    def move(self, dx, dy):
        """Nudge the pointer by (dx, dy) pixels."""
        if self.state != "ready" or (abs(dx) < 0.01 and abs(dy) < 0.01):
            return
        self.bus.call(PORTAL, PATH, RD, "NotifyPointerMotion",
                      GLib.Variant("(oa{sv}dd)", (self.session, {}, float(dx), float(dy))), None,
                      Gio.DBusCallFlags.NONE, -1, None, None)
