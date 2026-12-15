//! Tray icon and menu (StatusNotifierItem via ksni), like the Python
//! `build_menu` / `on_tray` / `_toggle`, plus the little waving figure icon
//! (`render.icon_pixmap`).
//!
//! The tray only speaks the command protocol (see DESIGN.md): every menu
//! action is turned into a command string and handed to `send`. The app pushes
//! the `state` JSON back with [`TrayHandle::update`] whenever something changes
//! and the menu is rebuilt from it.
//!
//! This file is also compiled into `stickmen-rs-settings` (via `#[path]`) for
//! the icon drawing, so it only uses `super::poses` from the main crate.
use super::poses as P;
use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub type SendFn = Arc<dyn Fn(String) + std::marker::Send + Sync>;

/// Fallbacks used until the first `update` (same as the Python constants).
pub const COLORS: [(&str, &str); 10] = [
    ("Orange", "#ff8a1f"),
    ("Blue", "#2f8cff"),
    ("Green", "#2ecc40"),
    ("Red", "#ff3b3b"),
    ("Yellow", "#ffd21f"),
    ("Purple", "#a55cff"),
    ("Pink", "#ff5fb0"),
    ("Cyan", "#22d3ee"),
    ("White", "#f2f2f2"),
    ("Black", "#202020"),
];
const FIGHT_LEVELS: [&str; 5] = ["Never", "Rarely", "Sometimes", "Often", "All the time"];
const BUILD_LEVELS: [&str; 4] = ["Never", "Rarely", "Sometimes", "Often"];
const SIZES: [(&str, i64); 3] = [("Small", 54), ("Medium", 72), ("Large", 96)];

// ------------------------------------------------------------------ the icon

/// "#rrggbb" (or "#rgb") -> (r, g, b). Unknown strings give orange.
pub fn parse_hex(c: &str) -> (u8, u8, u8) {
    let h = c.trim().trim_start_matches('#');
    let v = |s: &str| u8::from_str_radix(s, 16).ok();
    let rgb = match h.len() {
        6 => (v(&h[0..2]), v(&h[2..4]), v(&h[4..6])),
        3 => (
            v(&h[0..1]).map(|x| x * 17),
            v(&h[1..2]).map(|x| x * 17),
            v(&h[2..3]).map(|x| x * 17),
        ),
        _ => (None, None, None),
    };
    match rgb {
        (Some(r), Some(g), Some(b)) => (r, g, b),
        _ => (0xff, 0x8a, 0x1f),
    }
}

/// Qt's `outline_for`: dark outline for light colours, light outline for dark ones.
fn outline_for(r: u8, g: u8, b: u8) -> (u8, u8, u8, u8) {
    let mx = r.max(g).max(b) as u32;
    let mn = r.min(g).min(b) as u32;
    if (mx + mn) / 2 > 80 { (0, 0, 0, 120) } else { (255, 255, 255, 150) }
}

/// QColor::darker(135): HSV value / 1.35 (with hue and saturation kept every
/// channel scales the same).
fn darker(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let d = |c: u8| ((c as u32 * 100 + 67) / 135) as u8;
    (d(r), d(g), d(b))
}

const BACK: [&[usize]; 2] = [&[P::HIP, P::BKNEE, P::BFOOT], &[P::SH, P::BELBOW, P::BHAND]];
const FRONT: [&[usize]; 3] = [&[P::HIP, P::NECKJ], &[P::HIP, P::FKNEE, P::FFOOT], &[P::SH, P::FELBOW, P::FHAND]];

fn chains(pb: &mut PathBuilder, pts: &P::Pts, chains: &[&[usize]], ox: f32, oy: f32) {
    for ch in chains {
        let (x0, y0) = pts[ch[0]];
        pb.move_to(x0 + ox, y0 + oy);
        for &j in &ch[1..] {
            pb.line_to(pts[j].0 + ox, pts[j].1 + oy);
        }
    }
}

fn paint(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, a);
    p.anti_alias = true;
    p
}

/// A little waving stick figure for the tray / menus (render.py `icon_pixmap`).
/// Premultiplied RGBA, like every tiny-skia pixmap.
pub fn icon_pixmap(color: &str, size: u32) -> Pixmap {
    let size = size.max(1);
    let mut pm = Pixmap::new(size, size).expect("icon size");
    let s = size as f32;
    let h = s * 0.86;
    let pts = P::fk(&P::wave(0.6), h, 1.0);
    let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for &(x, y) in pts.iter() {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let ox = s / 2.0 - (x0 + x1) / 2.0;
    let oy = s / 2.0 - (y0 - P::HEAD_R * h + y1 + P::LINE * h / 2.0) / 2.0;

    let (r, g, b) = parse_hex(color);
    let (br, bg, bb) = darker(r, g, b);
    let (or, og, ob, oa) = outline_for(r, g, b);
    let lw = P::LINE * h;
    let head = (pts[P::HEAD].0 + ox, pts[P::HEAD].1 + oy);
    let hr = P::HEAD_R * h;
    let stroke = |w: f32| Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    let id = Transform::identity();

    // One path for the outline so overlapping strokes don't darken twice.
    let mut pb = PathBuilder::new();
    chains(&mut pb, &pts, &BACK, ox, oy);
    chains(&mut pb, &pts, &FRONT, ox, oy);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint(or, og, ob, oa), &stroke(lw + 2.6), id, None);
    }
    if let Some(c) = PathBuilder::from_circle(head.0, head.1, hr + 1.3) {
        pm.fill_path(&c, &paint(or, og, ob, oa), FillRule::Winding, id, None);
    }
    for (set, (cr, cg, cb)) in [(&BACK[..], (br, bg, bb)), (&FRONT[..], (r, g, b))] {
        let mut pb = PathBuilder::new();
        chains(&mut pb, &pts, set, ox, oy);
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &paint(cr, cg, cb, 255), &stroke(lw), id, None);
        }
    }
    if let Some(c) = PathBuilder::from_circle(head.0, head.1, hr) {
        pm.fill_path(&c, &paint(r, g, b, 255), FillRule::Winding, id, None);
    }
    pm
}

/// The icon as ARGB32 in network byte order (not premultiplied), for
/// StatusNotifierItem pixmaps.
pub fn icon_argb(color: &str, size: u32) -> ksni::Icon {
    let pm = icon_pixmap(color, size);
    let mut data = Vec::with_capacity(pm.data().len());
    for px in pm.pixels() {
        let c = px.demultiply();
        data.extend_from_slice(&[c.alpha(), c.red(), c.green(), c.blue()]);
    }
    ksni::Icon { width: size as i32, height: size as i32, data }
}

/// The icon as PNG bytes (for menu items).
pub fn icon_png(color: &str, size: u32) -> Vec<u8> {
    icon_pixmap(color, size).encode_png().unwrap_or_default()
}

// ------------------------------------------------------------------ the tray

struct StickTray {
    send: SendFn,
    state: Value,
    /// PNG menu icons by colour string.
    icons: HashMap<String, Vec<u8>>,
    /// Tray pixmaps, drawn once.
    pixmaps: Vec<ksni::Icon>,
}

fn s_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

impl StickTray {
    fn colors(&self) -> Vec<(String, String)> {
        let from_state: Vec<(String, String)> = self.state["colors"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        if from_state.is_empty() {
            COLORS.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect()
        } else {
            from_state
        }
    }

    fn levels(&self, key: &str, fallback: &[&str]) -> Vec<String> {
        let l = s_list(&self.state[key]);
        if l.is_empty() { fallback.iter().map(|s| s.to_string()).collect() } else { l }
    }

    fn sizes(&self) -> Vec<(String, i64)> {
        let l: Vec<(String, i64)> = self.state["sizes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_i64()?)))
                    .collect()
            })
            .unwrap_or_default();
        if l.is_empty() { SIZES.iter().map(|(n, px)| (n.to_string(), *px)).collect() } else { l }
    }

    fn flag(&self, ptr: &str) -> bool {
        self.state.pointer(ptr).and_then(Value::as_bool).unwrap_or(false)
    }

    fn icon(&self, color: &str) -> Vec<u8> {
        self.icons.get(color).cloned().unwrap_or_default()
    }

    fn set_state(&mut self, v: Value) {
        self.state = v;
        let mut want: Vec<String> = self.colors().into_iter().map(|(_, c)| c).collect();
        if let Some(figs) = self.state["figures"].as_array() {
            want.extend(figs.iter().filter_map(|f| f["color"].as_str().map(String::from)));
        }
        for c in want {
            self.icons.entry(c).or_insert_with_key(|c| icon_png(c, 32));
        }
    }

    /// Set a value in the local copy of the state so the menu shows the change
    /// right away (the app's next `update` confirms it).
    fn poke(&mut self, ptr: &str, v: Value) {
        if self.state.is_null() {
            self.state = json!({});
        }
        let mut cur = &mut self.state;
        for part in ptr.trim_start_matches('/').split('/') {
            if !cur.is_object() {
                *cur = json!({});
            }
            cur = cur.as_object_mut().unwrap().entry(part.to_string()).or_insert(Value::Null);
        }
        *cur = v;
    }
}

/// `_toggle`: a checkable item that sends `set <key> 0|1`.
fn toggle(label: &str, checked: bool, key: &'static str, ptr: &'static str) -> MenuItem<StickTray> {
    CheckmarkItem {
        label: label.into(),
        checked,
        activate: Box::new(move |t: &mut StickTray| {
            let on = !t.flag(ptr);
            t.poke(ptr, Value::Bool(on));
            (t.send)(format!("set {key} {}", on as u8));
        }),
        ..Default::default()
    }
    .into()
}

fn item(label: impl Into<String>, cmd: String) -> MenuItem<StickTray> {
    StandardItem { label: label.into(), activate: Box::new(move |t: &mut StickTray| (t.send)(cmd.clone())), ..Default::default() }
        .into()
}

/// Menu labels treat '_' as a mnemonic marker; keep names literal.
fn lit(s: &str) -> String {
    s.replace('_', "__")
}

impl ksni::Tray for StickTray {
    fn id(&self) -> String {
        "stickmen-rs".into()
    }

    fn title(&self) -> String {
        "Stickmen".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "Stickmen".into(), ..Default::default() }
    }

    /// Left click: open the settings window.
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.send)("settings".into());
    }

    /// Middle click: add a figure (next unused colour).
    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        (self.send)("add".into());
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let colors = self.colors();
        let figs: Vec<(i64, String, String)> = self.state["figures"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| {
                        Some((
                            f["id"].as_i64()?,
                            f["name"].as_str().unwrap_or("").to_string(),
                            f["color"].as_str().unwrap_or("#ff8a1f").to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut m: Vec<MenuItem<Self>> = Vec::new();
        m.push(item("Settings…", "settings".into()));
        m.push(MenuItem::Separator);

        // Add a stick figure ▸
        let mut add: Vec<MenuItem<Self>> = colors
            .iter()
            .map(|(name, col)| {
                StandardItem {
                    label: lit(name),
                    icon_data: self.icon(col),
                    activate: Box::new({
                        let cmd = format!("add {name}");
                        move |t: &mut Self| (t.send)(cmd.clone())
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();
        add.push(MenuItem::Separator);
        add.push(
            StandardItem {
                label: "Random color".into(),
                activate: Box::new(|t: &mut Self| {
                    use rand::RngExt;
                    let c = t.colors();
                    if !c.is_empty() {
                        let i = rand::rng().random_range(0..c.len());
                        (t.send)(format!("add {}", c[i].0));
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        add.push(MenuItem::Separator);
        add.push(
            StandardItem {
                label: "Giant (10× size, smashes everyone)".into(),
                icon_data: self.icon("#7a1f1f"),
                activate: Box::new(|t: &mut Self| (t.send)("add Giant".into())),
                ..Default::default()
            }
            .into(),
        );
        m.push(SubMenu { label: "Add a stick figure".into(), submenu: add, ..Default::default() }.into());

        // Remove ▸
        let mut rem: Vec<MenuItem<Self>> = figs
            .iter()
            .map(|(id, name, col)| {
                StandardItem {
                    label: lit(name),
                    icon_data: self.icon(col),
                    activate: Box::new({
                        let cmd = format!("remove {id}");
                        move |t: &mut Self| (t.send)(cmd.clone())
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();
        if !figs.is_empty() {
            rem.push(MenuItem::Separator);
            rem.push(item("Remove all", "remove-all".into()));
        }
        m.push(SubMenu { label: "Remove".into(), enabled: !figs.is_empty(), submenu: rem, ..Default::default() }.into());
        m.push(MenuItem::Separator);

        // Fighting ▸
        let fights = self.levels("fight_levels", &FIGHT_LEVELS);
        let cur = self.state["fight"].as_str().unwrap_or("");
        m.push(
            SubMenu {
                label: "Fighting".into(),
                submenu: vec![
                    RadioGroup {
                        selected: fights.iter().position(|n| n == cur).unwrap_or(usize::MAX),
                        select: Box::new(|t: &mut Self, i| {
                            if let Some(n) = t.levels("fight_levels", &FIGHT_LEVELS).get(i).cloned() {
                                t.poke("/fight", Value::String(n.clone()));
                                (t.send)(format!("set fight {n}"));
                            }
                        }),
                        options: fights.iter().map(|n| RadioItem { label: lit(n), ..Default::default() }).collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        // Buildings ▸
        let builds = self.levels("build_levels", &BUILD_LEVELS);
        let cur = self.state["build"].as_str().unwrap_or("");
        m.push(
            SubMenu {
                label: "Buildings".into(),
                submenu: vec![
                    item("Build something now", "build".into()),
                    item("Tear them all down", "tear all".into()),
                    MenuItem::Separator,
                    RadioGroup {
                        selected: builds.iter().position(|n| n == cur).unwrap_or(usize::MAX),
                        select: Box::new(|t: &mut Self, i| {
                            if let Some(n) = t.levels("build_levels", &BUILD_LEVELS).get(i).cloned() {
                                t.poke("/build", Value::String(n.clone()));
                                (t.send)(format!("set build {n}"));
                            }
                        }),
                        options: builds
                            .iter()
                            .map(|n| RadioItem { label: format!("Build: {}", lit(n)), ..Default::default() })
                            .collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        // Toys ▸
        let mut toys: Vec<MenuItem<Self>> = self.state["toy_kinds"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|k| {
                        let (id, label) = (k[0].as_str()?.to_string(), k[1].as_str()?.to_string());
                        Some(item(&label, format!("toy {id}")))
                    })
                    .collect()
            })
            .unwrap_or_default();
        toys.push(MenuItem::Separator);
        toys.push(item("Clear all toys", "toys-clear".into()));
        m.push(SubMenu { label: "Toys".into(), submenu: toys, ..Default::default() }.into());

        // Gravity ▸
        const GRAVITIES: [(&str, f64); 6] =
            [("Floaty (0.1×)", 0.1), ("Moon (0.17×)", 0.17), ("Low (0.5×)", 0.5), ("Normal", 1.0), ("Heavy (2×)", 2.0), ("Crushing (4×)", 4.0)];
        let gnow = self.state["gravity"].as_f64().unwrap_or(1.0);
        m.push(
            SubMenu {
                label: "Gravity".into(),
                submenu: vec![
                    RadioGroup {
                        selected: GRAVITIES.iter().position(|(_, v)| (v - gnow).abs() < 1e-3).unwrap_or(usize::MAX),
                        select: Box::new(|t: &mut Self, i| {
                            if let Some((_, v)) = GRAVITIES.get(i) {
                                t.poke("/gravity", json!(v));
                                (t.send)(format!("set gravity {v}"));
                            }
                        }),
                        options: GRAVITIES.iter().map(|(n, _)| RadioItem { label: n.to_string(), ..Default::default() }).collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        m.push(toggle("Motion blur", self.flag("/blur"), "blur", "/blur"));
        m.push(toggle("Mess with my cursor", self.flag("/cursor_fun"), "cursor_fun", "/cursor_fun"));
        m.push(toggle("My mouse pushes them", self.flag("/push"), "push", "/push"));
        m.push(toggle("Let them open apps and type", self.flag("/apps/enabled"), "apps", "/apps/enabled"));
        m.push(toggle("Click-through (can't grab them)", self.flag("/clickthrough"), "clickthrough", "/clickthrough"));
        m.push(toggle("Stay behind windows", self.flag("/behind"), "behind", "/behind"));

        // Size ▸
        let sizes = self.sizes();
        let px = self.state["size_px"].as_i64().unwrap_or(-1);
        m.push(
            SubMenu {
                label: "Size".into(),
                submenu: vec![
                    RadioGroup {
                        selected: sizes.iter().position(|(_, p)| *p == px).unwrap_or(usize::MAX),
                        select: Box::new(|t: &mut Self, i| {
                            if let Some((_, p)) = t.sizes().get(i).cloned() {
                                t.poke("/size_px", json!(p));
                                (t.send)(format!("set size_px {p}"));
                            }
                        }),
                        options: sizes.iter().map(|(n, _)| RadioItem { label: lit(n), ..Default::default() }).collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );
        m.push(MenuItem::Separator);
        m.push(toggle("Pause (hide them)", self.flag("/paused"), "paused", "/paused"));
        m.push(toggle("Start on login", self.flag("/autostart"), "autostart", "/autostart"));
        m.push(MenuItem::Separator);
        m.push(item("Quit", "quit".into()));
        m
    }
}

// ------------------------------------------------------------------ handle

/// Keeps the tray alive; dropping it removes the tray.
#[derive(Clone)]
pub struct TrayHandle {
    tx: tokio::sync::mpsc::UnboundedSender<Value>,
}

impl TrayHandle {
    /// Rebuild the menu from the `state` JSON. Cheap and non-blocking; can be
    /// called from any thread. Bursts are coalesced.
    pub fn update(&self, state: Value) {
        let _ = self.tx.send(state);
    }
}

/// Start the tray on the given tokio runtime. Menu actions call `send` with a
/// protocol command ("settings", "add Orange", "set fight Often", "remove 3",
/// "quit", ...); `send` is called on a runtime thread and must not block.
pub fn spawn(rt: &tokio::runtime::Handle, send: Arc<dyn Fn(String) + std::marker::Send + Sync>) -> TrayHandle {
    use ksni::TrayMethods;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let pixmaps = [22, 32, 48, 64].iter().map(|&s| icon_argb("#ff8a1f", s)).collect();
    let mut tray = StickTray { send, state: Value::Null, icons: HashMap::new(), pixmaps };
    tray.set_state(Value::Null);
    rt.spawn(async move {
        // Plasma may not be up yet at login: wait for the watcher instead of failing.
        let handle = match tray.assume_sni_available(true).spawn().await {
            Ok(h) => h,
            Err(e) => {
                eprintln!("stickmen: tray unavailable: {e}");
                return;
            }
        };
        while let Some(mut v) = rx.recv().await {
            while let Ok(newer) = rx.try_recv() {
                v = newer;
            }
            if handle.update(move |t| t.set_state(v)).await.is_none() {
                break;
            }
        }
        handle.shutdown().await;
    });
    TrayHandle { tx }
}
