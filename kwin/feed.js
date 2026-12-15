// Stickmen feed: tells the Stickmen overlay where the cursor and windows are.
// stickmen-rs loads this into KWin over D-Bus on start and unloads it on quit.
// It only reads state; it never moves or changes windows.

var SVC = "local.stickmenrs", OBJ = "/", IFACE = "local.stickmenrs.Feed";
var dirty = true, lastC = "", lastW = "", tick = 0;
var lastAck = Date.now(), lastProbe = 0, lastSent = 0;
var appPid = -1;   // the overlay process: skip its surface; tag our helper windows by caption

function askPid() {
    callDBus(SVC, OBJ, IFACE, "pid", function (p) { appPid = p; dirty = true; lastW = ""; });
}

function r(v) { return Math.round(v); }

function onThisDesk(w) {
    if (!(w.onAllDesktops || w.desktops.indexOf(workspace.currentDesktop) >= 0)) return false;
    var acts = w.activities;
    return !acts || acts.length === 0 || acts.indexOf(workspace.currentActivity) >= 0;
}

function windowsJson() {
    var out = [], fs = false;
    if (!workspace.showingDesktop) {
        var st = workspace.stackingOrder;
        for (var i = 0; i < st.length; i++) {
            var w = st[i];
            if (!(w.normalWindow || w.dialog) || w.minimized || w.hidden || !onThisDesk(w)) continue;
            if (w.pid === appPid) continue;                           // the overlay itself
            var cap = String(w.caption);
            var ours = cap.indexOf("Stickmen Notepad") === 0;          // the figures' notepad (own process)
            var g = w.frameGeometry, cg = w.clientGeometry || g;
            out.push('["' + w.internalId + '",' + r(g.x) + ',' + r(g.y) + ',' + r(g.width) + ',' + r(g.height) +
                     ',' + JSON.stringify(ours ? cap : "") + ',' + (w.pid || 0) +
                     ',' + r(cg.x) + ',' + r(cg.y) + ']');
            if (w.active && w.fullScreen) fs = true;
        }
    }
    var a = workspace.clientArea(KWin.MaximizeArea, workspace.activeScreen, workspace.currentDesktop);
    return '"w":[' + out.join(',') + '],"a":[' + r(a.x) + ',' + r(a.y) + ',' + r(a.width) + ',' + r(a.height) + '],"fs":' + fs;
}

function send(payload) {
    lastSent = Date.now();
    callDBus(SVC, OBJ, IFACE, "feed", payload, function () { lastAck = Date.now(); });
}

function onTick() {
    tick++;
    var now = Date.now();
    if (now - lastAck > 6000) {
        // Nobody has answered for a while (app not running): knock every 2 s
        // with the full state, so a (re)started app gets everything at once.
        if (now - lastProbe < 2000) return;
        lastProbe = now;
        dirty = true; lastC = ""; lastW = "";
        askPid();
    }
    var parts = [];
    var c = workspace.cursorPos, cs = r(c.x) + "," + r(c.y);
    if (cs !== lastC) { lastC = cs; parts.push('"c":[' + cs + ']'); }
    if (dirty || tick % 60 === 0) {
        dirty = false;
        var ws = windowsJson();
        if (ws !== lastW) { lastW = ws; parts.push(ws); }
    }
    if (parts.length)
        send("{" + parts.join(",") + "}");
    else if (now - lastSent > 2000)
        send("{}");     // heartbeat: nothing changed, but tell us whether the app is still there
}

function markDirty() { dirty = true; }

function connectAll(obj, names) {
    names.forEach(function (s) {
        try { if (obj[s] && obj[s].connect) obj[s].connect(markDirty); } catch (e) {}
    });
}

function hook(w) {
    connectAll(w, ["frameGeometryChanged", "minimizedChanged", "fullScreenChanged", "desktopsChanged",
                   "activitiesChanged", "activeChanged", "stackingOrderChanged", "hiddenChanged"]);
}

workspace.stackingOrder.forEach(hook);
workspace.windowAdded.connect(function (w) { hook(w); dirty = true; });
connectAll(workspace, ["windowRemoved", "windowActivated", "currentDesktopChanged", "currentActivityChanged",
                       "showingDesktopChanged", "screensChanged", "virtualScreenGeometryChanged"]);

askPid();
var timer = new QTimer();
timer.interval = 16;
timer.timeout.connect(onTick);
timer.start();
