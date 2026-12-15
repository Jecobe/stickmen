//! The app: owns the world and settings, runs frames, handles commands (from
//! D-Bus, the tray and the settings window) and the mouse.
use std::collections::VecDeque;
use std::process::Child;
use std::time::{Duration, Instant};

use futures_channel::oneshot;
use serde_json::{json, Value};
use smithay_client_toolkit::seat::pointer::CursorIcon;
use tiny_skia::PixmapMut;

use crate::config::Config;
use crate::modes::*;
use crate::overlay::{FrameOpts, IRect, Overlay};
use crate::render::{self, Rgba};
use crate::structures::{self, Structure};
use crate::util::*;
use crate::world::{self, World, FIGHT_LEVELS};
use crate::{act, behave, play, portal, toys};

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
pub const SIZES: [(&str, u32); 3] = [("Small", 54), ("Medium", 72), ("Large", 96)];
pub const SIZE_RANGE: (u32, u32) = (5, 140);
/// No GIL, parallel physics and rendering: far more than Python's 100.
pub const MAX_FIGURES: usize = 10_000;
pub const MAX_BUILDINGS: usize = 1000;
pub const GRAVITY_RANGE: (f32, f32) = (0.05, 4.0);

pub fn color_of(name: &str) -> String {
    COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, c)| c.to_string()).unwrap_or_else(|| name.to_string())
}

pub enum Msg {
    Feed(String),
    Command(String, Option<oneshot::Sender<String>>),
    PortalState(&'static str),
    PortalToken(String),
}

struct Drag {
    fig: u32,
    /// dragging a toy (and which part) instead of a figure
    toy: Option<(u32, toys::Part)>,
    start: (f32, f32),
    t: Instant,
    grabbed: bool,
    hist: Vec<(Instant, f32, f32)>,
}

// ------------------------------------------------------------------ menu
#[derive(Clone)]
pub enum MenuItem {
    Act(&'static str, String),
    Sep,
    Colors,
}

/// The right-click menu for a figure, drawn on the overlay itself.
#[derive(Clone)]
pub struct Menu {
    pub fig: u32,
    pub rect: IRect,
    pub items: Vec<MenuItem>,
    pub hover: Option<usize>,
    pub version: u64,
}

const ROW: i32 = 30;
const SEP: i32 = 9;
const MW: i32 = 210;

impl Menu {
    fn new(fig: u32, x: f32, y: f32, sw: i32, sh: i32) -> Menu {
        let mut items = Vec::new();
        for (l, c) in [
            ("Do a flip", "flip"),
            ("Wave", "wave"),
            ("Dance", "dance"),
            ("Push-ups", "pushups"),
            ("Sit down", "sit"),
            ("Stretch", "stretch"),
            ("Dash", "dash"),
            ("Build something", "build"),
        ] {
            items.push(MenuItem::Act(l, format!("act {fig} {c}")));
        }
        items.push(MenuItem::Colors);
        items.push(MenuItem::Sep);
        items.push(MenuItem::Act("Add a friend", "friend".into()));
        items.push(MenuItem::Act("Remove", format!("remove {fig}")));
        items.push(MenuItem::Sep);
        items.push(MenuItem::Act("Settings…", "settings".into()));
        let h: i32 = items.iter().map(|i| if matches!(i, MenuItem::Sep) { SEP } else { ROW }).sum::<i32>() + 8;
        let mx = (x as i32).min(sw - MW - 4).max(4);
        let my = if (y as i32) + h > sh - 4 { (y as i32 - h).max(4) } else { y as i32 };
        Menu { fig, rect: (mx, my, MW, h), items, hover: None, version: 1 }
    }

    fn row_at(&self, x: f32, y: f32) -> Option<(usize, f32)> {
        let (rx, ry, rw, rh) = self.rect;
        if x < rx as f32 || x >= (rx + rw) as f32 || y < ry as f32 || y >= (ry + rh) as f32 {
            return None;
        }
        let mut cy = ry + 4;
        for (i, it) in self.items.iter().enumerate() {
            let h = if matches!(it, MenuItem::Sep) { SEP } else { ROW };
            if (y as i32) >= cy && (y as i32) < cy + h {
                return Some((i, x - rx as f32));
            }
            cy += h;
        }
        None
    }

    pub fn draw(&self, pm: &mut PixmapMut, ox: f32, oy: f32) {
        let (rx, ry, rw, rh) = self.rect;
        let (x0, y0) = (rx as f32 + ox, ry as f32 + oy);
        if let Some(r) = tiny_skia::Rect::from_xywh(x0 + 0.5, y0 + 0.5, rw as f32 - 1.0, rh as f32 - 1.0) {
            let path = tiny_skia::PathBuilder::from_rect(r);
            pm.fill_path(&path, &render::paint(Rgba(36, 38, 44, 240)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            pm.stroke_path(&path, &render::paint(Rgba(90, 95, 105, 255)), &render::stroke(1.0), tiny_skia::Transform::identity(), None);
        }
        let mut cy = y0 + 4.0;
        for (i, it) in self.items.iter().enumerate() {
            match it {
                MenuItem::Sep => {
                    render::line(pm, (x0 + 10.0, cy + SEP as f32 / 2.0), (x0 + rw as f32 - 10.0, cy + SEP as f32 / 2.0), Rgba(80, 84, 92, 255), 1.0);
                    cy += SEP as f32;
                }
                MenuItem::Act(label, _) => {
                    if self.hover == Some(i) {
                        if let Some(r) = tiny_skia::Rect::from_xywh(x0 + 3.0, cy, rw as f32 - 6.0, ROW as f32) {
                            pm.fill_rect(r, &render::paint(Rgba(61, 174, 233, 200)), tiny_skia::Transform::identity(), None);
                        }
                    }
                    render::text_left(pm, label, x0 + 14.0, cy + ROW as f32 * 0.68, 14.0, Rgba(235, 235, 240, 255));
                    cy += ROW as f32;
                }
                MenuItem::Colors => {
                    let cell = (rw as f32 - 16.0) / COLORS.len() as f32;
                    for (k, (_, c)) in COLORS.iter().enumerate() {
                        let cx = x0 + 8.0 + cell * (k as f32 + 0.5);
                        render::circle(pm, cx, cy + ROW as f32 / 2.0, cell * 0.38 + 1.5, Rgba(0, 0, 0, 140));
                        render::circle(pm, cx, cy + ROW as f32 / 2.0, cell * 0.38, Rgba::parse(c));
                    }
                    cy += ROW as f32;
                }
            }
        }
    }
}

// ------------------------------------------------------------------ app
pub struct App {
    pub world: World,
    pub cfg: Config,
    pub size_px: u32,
    pub paused: bool,
    pub clickthrough: bool,
    pub behind: bool,
    pub quit: bool,
    drag: Option<Drag>,
    last_press: Option<(u32, Instant)>,
    pending_poke: Option<(u32, Instant)>,
    pub portal: Option<tokio::sync::mpsc::UnboundedSender<portal::Cmd>>,
    pub portal_state: &'static str,
    pub tray: Option<crate::tray::TrayHandle>,
    pub rt: tokio::runtime::Handle,
    pub dbus: Option<zbus::Connection>,
    settings_child: Option<Child>,
    last: Instant,
    frame_log: VecDeque<f32>,
    work_log: VecDeque<f32>,
    step_log: VecDeque<f32>,
    present_log: VecDeque<Instant>,
    tray_state: String,
    tray_t: Instant,
    pub t0: Instant,
    /// last time the open menu was used (it closes itself if left alone)
    menu_t: Instant,
    died_seen: u32,
}

impl App {
    pub fn new(cfg: Config, mut world: World, rt: tokio::runtime::Handle) -> App {
        let size_px = cfg.size_px.clamp(SIZE_RANGE.0, SIZE_RANGE.1);
        world.set_size(size_px as f32);
        world.fight = if FIGHT_LEVELS.iter().any(|(n, _)| *n == cfg.fight) { cfg.fight.clone() } else { "Sometimes".into() };
        world.blur = cfg.blur;
        world.gravity = cfg.gravity.clamp(GRAVITY_RANGE.0, GRAVITY_RANGE.1);
        crate::figure::set_gravity(world.gravity);
        world.cursor_fun = cfg.cursor_fun;
        world.push = cfg.push;
        world.grab_enabled = cfg.cursor_grab;
        world.grab_idle = cfg.cursor_idle.clamp(0.5, 120.0);
        world.grab_gap = cfg.cursor_gap.clamp(5.0, 600.0);
        world.grab_next = Instant::now() + Duration::from_secs(8);
        world.build = if structures::BUILD_LEVELS.iter().any(|(n, _)| *n == cfg.build) { cfg.build.clone() } else { "Sometimes".into() };
        world.max_buildings = cfg.max_buildings.min(MAX_BUILDINGS);
        world.build_kinds = cfg.build_kinds.iter().filter(|k| structures::KINDS.contains(&k.as_str())).cloned().collect();
        crate::apps_glue::configure(&mut world, &cfg);
        world.apps.set_runtime(rt.clone());
        let mut app = App {
            size_px,
            paused: false,
            clickthrough: cfg.clickthrough,
            behind: cfg.behind,
            quit: false,
            drag: None,
            last_press: None,
            pending_poke: None,
            portal: None,
            portal_state: "off",
            tray: None,
            rt,
            dbus: None,
            settings_child: None,
            last: Instant::now(),
            frame_log: VecDeque::new(),
            work_log: VecDeque::new(),
            step_log: VecDeque::new(),
            present_log: VecDeque::new(),
            tray_state: String::new(),
            tray_t: Instant::now(),
            t0: Instant::now(),
            menu_t: Instant::now(),
            died_seen: 0,
            world,
            cfg,
        };
        app.load_structures();
        let crew = app.cfg.crew.clone();
        let n = crew.len().max(1);
        let (l, r) = (app.world.left(), app.world.right());
        for (i, name) in crew.iter().enumerate() {
            let span = r - l;
            let x = l + span * (i as f32 + 0.5) / n as f32 + uni(-0.1, 0.1) * span / n as f32;
            app.add_figure(name, Some(x));
        }
        app
    }

    // --- figures ----------------------------------------------------------
    pub fn add_figure(&mut self, name: &str, x: Option<f32>) -> Option<u32> {
        if self.world.count() >= MAX_FIGURES {
            return None;
        }
        if name.eq_ignore_ascii_case("giant") {
            return Some(self.world.add_giant(x));
        }
        Some(self.world.add_figure(&color_of(name), name, x))
    }

    fn next_color(&self) -> String {
        let used: Vec<&str> = self.world.figs().map(|f| f.name.as_str()).collect();
        COLORS.iter().find(|(n, _)| !used.contains(n)).map(|(n, _)| n.to_string()).unwrap_or_else(|| pick(&COLORS).0.to_string())
    }

    fn remove(&mut self, id: u32) {
        if let Some(f) = self.world.fig(id) {
            if f.has_pts {
                let (cx, cy) = f.center();
                self.world.effect(world::EffKind::Poof, cx, cy, 1.2);
            }
        }
        self.world.remove_figure(id);
        if self.drag.as_ref().map(|d| d.fig) == Some(id) {
            self.drag = None;
        }
    }

    pub fn set_count(&mut self, n: usize) {
        let n = n.min(MAX_FIGURES);
        while self.world.count() < n {
            let c = self.next_color();
            self.add_figure(&c, None);
        }
        while self.world.count() > n {
            let id = self.world.figs().last().map(|f| f.id);
            match id {
                Some(id) => self.remove(id),
                None => break,
            }
        }
    }

    // --- saving -------------------------------------------------------------
    pub fn save(&mut self) {
        let w = &self.world;
        let c = &mut self.cfg;
        c.crew = w.figs().map(|f| f.name.clone()).collect();
        c.size_px = self.size_px;
        c.fight = w.fight.clone();
        c.blur = w.blur;
        c.gravity = w.gravity;
        c.behind = self.behind;
        c.cursor_fun = w.cursor_fun;
        c.push = w.push;
        c.clickthrough = self.clickthrough;
        c.cursor_grab = w.grab_enabled;
        c.cursor_idle = w.grab_idle;
        c.cursor_gap = w.grab_gap;
        c.build = w.build.clone();
        c.max_buildings = w.max_buildings;
        c.build_kinds = w.build_kinds.clone();
        c.structures = w.structures.iter().filter(|s| s.alive).map(|s| s.to_json()).collect();
        crate::apps_glue::save_config(w, c);
        c.save();
    }

    fn load_structures(&mut self) {
        let list = self.cfg.structures.clone();
        let (l, r, h) = (self.world.left(), self.world.right(), self.world.h);
        for v in list {
            if let Some(mut s) = Structure::from_json(&v) {
                s.x = s.x.clamp(l + 2.0 * h, r - 2.0 * h);
                self.world.structures.push(s);
            }
        }
        self.world.rebuild();
    }

    // --- frames -------------------------------------------------------------
    pub fn running(&self) -> bool {
        !(self.paused || self.world.fullscreen)
    }

    pub fn tick(&mut self, ov: &mut Overlay) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().clamp(0.001, 0.05);
        push_log(&mut self.frame_log, (now - self.last).as_secs_f32());
        self.last = now;
        if let Some((id, at)) = self.pending_poke {
            if now >= at {
                self.pending_poke = None;
                self.world.with_fig(id, |f, w| f.poke(w));
                self.world.run_cleanups();
            }
        }
        let clock = (now - self.t0).as_secs_f64();
        let t_step = Instant::now();
        if self.running() {
            crate::apps_glue::poll(&mut self.world);
            self.world.cursor_ready = self.portal_state == "ready";
            self.world.step(dt, clock);
        }
        push_log(&mut self.step_log, t_step.elapsed().as_secs_f32());
        let moves: Vec<(f32, f32)> = std::mem::take(&mut self.world.cursor_moves);
        if let Some(p) = &self.portal {
            for (dx, dy) in moves {
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    let _ = p.send(portal::Cmd::Move(dx as f64, dy as f64));
                }
            }
        }
        if self.world.figures_died != self.died_seen {
            self.died_seen = self.world.figures_died;
            self.save();
            self.tray_t = Instant::now() - Duration::from_secs(10);
        }
        if self.world.structures_dirty {
            self.world.structures_dirty = false;
            self.save();
            self.tray_t = Instant::now() - Duration::from_secs(10);
        }
        if let Some(d) = &self.drag {
            if d.grabbed {
                // nothing: positions come from pointer motion
            }
        }
        // an open menu takes clicks everywhere; don't let it sit there blocking the desktop
        if ov.menu.is_some() && self.menu_t.elapsed() > Duration::from_secs(8) {
            ov.menu = None;
        }
        if ov.ready() {
            let opts = FrameOpts {
                blur: self.world.blur,
                hidden: !self.running(),
                clickthrough: self.clickthrough,
                extra_input: ov.menu.as_ref().map(|m| vec![m.rect]).unwrap_or_default(),
                modal: ov.menu.is_some(),
            };
            let was_pending = ov.frame_pending;
            ov.render(&self.world, &opts);
            if ov.frame_pending && !was_pending {
                push_log_i(&mut self.present_log, Instant::now());
            }
        }
        push_log(&mut self.work_log, now.elapsed().as_secs_f32());
        if self.tray_t.elapsed() > Duration::from_millis(500) {
            self.tray_t = Instant::now();
            self.update_tray();
        }
        if let Some(c) = &mut self.settings_child {
            if let Ok(Some(_)) = c.try_wait() {
                self.settings_child = None;
            }
        }
    }

    fn update_tray(&mut self) {
        if self.tray.is_none() {
            return;
        }
        let st = self.state();
        let s = st.to_string();
        if s != self.tray_state {
            self.tray_state = s;
            if let Some(t) = &self.tray {
                t.update(st);
            }
        }
    }

    pub fn open_settings(&mut self) {
        // if it's already open, a second launch just brings that window forward and exits
        if let Ok(exe) = std::env::current_exe() {
            let path = exe.with_file_name("stickmen-rs-settings");
            match std::process::Command::new(&path).stdin(std::process::Stdio::null()).spawn() {
                Ok(c) => {
                    if self.settings_child.is_none() {
                        self.settings_child = Some(c);
                    }
                }
                Err(e) => eprintln!("stickmen-rs: can't start {}: {e}", path.display()),
            }
        }
    }

    pub fn set_grab(&mut self, on: bool) {
        self.world.grab_enabled = on;
        if let Some(p) = &self.portal {
            if on {
                self.world.grab_next = Instant::now() + Duration::from_secs(5);
                let _ = p.send(portal::Cmd::Start(self.cfg.cursor_token.clone()));
            } else {
                let _ = p.send(portal::Cmd::Stop);
            }
        }
    }

    // --- messages -------------------------------------------------------------
    pub fn handle(&mut self, ov: &mut Overlay, msg: Msg) {
        match msg {
            Msg::Feed(s) => {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    let now = (Instant::now() - self.t0).as_secs_f64();
                    self.world.apply_feed(&v, now);
                }
            }
            Msg::Command(c, reply) => {
                let r = self.command(ov, &c);
                if let Some(tx) = reply {
                    let _ = tx.send(r);
                }
            }
            Msg::PortalState(s) => {
                self.portal_state = s;
                self.world.cursor_ready = s == "ready";
            }
            Msg::PortalToken(t) => {
                self.cfg.cursor_token = Some(t);
                self.save();
            }
        }
    }

    pub fn state(&self) -> Value {
        let w = &self.world;
        let figs: Vec<Value> = w.figs().map(|f| json!({"id": f.id, "name": f.name, "color": f.color})).collect();
        let builds: Vec<Value> = w
            .structures
            .iter()
            .filter(|s| s.alive)
            .enumerate()
            .map(|(i, s)| json!({"index": i, "kind": s.kind, "name": structures::name_of(&s.kind), "color": s.color, "done": s.done(), "fraction": s.fraction()}))
            .collect();
        json!({
            "figures": figs,
            "colors": COLORS.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
            "max_figures": MAX_FIGURES,
            "size_px": self.size_px,
            "size_range": [SIZE_RANGE.0, SIZE_RANGE.1],
            "sizes": SIZES.iter().map(|(n, p)| json!([n, p])).collect::<Vec<_>>(),
            "fight": w.fight,
            "fight_levels": FIGHT_LEVELS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            "blur": w.blur, "behind": self.behind, "cursor_fun": w.cursor_fun, "push": w.push,
            "clickthrough": self.clickthrough, "paused": self.paused, "autostart": autostart_path().exists(),
            "grab": {"enabled": w.grab_enabled, "idle": w.grab_idle, "gap": w.grab_gap, "permission": self.portal_state},
            "build": w.build,
            "build_levels": structures::BUILD_LEVELS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            "max_buildings": w.max_buildings, "max_buildings_limit": MAX_BUILDINGS,
            "build_kinds": w.build_kinds,
            "kinds": structures::KINDS.iter().map(|k| json!([k, structures::name_of(k)])).collect::<Vec<_>>(),
            "buildings": builds,
            "apps": crate::apps_glue::state_json(w),
            "gravity": w.gravity,
            "gravity_range": [GRAVITY_RANGE.0, GRAVITY_RANGE.1],
            "toy_kinds": toys::KINDS.iter().map(|k| json!([k.1, k.2])).collect::<Vec<_>>(),
            "toys": w.toys.items.len(),
            "giants": w.figs().filter(|f| f.giant).count(),
        })
    }

    pub fn command(&mut self, ov: &mut Overlay, cmd: &str) -> String {
        let cmd = cmd.trim();
        let (head, rest) = match cmd.split_once(char::is_whitespace) {
            Some((h, r)) => (h, r.trim()),
            None => (cmd, ""),
        };
        let mut changed = true;
        let out: String = match head {
            "state" => {
                changed = false;
                self.state().to_string()
            }
            "show" | "settings" => {
                changed = false;
                self.open_settings();
                "ok".into()
            }
            "add" => {
                let name = if rest.is_empty() { self.next_color() } else { rest.to_string() };
                let name = COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)).map(|(n, _)| n.to_string()).unwrap_or(name);
                let name = if name.eq_ignore_ascii_case("giant") { "Giant".to_string() } else { name };
                if !name.starts_with('#') && name != "Giant" && !COLORS.iter().any(|(n, _)| *n == name) {
                    return format!("unknown color; try one of: {}", COLORS.iter().map(|c| c.0).collect::<Vec<_>>().join(", "));
                }
                match self.add_figure(&name, None) {
                    Some(id) => id.to_string(),
                    None => "too many".into(),
                }
            }
            "friend" => {
                let c = self.next_color();
                self.add_figure(&c, None);
                "ok".into()
            }
            "remove" => {
                if let Ok(id) = rest.parse() {
                    self.remove(id);
                }
                "ok".into()
            }
            "remove-all" => {
                let ids: Vec<u32> = self.world.figs().map(|f| f.id).collect();
                for id in ids {
                    self.remove(id);
                }
                "ok".into()
            }
            "count" => {
                if let Ok(n) = rest.parse::<usize>() {
                    self.set_count(n);
                }
                self.world.count().to_string()
            }
            "recolor" => {
                let mut it = rest.splitn(2, ' ');
                if let (Some(id), Some(name)) = (it.next().and_then(|s| s.parse::<u32>().ok()), it.next()) {
                    if let Some(f) = self.world.fig_mut(id) {
                        f.color = color_of(name);
                        f.name = name.to_string();
                    }
                }
                "ok".into()
            }
            "act" => {
                let mut it = rest.splitn(2, ' ');
                if let (Some(id), Some(what)) = (it.next().and_then(|s| s.parse::<u32>().ok()), it.next()) {
                    let what = what.to_string();
                    self.world.with_fig(id, |f, w| behave::command(f, w, &what));
                    self.world.run_cleanups();
                }
                changed = false;
                "ok".into()
            }
            "set" => {
                let mut it = rest.splitn(2, ' ');
                let key = it.next().unwrap_or("");
                let val = it.next().unwrap_or("").trim();
                self.set(ov, key, val)
            }
            "try-grab" => {
                changed = false;
                if self.try_grab() { "ok".into() } else { format!("can't now (permission: {})", self.portal_state) }
            }
            "try-apps" | "try-app" | "rescan-apps" => crate::apps_glue::command(&mut self.world, head, rest),
            "build" => {
                let kind = if structures::KINDS.contains(&rest) { Some(rest.to_string()) } else { None };
                self.build_now(kind)
            }
            "tear" | "demolish" => {
                let h = self.world.h;
                let fy = self.world.floor.y;
                let idx: Option<usize> = rest.parse().ok();
                let alive: Vec<usize> = (0..self.world.structures.len()).filter(|&i| self.world.structures[i].alive).collect();
                for (k, &i) in alive.iter().enumerate() {
                    if idx.is_none() || idx == Some(k) {
                        let (x, base) = (self.world.structures[i].x, fy);
                        self.world.structures[i].collapse(fy, h);
                        self.world.effect(world::EffKind::Dust, x, base, 2.0);
                    }
                }
                self.world.rebuild();
                "ok".into()
            }
            "toy" => match toys::kind_of(rest) {
                Some(k) => {
                    let mut tb = std::mem::take(&mut self.world.toys);
                    let id = tb.spawn(k, &self.world);
                    self.world.toys = tb;
                    changed = false;
                    id.to_string()
                }
                None => {
                    changed = false;
                    format!("unknown toy; try one of: {}", toys::KINDS.iter().map(|k| k.1).collect::<Vec<_>>().join(", "))
                }
            },
            "toys-clear" => {
                let mut tb = std::mem::take(&mut self.world.toys);
                tb.clear(&mut self.world);
                self.world.toys = tb;
                self.world.run_cleanups();
                changed = false;
                "ok".into()
            }
            "quit" => {
                self.quit = true;
                "bye".into()
            }
            "status" => {
                changed = false;
                let w = &self.world;
                json!({"running": self.running(), "feed": w.have_feed, "cursor": w.cursor, "area": w.area,
                       "windows": w.order.len(), "platforms": w.platforms.len(),
                       "grab": {"enabled": w.grab_enabled, "permission": self.portal_state, "idle_needed": w.grab_idle,
                                "cursor_idle_for": w.idle_time(), "grabber": w.grabber},
                       "figures": w.figs().map(|f| json!({"name": f.name, "x": f.x as i32, "y": f.gy as i32, "mode": f.mode,
                                  "act": f.act_name, "plat": f.plat, "anger": (f.anger * 100.0).round() / 100.0})).collect::<Vec<_>>()})
                .to_string()
            }
            "fps" => {
                changed = false;
                let med = |v: &VecDeque<f32>| {
                    let mut s: Vec<f32> = v.iter().cloned().collect();
                    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    if s.is_empty() { 0.0 } else { s[s.len() / 2] * 1000.0 }
                };
                let p = &self.present_log;
                let fps = if p.len() > 2 { (p.len() - 1) as f32 / (*p.back().unwrap() - *p.front().unwrap()).as_secs_f32() } else { 0.0 };
                let st = ov.stats;
                json!({"tick_ms_median": med(&self.frame_log), "work_ms_median": med(&self.work_log), "step_ms": med(&self.step_log),
                       "presented_fps": fps, "figures": self.world.count(), "sprites_drawn_last": st.sprites_drawn,
                       "draw_ms_last": st.draw_ms, "composite_ms_last": st.composite_ms, "copy_ms_last": st.copy_ms,
                       "damage_px_last": st.damage_px, "threads": rayon::current_num_threads()})
                .to_string()
            }
            "fling" => {
                let ids: Vec<u32> = self.world.figs().filter(|f| f.mode == GROUND).map(|f| f.id).collect();
                if let Some(&id) = ids.first() {
                    self.world.with_fig(id, |f, _w| f.to_rag(pick_sign() * 1600.0, -1400.0, 6.0, true, None, 0.0));
                }
                changed = false;
                "ok".into()
            }
            "nudge" => {
                let v: Vec<f64> = rest.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                if v.len() == 2 {
                    if let Some(p) = &self.portal {
                        let _ = p.send(portal::Cmd::Move(v[0], v[1]));
                    }
                }
                changed = false;
                self.portal_state.to_string()
            }
            "layer" => {
                if !rest.is_empty() {
                    let b = matches!(rest, "back" | "behind" | "bottom");
                    self.behind = b;
                    ov.set_behind(b);
                }
                if self.behind { "behind".into() } else { "front".into() }
            }
            _ => {
                changed = false;
                "?".into()
            }
        };
        if changed {
            self.save();
            self.tray_t = Instant::now() - Duration::from_secs(10);
        }
        out
    }

    fn set(&mut self, ov: &mut Overlay, key: &str, val: &str) -> String {
        let on = matches!(val, "1" | "true" | "on" | "yes");
        let w = &mut self.world;
        match key {
            "size_px" => {
                if let Ok(px) = val.parse::<u32>() {
                    self.size_px = px.clamp(SIZE_RANGE.0, SIZE_RANGE.1);
                    w.set_size(self.size_px as f32);
                }
            }
            "fight" => {
                if FIGHT_LEVELS.iter().any(|(n, _)| *n == val) {
                    w.fight = val.into();
                }
            }
            "blur" => w.blur = on,
            "gravity" => {
                if let Ok(gv) = val.parse::<f32>() {
                    w.gravity = gv.clamp(GRAVITY_RANGE.0, GRAVITY_RANGE.1);
                    crate::figure::set_gravity(w.gravity);
                }
            }
            "behind" => {
                self.behind = on;
                ov.set_behind(on);
            }
            "cursor_fun" => w.cursor_fun = on,
            "push" => w.push = on,
            "clickthrough" => self.clickthrough = on,
            "paused" => self.paused = on,
            "autostart" => set_autostart(on),
            "grab" => self.set_grab(on),
            "grab_idle" => {
                if let Ok(s) = val.parse::<f32>() {
                    w.grab_idle = s.clamp(0.5, 120.0);
                }
            }
            "grab_gap" => {
                if let Ok(s) = val.parse::<f32>() {
                    w.grab_gap = s.clamp(5.0, 600.0);
                    let cap = Instant::now() + Duration::from_secs_f32(w.grab_gap);
                    if w.grab_next > cap {
                        w.grab_next = cap;
                    }
                }
            }
            "build" => {
                if structures::BUILD_LEVELS.iter().any(|(n, _)| *n == val) {
                    w.build = val.into();
                }
            }
            "max_buildings" => {
                if let Ok(n) = val.parse::<usize>() {
                    w.max_buildings = n.min(MAX_BUILDINGS);
                }
            }
            "build_kind" => {
                let mut it = val.split_whitespace();
                if let (Some(k), Some(v)) = (it.next(), it.next()) {
                    let mut kinds: Vec<String> = w.build_kinds.iter().filter(|x| *x != k).cloned().collect();
                    if v == "1" && structures::KINDS.contains(&k) {
                        kinds.push(k.to_string());
                    }
                    w.build_kinds = structures::KINDS.iter().filter(|x| kinds.iter().any(|y| y == *x)).map(|s| s.to_string()).collect();
                }
            }
            _ => return crate::apps_glue::set(w, key, val),
        }
        "ok".into()
    }

    fn try_grab(&mut self) -> bool {
        if self.portal_state != "ready" || self.world.cursor.is_none() {
            return false;
        }
        let cx = self.world.cursor.unwrap().0;
        let mut best: Option<(u32, f32)> = None;
        let ids: Vec<u32> = self.world.figs().map(|f| f.id).collect();
        for id in ids {
            let ok = self.world.with_fig(id, |f, w| behave::can_grab_cursor(f, w, true)).unwrap_or(false);
            if ok {
                let d = (self.world.fig(id).unwrap().x - cx).abs();
                if best.map(|b| d < b.1).unwrap_or(true) {
                    best = Some((id, d));
                }
            }
        }
        let Some((id, _)) = best else { return false };
        if let Some(f) = self.world.fig_mut(id) {
            f.ovr_t = 0.0;
            f.start(act::boxed(behave::a_grab_cursor()), "grab_cursor");
        }
        true
    }

    fn build_now(&mut self, kind: Option<String>) -> String {
        let cands: Vec<u32> = self
            .world
            .figs()
            .filter(|f| f.mode == GROUND && f.plat == "floor" && !matches!(f.act_name, "build" | "knocked" | "spar" | "grab_cursor" | "app"))
            .map(|f| f.id)
            .collect();
        if cands.is_empty() {
            return "nobody is free".into();
        }
        let id = pick(&cands);
        let f = self.world.fig_mut(id).unwrap();
        f.ovr_t = 0.0;
        f.start(act::boxed(play::a_build(None, kind)), "build");
        let name = f.name.clone();
        self.world.run_cleanups();
        format!("{name} is on it")
    }

    // --- mouse ------------------------------------------------------------------
    pub fn dragging(&self) -> bool {
        self.drag.as_ref().map(|d| d.grabbed).unwrap_or(false)
    }

    pub fn pointer_press(&mut self, ov: &mut Overlay, x: f32, y: f32, button: u32) {
        const LEFT: u32 = 0x110;
        const RIGHT: u32 = 0x111;
        if let Some(m) = ov.menu.clone() {
            let hit = m.row_at(x, y);
            ov.menu = None;
            ov.set_cursor(CursorIcon::Grab);
            if let Some((i, rx)) = hit {
                match &m.items[i] {
                    MenuItem::Act(_, c) => {
                        let c = c.clone();
                        self.command(ov, &c);
                    }
                    MenuItem::Colors => {
                        let cell = (MW as f32 - 16.0) / COLORS.len() as f32;
                        let k = (((rx - 8.0) / cell).floor().max(0.0) as usize).min(COLORS.len() - 1);
                        self.command(ov, &format!("recolor {} {}", m.fig, COLORS[k].0));
                    }
                    MenuItem::Sep => {}
                }
            }
            return;
        }
        if let Some((tid, part)) = self.world.toys.at(x, y) {
            if button == RIGHT {
                // right-click a toy: gone
                let mut tb = std::mem::take(&mut self.world.toys);
                tb.remove(tid, &mut self.world);
                self.world.toys = tb;
            } else if button == LEFT {
                let now = Instant::now();
                self.drag = Some(Drag { fig: 0, toy: Some((tid, part)), start: (x, y), t: now, grabbed: false, hist: vec![(now, x, y)] });
            }
            return;
        }
        let Some(id) = ov.figure_at(&self.world, x, y) else { return };
        if button == RIGHT {
            ov.menu = Some(Menu::new(id, x, y, ov.width as i32, ov.height as i32));
            self.menu_t = Instant::now();
            ov.set_cursor(CursorIcon::Default);
            return;
        }
        if button != LEFT {
            return;
        }
        let now = Instant::now();
        // a second click on the same figure soon after = double click: flip
        if let Some((pid, t)) = self.last_press {
            if pid == id && now - t < Duration::from_millis(400) {
                self.last_press = None;
                self.pending_poke = None;
                self.world.with_fig(id, |f, w| behave::command(f, w, "flip"));
                self.world.run_cleanups();
                return;
            }
        }
        self.last_press = Some((id, now));
        self.drag = Some(Drag { fig: id, toy: None, start: (x, y), t: now, grabbed: false, hist: vec![(now, x, y)] });
    }

    pub fn pointer_motion(&mut self, ov: &mut Overlay, x: f32, y: f32) {
        if let Some(m) = &mut ov.menu {
            self.menu_t = Instant::now();
            let h = m.row_at(x, y).map(|(i, _)| i).filter(|&i| matches!(m.items[i], MenuItem::Act(..)));
            if h != m.hover {
                m.hover = h;
                m.version += 1;
            }
            return;
        }
        let Some(d) = &mut self.drag else { return };
        let now = Instant::now();
        d.hist.push((now, x, y));
        d.hist.retain(|h| (now - h.0).as_secs_f32() < 0.15);
        if let Some((tid, part)) = d.toy {
            let (sx, sy) = d.start;
            if !d.grabbed && (hypot(x - sx, y - sy) > 5.0 || (now - d.t).as_secs_f32() > 0.25) {
                d.grabbed = true;
                ov.set_cursor(CursorIcon::Grabbing);
            }
            if !d.grabbed {
                return;
            }
            let (vx, vy) = drag_velocity(&d.hist);
            let top = self.world.top();
            if let Some(t) = self.world.toys.get_mut(tid) {
                match part {
                    toys::Part::Muzzle => {
                        let (px, py) = t.pivot();
                        t.aim = (y - py).atan2(x - px).clamp(-std::f32::consts::PI - 0.25, 0.25);
                    }
                    toys::Part::Anchor => {
                        t.anchor = (x, y.max(top + 6.0));
                    }
                    toys::Part::Body => {
                        t.held = true;
                        let (mut nx, mut ny) = (x, y);
                        if t.kind == toys::Kind::Wrecker {
                            // the chain still holds it
                            let (ax, ay) = t.anchor;
                            let d = hypot(nx - ax, ny - ay).max(1.0);
                            if d > t.rope {
                                nx = ax + (nx - ax) / d * t.rope;
                                ny = ay + (ny - ay) / d * t.rope;
                            }
                        }
                        t.x = nx;
                        t.y = ny;
                        t.vx = vx;
                        t.vy = vy;
                    }
                }
                t.version += 1;
            }
            return;
        }
        let id = d.fig;
        if !d.grabbed {
            let (sx, sy) = d.start;
            if hypot(x - sx, y - sy) > 5.0 || (now - d.t).as_secs_f32() > 0.25 {
                d.grabbed = true;
                self.last_press = None;
                self.world.with_fig(id, |f, _w| {
                    let j = f.nearest_joint(sx, sy);
                    f.grab(j, (x, y));
                });
                self.world.run_cleanups();
                ov.set_cursor(CursorIcon::Grabbing);
            }
        }
        if self.dragging() {
            if let Some(f) = self.world.fig_mut(id) {
                if f.mode == HELD {
                    f.grip_pos = (x, y);
                }
            }
        }
    }

    pub fn pointer_release(&mut self, ov: &mut Overlay, _x: f32, _y: f32, button: u32) {
        if button != 0x110 {
            return;
        }
        let Some(d) = self.drag.take() else { return };
        ov.set_cursor(CursorIcon::Grab);
        if let Some((tid, part)) = d.toy {
            let mut tb = std::mem::take(&mut self.world.toys);
            if d.grabbed {
                if part == toys::Part::Body {
                    let (vx, vy) = drag_velocity(&d.hist);
                    let mut at = None;
                    if let Some(t) = tb.get_mut(tid) {
                        t.held = false;
                        t.vx = vx;
                        t.vy = vy;
                        t.thrown_t = 3.0;
                        if t.kind == toys::Kind::Bomb && hypot(vx, vy) > 500.0 {
                            t.armed = 3.0;
                        }
                        if matches!(t.kind, toys::Kind::Ball | toys::Kind::Shot | toys::Kind::Bomb | toys::Kind::Torch | toys::Kind::Lava | toys::Kind::Water) {
                            at = Some((t.x, t.y));
                        }
                    }
                    let into = at.and_then(|(px, py)| tb.cannon_near(px, py, tid));
                    if let Some(c) = into {
                        if let Some(toy) = toys::take(&mut tb, tid) {
                            tb.load_cannon(c, toys::Load::Toy(toy));
                        }
                    }
                }
            } else {
                // a click
                let kind = tb.get(tid).map(|t| t.kind);
                match kind {
                    Some(toys::Kind::Cannon) => tb.fire(tid, &mut self.world),
                    Some(toys::Kind::Bomb) => {
                        if let Some(t) = tb.get_mut(tid) {
                            if t.fuse <= 0.0 {
                                t.fuse = 2.5;
                                t.thrown_t = 4.0;
                            }
                        }
                    }
                    Some(toys::Kind::Torch) => {
                        if let Some(t) = tb.get_mut(tid) {
                            t.lit = !t.lit;
                            t.version += 1;
                        }
                    }
                    Some(toys::Kind::Lava) | Some(toys::Kind::Water) => tb.splash(tid),
                    Some(toys::Kind::Ball) | Some(toys::Kind::Shot) => {
                        if let Some(t) = tb.get_mut(tid) {
                            t.vy = -700.0;
                            t.vx += uni(-120.0, 120.0);
                            t.on_ground = false;
                        }
                    }
                    _ => {}
                }
            }
            self.world.toys = tb;
            self.world.run_cleanups();
            return;
        }
        if d.grabbed {
            let now = Instant::now();
            let hist: Vec<&(Instant, f32, f32)> = d.hist.iter().filter(|h| (now - h.0).as_secs_f32() < 0.08).collect();
            let (mut vx, mut vy) = (0.0, 0.0);
            if hist.len() >= 2 {
                let (a, b) = (hist[0], hist[hist.len() - 1]);
                let dt = (b.0 - a.0).as_secs_f32();
                if dt > 0.004 {
                    vx = (b.1 - a.1) / dt;
                    vy = (b.2 - a.2) / dt;
                }
            }
            let pos = self.world.fig(d.fig).map(|f| f.pts[crate::poses::HIP]);
            let cannon = pos.and_then(|(px, py)| self.world.toys.cannon_near(px, py, 0));
            if let (Some(c), false) = (cannon, self.world.fig(d.fig).map(|f| f.giant).unwrap_or(true)) {
                if self.world.toys.load_cannon(c, toys::Load::Fig(d.fig)) {
                    if let Some(f) = self.world.fig_mut(d.fig) {
                        f.stop("stowed");
                        f.mode = RAG;
                        f.grip = None;
                        f.stowed = Some(c);
                    }
                }
            } else if let Some(f) = self.world.fig_mut(d.fig) {
                f.release(vx, vy);
            }
            self.world.run_cleanups();
        } else {
            self.pending_poke = Some((d.fig, Instant::now() + Duration::from_millis(400)));
        }
    }

    pub fn pointer_leave(&mut self, _ov: &mut Overlay) {}

    pub fn shutdown(&mut self) {
        self.save();
        if let Some(p) = &self.portal {
            let _ = p.send(portal::Cmd::Stop);
        }
        if let Some(c) = &self.dbus {
            let c = c.clone();
            let _ = self.rt.block_on(async move {
                crate::dbus::unload_kwin_script(&c).await;
            });
        }
        if let Some(mut c) = self.settings_child.take() {
            let _ = c.kill();
        }
        crate::apps_glue::shutdown(&mut self.world);
    }
}

/// The mouse's velocity over the last ~80 ms of a drag.
fn drag_velocity(hist: &[(Instant, f32, f32)]) -> (f32, f32) {
    let now = Instant::now();
    let h: Vec<&(Instant, f32, f32)> = hist.iter().filter(|h| (now - h.0).as_secs_f32() < 0.08).collect();
    if h.len() >= 2 {
        let (a, b) = (h[0], h[h.len() - 1]);
        let dt = (b.0 - a.0).as_secs_f32();
        if dt > 0.004 {
            return ((b.1 - a.1) / dt, (b.2 - a.2) / dt);
        }
    }
    (0.0, 0.0)
}

fn push_log(v: &mut VecDeque<f32>, x: f32) {
    if v.len() >= 600 {
        v.pop_front();
    }
    v.push_back(x);
}

fn push_log_i(v: &mut VecDeque<Instant>, x: Instant) {
    if v.len() >= 600 {
        v.pop_front();
    }
    v.push_back(x);
}

pub fn autostart_path() -> std::path::PathBuf {
    dirs::config_dir().unwrap_or_default().join("autostart").join("stickmen.desktop")
}

fn set_autostart(on: bool) {
    let p = autostart_path();
    if on {
        // from an AppImage, start the .AppImage file itself (the running copy lives in a temporary mount)
        let exe = std::env::var("APPIMAGE")
            .ok()
            .filter(|p| !p.is_empty())
            .or_else(|| std::env::current_exe().ok().map(|e| e.display().to_string()))
            .unwrap_or_else(|| "stickmen-rs".into());
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(
            &p,
            format!("[Desktop Entry]\nType=Application\nName=Stickmen\nComment=Stick figures that live on your desktop\nExec={exe}\nIcon=stickmen\nTerminal=false\nCategories=Game;Amusement;\n"),
        );
    } else {
        let _ = std::fs::remove_file(p);
    }
}
