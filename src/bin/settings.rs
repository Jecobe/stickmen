//! `stickmen-rs-settings`: the settings window (settings_window.py), a separate
//! process that talks to the running app over D-Bus only (the command / state
//! protocol in DESIGN.md).
//!
//!   stickmen-rs-settings [--tab T]        the settings window (one at a time);
//!                                         T = figures|behavior|buildings|apps
//!   stickmen-rs-settings --fake-app [--secs N]
//!                                         testing: a stand-in app that owns
//!                                         local.stickmenrs, answers `state`
//!                                         with made-up data, logs commands and
//!                                         shows the real tray
//!
//! D-Bus calls run on a worker thread so a slow app never freezes the window.
#[path = "../poses.rs"]
#[allow(dead_code)]
mod poses;
#[path = "../tray.rs"]
#[allow(dead_code)]
mod tray;

use eframe::egui;
use egui::{Align, Align2, Button, Color32, DragValue, Frame, Layout, RichText, ScrollArea, Slider, TextureHandle, Ui, vec2};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

const SERVICE: &str = "local.stickmenrs";
const PATH: &str = "/";
const IFACE: &str = "local.stickmenrs.Feed";
/// Owned by the open settings window, so a second one just raises the first.
const SELF_NAME: &str = "local.stickmenrs.Settings";
const POLL: Duration = Duration::from_millis(400);
const POLL_DOWN: Duration = Duration::from_millis(2000);
/// At most ~15 commands per second per control while dragging.
const MIN_GAP: Duration = Duration::from_millis(66);
/// A value the user just changed wins over polled state for this long.
const HOLD: Duration = Duration::from_millis(1200);
const NOTEPAD: &str = "notepad";
const ORANGE: &str = "#ff8a1f";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--fake-app") {
        fake::run(arg("--secs").and_then(|s| s.parse().ok()));
        return;
    }
    let tab = match arg("--tab").as_deref() {
        Some("behavior") => Tab::Behavior,
        Some("buildings") => Tab::Build,
        Some("toys") => Tab::Toys,
        Some("apps") => Tab::Apps,
        _ => Tab::Figures,
    };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("tokio runtime");
    let conn = match rt.block_on(zbus::Connection::session()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("stickmen-rs-settings: no D-Bus session bus: {e}");
            std::process::exit(1);
        }
    };
    let ctx_cell: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let (raise_tx, raise_rx) = mpsc::channel::<()>();
    if !claim_single_instance(&rt, &conn, raise_tx, ctx_cell.clone()) {
        return; // the open window was asked to come forward
    }

    let icon = tray::icon_pixmap(ORANGE, 64);
    let icon = egui::IconData {
        rgba: icon.pixels().iter().flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        }).collect(),
        width: 64,
        height: 64,
    };
    let rt = Arc::new(rt);
    let viewport = egui::ViewportBuilder::default()
        .with_title("Stickmen Settings")
        .with_app_id("stickmen-rs-settings")
        .with_inner_size([460.0, 560.0])
        .with_min_inner_size([380.0, 420.0])
        .with_icon(icon);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let res = eframe::run_native(
        "Stickmen Settings",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let _ = ctx_cell.set(ctx.clone());
            let link = Link::start(rt, conn, ctx.clone());
            Ok(Box::new(SettingsApp::new(link, raise_rx, ctx, tab)))
        }),
    );
    if let Err(e) = res {
        eprintln!("stickmen-rs-settings: {e}");
        std::process::exit(1);
    }
}

// ------------------------------------------------------------------ single instance

struct Raiser {
    tx: mpsc::Sender<()>,
    ctx: Arc<OnceLock<egui::Context>>,
}

#[zbus::interface(name = "local.stickmenrs.Settings")]
impl Raiser {
    #[zbus(name = "raise")]
    fn raise(&self) {
        let _ = self.tx.send(());
        if let Some(c) = self.ctx.get() {
            c.request_repaint();
        }
    }
}

/// Own `local.stickmenrs.Settings`; if another window has it, ask that one to
/// come forward and return false.
fn claim_single_instance(
    rt: &tokio::runtime::Runtime,
    conn: &zbus::Connection,
    tx: mpsc::Sender<()>,
    ctx: Arc<OnceLock<egui::Context>>,
) -> bool {
    rt.block_on(async {
        if let Err(e) = conn.object_server().at("/", Raiser { tx, ctx }).await {
            eprintln!("stickmen-rs-settings: {e}");
            return true;
        }
        let flags = zbus::fdo::RequestNameFlags::DoNotQueue.into();
        match conn.request_name_with_flags(SELF_NAME, flags).await {
            Ok(zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner) => true,
            Ok(_) | Err(zbus::Error::NameTaken) => {
                let _ = conn.call_method(Some(SELF_NAME), "/", Some(SELF_NAME), "raise", &()).await;
                false
            }
            Err(e) => {
                eprintln!("stickmen-rs-settings: {e}");
                true
            }
        }
    })
}

// ------------------------------------------------------------------ D-Bus worker

enum Req {
    /// A command, optionally with a channel that hears when it has been sent.
    Cmd(String, Option<mpsc::Sender<()>>),
    Poll,
}

enum Resp {
    State(Value),
    Down(String),
}

struct Link {
    tx: mpsc::Sender<Req>,
    rx: mpsc::Receiver<Resp>,
}

impl Link {
    fn start(rt: Arc<tokio::runtime::Runtime>, conn: zbus::Connection, ctx: egui::Context) -> Link {
        let (tx, req_rx) = mpsc::channel::<Req>();
        let (resp_tx, rx) = mpsc::channel::<Resp>();
        std::thread::Builder::new()
            .name("dbus".into())
            .spawn(move || worker(&rt, &conn, req_rx, resp_tx, ctx))
            .expect("thread");
        Link { tx, rx }
    }

    fn send(&self, cmd: String) {
        let _ = self.tx.send(Req::Cmd(cmd, None));
    }

    /// Send and wait (briefly) until it has gone out, e.g. before closing.
    fn send_wait(&self, cmd: String) {
        let (atx, arx) = mpsc::channel();
        if self.tx.send(Req::Cmd(cmd, Some(atx))).is_ok() {
            let _ = arx.recv_timeout(Duration::from_secs(2));
        }
    }
}

fn call(rt: &tokio::runtime::Runtime, conn: &zbus::Connection, cmd: &str) -> Result<String, String> {
    rt.block_on(async {
        let body = (cmd,);
        let fut = conn.call_method(Some(SERVICE), PATH, Some(IFACE), "command", &body);
        match tokio::time::timeout(Duration::from_secs(3), fut).await {
            Ok(Ok(msg)) => msg.body().deserialize::<String>().map_err(|e| e.to_string()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("Stickmen didn't answer".into()),
        }
    })
}

fn worker(rt: &tokio::runtime::Runtime, conn: &zbus::Connection, rx: mpsc::Receiver<Req>, out: mpsc::Sender<Resp>, ctx: egui::Context) {
    let mut next_poll = Instant::now();
    loop {
        match rx.recv_timeout(next_poll.saturating_duration_since(Instant::now())) {
            Ok(Req::Cmd(c, ack)) => {
                let mut batch = vec![(c, ack)];
                while let Ok(r) = rx.try_recv() {
                    if let Req::Cmd(c, a) = r {
                        batch.push((c, a));
                    }
                }
                for (c, ack) in batch {
                    if let Err(e) = call(rt, conn, &c) {
                        eprintln!("stickmen-rs-settings: {c}: {e}");
                    }
                    if let Some(a) = ack {
                        let _ = a.send(());
                    }
                }
            }
            Ok(Req::Poll) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let (resp, wait) = match call(rt, conn, "state") {
            Ok(s) => match serde_json::from_str::<Value>(&s) {
                Ok(v) if v.is_object() => (Resp::State(v), POLL),
                Ok(_) => (Resp::Down("unexpected state".into()), POLL_DOWN),
                Err(e) => (Resp::Down(format!("bad state: {e}")), POLL_DOWN),
            },
            Err(e) => (Resp::Down(e), POLL_DOWN),
        };
        if out.send(resp).is_err() {
            return;
        }
        ctx.request_repaint();
        next_poll = Instant::now() + wait;
    }
}

// ------------------------------------------------------------------ state helpers

fn vb(v: &Value, p: &str) -> bool {
    v.pointer(p).and_then(Value::as_bool).unwrap_or(false)
}

fn vi(v: &Value, p: &str, d: i64) -> i64 {
    v.pointer(p).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64))).unwrap_or(d)
}

fn vf(v: &Value, p: &str, d: f64) -> f64 {
    v.pointer(p).and_then(Value::as_f64).unwrap_or(d)
}

fn vs(v: &Value, p: &str) -> String {
    v.pointer(p).and_then(Value::as_str).unwrap_or("").to_string()
}

fn vlist(v: &Value, p: &str) -> Vec<String> {
    v.pointer(p)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// `[["Orange", "#ff8a1f"], ...]` -> pairs.
fn vpairs(v: &Value, p: &str) -> Vec<(String, Value)> {
    v.pointer(p)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| Some((x.get(0)?.as_str()?.to_string(), x.get(1)?.clone()))).collect())
        .unwrap_or_default()
}

fn colors(st: &Value) -> Vec<(String, String)> {
    let c: Vec<(String, String)> =
        vpairs(st, "/colors").into_iter().filter_map(|(n, c)| Some((n, c.as_str()?.to_string()))).collect();
    if c.is_empty() { tray::COLORS.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect() } else { c }
}

#[derive(Clone)]
struct Fig {
    id: i64,
    name: String,
    color: String,
    label: String,
}

/// The figures, labelled like the Python list ("Orange", "Orange 2", ...).
fn figures(st: &Value) -> Vec<Fig> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    st["figures"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let name = f["name"].as_str().unwrap_or("").to_string();
                    let n = seen.entry(name.clone()).or_insert(0);
                    *n += 1;
                    let label = if *n == 1 { name.clone() } else { format!("{name} {n}") };
                    Some(Fig { id: f["id"].as_i64()?, color: f["color"].as_str().unwrap_or(ORANGE).to_string(), name, label })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Write `v` into the state at `key`: a JSON pointer ("/grab/idle"),
/// "app:<desktop id>" (checked flag of an app) or "kind:<kind>" (build_kinds).
fn put(st: &mut Value, key: &str, v: Value) {
    if !st.is_object() {
        *st = json!({});
    }
    if let Some(id) = key.strip_prefix("app:") {
        if let Some(list) = st.pointer_mut("/apps/list").and_then(Value::as_array_mut) {
            for a in list.iter_mut().filter(|a| a["id"] == id) {
                a["checked"] = v.clone();
            }
        }
    } else if let Some(kind) = key.strip_prefix("kind:") {
        if !st["build_kinds"].is_array() {
            st["build_kinds"] = json!([]);
        }
        let arr = st["build_kinds"].as_array_mut().unwrap();
        arr.retain(|k| k != kind);
        if v.as_bool().unwrap_or(false) {
            arr.push(json!(kind));
        }
    } else {
        let mut cur = st;
        for part in key.trim_start_matches('/').split('/') {
            if !cur.is_object() {
                *cur = json!({});
            }
            cur = &mut cur[part];
        }
        *cur = v;
    }
}

// ------------------------------------------------------------------ icons

fn texture_from(ctx: &egui::Context, name: String, pm: &tiny_skia::Pixmap) -> TextureHandle {
    let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
    ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
}

/// Little figure icons by colour (2x for HiDPI).
#[derive(Default)]
struct FigIcons(HashMap<String, TextureHandle>);

impl FigIcons {
    fn get(&mut self, ctx: &egui::Context, color: &str) -> TextureHandle {
        self.0
            .entry(color.to_string())
            .or_insert_with(|| texture_from(ctx, format!("fig{color}"), &tray::icon_pixmap(color, 56)))
            .clone()
    }
}

/// Theme icon lookup for the app list. Only PNGs (hicolor / pixmaps); SVG-only
/// icons show no picture.
fn find_icon(name: &str) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        let p = Path::new(name);
        return (p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) && p.is_file()).then(|| p.to_path_buf());
    }
    let name = name.strip_suffix(".png").unwrap_or(name);
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(d) = dirs::data_dir() {
        bases.push(d.join("icons"));
    }
    if let Some(h) = dirs::home_dir() {
        bases.push(h.join(".icons"));
    }
    let xdg = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let xdg = if xdg.is_empty() { "/usr/local/share:/usr/share".to_string() } else { xdg };
    for d in xdg.split(':').filter(|d| !d.is_empty()) {
        bases.push(Path::new(d).join("icons"));
    }
    if let Some(d) = dirs::data_dir() {
        bases.push(d.join("flatpak/exports/share/icons"));
    }
    bases.push("/var/lib/flatpak/exports/share/icons".into());
    for size in ["48x48", "64x64", "32x32", "96x96", "128x128", "256x256", "24x24", "22x22", "512x512", "16x16"] {
        for b in &bases {
            let p = b.join("hicolor").join(size).join("apps").join(format!("{name}.png"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let p = Path::new("/usr/share/pixmaps").join(format!("{name}.png"));
    p.is_file().then_some(p)
}

fn load_icon(name: &str) -> Option<egui::ColorImage> {
    use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
    const T: u32 = 44;
    let mut pm = Pixmap::decode_png(&std::fs::read(find_icon(name)?).ok()?).ok()?;
    let scale = |src: &Pixmap, s: f32| -> Option<Pixmap> {
        let w = ((src.width() as f32 * s).round() as u32).max(1);
        let h = ((src.height() as f32 * s).round() as u32).max(1);
        let mut out = Pixmap::new(w, h)?;
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
        out.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(s, s), None);
        Some(out)
    };
    while pm.width().max(pm.height()) >= T * 2 {
        pm = scale(&pm, 0.5)?;
    }
    let m = pm.width().max(pm.height());
    if m != T {
        pm = scale(&pm, T as f32 / m as f32)?;
    }
    Some(egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()))
}

/// App icons, resolved and decoded on a background thread.
struct AppIcons {
    map: HashMap<String, Option<TextureHandle>>,
    req: mpsc::Sender<String>,
    got: mpsc::Receiver<(String, Option<egui::ColorImage>)>,
}

impl AppIcons {
    fn new(ctx: egui::Context) -> AppIcons {
        let (req, req_rx) = mpsc::channel::<String>();
        let (got_tx, got) = mpsc::channel();
        std::thread::Builder::new()
            .name("icons".into())
            .spawn(move || {
                for name in req_rx {
                    let img = load_icon(&name);
                    if got_tx.send((name, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("thread");
        AppIcons { map: HashMap::new(), req, got }
    }

    fn get(&mut self, ctx: &egui::Context, name: &str) -> Option<TextureHandle> {
        while let Ok((n, img)) = self.got.try_recv() {
            let tex = img.map(|i| ctx.load_texture(format!("app{n}"), i, egui::TextureOptions::LINEAR));
            self.map.insert(n, tex);
        }
        match self.map.get(name) {
            Some(t) => t.clone(),
            None => {
                self.map.insert(name.to_string(), None);
                let _ = self.req.send(name.to_string());
                None
            }
        }
    }
}

// ------------------------------------------------------------------ widgets

fn text_w(ui: &Ui, s: &str) -> f32 {
    ui.painter().layout_no_wrap(s.to_owned(), egui::TextStyle::Body.resolve(ui.style()), Color32::WHITE).size().x
}

/// The width of a form's label column.
fn label_col(ui: &Ui, labels: &[&str]) -> f32 {
    labels.iter().map(|l| text_w(ui, l)).fold(0.0, f32::max)
}

/// A QFormLayout row: right-aligned label, then the field.
fn form_row<R>(ui: &mut Ui, lw: f32, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.add_space((lw - text_w(ui, label)).max(0.0));
        ui.label(label);
        add(ui)
    })
    .inner
}

/// `_note`: a greyed, word-wrapped label.
fn note(ui: &mut Ui, text: &str) {
    let c = ui.visuals().weak_text_color();
    ui.add(egui::Label::new(RichText::new(text).color(c)).wrap());
}

/// A spin box: drag/type the value or step it with − / +.
/// Returns (changed, being dragged or edited).
fn spin(ui: &mut Ui, v: &mut f64, lo: f64, hi: f64, step: f64, decimals: usize, suffix: &str) -> (bool, bool) {
    let r = ui.add(
        DragValue::new(v)
            .range(lo..=hi)
            .speed(step * 0.25)
            .fixed_decimals(decimals)
            .suffix(suffix.to_string()),
    );
    let mut changed = r.changed();
    if ui.small_button("−").clicked() {
        *v = (*v - step).max(lo);
        changed = true;
    }
    if ui.small_button("+").clicked() {
        *v = (*v + step).min(hi);
        changed = true;
    }
    (changed, r.dragged() || r.has_focus())
}

/// A combo box; returns the index the user picked (if it differs).
fn combo(ui: &mut Ui, id: &str, width: f32, current: &str, items: &[String]) -> Option<usize> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(current.to_string()).show_ui(ui, |ui| {
        for (i, it) in items.iter().enumerate() {
            if ui.selectable_label(it == current, it.as_str()).clicked() && it != current {
                chosen = Some(i);
            }
        }
    });
    chosen
}

/// A QListWidget row: optional icon + text, click to select.
fn list_row(ui: &mut Ui, selected: bool, icon: Option<&TextureHandle>, isz: f32, text: &str) -> egui::Response {
    let h = isz.max(16.0) + 6.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let vis = ui.visuals().clone();
        if selected {
            ui.painter().rect_filled(rect, 3.0, vis.selection.bg_fill);
        } else if resp.hovered() && ui.is_enabled() {
            ui.painter().rect_filled(rect, 3.0, vis.widgets.hovered.weak_bg_fill);
        }
        let x = rect.left() + 4.0;
        if let Some(t) = icon {
            let r = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - isz / 2.0), vec2(isz, isz));
            egui::Image::from_texture(t).paint_at(ui, r);
        }
        let color = if selected {
            vis.selection.stroke.color
        } else if ui.is_enabled() {
            vis.text_color()
        } else {
            vis.weak_text_color()
        };
        ui.painter().text(
            egui::pos2(x + isz + 6.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            egui::TextStyle::Body.resolve(ui.style()),
            color,
        );
    }
    resp
}

fn list_frame(ui: &Ui) -> Frame {
    Frame::group(ui.style()).inner_margin(2.0)
}

// ------------------------------------------------------------------ settings window

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Figures,
    Behavior,
    Build,
    Toys,
    Apps,
}

const PERMISSION: [(&str, &str); 5] = [
    ("ready", "Permission: granted"),
    ("asking", "Waiting for KDE's permission…"),
    ("denied", "Permission was declined"),
    ("error", "Couldn't get permission"),
    ("off", "Off"),
];

struct SettingsApp {
    link: Link,
    raise: mpsc::Receiver<()>,
    /// Last polled state with the user's fresh edits laid over it.
    st: Value,
    down: Option<String>,
    tab: Tab,
    /// key -> (value the user set, when) — see `put` for keys.
    overrides: HashMap<String, (Value, Instant)>,
    /// key -> (last send, command waiting for its turn)
    throttle: HashMap<String, (Option<Instant>, Option<String>)>,
    sel_fig: Option<i64>,
    sel_build: Option<i64>,
    search: String,
    figs: FigIcons,
    apps: AppIcons,
    blank: TextureHandle,
}

impl SettingsApp {
    fn new(link: Link, raise: mpsc::Receiver<()>, ctx: egui::Context, tab: Tab) -> SettingsApp {
        let blank = ctx.load_texture("blank", egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]), Default::default());
        SettingsApp {
            link,
            raise,
            st: Value::Null,
            down: None,
            tab,
            overrides: HashMap::new(),
            throttle: HashMap::new(),
            sel_fig: None,
            sel_build: None,
            search: String::new(),
            figs: FigIcons::default(),
            apps: AppIcons::new(ctx),
            blank,
        }
    }

    /// Take in polled state / raise requests and send throttled commands that are due.
    fn pump(&mut self, ctx: &egui::Context) {
        while self.raise.try_recv().is_ok() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        while let Ok(r) = self.link.rx.try_recv() {
            match r {
                Resp::Down(e) => self.down = Some(e),
                Resp::State(mut ns) => {
                    self.down = None;
                    let n = ns["figures"].as_array().map_or(0, |a| a.len());
                    ns["_count"] = json!(n);
                    let now = Instant::now();
                    let throttle = &self.throttle;
                    self.overrides.retain(|k, (v, at)| {
                        let keep = now.duration_since(*at) < HOLD || throttle.get(k).is_some_and(|t| t.1.is_some());
                        if keep {
                            put(&mut ns, k, v.clone());
                        }
                        keep
                    });
                    self.st = ns;
                }
            }
        }
        let now = Instant::now();
        let mut wait: Option<Duration> = None;
        for (last, pending) in self.throttle.values_mut() {
            if pending.is_none() {
                continue;
            }
            let since = last.map_or(MIN_GAP, |l| now.duration_since(l));
            if since >= MIN_GAP {
                self.link.send(pending.take().unwrap());
                *last = Some(now);
            } else {
                let w = MIN_GAP - since;
                wait = Some(wait.map_or(w, |x| x.min(w)));
            }
        }
        if let Some(w) = wait {
            ctx.request_repaint_after(w);
        }
    }

    /// The user changed `key` to `v`: show it now, keep it over polled state for
    /// a moment and send `cmd` (throttled ones at most every MIN_GAP).
    fn edit(&mut self, key: &str, v: Value, cmd: String, throttled: bool) {
        put(&mut self.st, key, v.clone());
        let now = Instant::now();
        self.overrides.insert(key.to_string(), (v, now));
        if !throttled {
            self.throttle.remove(key);
            self.link.send(cmd);
            return;
        }
        let t = self.throttle.entry(key.to_string()).or_insert((None, None));
        if t.0.is_none_or(|l| now.duration_since(l) >= MIN_GAP) {
            self.link.send(cmd);
            *t = (Some(now), None);
        } else {
            t.1 = Some(cmd);
        }
    }

    /// Still dragging: keep our value on top of polled state.
    fn touch(&mut self, key: &str) {
        if let Some(o) = self.overrides.get_mut(key) {
            o.1 = Instant::now();
        }
    }

    fn check(&mut self, ui: &mut Ui, label: &str, ptr: &str, key: &str) {
        let mut on = vb(&self.st, ptr);
        if ui.checkbox(&mut on, label).changed() {
            self.edit(ptr, json!(on), format!("set {key} {}", on as u8), false);
        }
    }

    // --- tabs ------------------------------------------------------------------
    fn figures_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let max = vi(&self.st, "/max_figures", 500).max(0);
        let figs = figures(&self.st);
        if self.sel_fig.is_none_or(|id| !figs.iter().any(|f| f.id == id)) {
            self.sel_fig = figs.first().map(|f| f.id); // like refresh(): no wave
        }
        let sel = self.sel_fig.and_then(|id| figs.iter().find(|f| f.id == id)).cloned();
        let n_real = figs.len() as i64;

        let mut n = vi(&self.st, "/_count", n_real);
        let r = ui
            .horizontal(|ui| {
                ui.label("How many:");
                ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(80.0);
                ui.add(Slider::new(&mut n, 0..=max))
            })
            .inner;
        if r.changed() {
            self.edit("/_count", json!(n), format!("count {n}"), true);
        } else if r.dragged() {
            self.touch("/_count");
        }

        let palette: Vec<(String, TextureHandle)> =
            colors(&self.st).into_iter().map(|(name, c)| (name, self.figs.get(&ctx, &c))).collect();
        let mut recolor: Option<String> = None;
        let (mut remove, mut add, mut giant) = (false, false, false);
        egui::Panel::bottom("figs_bottom").frame(Frame::NONE).show_separator_line(false).resizable(false).show(
            ui,
            |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Color:");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        add = ui.add_enabled(n_real < max, Button::new("Add one")).clicked();
                        giant = ui
                            .add_enabled(n_real < max, Button::new("Summon giant"))
                            .on_hover_text("Ten times everyone's size; hunts the others down and sends them flying")
                            .clicked();
                        remove = ui.add_enabled(sel.is_some(), Button::new("Remove")).clicked();
                        ui.add_enabled_ui(sel.is_some(), |ui| {
                            let cur = sel.as_ref().map(|f| f.name.clone()).unwrap_or_default();
                            let w = ui.available_width() - ui.spacing().item_spacing.x;
                            let mut shown: egui::Atoms = egui::Atoms::default();
                            if let Some((_, t)) = palette.iter().find(|(n, _)| *n == cur) {
                                shown.push_right(egui::Image::from_texture(t).fit_to_exact_size(vec2(18.0, 18.0)));
                            }
                            shown.push_right(cur.clone());
                            egui::ComboBox::from_id_salt("color").width(w).selected_text(shown).show_ui(ui, |ui| {
                                for (name, t) in &palette {
                                    let img = egui::Image::from_texture(t).fit_to_exact_size(vec2(18.0, 18.0));
                                    if ui.add(Button::selectable(*name == cur, (img, name.as_str()))).clicked() {
                                        recolor = Some(name.clone());
                                    }
                                }
                            });
                        });
                    });
                });
                note(ui, "Selecting a figure makes it wave so you can spot it.");
            },
        );

        let icons: Vec<TextureHandle> = figs.iter().map(|f| self.figs.get(&ctx, &f.color)).collect();
        let mut picked: Option<i64> = None;
        list_frame(ui).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 34.0, figs.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let f = &figs[i];
                    if list_row(ui, Some(f.id) == self.sel_fig, Some(&icons[i]), 28.0, &f.label).clicked() {
                        picked = Some(f.id);
                    }
                }
            });
        });

        if let Some(id) = picked
            && Some(id) != self.sel_fig
        {
            self.sel_fig = Some(id);
            self.link.send(format!("act {id} wave"));
        }
        if let (Some(name), Some(f)) = (recolor, &sel) {
            self.link.send(format!("recolor {} {name}", f.id));
        }
        if remove && let Some(f) = &sel {
            self.link.send(format!("remove {}", f.id));
        }
        if add {
            self.link.send("add".into());
        }
        if giant {
            self.link.send("add Giant".into());
        }
    }

    fn behavior_tab(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let lw = label_col(ui, &["Size:", "Where they live:", "How often they fight:", "Gravity:"]);
            let field = |ui: &Ui| ui.available_width();

            let range = self.st.pointer("/size_range").and_then(Value::as_array).cloned().unwrap_or_default();
            let lo = range.first().and_then(Value::as_i64).unwrap_or(40);
            let hi = range.get(1).and_then(Value::as_i64).unwrap_or(140);
            let mut px = vi(&self.st, "/size_px", 72);
            let r = form_row(ui, lw, "Size:", |ui| {
                ui.spacing_mut().slider_width = (field(ui) - 72.0).max(60.0);
                ui.add(Slider::new(&mut px, lo..=hi).suffix(" px"))
            });
            if r.changed() {
                self.edit("/size_px", json!(px), format!("set size_px {px}"), true);
            } else if r.dragged() {
                self.touch("/size_px");
            }

            let places = ["In front of my windows".to_string(), "Behind my windows (on the desktop)".to_string()];
            let behind = vb(&self.st, "/behind");
            if let Some(i) = form_row(ui, lw, "Where they live:", |ui| {
                combo(ui, "layer", field(ui), &places[behind as usize], &places)
            }) {
                self.edit("/behind", json!(i == 1), format!("set behind {i}"), false);
            }
            note(
                ui,
                "Behind your windows they still walk on title bars and the taskbar, but anything \
                 a window covers is hidden, including figures standing behind it.",
            );

            let levels = vlist(&self.st, "/fight_levels");
            let cur = vs(&self.st, "/fight");
            if let Some(i) = form_row(ui, lw, "How often they fight:", |ui| combo(ui, "fight", field(ui), &cur, &levels)) {
                self.edit("/fight", json!(levels[i]), format!("set fight {}", levels[i]), false);
            }

            let grange = self.st.pointer("/gravity_range").and_then(Value::as_array).cloned().unwrap_or_default();
            let glo = grange.first().and_then(Value::as_f64).unwrap_or(0.05);
            let ghi = grange.get(1).and_then(Value::as_f64).unwrap_or(4.0);
            let mut gv = self.st.pointer("/gravity").and_then(Value::as_f64).unwrap_or(1.0);
            let mut reset = false;
            let r = form_row(ui, lw, "Gravity:", |ui| {
                ui.spacing_mut().slider_width = (field(ui) - 120.0).max(60.0);
                let r = ui.add(Slider::new(&mut gv, glo..=ghi).logarithmic(true).suffix("×").max_decimals(2));
                reset = ui.small_button("Normal").clicked();
                r
            });
            if reset {
                gv = 1.0;
            }
            if r.changed() || reset {
                let gv = (gv * 100.0).round() / 100.0;
                self.edit("/gravity", json!(gv), format!("set gravity {gv}"), true);
            } else if r.dragged() {
                self.touch("/gravity");
            }

            self.check(ui, "Motion blur (speed streaks, afterimages, stretching)", "/blur", "blur");
            self.check(ui, "Let them mess with my cursor", "/cursor_fun", "cursor_fun");
            self.check(ui, "My mouse pushes them (no clicking needed)", "/push", "push");
            note(
                ui,
                "Bump into them to shove them; swipe fast to send them flying. \
                 You can still grab and throw them.",
            );

            self.check(ui, "Let them grab my cursor and move it", "/grab/enabled", "grab");
            let grab = vb(&self.st, "/grab/enabled");
            let lw2 = label_col(ui, &["Only after the cursor sits still for:", "Rest between grabs (at least):"]);
            let mut idle = vf(&self.st, "/grab/idle", 2.5);
            let (ch, busy) = form_row(ui, lw2, "Only after the cursor sits still for:", |ui| {
                ui.add_enabled_ui(grab, |ui| spin(ui, &mut idle, 0.5, 120.0, 0.5, 1, " s")).inner
            });
            if ch {
                idle = (idle * 10.0).round() / 10.0;
                self.edit("/grab/idle", json!(idle), format!("set grab_idle {idle}"), true);
            } else if busy {
                self.touch("/grab/idle");
            }
            let mut gap = vf(&self.st, "/grab/gap", 30.0).round();
            let (ch, busy) = form_row(ui, lw2, "Rest between grabs (at least):", |ui| {
                ui.add_enabled_ui(grab, |ui| spin(ui, &mut gap, 5.0, 600.0, 5.0, 0, " s")).inner
            });
            if ch {
                let g = gap.round() as i64;
                self.edit("/grab/gap", json!(g), format!("set grab_gap {g}"), true);
            } else if busy {
                self.touch("/grab/gap");
            }
            let perm = vs(&self.st, "/grab/permission");
            let text = PERMISSION.iter().find(|(k, _)| *k == perm).map_or(perm.clone(), |(_, t)| t.to_string());
            let mut try_now = false;
            ui.horizontal(|ui| {
                ui.label(text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    try_now = ui.add_enabled(perm == "ready", Button::new("Try it now")).clicked();
                });
            });
            if try_now {
                self.link.send("try-grab".into());
            }
            note(
                ui,
                "KDE asks for permission the first time. They only move the pointer \
                 (never click or type), only after it has sat still for the time above, \
                 and let go the moment you move the mouse.",
            );

            self.check(ui, "Click-through (you can't grab them)", "/clickthrough", "clickthrough");
            self.check(ui, "Pause and hide them", "/paused", "paused");
            self.check(ui, "Start on login", "/autostart", "autostart");
        });
    }

    fn toys_tab(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label("Drop a toy onto the desktop:");
            ui.add_space(4.0);
            let kinds: Vec<(String, String)> = self
                .st
                .pointer("/toy_kinds")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|k| Some((k[0].as_str()?.to_string(), k[1].as_str()?.to_string()))).collect())
                .unwrap_or_default();
            egui::Grid::new("toys").num_columns(2).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                for (i, (id, label)) in kinds.iter().enumerate() {
                    if ui.add_sized(vec2(190.0, 26.0), Button::new(label.as_str())).clicked() {
                        self.link.send(format!("toy {id}"));
                    }
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
            ui.add_space(6.0);
            let n = self.st.pointer("/toys").and_then(Value::as_u64).unwrap_or(0);
            ui.horizontal(|ui| {
                ui.label(format!("On the desktop: {n}"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(n > 0, Button::new("Clear all toys")).clicked() {
                        self.link.send("toys-clear".into());
                    }
                });
            });
            ui.add_space(8.0);
            note(ui, "Drag a toy to move it and throw it; right-click a toy to get rid of it.");
            note(
                ui,
                "Cannon: drag the barrel to aim, drag the wheels to move it, click it to fire. Drop balls, \
                 explosives or stick figures onto it to load it: it fires everything loaded at once \
                 (an iron ball when it's empty).",
            );
            note(ui, "Explosive: click it to light the fuse, or throw it hard and it goes off when it hits something.");
            note(ui, "Wrecking ball: pull the ball back and let go; drag the hook at the top to move it.");
            note(
                ui,
                "Torch: anyone the flame touches catches fire, runs around screaming and burns to ash \
                 unless water puts them out. Click it to light or put it out.",
            );
            note(
                ui,
                "Lava and water buckets: pick one up to pour it (click for a splash). Lava sets fire to \
                 whoever walks into it; water puts out fires and turns lava to stone.",
            );
        });
    }

    fn build_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let lw = label_col(ui, &["How often they build:", "Most buildings at once:", "They can build:"]);
        let levels = vlist(&self.st, "/build_levels");
        let cur = vs(&self.st, "/build");
        if let Some(i) = form_row(ui, lw, "How often they build:", |ui| {
            let w = ui.available_width();
            combo(ui, "build", w, &cur, &levels)
        }) {
            self.edit("/build", json!(levels[i]), format!("set build {}", levels[i]), false);
        }
        let limit = vi(&self.st, "/max_buildings_limit", 8) as f64;
        let mut most = vi(&self.st, "/max_buildings", 3) as f64;
        let (ch, busy) = form_row(ui, lw, "Most buildings at once:", |ui| spin(ui, &mut most, 0.0, limit, 1.0, 0, ""));
        if ch {
            let m = most.round() as i64;
            self.edit("/max_buildings", json!(m), format!("set max_buildings {m}"), true);
        } else if busy {
            self.touch("/max_buildings");
        }
        let kinds: Vec<(String, String)> = vpairs(&self.st, "/kinds")
            .into_iter()
            .map(|(k, n)| (k, n.as_str().unwrap_or("").to_string()))
            .collect();
        let on: Vec<String> = vlist(&self.st, "/build_kinds");
        let mut toggled: Option<(String, bool)> = None;
        form_row(ui, lw, "They can build:", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (k, name) in &kinds {
                    let mut b = on.contains(k);
                    if ui.checkbox(&mut b, name.as_str()).changed() {
                        toggled = Some((k.clone(), b));
                    }
                }
            });
        });
        if let Some((k, b)) = toggled {
            self.edit(&format!("kind:{k}"), json!(b), format!("set build_kind {k} {}", b as u8), false);
        }
        note(
            ui,
            "They build on top of the taskbar, one piece at a time, and others come to help. \
             Then they play in them: the house has doors, a bed, a table, an attic and \
             a roof; there's a tower to dive off, a slide and a swing. Buildings never \
             take clicks and are kept when you restart.",
        );
        if ui.button("Build something now").clicked() {
            self.link.send("build".into());
        }

        struct B {
            index: i64,
            color: String,
            text: String,
        }
        let builds: Vec<B> = self.st["buildings"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        let name = s["name"].as_str().map(String::from).unwrap_or_else(|| {
                            let k = s["kind"].as_str().unwrap_or("");
                            kinds.iter().find(|(kk, _)| kk == k).map_or(k.to_string(), |(_, n)| n.clone())
                        });
                        let state = if s["done"].as_bool().unwrap_or(true) {
                            String::new()
                        } else {
                            format!(" (building, {}%)", (s["fraction"].as_f64().unwrap_or(0.0) * 100.0) as i64)
                        };
                        Some(B {
                            index: s["index"].as_i64()?,
                            color: s["color"].as_str().unwrap_or(ORANGE).to_string(),
                            text: name + &state,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if self.sel_build.is_some_and(|i| !builds.iter().any(|b| b.index == i)) {
            self.sel_build = None;
        }
        let (mut tear_sel, mut tear_all) = (false, false);
        egui::Panel::bottom("builds_bottom").frame(Frame::NONE).show_separator_line(false).resizable(false).show(
            ui,
            |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    tear_sel = ui.add_enabled(!builds.is_empty(), Button::new("Tear down")).clicked();
                    tear_all = ui.button("Tear them all down").clicked();
                });
            },
        );
        let icons: Vec<TextureHandle> = builds.iter().map(|b| self.figs.get(&ctx, &b.color)).collect();
        let mut picked = None;
        ui.add_space(4.0);
        list_frame(ui).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 24.0, builds.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let b = &builds[i];
                    if list_row(ui, Some(b.index) == self.sel_build, Some(&icons[i]), 18.0, &b.text).clicked() {
                        picked = Some(b.index);
                    }
                }
            });
        });
        if picked.is_some() {
            self.sel_build = picked;
        }
        if tear_sel && let Some(i) = self.sel_build {
            self.link.send(format!("tear {i}"));
            self.sel_build = None;
        }
        if tear_all {
            self.link.send("tear all".into());
        }
    }

    fn apps_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let enabled = vb(&self.st, "/apps/enabled");
        let ui_on = vb(&self.st, "/apps/ui");
        self.check(ui, "Let them open apps and type", "/apps/enabled", "apps");
        note(
            ui,
            "One of them runs to the start button and stomps on it to open an app. \
             They only ever type into their own Stickmen Notepad, never into your \
             other apps.",
        );
        ui.add_enabled_ui(enabled, |ui| {
            self.check(ui, "Let them press buttons and type inside the apps they open", "/apps/ui", "apps_ui")
        });
        note(
            ui,
            "They read the app's buttons and text boxes, jump onto them, stomp buttons and \
             type into boxes. Only in apps they opened themselves, never in chat, mail, \
             browser or system apps, never Enter, and never buttons like Send, Delete, \
             Save, Buy or Log out.",
        );
        ui.add_enabled_ui(enabled && ui_on, |ui| {
            self.check(ui, "Allow chat apps (Discord, Slack, Signal…)", "/apps/chat", "apps_chat")
        });
        note(
            ui,
            "In chat apps they only type a draft into the message box. They never press \
             Enter or Send and don't click anything else, so nothing is sent unless you \
             send it. They can only see inside a chat app that was started with \
             accessibility on (they do that when they open it themselves).",
        );

        let lw = label_col(ui, &["How often:", "Which apps:"]);
        let freqs = {
            let f = vlist(&self.st, "/apps/freqs");
            if f.is_empty() { vec!["Rarely".into(), "Sometimes".into(), "Often".into()] } else { f }
        };
        let cur = vs(&self.st, "/apps/freq");
        if let Some(i) = form_row(ui, lw, "How often:", |ui| {
            let w = ui.available_width();
            ui.add_enabled_ui(enabled, |ui| combo(ui, "freq", w, &cur, &freqs)).inner
        }) {
            self.edit("/apps/freq", json!(freqs[i]), format!("set apps_freq {}", freqs[i]), false);
        }
        let modes = [
            "Whitelist: only the checked apps".to_string(),
            "Blacklist: any app except the checked ones".to_string(),
        ];
        let mode = vs(&self.st, "/apps/mode");
        let black = mode == "blacklist";
        if let Some(i) = form_row(ui, lw, "Which apps:", |ui| {
            let w = ui.available_width();
            ui.add_enabled_ui(enabled, |ui| combo(ui, "mode", w, &modes[black as usize], &modes)).inner
        }) {
            let m = if i == 1 { "blacklist" } else { "whitelist" };
            self.edit("/apps/mode", json!(m), format!("set apps_mode {m}"), false);
        }
        if form_row(ui, lw, "", |ui| {
            ui.button("Try it now").on_hover_text("Make one of them open an app right away").clicked()
        }) {
            self.link.send("try-apps".into());
        }

        let mut rescan = false;
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let bw = text_w(ui, "Rescan") + 2.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x;
                let clear_w = if self.search.is_empty() { 0.0 } else { 24.0 };
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search apps…")
                        .desired_width(ui.available_width() - bw - clear_w - ui.spacing().item_spacing.x),
                );
                if !self.search.is_empty() && ui.small_button("✕").clicked() {
                    self.search.clear();
                }
                rescan = ui.button("Rescan").clicked();
            });
        });
        if rescan {
            self.link.send("rescan-apps".into());
        }

        // "Checked apps are <b>allowed</b>:" — egui has no bold face, so it's the strong colour.
        let mut job = egui::text::LayoutJob::default();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let (plain, strong) = (ui.visuals().text_color(), ui.visuals().strong_text_color());
        let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
        job.append("Checked apps are ", 0.0, fmt(plain));
        if black {
            job.append("blocked", 0.0, fmt(strong));
            job.append(" (games, system tools and terminals start out blocked):", 0.0, fmt(plain));
        } else {
            job.append("allowed", 0.0, fmt(strong));
            job.append(":", 0.0, fmt(plain));
        }
        job.wrap.max_width = ui.available_width();
        ui.add(egui::Label::new(job).wrap());

        let q = self.search.trim().to_lowercase();
        let list: Vec<(String, String, String, bool)> = self.st["apps"]["list"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let id = x["id"].as_str()?.to_string();
                        let name = x["name"].as_str().unwrap_or(&id).to_string();
                        if !q.is_empty() && !name.to_lowercase().contains(&q) && !id.to_lowercase().contains(&q) {
                            return None;
                        }
                        Some((id, name, x["icon"].as_str().unwrap_or("").to_string(), x["checked"].as_bool().unwrap_or(false)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut toggled: Option<(String, bool)> = None;
        ui.add_enabled_ui(enabled, |ui| {
            list_frame(ui).show(ui, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 26.0, list.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for i in range {
                        let (id, name, icon, checked) = &list[i];
                        let tex = if id == NOTEPAD { Some(self.figs.get(&ctx, ORANGE)) } else { self.apps.get(&ctx, icon) };
                        let tex = tex.unwrap_or_else(|| self.blank.clone());
                        let img = egui::Image::from_texture(&tex).fit_to_exact_size(vec2(22.0, 22.0));
                        let mut on = *checked;
                        let r = ui
                            .add_sized(
                                [ui.available_width(), 26.0],
                                egui::Checkbox::new(&mut on, (img, name.as_str(), egui::Atom::grow())),
                            )
                            .on_hover_text(id.as_str());
                        if r.changed() {
                            toggled = Some((id.clone(), on));
                        }
                    }
                });
            });
        });
        if let Some((id, on)) = toggled {
            self.edit(&format!("app:{id}"), json!(on), format!("set app_checked {id} {}", on as u8), false);
        }
    }

    fn quit(&mut self, ctx: &egui::Context) {
        self.link.send_wait("quit".into());
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl SettingsApp {
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        let mut quit = false;
        egui::Panel::bottom("bottom").resizable(false).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                quit = ui.add_enabled(self.down.is_none(), Button::new("Quit Stickmen")).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
            ui.add_space(4.0);
        });
        if quit {
            self.quit(&ctx);
        }
        egui::CentralPanel::default_margins().show(ui, |ui| {
            if let Some(why) = self.down.clone() {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.3);
                    ui.heading("Stickmen isn't running.").on_hover_text(why);
                    ui.add_space(4.0);
                    ui.label("Start it, then press Retry.");
                    ui.add_space(10.0);
                    if ui.button("Retry").clicked() {
                        let _ = self.link.tx.send(Req::Poll);
                    }
                });
                return;
            }
            if self.st.is_null() {
                ui.centered_and_justified(|ui| ui.weak("Connecting…"));
                return;
            }
            ui.horizontal(|ui| {
                for (t, name) in [
                    (Tab::Figures, "Stick figures"),
                    (Tab::Behavior, "Behavior"),
                    (Tab::Build, "Buildings"),
                    (Tab::Toys, "Toys"),
                    (Tab::Apps, "Apps & typing"),
                ] {
                    ui.selectable_value(&mut self.tab, t, name);
                }
            });
            ui.separator();
            match self.tab {
                Tab::Figures => self.figures_tab(ui),
                Tab::Behavior => self.behavior_tab(ui),
                Tab::Build => self.build_tab(ui),
                Tab::Toys => self.toys_tab(ui),
                Tab::Apps => self.apps_tab(ui),
            }
        });
    }
}

// ------------------------------------------------------------------ fake app (testing)

mod fake {
    //! A stand-in for the real app: owns `local.stickmenrs`, keeps a made-up
    //! state that follows the commands, logs everything and shows the tray.
    use super::tray;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    pub struct Fake {
        st: Value,
        next_id: i64,
    }

    fn colors() -> Vec<(String, String)> {
        tray::COLORS.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect()
    }

    impl Fake {
        pub fn new() -> Fake {
            let apps = [
                ("notepad", "Stickmen Notepad (they type in it)", "accessories-text-editor", true),
                ("org.kde.kcalc", "KCalc", "accessories-calculator", true),
                ("firefox", "Firefox", "firefox", false),
                ("org.kde.okular", "Okular", "okular", true),
                ("org.kde.ark", "Ark", "ark", true),
                ("org.kde.filelight", "Filelight", "filelight", true),
                ("org.kde.dolphin", "Dolphin", "system-file-manager", false),
                ("org.kde.konsole", "Konsole", "utilities-terminal", false),
                ("steam", "Steam", "steam", false),
                ("discord", "Discord", "discord", false),
                ("org.qbittorrent.qBittorrent", "qBittorrent", "qbittorrent", false),
                ("spotify-launcher", "Spotify", "spotify-launcher", true),
                ("org.kde.kwrite", "KWrite", "accessories-text-editor", true),
                ("btop", "btop++", "btop", false),
                ("blender", "Blender", "blender", false),
            ];
            let st = json!({
                "figures": [
                    {"id": 1, "name": "Orange", "color": "#ff8a1f"},
                    {"id": 2, "name": "Blue", "color": "#2f8cff"},
                    {"id": 3, "name": "Green", "color": "#2ecc40"},
                    {"id": 4, "name": "Orange", "color": "#ff8a1f"},
                    {"id": 5, "name": "Purple", "color": "#a55cff"},
                ],
                "colors": colors().iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
                "max_figures": 500,
                "size_px": 72, "size_range": [5, 140],
                "sizes": [["Small", 54], ["Medium", 72], ["Large", 96]],
                "fight": "Sometimes",
                "fight_levels": ["Never", "Rarely", "Sometimes", "Often", "All the time"],
                "blur": true, "behind": false, "cursor_fun": true, "push": false,
                "clickthrough": false, "paused": false, "autostart": false,
                "grab": {"enabled": false, "idle": 2.5, "gap": 30.0, "permission": "off"},
                "build": "Sometimes", "build_levels": ["Never", "Rarely", "Sometimes", "Often"],
                "max_buildings": 3, "max_buildings_limit": 8,
                "build_kinds": ["house", "tower", "slide", "swing"],
                "kinds": [["house", "House"], ["tower", "Lookout tower"], ["slide", "Slide"], ["swing", "Swing"]],
                "buildings": [
                    {"index": 0, "kind": "house", "name": "House", "color": "#ff8a1f", "done": true, "fraction": 1.0},
                    {"index": 1, "kind": "tower", "name": "Lookout tower", "color": "#2f8cff", "done": false, "fraction": 0.4},
                ],
                "apps": {"enabled": true, "ui": true, "chat": false, "freq": "Sometimes",
                         "freqs": ["Rarely", "Sometimes", "Often"], "mode": "whitelist",
                         "list": apps.iter().map(|(id, n, i, c)| json!({"id": id, "name": n, "icon": i, "checked": c})).collect::<Vec<_>>()},
            });
            Fake { st, next_id: 6 }
        }

        fn figs(&mut self) -> &mut Vec<Value> {
            self.st["figures"].as_array_mut().unwrap()
        }

        fn add(&mut self, name: &str) {
            let cols = colors();
            let name = if name.is_empty() {
                let used: Vec<String> = self.figs().iter().filter_map(|f| f["name"].as_str().map(String::from)).collect();
                cols.iter().find(|(n, _)| !used.contains(n)).map_or("Orange".to_string(), |(n, _)| n.clone())
            } else {
                name.to_string()
            };
            let color = cols.iter().find(|(n, _)| *n == name).map_or(name.clone(), |(_, c)| c.clone());
            let id = self.next_id;
            self.next_id += 1;
            if self.figs().len() < 500 {
                self.figs().push(json!({"id": id, "name": name, "color": color}));
            }
        }

        fn reindex(&mut self) {
            if let Some(b) = self.st["buildings"].as_array_mut() {
                for (i, s) in b.iter_mut().enumerate() {
                    s["index"] = json!(i);
                }
            }
        }

        pub fn state(&self) -> Value {
            self.st.clone()
        }

        pub fn apply(&mut self, line: &str) -> String {
            let line = line.trim();
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            let rest = rest.trim();
            match verb {
                "state" => {
                    // let unfinished buildings grow a bit
                    if let Some(b) = self.st["buildings"].as_array_mut() {
                        for s in b.iter_mut().filter(|s| s["done"] == false) {
                            let f = (s["fraction"].as_f64().unwrap_or(0.0) + 0.0005).min(1.0);
                            s["fraction"] = json!(f);
                            s["done"] = json!(f >= 1.0);
                        }
                    }
                    return self.st.to_string();
                }
                "status" | "fps" => return "{}".into(),
                "settings" | "show" => {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe).spawn();
                    }
                }
                "add" => self.add(rest),
                "remove" => {
                    let id: i64 = rest.parse().unwrap_or(-1);
                    self.figs().retain(|f| f["id"] != id);
                }
                "remove-all" => self.figs().clear(),
                "count" => {
                    let n = rest.parse::<usize>().unwrap_or(0).min(500);
                    while self.figs().len() < n {
                        self.add("");
                    }
                    self.figs().truncate(n);
                }
                "recolor" => {
                    let (id, name) = rest.split_once(' ').unwrap_or((rest, "Orange"));
                    let id: i64 = id.parse().unwrap_or(-1);
                    let color = colors().into_iter().find(|(n, _)| n == name).map_or(name.to_string(), |(_, c)| c);
                    for f in self.figs().iter_mut().filter(|f| f["id"] == id) {
                        f["name"] = json!(name);
                        f["color"] = json!(color);
                    }
                }
                "set" => {
                    let (key, val) = rest.split_once(' ').unwrap_or((rest, ""));
                    let b = val == "1";
                    let num = val.parse::<f64>().unwrap_or(0.0);
                    match key {
                        "size_px" | "max_buildings" => self.st[key] = json!(num as i64),
                        "fight" | "build" => self.st[key] = json!(val),
                        "blur" | "behind" | "cursor_fun" | "push" | "clickthrough" | "paused" | "autostart" => {
                            self.st[key] = json!(b)
                        }
                        "grab" => {
                            self.st["grab"]["enabled"] = json!(b);
                            self.st["grab"]["permission"] = json!(if b { "ready" } else { "off" });
                        }
                        "grab_idle" => self.st["grab"]["idle"] = json!(num),
                        "grab_gap" => self.st["grab"]["gap"] = json!(num),
                        "build_kind" => {
                            let (k, v) = val.split_once(' ').unwrap_or((val, "0"));
                            let arr = self.st["build_kinds"].as_array_mut().unwrap();
                            arr.retain(|x| x != k);
                            if v == "1" {
                                arr.push(json!(k));
                            }
                        }
                        "apps" => self.st["apps"]["enabled"] = json!(b),
                        "apps_ui" => self.st["apps"]["ui"] = json!(b),
                        "apps_chat" => self.st["apps"]["chat"] = json!(b),
                        "apps_freq" => self.st["apps"]["freq"] = json!(val),
                        "apps_mode" => self.st["apps"]["mode"] = json!(val),
                        "app_checked" => {
                            let (id, v) = val.split_once(' ').unwrap_or((val, "0"));
                            if let Some(l) = self.st["apps"]["list"].as_array_mut() {
                                for a in l.iter_mut().filter(|a| a["id"] == id) {
                                    a["checked"] = json!(v == "1");
                                }
                            }
                        }
                        _ => return format!("unknown setting {key}"),
                    }
                }
                "build" => {
                    let max = self.st["max_buildings"].as_u64().unwrap_or(3) as usize;
                    let kinds = [("house", "House"), ("tower", "Lookout tower"), ("slide", "Slide"), ("swing", "Swing")];
                    let b = self.st["buildings"].as_array_mut().unwrap();
                    if b.len() < max {
                        let (k, n) = kinds[b.len() % kinds.len()];
                        b.push(json!({"kind": k, "name": n, "color": "#2ecc40", "done": false, "fraction": 0.05}));
                    }
                    self.reindex();
                }
                "tear" => {
                    if rest == "all" {
                        self.st["buildings"] = json!([]);
                    } else if let Ok(i) = rest.parse::<usize>() {
                        let b = self.st["buildings"].as_array_mut().unwrap();
                        if i < b.len() {
                            b.remove(i);
                        }
                        self.reindex();
                    }
                }
                "try-grab" | "try-apps" | "rescan-apps" | "act" | "quit" => {}
                _ => return format!("unknown command {verb}"),
            }
            "ok".into()
        }
    }

    struct Feed {
        fake: Arc<Mutex<Fake>>,
        tray: tray::TrayHandle,
        quit: tokio::sync::mpsc::UnboundedSender<()>,
    }

    #[zbus::interface(name = "local.stickmenrs.Feed")]
    impl Feed {
        #[zbus(name = "command")]
        fn command(&self, s: String) -> String {
            if s.trim() != "state" {
                eprintln!("fake-app: dbus: {s}");
            }
            let mut f = self.fake.lock().unwrap();
            let out = f.apply(&s);
            if s.trim() == "quit" {
                let _ = self.quit.send(());
            } else if s.trim() != "state" {
                self.tray.update(f.state());
            }
            out
        }

        #[zbus(name = "feed")]
        fn feed(&self, _s: String) -> i32 {
            0
        }

        #[zbus(name = "pid")]
        fn pid(&self) -> i32 {
            std::process::id() as i32
        }
    }

    pub fn run(secs: Option<u64>) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");
        let fake = Arc::new(Mutex::new(Fake::new()));
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let tray = tray::spawn(rt.handle(), Arc::new(move |c| {
            let _ = cmd_tx.send(c);
        }));
        tray.update(fake.lock().unwrap().state());
        let (quit_tx, mut quit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        rt.block_on(async {
            let conn = zbus::Connection::session().await.expect("session bus");
            conn.object_server()
                .at("/", Feed { fake: fake.clone(), tray: tray.clone(), quit: quit_tx.clone() })
                .await
                .expect("serve");
            if let Err(e) = conn.request_name(super::SERVICE).await {
                eprintln!("fake-app: can't own {}: {e}", super::SERVICE);
                return;
            }
            eprintln!("fake-app: owning {} (pid {})", super::SERVICE, std::process::id());
            let deadline = async {
                match secs {
                    Some(s) => tokio::time::sleep(std::time::Duration::from_secs(s)).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    Some(c) = cmd_rx.recv() => {
                        eprintln!("fake-app: tray: {c}");
                        let mut f = fake.lock().unwrap();
                        f.apply(&c);
                        if c == "quit" { break; }
                        tray.update(f.state());
                    }
                    _ = quit_rx.recv() => break,
                    _ = &mut deadline => break,
                }
            }
            // let the reply to `quit` go out
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        });
        eprintln!("fake-app: bye");
        drop(tray);
        rt.shutdown_timeout(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(tab: Tab) -> (SettingsApp, mpsc::Receiver<Req>, mpsc::Sender<Resp>, egui::Context) {
        let ctx = egui::Context::default();
        let (tx, req_rx) = mpsc::channel();
        let (resp_tx, rx) = mpsc::channel();
        let (_raise_tx, raise_rx) = mpsc::channel();
        let app = SettingsApp::new(Link { tx, rx }, raise_rx, ctx.clone(), tab);
        (app, req_rx, resp_tx, ctx)
    }

    fn cmds(rx: &mpsc::Receiver<Req>) -> Vec<String> {
        rx.try_iter().filter_map(|r| if let Req::Cmd(c, _) = r { Some(c) } else { None }).collect()
    }

    fn polled() -> Value {
        let mut f = fake::Fake::new();
        f.apply("count 40");
        f.state()
    }

    #[test]
    fn drag_is_throttled_and_not_overwritten_by_polls() {
        let (mut app, req, resp, ctx) = app(Tab::Behavior);
        resp.send(Resp::State(polled())).unwrap();
        app.pump(&ctx);
        assert_eq!(vi(&app.st, "/size_px", 0), 72);
        let t0 = Instant::now();
        let mut px = 72;
        while t0.elapsed() < Duration::from_millis(1000) {
            px += 1;
            app.edit("/size_px", json!(px), format!("set size_px {px}"), true);
            resp.send(Resp::State(polled())).unwrap(); // stale poll mid-drag
            app.pump(&ctx);
            std::thread::sleep(Duration::from_millis(16));
        }
        let mut sent = cmds(&req);
        assert!((10..=17).contains(&sent.len()), "{} sends in 1 s", sent.len());
        assert_eq!(vi(&app.st, "/size_px", 0), px, "poll fought the drag");
        std::thread::sleep(MIN_GAP);
        app.pump(&ctx);
        sent.extend(cmds(&req));
        assert_eq!(sent.last(), Some(&format!("set size_px {px}")), "final value not sent");
        std::thread::sleep(HOLD);
        resp.send(Resp::State(polled())).unwrap();
        app.pump(&ctx);
        assert_eq!(vi(&app.st, "/size_px", 0), 72, "app state should win after the hold");
    }

    #[test]
    fn overrides_for_lists() {
        let mut st = polled();
        put(&mut st, "app:firefox", json!(true));
        put(&mut st, "kind:tower", json!(false));
        put(&mut st, "/grab/idle", json!(4.5));
        assert!(st["apps"]["list"].as_array().unwrap().iter().any(|a| a["id"] == "firefox" && a["checked"] == true));
        assert!(!vlist(&st, "/build_kinds").contains(&"tower".to_string()));
        assert_eq!(vf(&st, "/grab/idle", 0.0), 4.5);
        let labels: Vec<String> = figures(&st).iter().map(|f| f.label.clone()).collect();
        assert_eq!(&labels[..5], &["Orange", "Blue", "Green", "Orange 2", "Purple"]);
    }

    #[test]
    fn every_tab_draws() {
        for tab in [Tab::Figures, Tab::Behavior, Tab::Build, Tab::Toys, Tab::Apps] {
            let (mut app, _req, resp, ctx) = app(tab);
            for i in 0..3 {
                if i == 1 {
                    resp.send(Resp::State(polled())).unwrap();
                }
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 560.0))),
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |ui| app.draw(ui));
            }
            assert!(!app.st.is_null());
        }
    }

    /// Drag the real Size slider with synthetic pointer events (60 fps for ~1 s).
    #[test]
    fn slider_drag_through_the_ui() {
        let (mut app, req, resp, ctx) = app(Tab::Behavior);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 560.0));
        let frame = |events: Vec<egui::Event>, app: &mut SettingsApp| {
            let input = egui::RawInput { screen_rect: Some(rect), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| app.draw(ui));
        };
        resp.send(Resp::State(polled())).unwrap();
        frame(vec![], &mut app);
        frame(vec![], &mut app);
        let press = |x: f32, pressed: bool| egui::Event::PointerButton {
            pos: egui::pos2(x, 51.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mv = |x: f32| egui::Event::PointerMoved(egui::pos2(x, 51.0));
        frame(vec![mv(150.0), press(150.0, true)], &mut app);
        let mut x = 150.0;
        for _ in 0..60 {
            x += 3.0;
            if x > 360.0 { x = 360.0; }
            resp.send(Resp::State(polled())).unwrap();
            frame(vec![mv(x)], &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        frame(vec![press(x, false)], &mut app);
        std::thread::sleep(MIN_GAP + Duration::from_millis(5));
        frame(vec![], &mut app);
        let sent: Vec<String> = cmds(&req).into_iter().filter(|c| c.starts_with("set size_px")).collect();
        let shown = vi(&app.st, "/size_px", 0);
        eprintln!("{} sends, last {:?}, shown {shown}", sent.len(), sent.last());
        assert!(sent.len() >= 3 && sent.len() <= 20, "{} sends", sent.len());
        assert_eq!(sent.last(), Some(&format!("set size_px {shown}")));
        assert!(shown > 72, "slider didn't move ({shown})");
    }

    #[test]
    fn icon_is_drawn() {
        let pm = tray::icon_pixmap("#2f8cff", 32);
        let opaque = pm.pixels().iter().filter(|p| p.alpha() > 200).count();
        assert!(opaque > 30, "{opaque} opaque pixels");
        let ic = tray::icon_argb("#2f8cff", 22);
        assert_eq!(ic.data.len(), 22 * 22 * 4);
        assert!(tray::icon_png("#202020", 32).starts_with(b"\x89PNG"));
    }
}
