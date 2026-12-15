//! Letting the figures open apps and type (ported from apps.py).
//!
//! Typing only ever goes into their own notepad window (a separate small
//! process, `stickmen-rs-notepad`), never into other programs: injecting
//! keystrokes into whatever has focus could land in a terminal or a chat.
//!
//! Which apps they may open is either a whitelist (only the checked apps) or a
//! blacklist (anything installed except the checked apps). Entries that could
//! shut down / log out / ask for a password are never offered at all.
//!
//! With "use apps" on, a figure can look inside an app IT launched (through the
//! accessibility tree, AT-SPI): find its buttons and text boxes, stand on them,
//! stomp buttons (an accessibility "press") and type into text boxes. Never in
//! apps the user already had open, never buttons that could send, delete, buy,
//! save, log in/out etc., never in chat/mail/browser/system apps, never Enter.
//!
//! Threads: everything here runs on the main thread except the AT-SPI worker
//! (a tokio task, started by `set_runtime`) and two tiny reader threads (the
//! notepad's stdout, and one `wait()` per launched app so it never becomes a
//! zombie). `AppBridge::poll(&mut world)` must be called once per frame.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::act::{self, boxed, cx, fig, frame, hold, hold_k};
use crate::behave;
use crate::figure::{g, Figure};
use crate::modes::*;
use crate::poses as P;
use crate::util::*;
use crate::world::{self, EffKind, FigId, Plat, World};

pub const NOTEPAD: &str = "notepad";
pub const NOTEPAD_TITLE: &str = "Stickmen Notepad";
/// The notepad program, next to our own executable.
pub const NOTEPAD_BIN: &str = "stickmen-rs-notepad";
pub const FREQS: [(&str, (f32, f32)); 3] =
    [("Rarely", (480.0, 900.0)), ("Sometimes", (120.0, 300.0)), ("Often", (40.0, 90.0))];
pub const DEFAULT_ALLOW: [&str; 3] = [NOTEPAD, "org.kde.kcalc", "org.kde.dolphin"];
/// Pre-checked in blacklist mode the first time (the user can change them).
pub const RISKY_CATEGORIES: [&str; 6] =
    ["Game", "System", "Settings", "PackageManager", "TerminalEmulator", "Security"];
/// Never offered, in either mode.
pub static NEVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(shutdown|reboot|poweroff|halt|logout|systemctl|loginctl|qdbus\w*|dbus-send|sudo|pkexec|kdesu|su|rm|dd|mkfs\w*)\b",
    )
    .unwrap()
});
/// Buttons whose label matches this are never pressed.
pub static DANGER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(delet|remov|eras|trash|format|uninstall|install|updat|upgrad|send|post|publish|submit|share|upload|",
        r"download|buy|purchas|pay|checkout|order|confirm|apply|accept|\bok\b|\byes\b|save|overwrit|replac|",
        r"shut|restart|reboot|log ?out|log ?in|sign ?(in|out|up)|quit|exit|close|discard|reset|kill|terminat|",
        r"stop|eject|mount|burn|call|join|leave|invite|block|report|subscrib|follow|like|run|execut|terminal|",
        r"empty|wipe|revert|commit|push|merge|print|mail|message|reply|forward|connect|pair|record|camera|",
        r"microphone|admin|password|setting|preference|configur|new window|new tab|open)",
    ))
    .unwrap()
});
/// Apps they may open but must not touch inside.
pub const NO_TOUCH: [&str; 13] = [
    "Chat",
    "InstantMessaging",
    "Email",
    "Telephony",
    "VideoConference",
    "WebBrowser",
    "Network",
    "Finance",
    "PackageManager",
    "System",
    "Settings",
    "TerminalEmulator",
    "Security",
];
/// Chat apps: only touchable when the user turns on "Allow chat apps", and even
/// then only to type a DRAFT into the message box. Never Enter, never Send, no
/// buttons (reactions, calls, mute...). Automated sending from a personal account
/// is "self-botting" (against e.g. Discord's terms) and would reach real people.
pub const CHAT_CATEGORIES: [&str; 5] = ["Chat", "InstantMessaging", "Email", "VideoConference", "Telephony"];
pub static CHAT_NAMES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)discord|vesktop|vencord|slack|signal|telegram|element|whatsapp|teams|zoom|matrix|messenger|thunderbird|skype|nheko|fractal",
    )
    .unwrap()
});
pub const FIELD_CODES: [&str; 12] = ["%f", "%F", "%u", "%U", "%d", "%D", "%n", "%N", "%k", "%v", "%m", "%i"];
static TAGS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

pub const LINES: [&str; 18] = [
    "hello? is this thing on",
    "dear diary, the cursor chased me again today",
    "note to self: the X button is not a trampoline",
    "i am not a pixel. i am a stick figure.",
    "asdfghjkl",
    "brb, climbing a window",
    "if you can read this, you are taller than me",
    r"\o/  \o/  \o/",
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
];

fn freq_range(name: &str) -> (f32, f32) {
    FREQS.iter().find(|(n, _)| *n == name).map(|(_, r)| *r).unwrap_or(FREQS[1].1)
}

// ------------------------------------------------------------------ the apps
#[derive(Clone, Debug)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub categories: HashSet<String>,
    pub exec: String,
    pub terminal: bool,
}

impl AppInfo {
    fn has_cat(&self, set: &[&str]) -> bool {
        set.iter().any(|c| self.categories.contains(*c))
    }
    pub fn is_chat(&self) -> bool {
        self.has_cat(&CHAT_CATEGORIES) || CHAT_NAMES.is_match(&format!("{} {}", self.id, self.name))
    }
    pub fn risky(&self) -> bool {
        self.has_cat(&RISKY_CATEGORIES) || self.terminal || self.exec.to_lowercase().contains("steam")
    }
}

pub fn notepad_info() -> AppInfo {
    AppInfo {
        id: NOTEPAD.into(),
        name: "Stickmen Notepad (they type in it)".into(),
        icon: "accessories-text-editor".into(),
        categories: HashSet::new(),
        exec: String::new(),
        terminal: false,
    }
}

/// The `[Desktop Entry]` keys of a .desktop file (first value wins). None if it
/// can't be read.
fn parse_desktop(path: &Path) -> Option<HashMap<String, String>> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut entry = HashMap::new();
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            if in_section {
                break;
            }
            in_section = line == "[Desktop Entry]";
            continue;
        }
        if in_section
            && !line.starts_with('#')
            && let Some((k, v)) = line.split_once('=')
        {
            entry.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    Some(entry)
}

/// Where .desktop files live: $XDG_DATA_HOME, $XDG_DATA_DIRS, and the flatpak
/// exports in case the environment we were started from lacks them.
pub fn data_dirs() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let dirs_var = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut out = vec![data_home];
    out.extend(dirs_var.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    for fp in [home.join(".local/share/flatpak/exports/share"), PathBuf::from("/var/lib/flatpak/exports/share")] {
        if !out.contains(&fp) {
            out.push(fp);
        }
    }
    out
}

/// All *.desktop files below `dir` (symlinked files yes, symlinked dirs no).
fn desktop_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            desktop_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "desktop") && (ft.is_file() || p.is_file()) {
            out.push(p);
        }
    }
}

/// Installed launchable apps, like the app menu shows them.
pub fn scan_apps() -> Vec<AppInfo> {
    scan_apps_in(&data_dirs())
}

pub fn scan_apps_in(bases: &[PathBuf]) -> Vec<AppInfo> {
    let mut seen: HashMap<String, Option<AppInfo>> = HashMap::new();
    let mut found = Vec::new();
    for base in bases {
        let appdir = base.join("applications");
        if !appdir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        desktop_files(&appdir, &mut files);
        files.sort();
        for f in files {
            let Ok(rel) = f.strip_prefix(&appdir) else { continue };
            let rel = rel.to_string_lossy();
            let app_id = rel[..rel.len() - ".desktop".len()].replace('/', "-");
            if seen.contains_key(&app_id) {
                continue; // earlier directories win, like the menu
            }
            let e = parse_desktop(&f);
            let get = |k: &str| e.as_ref().and_then(|e| e.get(k)).map(|s| s.as_str()).unwrap_or("");
            let mut ok = e.as_ref().is_some_and(|e| !e.is_empty())
                && get("Type") == "Application"
                && !get("Exec").is_empty()
                && get("NoDisplay").to_lowercase() != "true"
                && get("Hidden").to_lowercase() != "true";
            if ok {
                let only: Vec<&str> = get("OnlyShowIn").split(';').filter(|s| !s.is_empty()).collect();
                let notin: Vec<&str> = get("NotShowIn").split(';').filter(|s| !s.is_empty()).collect();
                ok = (only.is_empty() || only.contains(&"KDE")) && !notin.contains(&"KDE");
            }
            // never ourselves (the Python version's id is "stickmen")
            if ok && (NEVER.is_match(get("Exec")) || app_id == "stickmen" || app_id.starts_with("stickmen-rs")) {
                ok = false;
            }
            let info = ok.then(|| AppInfo {
                id: app_id.clone(),
                name: e.as_ref().and_then(|e| e.get("Name")).cloned().unwrap_or_else(|| app_id.clone()),
                icon: get("Icon").to_string(),
                categories: get("Categories").split(';').filter(|c| !c.is_empty()).map(String::from).collect(),
                exec: get("Exec").to_string(),
                terminal: get("Terminal").to_lowercase() == "true",
            });
            if let Some(i) = &info {
                found.push(i.clone());
            }
            seen.insert(app_id, info);
        }
    }
    found.sort_by_key(|a| a.name.to_lowercase()); // stable, like Python's sorted()
    let mut out = vec![notepad_info()];
    out.extend(found);
    out
}

/// Python's `shlex.split` (POSIX mode, no comments). None on a missing closing
/// quote or a trailing backslash.
pub fn shlex_split(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut tok = String::new();
    let mut in_tok = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if in_tok {
                    out.push(std::mem::take(&mut tok));
                    in_tok = false;
                }
            }
            '\\' => {
                tok.push(chars.next()?);
                in_tok = true;
            }
            '\'' => {
                in_tok = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        x => tok.push(x),
                    }
                }
            }
            '"' => {
                in_tok = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let n = chars.next()?;
                            if n != '"' && n != '\\' {
                                tok.push('\\');
                            }
                            tok.push(n);
                        }
                        x => tok.push(x),
                    }
                }
            }
            x => {
                tok.push(x);
                in_tok = true;
            }
        }
    }
    if in_tok {
        out.push(tok);
    }
    Some(out)
}

/// The command line from a .desktop Exec= value, without % field codes.
pub fn exec_argv(info: &AppInfo) -> Option<Vec<String>> {
    let parts = shlex_split(&info.exec)?;
    let out: Vec<String> = parts
        .into_iter()
        .filter(|p| !FIELD_CODES.contains(&p.as_str()))
        .map(|p| if p == "%c" { info.name.clone() } else { p.replace("%%", "%") })
        .collect();
    (!out.is_empty()).then_some(out)
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// The parent of a process, from /proc.
fn ppid(pid: i64) -> Option<i64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Is process pid the process root, or started (directly or not) by it?
pub fn descends_from(pid: i64, root: i64) -> bool {
    let mut pid = pid;
    for _ in 0..32 {
        if pid == root {
            return true;
        }
        if pid <= 1 {
            return false;
        }
        match ppid(pid) {
            Some(p) => pid = p,
            None => return false,
        }
    }
    false
}

pub fn ancestors_cmdlines(pid: i64, depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut pid = pid;
    for _ in 0..depth {
        if pid <= 1 {
            break;
        }
        let Ok(b) = std::fs::read(format!("/proc/{pid}/cmdline")) else { break };
        let b: Vec<u8> = b.into_iter().map(|c| if c == 0 { b' ' } else { c }).collect();
        out.push(String::from_utf8_lossy(&b).into_owned());
        match ppid(pid) {
            Some(p) => pid = p,
            None => break,
        }
    }
    out
}

/// Is this (already running) process an instance of the app? Matches the
/// flatpak app id or the program name from its Exec line.
pub fn belongs_to(pid: i64, info: &AppInfo) -> bool {
    let argv = exec_argv(info).unwrap_or_default();
    let mut keys: Vec<String> = Vec::new();
    if !argv.is_empty() && basename(&argv[0]) == "flatpak" {
        if let Some(k) = argv[1..].iter().rfind(|a| a.contains('.') && !a.starts_with('-') && !a.contains("@@")) {
            keys.push(k.clone());
        }
    } else if !argv.is_empty() {
        keys.push(basename(&argv[0]).to_string());
    }
    let keys: Vec<String> = keys.into_iter().filter(|k| !k.is_empty()).map(|k| k.to_lowercase()).collect();
    if keys.is_empty() {
        return false;
    }
    ancestors_cmdlines(pid, 12).iter().any(|c| {
        let c = c.to_lowercase();
        keys.iter().any(|k| c.contains(k.as_str()))
    })
}

/// Start a program detached (its own session, so it outlives us), with its
/// output going nowhere (not into ours). Returns its pid.
fn detached(program: &str, args: &[String], a11y: bool) -> Option<u32> {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if a11y {
        c.env("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1") // Qt apps then expose their widgets
            .env("QT_ACCESSIBILITY", "1")
            .env("ACCESSIBILITY_ENABLED", "1"); // Chromium / Electron apps
    }
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn().ok()?;
    let pid = child.id();
    // reap it whenever it exits, so it never lingers as a zombie
    std::thread::Builder::new()
        .name("stickmen-reap".into())
        .spawn(move || {
            let _ = child.wait();
        })
        .ok();
    Some(pid)
}

fn clean(name: &str) -> String {
    TAGS_RE.replace_all(name, "").trim().to_string()
}

// ---------------------------------------------------------------- sessions
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WKind {
    Button,
    Text,
}

/// A button or text box found inside an app (rect in window coordinates).
#[derive(Clone, Debug)]
pub struct Widget {
    pub i: usize,
    pub kind: WKind,
    pub name: String,
    pub rect: (i32, i32, i32, i32),
}

/// One thing to do in an app.
#[derive(Clone, Debug)]
pub enum Step {
    Press(Widget),
    Type(Widget, String),
}

impl Step {
    pub fn widget(&self) -> &Widget {
        match self {
            Step::Press(w) | Step::Type(w, _) => w,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessState {
    Waiting,
    Scanning,
    Ready,
    Failed,
}

/// An app a figure launched and is (maybe) using.
#[derive(Debug)]
pub struct Session {
    pub sid: u64,
    pub app_id: String,
    pub info: Option<AppInfo>,
    /// window ids that existed before the launch
    pub known: HashSet<String>,
    pub t0: Instant,
    pub wid: Option<String>,
    pub pid: Option<i64>,
    /// the process we started; its window must descend from it
    pub launch_pid: i64,
    pub state: SessState,
    pub widgets: Vec<Widget>,
    pub force_ui: bool,
}

// ------------------------------------------------------- the AT-SPI worker
enum Job {
    Scan { sid: u64, pid: i64, chat: bool },
    Press { sid: u64, i: usize },
    Type { sid: u64, i: usize, text: String },
    Forget { sid: u64 },
}

struct ScanResult {
    sid: u64,
    widgets: Option<Vec<Widget>>,
}

mod a11y {
    //! All AT-SPI calls happen on this task so the animation never stalls.
    use super::{Job, ScanResult, WKind, Widget, clean};
    use atspi::proxy::accessible::AccessibleProxy;
    use atspi::proxy::action::ActionProxy;
    use atspi::proxy::collection::CollectionProxy;
    use atspi::proxy::component::ComponentProxy;
    use atspi::proxy::editable_text::EditableTextProxy;
    use atspi::proxy::text::TextProxy;
    use atspi::{
        AccessibilityConnection, CoordType, Interface, MatchType, ObjectMatchRule, ObjectRefOwned, SortOrder, State,
    };
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use zbus::Connection;
    use zbus::names::BusName;
    use zbus::proxy::CacheProperties;

    type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

    macro_rules! mk_proxy {
        ($fname:ident, $ty:ident) => {
            async fn $fname(conn: &Connection, o: &ObjectRefOwned) -> Res<$ty<'static>> {
                let name = o.name().ok_or("null object")?.clone();
                Ok($ty::builder(conn)
                    .destination(name)?
                    .path(o.path().clone())?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await?)
            }
        };
    }
    mk_proxy!(accessible, AccessibleProxy);
    mk_proxy!(component, ComponentProxy);
    mk_proxy!(action, ActionProxy);
    mk_proxy!(text_iface, TextProxy);
    mk_proxy!(editable, EditableTextProxy);
    mk_proxy!(collection, CollectionProxy);

    pub(super) async fn worker(mut rx: tokio::sync::mpsc::UnboundedReceiver<Job>, out: mpsc::Sender<ScanResult>) {
        let mut conn: Option<AccessibilityConnection> = None;
        let mut objs: HashMap<u64, Vec<ObjectRefOwned>> = HashMap::new();
        while let Some(job) = rx.recv().await {
            if conn.is_none() && !matches!(job, Job::Forget { .. }) {
                conn = tokio::time::timeout(Duration::from_secs(5), AccessibilityConnection::new())
                    .await
                    .ok()
                    .and_then(|r| r.ok());
            }
            match job {
                Job::Scan { sid, pid, chat } => {
                    let mut widgets = None;
                    if let Some(c) = &conn {
                        match tokio::time::timeout(Duration::from_secs(60), scan(c.connection(), pid, chat)).await {
                            Ok(Ok(Some((w, o)))) => {
                                objs.insert(sid, o);
                                widgets = Some(w);
                            }
                            Ok(Ok(None)) | Err(_) => {}
                            Ok(Err(_)) => conn = None, // reconnect next time (a11y bus restarted?)
                        }
                    }
                    let _ = out.send(ScanResult { sid, widgets });
                }
                Job::Press { sid, i } => {
                    if let (Some(c), Some(o)) = (&conn, objs.get(&sid).and_then(|v| v.get(i))) {
                        let _ = tokio::time::timeout(Duration::from_secs(5), press(c.connection(), o)).await;
                    }
                }
                Job::Type { sid, i, text } => {
                    if let (Some(c), Some(o)) = (&conn, objs.get(&sid).and_then(|v| v.get(i))) {
                        let _ = tokio::time::timeout(Duration::from_secs(5), type_text(c.connection(), o, &text)).await;
                    }
                }
                Job::Forget { sid } => {
                    objs.remove(&sid);
                }
            }
        }
    }

    async fn press(conn: &Connection, o: &ObjectRefOwned) -> Res<()> {
        action(conn, o).await?.do_action(0).await?;
        Ok(())
    }

    async fn type_text(conn: &Connection, o: &ObjectRefOwned, text: &str) -> Res<()> {
        let text = text.replace(['\n', '\r'], " "); // never Enter
        let t = text_iface(conn, o).await?;
        let n = t.character_count().await?;
        let e = editable(conn, o).await?;
        let ok = matches!(e.insert_text(n, &text, text.chars().count() as i32).await, Ok(true));
        if !ok {
            // some apps only support replacing the whole contents
            let cur = if n > 0 { t.get_text(0, n).await? } else { String::new() };
            e.set_text_contents(&(cur + &text)).await?;
        }
        Ok(())
    }

    async fn children(p: &AccessibleProxy<'_>) -> Res<Vec<ObjectRefOwned>> {
        match p.get_children().await {
            Ok(c) => Ok(c),
            Err(_) => {
                let n = p.child_count().await?;
                let mut out = Vec::new();
                for i in 0..n {
                    out.push(p.get_child_at_index(i).await?);
                }
                Ok(out)
            }
        }
    }

    /// The application object of process `pid` on the accessibility bus.
    async fn find(conn: &Connection, pid: i64) -> Res<Option<AccessibleProxy<'static>>> {
        let root = AccessibleProxy::builder(conn)
            .destination("org.a11y.atspi.Registry")?
            .path("/org/a11y/atspi/accessible/root")?
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let dbus = zbus::fdo::DBusProxy::new(conn).await?;
        for app in root.get_children().await? {
            let Some(name) = app.name() else { continue };
            let Ok(p) = dbus.get_connection_unix_process_id(BusName::Unique(name.clone())).await else { continue };
            if p as i64 == pid {
                return Ok(Some(accessible(conn, &app).await?));
            }
        }
        Ok(None)
    }

    type Found = (Vec<Widget>, Vec<ObjectRefOwned>);

    async fn scan(conn: &Connection, pid: i64, chat: bool) -> Res<Option<Found>> {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut app = None;
        while Instant::now() < deadline {
            app = find(conn, pid).await?;
            if let Some(a) = &app
                && a.child_count().await.unwrap_or(0) > 0
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let Some(app) = app else { return Ok(None) };
        tokio::time::sleep(Duration::from_millis(500)).await; // let it finish laying out
        Ok(Some(walk(conn, &app, chat).await?))
    }

    async fn extents(conn: &Connection, o: &ObjectRefOwned) -> Option<(i32, i32, i32, i32)> {
        component(conn, o).await.ok()?.get_extents(CoordType::Window).await.ok()
    }

    /// Chromium apps have huge trees: ask the app for editable, visible fields
    /// directly (AT-SPI Collection) instead of walking everything.
    async fn chat_fields(conn: &Connection, win: &ObjectRefOwned) -> Option<Vec<ObjectRefOwned>> {
        let rule = ObjectMatchRule::builder()
            .states([State::Editable, State::Showing], MatchType::All)
            .attributes(HashMap::new(), MatchType::All)
            .roles(&[], MatchType::All)
            .interfaces(std::iter::empty::<Interface>(), MatchType::All)
            .invert(false)
            .build();
        let c = collection(conn, win).await.ok()?;
        c.get_matches(rule, SortOrder::Canonical, 50, true).await.ok()
    }

    async fn walk(conn: &Connection, app: &AccessibleProxy<'_>, chat: bool) -> Res<Found> {
        let (mut widgets, mut objs) = (Vec::new(), Vec::new());
        let (limit, max_depth) = if chat { (20000usize, 150usize) } else { (2000, 40) };
        let wins = children(app).await?;
        if chat {
            for win in &wins {
                if win.is_null() {
                    continue;
                }
                let Ok(wp) = accessible(conn, win).await else { continue };
                if !wp.get_state().await.is_ok_and(|s| s.contains(State::Showing)) {
                    continue;
                }
                let Some(found) = chat_fields(conn, win).await else { continue };
                if found.is_empty() {
                    continue;
                }
                for o in found {
                    let Ok(p) = accessible(conn, &o).await else { continue };
                    if p.get_role_name().await.is_ok_and(|r| r == "password text") {
                        continue;
                    }
                    let Some((x, y, w, h)) = extents(conn, &o).await else { continue };
                    if w >= 40 && h >= 8 {
                        let name = clean(&p.name().await.unwrap_or_default());
                        widgets.push(Widget { i: objs.len(), kind: WKind::Text, name, rect: (x, y, w, h) });
                        objs.push(o);
                    }
                }
                return Ok((widgets, objs));
            }
        }
        // the main window is enough: the first one that is showing
        let mut main = None;
        for win in wins {
            if win.is_null() {
                continue;
            }
            let Ok(wp) = accessible(conn, &win).await else { continue };
            if wp.get_state().await.is_ok_and(|s| s.contains(State::Showing)) {
                main = Some(win);
                break;
            }
        }
        let Some(main) = main else { return Ok((widgets, objs)) };
        // depth-first, children in order (an explicit stack instead of recursion)
        let mut stack = vec![(main, 0usize)];
        let mut count = 0usize;
        while let Some((o, depth)) = stack.pop() {
            if o.is_null() || depth > max_depth || count > limit {
                continue;
            }
            count += 1;
            let Ok(p) = accessible(conn, &o).await else { continue };
            let (st, rn) = tokio::join!(p.get_state(), p.get_role_name());
            let Ok(st) = st else { continue };
            if depth > 0 && !st.contains(State::Showing) {
                continue; // hidden panel / closed menu: skip its subtree
            }
            let rn = rn.unwrap_or_default();
            let kind = match rn.as_str() {
                "push button" | "button" | "toggle button" if st.contains(State::Enabled) => Some(WKind::Button),
                "text" | "entry" | "section" | "paragraph" if st.contains(State::Editable) => Some(WKind::Text),
                _ => None,
            };
            if let Some(kind) = kind
                && let Some((x, y, w, h)) = extents(conn, &o).await
                && w >= 8
                && h >= 8
            {
                let name = clean(&p.name().await.unwrap_or_default());
                widgets.push(Widget { i: objs.len(), kind, name, rect: (x, y, w, h) });
                objs.push(o.clone());
            }
            if let Ok(kids) = children(&p).await {
                for k in kids.into_iter().rev() {
                    stack.push((k, depth + 1));
                }
            }
        }
        Ok((widgets, objs))
    }

    /// Read-only look at the real accessibility bus (lists apps, scans the
    /// widgets of one that is running; never presses or types anything).
    /// `cargo test --release a11y_read_only -- --ignored --nocapture`
    #[cfg(test)]
    #[test]
    #[ignore]
    fn a11y_read_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = AccessibilityConnection::new().await.expect("a11y bus");
            let conn = c.connection();
            let root = AccessibleProxy::builder(conn)
                .destination("org.a11y.atspi.Registry")
                .unwrap()
                .path("/org/a11y/atspi/accessible/root")
                .unwrap()
                .cache_properties(CacheProperties::No)
                .build()
                .await
                .unwrap();
            let dbus = zbus::fdo::DBusProxy::new(conn).await.unwrap();
            let apps = root.get_children().await.unwrap();
            println!("{} apps on the a11y bus", apps.len());
            let mut pids = Vec::new();
            for a in &apps {
                let Some(name) = a.name() else { continue };
                let pid = dbus.get_connection_unix_process_id(BusName::Unique(name.clone())).await.unwrap_or(0);
                let p = accessible(conn, a).await.unwrap();
                let n = p.name().await.unwrap_or_default();
                let kids = p.child_count().await.unwrap_or(-1);
                println!("  pid {pid:>8} {n:30} windows {kids}");
                if kids > 0 && pid > 0 {
                    pids.push((pid, n));
                }
            }
            for (pid, n) in pids.iter().take(3) {
                if let Ok(Some(app)) = find(conn, *pid as i64).await {
                    for win in children(&app).await.unwrap_or_default() {
                        let Ok(wp) = accessible(conn, &win).await else { continue };
                        let st = wp.get_state().await.map(|s| s.iter().map(|x| x.to_static_str()).collect::<Vec<_>>());
                        println!(
                            "  window {:?} role {:?} kids {:?} states {:?}",
                            wp.name().await,
                            wp.get_role_name().await,
                            wp.child_count().await,
                            st
                        );
                        // exercise Collection + Component even on a hidden window (counts only)
                        let found = chat_fields(conn, &win).await;
                        println!("    collection matches: {:?}", found.as_ref().map(|f| f.len()));
                        if let Some(f) = found {
                            let mut sizes = Vec::new();
                            for o in f.iter().take(5) {
                                sizes.push(extents(conn, o).await.map(|e| (e.2, e.3)));
                            }
                            println!("    their sizes: {sizes:?}");
                        }
                        println!("    window extents: {:?}", extents(conn, &win).await);
                    }
                }
                let t0 = Instant::now();
                let r = scan(conn, *pid as i64, false).await;
                match r {
                    Ok(Some((w, o))) => {
                        println!("scan {n} ({pid}): {} widgets, {} objects in {:?}", w.len(), o.len(), t0.elapsed());
                        for x in w.iter().take(12) {
                            println!("    {:?} {:?} {:?}", x.kind, x.name, x.rect);
                        }
                    }
                    Ok(None) => println!("scan {n}: not found"),
                    Err(e) => println!("scan {n}: error {e}"),
                }
                let t0 = Instant::now();
                match scan(conn, *pid as i64, true).await {
                    Ok(Some((w, _))) => println!("chat-scan {n}: {} text fields in {:?}", w.len(), t0.elapsed()),
                    other => println!("chat-scan {n}: {:?}", other.map(|o| o.is_some())),
                }
            }
        });
    }
}

// ---------------------------------------------------------------- notepad
/// The running notepad window process.
struct NotepadProc {
    child: Child,
    stdin: ChildStdin,
}

// ---------------------------------------------------------------- the bridge
/// What the figures are allowed to do with apps; the activities below call into this.
pub struct AppBridge {
    pub enabled: bool,
    pub freq: String,
    /// "whitelist" | "blacklist"
    pub mode: String,
    pub allow: Vec<String>,
    /// filled with the risky apps on first use
    pub block: Option<Vec<String>>,
    pub apps: Vec<AppInfo>,
    /// may they press buttons / type inside apps?
    pub ui: bool,
    /// ...including chat apps (drafts only)?
    pub chat: bool,
    pub busy: Option<FigId>,
    pub next_time: Instant,
    pub session: Option<Session>,
    /// debug/demo: next app to open, touching allowed
    pub force_next: Option<String>,
    next_sid: u64,
    notepad: Option<NotepadProc>,
    /// the user typed in the notepad: keep its text, never close it for them
    notepad_edited: Arc<AtomicBool>,
    /// its text when the user closed it (restored when it opens again)
    notepad_saved: Arc<Mutex<Option<String>>>,
    jobs: Option<tokio::sync::mpsc::UnboundedSender<Job>>,
    results_tx: mpsc::Sender<ScanResult>,
    results: Mutex<mpsc::Receiver<ScanResult>>,
}

// World (and so this) is shared read-only with the physics threads.
const _: () = {
    const fn ok<T: Send + Sync>() {}
    ok::<AppBridge>()
};

impl Default for AppBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl AppBridge {
    pub fn new() -> AppBridge {
        let (results_tx, rx) = mpsc::channel();
        let mut ab = AppBridge {
            enabled: false,
            freq: "Sometimes".into(),
            mode: "whitelist".into(),
            allow: DEFAULT_ALLOW.iter().map(|s| s.to_string()).collect(),
            block: None,
            apps: Vec::new(),
            ui: false,
            chat: false,
            busy: None,
            next_time: Instant::now(),
            session: None,
            force_next: None,
            next_sid: 1,
            notepad: None,
            notepad_edited: Arc::new(AtomicBool::new(false)),
            notepad_saved: Arc::new(Mutex::new(None)),
            jobs: None,
            results_tx,
            results: Mutex::new(rx),
        };
        ab.rescan();
        ab
    }

    /// Start the AT-SPI worker on this runtime. Until this is called, looking
    /// inside apps always fails (they still open, and the notepad works).
    pub fn set_runtime(&mut self, rt: tokio::runtime::Handle) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        rt.spawn(a11y::worker(rx, self.results_tx.clone()));
        self.jobs = Some(tx);
    }

    fn submit(&self, job: Job) {
        let job = match &self.jobs {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(e) => e.0,
            },
            None => job,
        };
        if let Job::Scan { sid, .. } = job {
            let _ = self.results_tx.send(ScanResult { sid, widgets: None }); // no AT-SPI: failed
        }
    }

    pub fn rescan(&mut self) {
        self.apps = scan_apps();
        if self.block.is_none() {
            self.block = Some(self.apps.iter().filter(|a| a.risky()).map(|a| a.id.clone()).collect());
        }
    }

    // --- settings ------------------------------------------------------------
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        if on {
            self.schedule(true); // show it off shortly after switching it on
        }
    }

    pub fn set_freq(&mut self, name: &str) -> bool {
        if FREQS.iter().any(|(n, _)| *n == name) {
            self.freq = name.into();
            self.schedule(false);
            true
        } else {
            false
        }
    }

    pub fn set_mode(&mut self, mode: &str) {
        self.mode = if mode == "blacklist" { "blacklist" } else { "whitelist" }.into();
    }

    /// The "apps" part of the `state` command.
    pub fn state_json(&self) -> Value {
        let list: Vec<Value> = self
            .apps
            .iter()
            .map(|a| json!({"id": a.id, "name": a.name, "icon": a.icon, "checked": self.is_checked(&a.id)}))
            .collect();
        json!({
            "enabled": self.enabled, "ui": self.ui, "chat": self.chat, "freq": self.freq,
            "freqs": FREQS.iter().map(|(n, _)| *n).collect::<Vec<_>>(), "mode": self.mode, "list": list,
        })
    }

    // --- which apps ------------------------------------------------------------
    pub fn candidates(&self) -> Vec<String> {
        if self.mode == "blacklist" {
            let blocked: HashSet<&String> = self.block.iter().flatten().collect();
            self.apps.iter().filter(|a| !blocked.contains(&a.id)).map(|a| a.id.clone()).collect()
        } else {
            let have: HashSet<&str> = self.apps.iter().map(|a| a.id.as_str()).collect();
            self.allow.iter().filter(|i| have.contains(i.as_str())).cloned().collect()
        }
    }

    fn has_candidates(&self) -> bool {
        if self.mode == "blacklist" {
            let blocked = self.block.as_deref().unwrap_or(&[]);
            self.apps.iter().any(|a| !blocked.contains(&a.id))
        } else {
            self.allow.iter().any(|i| self.apps.iter().any(|a| a.id == *i))
        }
    }

    pub fn is_checked(&self, app_id: &str) -> bool {
        let lst = if self.mode == "blacklist" { self.block.as_deref().unwrap_or(&[]) } else { &self.allow[..] };
        lst.iter().any(|i| i == app_id)
    }

    pub fn set_checked(&mut self, app_id: &str, on: bool) {
        let lst = if self.mode == "blacklist" { self.block.get_or_insert_with(Vec::new) } else { &mut self.allow };
        let pos = lst.iter().position(|i| i == app_id);
        match (on, pos) {
            (true, None) => lst.push(app_id.to_string()),
            (false, Some(i)) => {
                lst.remove(i);
            }
            _ => {}
        }
    }

    // --- scheduling ------------------------------------------------------------
    pub fn schedule(&mut self, soon: bool) {
        let (lo, hi) = if soon { (8.0, 15.0) } else { freq_range(&self.freq) };
        self.next_time = Instant::now() + Duration::from_secs_f32(uni(lo, hi));
    }

    pub fn ready(&self) -> bool {
        self.enabled && self.busy.is_none() && Instant::now() >= self.next_time && self.has_candidates()
    }

    pub fn claim(&mut self, fig: FigId) {
        self.busy = Some(fig);
    }

    pub fn release(&mut self, fig: FigId) {
        if self.busy == Some(fig) {
            self.busy = None;
            self.schedule(false);
        }
    }

    pub fn pick_app(&self) -> Option<String> {
        if let Some(f) = &self.force_next
            && !f.is_empty()
        {
            return Some(f.clone());
        }
        let c = self.candidates();
        if c.is_empty() {
            return None;
        }
        // Their own notepad is the fun one; favour it when it's allowed.
        if c.iter().any(|i| i == NOTEPAD) && chance(0.5) {
            return Some(NOTEPAD.into());
        }
        Some(pick(&c))
    }

    pub fn info(&self, app_id: &str) -> Option<&AppInfo> {
        self.apps.iter().find(|a| a.id == app_id)
    }

    // --- launching ---------------------------------------------------------------
    /// Open an app (or their notepad). Needs the world for the windows that
    /// already exist.
    pub fn launch(w: &mut World, app_id: &str) {
        #[cfg(test)]
        {
            // tests never start anything
            tests::LAUNCHED.lock().unwrap().push(app_id.to_string());
            if w.apps.force_next.as_deref() == Some(app_id) {
                w.apps.force_next = None;
            }
            return;
        }
        #[allow(unreachable_code)]
        let geo = &w.geo;
        let ab = &mut w.apps;
        if app_id == NOTEPAD {
            ab.open_notepad();
            return;
        }
        let force = ab.force_next.as_deref() == Some(app_id);
        if let Some(s) = ab.session.as_mut()
            && s.app_id == app_id
            && s.wid.as_ref().is_some_and(|wid| geo.contains_key(wid))
        {
            // still open from last time: use that one again
            s.force_ui = s.force_ui || force;
            s.state = SessState::Scanning;
            let job =
                Job::Scan { sid: s.sid, pid: s.pid.unwrap_or(0), chat: s.info.as_ref().is_some_and(|i| i.is_chat()) };
            ab.force_next = None;
            ab.submit(job);
            return;
        }
        let info = ab.info(app_id).cloned();
        let argv = info.as_ref().and_then(exec_argv);
        let pid = match argv.and_then(|a| detached(&a[0], &a[1..], true)) {
            Some(p) => p as i64,
            None => {
                detached("gtk-launch", &[app_id.to_string()], false);
                0
            }
        };
        if let Some(old) = ab.session.take() {
            ab.submit(Job::Forget { sid: old.sid });
        }
        let sid = ab.next_sid;
        ab.next_sid += 1;
        ab.session = Some(Session {
            sid,
            app_id: app_id.to_string(),
            info,
            known: geo.keys().cloned().collect(),
            t0: Instant::now(),
            wid: None,
            pid: None,
            launch_pid: pid,
            state: SessState::Waiting,
            widgets: Vec::new(),
            force_ui: force,
        });
        if force {
            ab.force_next = None;
        }
    }

    pub fn session_by(&self, sid: Option<u64>) -> Option<&Session> {
        self.session.as_ref().filter(|s| Some(s.sid) == sid)
    }

    // --- looking inside the app the figure opened -----------------------------------
    /// Called every frame (main thread, before `World::step`): spot the launched
    /// app's window, collect scan results, notice the notepad closing.
    pub fn poll(w: &mut World) {
        let (order, pids, tags) = (&w.order, &w.pids, &w.tags);
        let ab = &mut w.apps;
        ab.poll_notepad();
        let untagged = |wid: &String| tags.get(wid).is_none_or(|c| c.is_empty());
        let pid_of = |wid: &String| pids.get(wid).copied().filter(|p| *p != 0);
        let may = ab.session.as_ref().is_some_and(|s| ab.may_touch(s));
        let chat_on = ab.chat;
        let mut job = None;
        if let Some(s) = ab.session.as_mut()
            && s.state == SessState::Waiting
        {
            let age = s.t0.elapsed().as_secs_f32();
            if age > 10.0 {
                s.state = SessState::Failed;
            } else if age > 2.5 && chat_on && s.info.as_ref().is_some_and(|i| i.is_chat()) && may {
                // Chat apps are usually already open: "opening" one just focuses
                // it. With chat allowed, use the user's existing window of it.
                let info = s.info.clone().unwrap();
                for wid in order.iter().rev() {
                    if let Some(pid) = pid_of(wid)
                        && untagged(wid)
                        && belongs_to(pid, &info)
                    {
                        s.wid = Some(wid.clone());
                        s.pid = Some(pid);
                        s.state = SessState::Scanning;
                        job = Some(Job::Scan { sid: s.sid, pid, chat: true });
                        break;
                    }
                }
            }
            if s.state == SessState::Waiting && age <= 10.0 {
                for wid in order {
                    let Some(pid) = pid_of(wid) else { continue };
                    if s.known.contains(wid) || !untagged(wid) {
                        continue;
                    }
                    s.known.insert(wid.clone());
                    if !(s.launch_pid != 0 && descends_from(pid, s.launch_pid)) {
                        continue; // someone else's new window: never touch it
                    }
                    s.wid = Some(wid.clone());
                    s.pid = Some(pid);
                    s.state = SessState::Scanning;
                    job = Some(Job::Scan { sid: s.sid, pid, chat: s.info.as_ref().is_some_and(|i| i.is_chat()) });
                    break;
                }
            }
        }
        if let Some(j) = job {
            ab.submit(j);
        }
        let results: Vec<ScanResult> = ab.results.lock().unwrap().try_iter().collect();
        for r in results {
            if let Some(s) = ab.session.as_mut().filter(|s| s.sid == r.sid) {
                s.state = if r.widgets.as_ref().is_some_and(|w| !w.is_empty()) {
                    SessState::Ready
                } else {
                    SessState::Failed
                };
                s.widgets = r.widgets.unwrap_or_default();
            }
        }
    }

    pub fn may_touch(&self, s: &Session) -> bool {
        let Some(info) = &s.info else { return false };
        if !(self.ui || s.force_ui) {
            return false;
        }
        if info.is_chat() {
            return self.chat;
        }
        !info.has_cat(&NO_TOUCH)
    }

    /// A few things to do in the app: a sum on a calculator, otherwise type
    /// into a text box and press a couple of harmless buttons.
    pub fn plan(&self, s: &Session) -> Vec<Step> {
        if !self.may_touch(s) {
            return Vec::new();
        }
        plan_widgets(&s.widgets, s.info.as_ref().is_some_and(|i| i.is_chat()))
    }

    /// Make the widgets in the plan standable for the figure.
    pub fn show_widgets(w: &mut World, sid: u64, steps: &[Step]) {
        let Some(wid) = w.apps.session_by(Some(sid)).and_then(|s| s.wid.clone()) else { return };
        let mut extra = HashMap::new();
        for st in steps {
            let wd = st.widget();
            let (x, y, ww, _h) = wd.rect;
            extra.insert(format!("ui{}", wd.i), (wid.clone(), x as f32, y as f32, ww as f32));
        }
        w.set_extra(extra);
    }

    pub fn hide_widgets(w: &mut World) {
        w.set_extra(HashMap::new());
    }

    pub fn press(&self, sid: u64, widget: &Widget) {
        let Some(s) = self.session_by(Some(sid)) else { return };
        if self.may_touch(s) && !s.info.as_ref().is_some_and(|i| i.is_chat()) && !DANGER.is_match(&widget.name) {
            self.submit(Job::Press { sid, i: widget.i });
        }
    }

    pub fn type_into(&self, sid: u64, widget: &Widget, text: &str) {
        let Some(s) = self.session_by(Some(sid)) else { return };
        if self.may_touch(s) {
            self.submit(Job::Type { sid, i: widget.i, text: text.replace('\n', " ") });
        }
    }

    // --- the notepad ------------------------------------------------------------------
    fn open_notepad(&mut self) {
        if self.notepad.is_some() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let path = exe.with_file_name(NOTEPAD_BIN);
        let spawned = Command::new(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                eprintln!("stickmen-rs: can't start {}: {e}", path.display());
                return;
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };
        let (edited, saved) = (self.notepad_edited.clone(), self.notepad_saved.clone());
        std::thread::Builder::new()
            .name("stickmen-notepad".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if line == "edited" {
                        edited.store(true, Ordering::Relaxed);
                    } else if let Some(j) = line.strip_prefix("text ")
                        && let Ok(t) = serde_json::from_str::<String>(j)
                    {
                        *saved.lock().unwrap() = Some(t);
                    }
                }
            })
            .ok();
        self.notepad = Some(NotepadProc { child, stdin });
        // A page the user wrote on is kept (the Python window was only hidden);
        // otherwise it starts blank.
        if self.notepad_edited.load(Ordering::Relaxed) {
            let saved = self.notepad_saved.lock().unwrap().take();
            if let Some(t) = saved {
                self.notepad_send(&format!("#load {}", serde_json::to_string(&t).unwrap()));
            }
        }
    }

    fn notepad_send(&mut self, line: &str) {
        let Some(np) = self.notepad.as_mut() else { return };
        let r = writeln!(np.stdin, "{line}").and_then(|_| np.stdin.flush());
        if r.is_err() {
            self.drop_notepad();
        }
    }

    fn drop_notepad(&mut self) {
        if let Some(NotepadProc { mut child, stdin }) = self.notepad.take() {
            drop(stdin); // it exits when its input closes
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn poll_notepad(&mut self) {
        if let Some(np) = self.notepad.as_mut()
            && !matches!(np.child.try_wait(), Ok(None))
        {
            self.notepad = None; // closed by the user (or crashed)
        }
    }

    pub fn notepad_open(&self) -> bool {
        self.notepad.is_some()
    }

    /// KWin's id for the notepad window, once the feed has reported it.
    pub fn notepad_window(w: &World) -> Option<String> {
        if w.apps.notepad_open() { w.tagged(NOTEPAD_TITLE) } else { None }
    }

    /// Type one character ('\u{8}' deletes the last one).
    pub fn type_char(&mut self, ch: char) {
        if self.notepad_open() {
            let s = serde_json::to_string(&ch.to_string()).unwrap();
            self.notepad_send(&format!("#type {s}"));
        }
    }

    pub fn can_close_notepad(&self) -> bool {
        self.notepad_open() && !self.notepad_edited.load(Ordering::Relaxed)
    }

    pub fn close_notepad(&mut self) {
        if self.can_close_notepad() {
            self.notepad_send("#quit");
            self.drop_notepad();
        }
    }

    /// We're quitting: the notepad goes too (like the Python in-process window).
    /// Launched apps stay open.
    pub fn shutdown(&mut self) {
        self.notepad_send("#quit");
        self.drop_notepad();
        self.jobs = None; // ends the AT-SPI worker
    }

    pub fn message(w: &World) -> String {
        pick(&LINES).replace("{windows}", &w.order.len().to_string()).replace("{time}", &hhmm())
    }
}

/// The plan for a list of widgets (see `AppBridge::plan`).
pub fn plan_widgets(widgets: &[Widget], is_chat: bool) -> Vec<Step> {
    if is_chat {
        // Only a draft in the message box: no buttons, no Enter.
        let boxes: Vec<&Widget> = widgets.iter().filter(|x| x.kind == WKind::Text && x.rect.2 >= 80).collect();
        if boxes.is_empty() {
            return Vec::new();
        }
        let msg = boxes.iter().find(|x| x.name.to_lowercase().contains("message"));
        // the lowest box is the composer (first one on ties, like Python's max)
        let lowest = boxes.iter().fold(boxes[0], |a, b| if b.rect.1 > a.rect.1 { b } else { a });
        let bx = msg.copied().unwrap_or(lowest);
        let drafts: Vec<&str> = LINES[..15].iter().copied().filter(|l| !l.contains('\n')).collect();
        return vec![Step::Type(bx.clone(), pick(&drafts).to_string())];
    }
    let buttons: Vec<&Widget> =
        widgets.iter().filter(|x| x.kind == WKind::Button && !x.name.is_empty() && !DANGER.is_match(&x.name)).collect();
    let texts: Vec<&Widget> = widgets.iter().filter(|x| x.kind == WKind::Text && x.rect.2 >= 40).collect();
    let mut named: HashMap<String, &Widget> = HashMap::new();
    for b in &buttons {
        named.insert(b.name.to_lowercase(), b); // later ones win, like the Python dict
    }
    const WORDS: [&str; 10] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let digits: Vec<&Widget> = WORDS
        .iter()
        .enumerate()
        .filter_map(|(n, word)| named.get(&n.to_string()).or_else(|| named.get(*word)).copied())
        .collect();
    let first = |keys: &[&str]| keys.iter().find_map(|k| named.get(*k).copied());
    let plus = first(&["+", "plus", "add"]);
    let equals = first(&["=", "equals", "equal", "result"]);
    let clear = first(&["all clear", "ac", "clear all", "c"]);
    if let (true, Some(plus), Some(equals)) = (digits.len() >= 4, plus, equals) {
        let mut idx: Vec<usize> = (0..digits.len()).collect();
        shuffle(&mut idx);
        let (a, b) = (digits[idx[0]], digits[idx[1]]);
        let mut steps = Vec::new();
        if let Some(c) = clear {
            steps.push(Step::Press(c.clone()));
        }
        steps.push(Step::Press(a.clone()));
        if chance(0.4) {
            steps.push(Step::Press(pick(&digits).clone()));
        }
        steps.extend([Step::Press(plus.clone()), Step::Press(b.clone()), Step::Press(equals.clone())]);
        return steps;
    }
    let mut steps = Vec::new();
    if !texts.is_empty() && chance(0.7) {
        steps.push(Step::Type(pick(&texts).clone(), pick(&LINES[..15]).to_string()));
    }
    if !buttons.is_empty() {
        let n = buttons.len().min(randint(1, 3) as usize);
        let mut idx: Vec<usize> = (0..buttons.len()).collect();
        shuffle(&mut idx);
        for &i in &idx[..n] {
            steps.push(Step::Press(buttons[i].clone()));
        }
    }
    steps
}

/// Local time as HH:MM.
fn hhmm() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return "now".into();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

// ---------------------------------------------------------------- commands
/// Make one figure open an app right now (the settings "Try it now" button).
/// Called outside the frame step (all figures are in the world).
pub fn try_apps(w: &mut World) -> bool {
    if w.apps.busy.is_some() {
        return false;
    }
    let mut figs: Vec<(bool, FigId)> =
        w.figs().filter(|f| f.mode == GROUND && f.act_name != "knocked").map(|f| (f.plat != "floor", f.id)).collect();
    figs.sort_by_key(|c| c.0); // stable: floor ones first
    let Some(&(_, id)) = figs.first() else { return false };
    if let Some(f) = w.fig_mut(id) {
        f.ovr_t = 0.0;
        f.start(boxed(a_open_app(true)), "app");
    }
    w.run_cleanups();
    true
}

/// Debug: open + use one app now (`try-app <desktop-id>`).
pub fn try_app(w: &mut World, app_id: &str) -> bool {
    w.apps.force_next = Some(app_id.trim().to_string());
    try_apps(w)
}

// ---------------------------------------------------------------- activities
/// For think(): the "app" choice, when standing on the floor and it's time.
pub fn options(_f: &mut Figure, w: &mut World, p: &world::Plat, opts: &mut Vec<behave::Opt>) {
    if p.pid == "floor" && w.apps.ready() {
        behave::add(opts, 8.0, "app", boxed(a_open_app(false)));
    }
}

/// The widest platform (the first one on ties).
fn widest(segs: &[Plat]) -> Option<&Plat> {
    let mut best: Option<&Plat> = None;
    for s in segs {
        if best.is_none_or(|b| s.width() > b.width()) {
            best = Some(s);
        }
    }
    best
}

/// Tuck while still going up.
async fn rise() {
    loop {
        {
            let f = fig();
            if !(f.mode == AIR && f.vy < 0.0) {
                break;
            }
            f.target = P::tuck();
        }
        frame().await;
    }
}

/// The ground-pound pose until landing; `hit` runs once, just before touching
/// `ground_y` (None: the floor, wherever it is that frame). Returns whether it ran.
async fn pound(ground_y: Option<f32>, hit: impl FnOnce(&mut Figure, &mut World) + Send) -> bool {
    let mut hit = Some(hit);
    loop {
        {
            let (f, w) = cx();
            if f.mode != AIR {
                break;
            }
            f.target = P::ground_pound();
            f.k = 30.0;
            let gy = ground_y.unwrap_or(w.floor.y);
            if f.bottom + f.vy * f.dt * 1.5 >= gy
                && let Some(h) = hit.take()
            {
                h(f, w);
            }
        }
        frame().await;
    }
    hit.is_none()
}

/// Run to the start button, stomp it, and an app opens. If it's their
/// notepad, go and type in it. force=true is the "Try it now" button.
pub async fn a_open_app(force: bool) {
    let (me, app_id) = {
        let (f, w) = cx();
        let ab = &mut w.apps;
        if ab.busy.is_some() || !(force || ab.ready()) {
            return;
        }
        let Some(app_id) = ab.pick_app().or_else(|| force.then(|| NOTEPAD.to_string())) else { return };
        ab.claim(f.id);
        f.say("!", 0.6);
        (f.id, app_id)
    };
    let _release = act::OnDrop::new(move |w: &mut World| w.apps.release(me));
    // get down to the floor, hopping window to window if they're stacked
    for _ in 0..4 {
        let down = {
            let (f, w) = cx();
            (f.mode == GROUND && f.plat != "floor").then_some((f.x, w.floor.y))
        };
        let Some((x, y)) = down else { break };
        behave::a_jump_to(x, y).await;
        frame().await;
    }
    let tx = {
        let (f, w) = cx();
        w.floor.x0 + 0.7 * f.h
    };
    behave::a_walk(tx, true, 12.0).await;
    {
        let f = fig();
        if f.mode != GROUND || f.plat != "floor" {
            return;
        }
    }
    hold_k(0.15, |_| P::crouch(1.0), 26.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let h = f.h;
        f.launch(0.0, -(2.0 * g() * 2.2 * h).sqrt(), false);
    }
    rise().await;
    {
        let f = fig();
        if f.mode != AIR {
            return;
        }
        f.vy = f.vy.max(1900.0);
    }
    let id = app_id.clone();
    let fired = pound(None, move |f: &mut Figure, w: &mut World| {
        w.effect(EffKind::Impact, f.x, w.floor.y + 0.22 * f.h, 1.1);
        AppBridge::launch(w, &id);
    })
    .await;
    if !fired {
        return;
    }
    let use_ui = {
        let ab = &act::world().apps;
        ab.ui || ab.session.as_ref().is_some_and(|s| s.force_ui)
    };
    if app_id == NOTEPAD {
        go_type().await;
    } else if use_ui {
        use_app().await;
    } else {
        hold_k(1.0, P::victory, 14.0).await;
    }
}

/// Get onto the notepad's title bar and type a line into it.
pub async fn go_type() {
    let mut wid: Option<String> = None;
    let mut t = 0.0;
    while wid.is_none() && t < 4.0 {
        {
            let (f, w) = cx();
            wid = AppBridge::notepad_window(w);
            f.target = P::stand0(f.t);
        }
        frame().await;
        t += fig().dt;
    }
    let Some(wid) = wid else { return };
    for _ in 0..4 {
        // get onto its title bar
        let tgt = {
            let (f, w) = cx();
            if f.mode == GROUND && f.plat == wid {
                break;
            }
            if f.mode != GROUND {
                return;
            }
            let segs = w.plats_of(&wid);
            widest(&segs).map(|seg| {
                let h = f.h;
                let (lo, hi) = (seg.x0 + 0.4 * h, seg.x1 - 0.4 * h);
                let tx = if hi > lo { clamp(f.x, lo, hi) } else { (seg.x0 + seg.x1) / 2.0 };
                (tx, seg.y)
            })
        };
        let Some((tx, ty)) = tgt else {
            hold_k(1.0, P::shrug, 12.0).await;
            return;
        };
        behave::a_jump_to(tx, ty).await;
        frame().await;
    }
    let tx = {
        let (f, w) = cx();
        if !(f.mode == GROUND && f.plat == wid) {
            return;
        }
        let Some(p) = w.find_plat(&wid, f.x, f.h) else { return };
        let h = f.h;
        clamp(p.x0 + 0.35 * p.width(), p.x0 + 0.5 * h, p.x1 - 0.5 * h)
    };
    behave::a_walk(tx, false, 12.0).await;
    let msg = AppBridge::message(act::world());
    for ch in msg.chars() {
        {
            let (f, w) = cx();
            if f.mode != GROUND || f.plat != wid || AppBridge::notepad_window(w).as_deref() != Some(wid.as_str()) {
                return;
            }
        }
        if ch.is_alphabetic() && chance(0.04) {
            // typo, notice, fix
            let typo = pick(&"qwertyuiopasdfghjklzxcvbnm".chars().collect::<Vec<_>>());
            act::world().apps.type_char(typo);
            hold_k(uni(0.25, 0.5), P::kneel_type, 30.0).await;
            act::world().apps.type_char('\u{8}');
            hold_k(0.12, P::kneel_type, 30.0).await;
        }
        act::world().apps.type_char(ch);
        let mut pause = uni(0.05, 0.13);
        if " .,\n".contains(ch) && chance(0.4) {
            pause += uni(0.1, 0.35);
        }
        hold_k(pause, P::kneel_type, 30.0).await;
    }
    act::world().apps.type_char('\n');
    hold_k(1.2, P::read_back, 10.0).await;
    if chance(0.5) && act::world().apps.can_close_notepad() {
        stomp_close(wid).await;
    }
}

/// Look inside the app that just opened (its buttons and text boxes, via
/// accessibility), then go stand on them: stomp buttons, type into boxes.
pub async fn use_app() {
    let sid = act::world().apps.session.as_ref().map(|s| s.sid);
    let mut t = 0.0;
    loop {
        {
            let (f, w) = cx();
            let Some(s) = w.apps.session_by(sid) else { break };
            if !matches!(s.state, SessState::Waiting | SessState::Scanning) || t >= 12.0 {
                break;
            }
            f.target = P::curious(f.t);
            if let Some(&(gx, gy, gw, gh)) = s.wid.as_ref().and_then(|wid| w.geo.get(wid)) {
                f.look = Some((gx + gw / 2.0, gy + gh / 2.0));
                f.facing = sgn(gx + gw / 2.0 - f.x);
            }
        }
        frame().await;
        t += fig().dt;
    }
    let steps = {
        let ab = &act::world().apps;
        match ab.session_by(sid) {
            Some(s) if s.state == SessState::Ready => ab.plan(s),
            _ => Vec::new(),
        }
    };
    let (Some(sid), false) = (sid, steps.is_empty()) else {
        fig().say("?", 1.0);
        hold_k(1.2, P::shrug, 12.0).await;
        return;
    };
    AppBridge::show_widgets(act::world(), sid, &steps);
    let mut hide = act::OnDrop::new(|w: &mut World| AppBridge::hide_widgets(w));
    for step in &steps {
        let wd = step.widget().clone();
        let pid = format!("ui{}", wd.i);
        for _ in 0..3 {
            let tgt = {
                let (f, w) = cx();
                if f.mode != GROUND || f.plat == pid {
                    break;
                }
                let segs = w.plats_of(&pid);
                let Some(seg) = widest(&segs) else { break };
                ((seg.x0 + seg.x1) / 2.0, seg.y)
            };
            behave::a_jump_to(tgt.0, tgt.1).await;
            frame().await;
        }
        {
            let f = fig();
            if f.mode != GROUND {
                return;
            }
            if f.plat != pid {
                continue; // couldn't get there (covered?): skip it
            }
        }
        match step {
            Step::Press(_) => {
                stomp(move |f: &mut Figure, w: &mut World| {
                    w.apps.press(sid, &wd);
                    w.effect(EffKind::Impact, f.x, f.gy + 8.0, 0.55);
                })
                .await;
                hold(0.2, P::stand0).await;
            }
            Step::Type(_, text) => {
                for ch in text.chars() {
                    {
                        let (f, w) = cx();
                        if f.mode != GROUND || f.plat != pid {
                            break;
                        }
                        w.apps.type_into(sid, &wd, &ch.to_string());
                    }
                    hold_k(uni(0.05, 0.13), P::kneel_type, 30.0).await;
                }
            }
        }
    }
    if fig().mode == GROUND {
        hold_k(0.9, P::victory, 14.0).await;
    }
    hide.cancel();
    AppBridge::hide_widgets(act::world());
    let down = {
        let (f, w) = cx();
        (f.mode == GROUND && f.plat != "floor").then_some((f.x, w.floor.y))
    };
    if let Some((x, y)) = down {
        behave::a_jump_to(x, y).await;
    }
}

/// Small hop and a ground-pound on whatever we're standing on.
pub async fn stomp(on_impact: impl FnOnce(&mut Figure, &mut World) + Send) {
    hold_k(0.1, |_| P::crouch(0.8), 26.0).await;
    let ground = {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let (g, h) = (f.gy, f.h);
        f.launch(0.0, -(2.0 * crate::figure::g() * 0.9 * h).sqrt(), false);
        g
    };
    rise().await;
    pound(Some(ground), on_impact).await;
}

/// Walk to the window's close button and stomp on it.
pub async fn stomp_close(wid: String) {
    let (g, bx, tx) = {
        let (f, w) = cx();
        let g = w.geo.get(&wid).copied();
        let p = w.find_plat(&wid, f.x, f.h);
        let (Some(g), Some(p)) = (g, p) else { return };
        if !p.rreal {
            return;
        }
        let bx = g.0 + g.2 - 16.0;
        (g, bx, bx.min(p.x1 - 0.1 * f.h))
    };
    behave::a_walk(tx, false, 12.0).await;
    {
        let f = fig();
        if f.mode != GROUND || f.plat != wid {
            return;
        }
        f.facing = 1.0;
    }
    hold(0.4, P::look_down).await;
    hold_k(0.12, |_| P::crouch(0.8), 26.0).await;
    {
        let f = fig();
        if f.mode != GROUND {
            return;
        }
        let h = f.h;
        f.launch(0.0, -(2.0 * crate::figure::g() * 1.2 * h).sqrt(), false);
    }
    rise().await;
    pound(Some(g.1), move |_f: &mut Figure, w: &mut World| {
        w.effect(EffKind::Impact, bx, g.1 + 14.0, 0.8);
        w.apps.close_notepad();
    })
    .await;
}

// ---------------------------------------------------------------- tests
#[cfg(test)]
mod tests {
    use super::*;

    pub static LAUNCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The whole activity in a headless world (launching is a no-op in tests).
    #[test]
    fn open_app_activity() {
        let mut w = World::new((0.0, 0.0, 1920.0, 1080.0), 72.0);
        let feed = json!({"a": [0, 0, 1920, 1040], "w": [["A", 300, 300, 900, 600], ["B", 1000, 500, 700, 400]], "c": [900, 500]});
        w.apply_feed(&feed, 0.0);
        let id = w.add_figure("#ff8a1f", "Orange", Some(1500.0));
        let (dt, mut t) = (1.0 / 60.0, 0.0f64);
        for _ in 0..120 {
            t += dt as f64;
            AppBridge::poll(&mut w);
            w.step(dt, t);
        }
        w.apps.enabled = true;
        w.apps.allow = vec![NOTEPAD.into(), "org.kde.kcalc".into()];
        for (app, secs) in [(NOTEPAD, 12.0), ("org.kde.kcalc", 12.0)] {
            // figures in the air can't be sent off; wait until ours has landed
            for _ in 0..600 {
                if w.fig(id).map(|f| f.mode == GROUND && f.act_name != "knocked").unwrap_or(false) {
                    break;
                }
                t += dt as f64;
                AppBridge::poll(&mut w);
                w.step(dt, t);
            }
            w.apps.force_next = Some(app.into());
            assert!(try_apps(&mut w));
            assert_eq!(w.fig(id).unwrap().act_name, "app");
            let mut min_x = f32::MAX;
            let mut seen_busy = false;
            for _ in 0..(secs * 60.0) as usize {
                t += dt as f64;
                AppBridge::poll(&mut w);
                w.step(dt, t);
                let f = w.fig(id).unwrap();
                min_x = min_x.min(f.x);
                seen_busy |= w.apps.busy == Some(id);
                if f.act_name != "app" {
                    break;
                }
            }
            let f = w.fig(id).unwrap();
            println!(
                "{app}: ran to x={min_x:.0} (floor x0 {}), now {:?}, busy {:?}",
                w.floor.x0, f.act_name, w.apps.busy
            );
            assert!(seen_busy);
            assert!(min_x < w.floor.x0 + 1.5 * w.h);
            assert_ne!(f.act_name, "app");
            assert_eq!(w.apps.busy, None, "released");
            assert!(w.apps.next_time > Instant::now(), "rescheduled");
            assert_eq!(LAUNCHED.lock().unwrap().last().map(|s| s.as_str()), Some(app));
        }
    }

    fn btn(i: usize, name: &str) -> Widget {
        Widget { i, kind: WKind::Button, name: name.into(), rect: (10 * i as i32, 100, 40, 30) }
    }

    fn names(steps: &[Step]) -> Vec<String> {
        steps
            .iter()
            .map(|s| match s {
                Step::Press(w) => w.name.clone(),
                Step::Type(w, t) => format!("type[{}]:{t:?}", w.name),
            })
            .collect()
    }

    #[test]
    fn scan_real_system() {
        let apps = scan_apps();
        assert_eq!(apps[0].id, NOTEPAD);
        let risky = apps.iter().filter(|a| a.risky()).count();
        let chat = apps.iter().filter(|a| a.is_chat()).count();
        println!("dirs: {:?}", data_dirs());
        println!("{} apps (incl. notepad), {} risky, {} chat", apps.len(), risky, chat);
        for a in apps.iter().take(8) {
            println!("  {:40} {:30} argv={:?}", a.id, a.name, exec_argv(a));
        }
        for id in ["org.kde.kcalc", "org.kde.dolphin", "org.kde.konsole", "org.kde.systemsettings"] {
            if let Some(a) = apps.iter().find(|a| a.id == id) {
                println!("  {id}: risky={} chat={} cats={:?}", a.risky(), a.is_chat(), a.categories);
            }
        }
        let flat: Vec<&str> = apps.iter().filter(|a| a.exec.contains("flatpak")).map(|a| a.id.as_str()).collect();
        println!("  flatpak apps: {} {:?}", flat.len(), &flat[..flat.len().min(5)]);
        for a in &apps[1..] {
            assert!(!NEVER.is_match(&a.exec), "{}", a.exec);
        }
        let ids: HashSet<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), apps.len(), "duplicate ids");
    }

    #[test]
    fn scan_fixture() {
        let dir = std::env::temp_dir().join(format!("stickmen-apps-test-{}", std::process::id()));
        let a = dir.join("a/applications");
        let b = dir.join("b/applications/kde");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let w = |p: PathBuf, s: &str| std::fs::write(p, s).unwrap();
        w(
            a.join("x.desktop"),
            "[Desktop Entry]\nType=Application\nName=Zed\nName[de]=Zett\nExec=zed %U\nCategories=Utility;TextEditor;\n",
        );
        w(a.join("hidden.desktop"), "[Desktop Entry]\nType=Application\nName=H\nExec=h\nNoDisplay=true\n");
        w(a.join("gnome.desktop"), "[Desktop Entry]\nType=Application\nName=G\nExec=g\nOnlyShowIn=GNOME;\n");
        w(a.join("off.desktop"), "[Desktop Entry]\nType=Application\nName=Off\nExec=systemctl poweroff\n");
        w(a.join("link.desktop"), "[Desktop Entry]\nType=Link\nName=L\nURL=x\n");
        w(dir.join("b/applications/x.desktop"), "[Desktop Entry]\nType=Application\nName=Shadowed\nExec=x\n");
        w(
            b.join("calc.desktop"),
            "[Desktop Entry]\nType=Application\nName=alpha calc\nExec=kcalc\n[Desktop Action new]\nName=Other\n",
        );
        w(
            dir.join("b/applications/chat.desktop"),
            "[Desktop Entry]\nType=Application\nName=Vesktop\nExec=flatpak run --branch=stable dev.vencord.Vesktop @@u %U @@\nCategories=Network;\n",
        );
        let apps = scan_apps_in(&[dir.join("a"), dir.join("b")]);
        let ids: Vec<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["notepad", "kde-calc", "chat", "x"]);
        assert_eq!(apps[3].name, "Zed");
        assert_eq!(exec_argv(&apps[3]).unwrap(), vec!["zed"]);
        assert!(apps[2].is_chat());
        assert_eq!(
            exec_argv(&apps[2]).unwrap(),
            vec!["flatpak", "run", "--branch=stable", "dev.vencord.Vesktop", "@@u", "@@"]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn shlex_and_argv() {
        assert_eq!(
            shlex_split(r#"a "b c" 'd e' f\ g "h\"i" "j\k" ''"#).unwrap(),
            vec!["a", "b c", "d e", "f g", "h\"i", "j\\k", ""]
        );
        assert!(shlex_split("a 'b").is_none());
        assert!(shlex_split("a \\").is_none());
        let mut i = notepad_info();
        i.name = "My App".into();
        i.exec = "/usr/bin/foo --name %c -x %% %f %U --icon %i".into();
        assert_eq!(exec_argv(&i).unwrap(), vec!["/usr/bin/foo", "--name", "My App", "-x", "%", "--icon"]);
        i.exec = "%U".into();
        assert!(exec_argv(&i).is_none());
        assert!(exec_argv(&notepad_info()).is_none());
    }

    #[test]
    fn filters() {
        for s in [
            "systemctl suspend",
            "qdbus org.kde.ksmserver /KSMServer logout",
            "sudo foo",
            "rm -rf x",
            "mkfs.ext4 /dev/x",
            "sh -c 'su'",
        ] {
            assert!(NEVER.is_match(s), "{s}");
        }
        for s in ["kcalc", "dolphin %u", "firefox %u", "rmdir", "subl", "ddd", "flatpak run org.kde.kdenlive"] {
            assert!(!NEVER.is_match(s), "{s}");
        }
        for s in ["Delete", "Send message", "OK", "Yes", "Log out", "Sign in", "Open", "Settings…", "Save As", "Run"]
        {
            assert!(DANGER.is_match(s), "{s}");
        }
        for s in ["7", "+", "=", "AC", "C", "Bold", "Zoom In", "Back", "Clear"] {
            assert!(!DANGER.is_match(s), "{s}");
        }
        assert!(CHAT_NAMES.is_match("com.discordapp.Discord Discord"));
        assert_eq!(clean("<b>Hi</b> there "), "Hi there");
    }

    #[test]
    fn kcalc_plan() {
        let mut ws = Vec::new();
        for n in ["MC", "MR", "M+", "MS", "AC", "C", "÷", "×", "−", "+", "=", ".", "±", "%"] {
            ws.push(btn(ws.len(), n));
        }
        for d in 0..10 {
            ws.push(btn(ws.len(), &d.to_string()));
        }
        ws.push(Widget { i: ws.len(), kind: WKind::Text, name: "".into(), rect: (0, 0, 300, 40) });
        let mut found = None;
        for _ in 0..20000 {
            let p = names(&plan_widgets(&ws, false));
            if p == ["AC", "5", "+", "3", "="] {
                found = Some(p);
                break;
            }
            assert_eq!(p[0], "AC");
            assert_eq!(p[p.len() - 3], "+");
            assert_eq!(p[p.len() - 1], "=");
        }
        println!("KCalc plan for 5+3: {:?}", found.expect("never planned 5+3"));
        // number words / "All clear"
        let mut ws2 = Vec::new();
        for n in ["All clear", "Plus", "Equals"] {
            ws2.push(btn(ws2.len(), n));
        }
        for n in ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"] {
            ws2.push(btn(ws2.len(), n));
        }
        let p = names(&plan_widgets(&ws2, false));
        println!("number-word plan: {p:?}");
        assert_eq!(p[0], "All clear");
        assert_eq!(p[p.len() - 1], "Equals");
        // not a calculator: maybe type, then 1-3 harmless buttons
        let ws3 = vec![
            btn(0, "Bold"),
            btn(1, "Delete"),
            btn(2, "Italic"),
            btn(3, ""),
            Widget { i: 4, kind: WKind::Text, name: "doc".into(), rect: (0, 0, 300, 200) },
        ];
        for _ in 0..200 {
            let p = plan_widgets(&ws3, false);
            for s in &p {
                if let Step::Press(w) = s {
                    assert!(w.name == "Bold" || w.name == "Italic", "{}", w.name);
                }
            }
        }
        println!("editor plan: {:?}", names(&plan_widgets(&ws3, false)));
        // chat: one draft, into the message box, no newline, no buttons
        let ws4 = vec![
            btn(0, "Emoji"),
            Widget { i: 1, kind: WKind::Text, name: "Search".into(), rect: (0, 0, 200, 30) },
            Widget { i: 2, kind: WKind::Text, name: "Message #general".into(), rect: (0, 500, 600, 40) },
        ];
        let p = plan_widgets(&ws4, true);
        assert_eq!(p.len(), 1);
        match &p[0] {
            Step::Type(w, t) => {
                assert_eq!(w.i, 2);
                assert!(!t.contains('\n'));
            }
            _ => panic!(),
        }
        println!("chat plan: {:?}", names(&p));
    }

    #[test]
    fn proc_ancestry() {
        let me = std::process::id() as i64;
        let parent = ppid(me).unwrap();
        assert!(descends_from(me, me));
        assert!(descends_from(me, parent));
        assert!(!descends_from(parent, me));
        assert!(!descends_from(1, me));
        let cmds = ancestors_cmdlines(me, 12);
        println!("ancestors of the test: {}", cmds.len());
        for c in &cmds {
            println!("  {}", &c[..c.len().min(100)]);
        }
        let exe = std::env::current_exe().unwrap();
        let mut info = notepad_info();
        info.exec = format!("{} --x %U", exe.display());
        assert!(belongs_to(me, &info));
        info.exec = "flatpak run --branch=stable --command=foo com.example.NotRunningHere @@u %U @@".into();
        assert!(!belongs_to(me, &info));
        info.exec = "definitely-not-a-program-name".into();
        assert!(!belongs_to(me, &info));
    }

    #[test]
    fn bridge_lists() {
        let mut ab = AppBridge::new();
        assert!(!ab.ready()); // disabled
        ab.enabled = true;
        assert!(ab.is_checked(NOTEPAD));
        assert!(ab.candidates().contains(&NOTEPAD.to_string()));
        ab.set_checked(NOTEPAD, false);
        assert!(!ab.is_checked(NOTEPAD));
        ab.set_checked(NOTEPAD, true);
        ab.set_mode("blacklist");
        let risky = ab.block.clone().unwrap();
        println!("blacklist pre-checks {} risky apps", risky.len());
        assert!(!ab.candidates().iter().any(|c| risky.contains(c)));
        assert_eq!(ab.candidates().len(), ab.apps.len() - risky.len());
        ab.set_mode("whitelist");
        assert!(ab.ready());
        ab.schedule(false);
        assert!(!ab.ready());
        let st = ab.state_json();
        assert_eq!(st["list"][0]["id"], "notepad");
        assert_eq!(st["list"][0]["checked"], true);
        assert_eq!(st["freqs"][2], "Often");
        // no runtime: a scan fails right away instead of hanging
        ab.submit(Job::Scan { sid: 7, pid: 1, chat: false });
        let r: Vec<ScanResult> = ab.results.lock().unwrap().try_iter().collect();
        assert!(r.len() == 1 && r[0].sid == 7 && r[0].widgets.is_none());
        // message placeholders
        let mut w = World::new((0.0, 0.0, 1920.0, 1080.0), 72.0);
        w.order = vec!["a".into(), "b".into()];
        for _ in 0..200 {
            let m = AppBridge::message(&w);
            assert!(!m.contains('{'), "{m}");
        }
        println!("time now: {}", hhmm());
    }
}
