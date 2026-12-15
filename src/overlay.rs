//! The full-screen transparent Wayland layer surface the figures live on.
//!
//! Rendering: every figure, effect and building is a sprite (its own small
//! pixmap) that's redrawn only when it would look different — on all cores at
//! once (rayon). Changed areas of the frame are re-composited in parallel
//! horizontal bands, and only those pixels are copied into the shared-memory
//! buffer and reported to the compositor as damage.
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use rayon::prelude::*;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};
use tiny_skia::Pixmap;
use smithay_client_toolkit::reexports::client::{
    globals::GlobalList,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

use crate::app::App;
use crate::figure::Figure;
use crate::poses as P;
use crate::render;
use crate::world::World;

pub type IRect = (i32, i32, i32, i32); // x, y, w, h

fn inter(a: IRect, b: IRect) -> Option<IRect> {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = (a.0 + a.2).min(b.0 + b.2);
    let y1 = (a.1 + a.3).min(b.1 + b.3);
    if x1 > x0 && y1 > y0 { Some((x0, y0, x1 - x0, y1 - y0)) } else { None }
}

fn union(a: IRect, b: IRect) -> IRect {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = (a.0 + a.2).max(b.0 + b.2);
    let y1 = (a.1 + a.3).max(b.1 + b.3);
    (x0, y0, x1 - x0, y1 - y0)
}

/// Merge rectangles that overlap or nearly touch, so each pixel is redone once.
fn merge_rects(mut rs: Vec<IRect>) -> Vec<IRect> {
    let grow = |r: IRect| (r.0 - 8, r.1 - 8, r.2 + 16, r.3 + 16);
    let mut changed = true;
    while changed {
        changed = false;
        let mut out: Vec<IRect> = Vec::with_capacity(rs.len());
        for r in rs.drain(..) {
            if let Some(o) = out.iter_mut().find(|o| inter(grow(**o), r).is_some()) {
                *o = union(*o, r);
                changed = true;
            } else {
                out.push(r);
            }
        }
        rs = out;
    }
    rs
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Struct(String),
    Fig(u32),
    Eff(u64),
    Toy(u32),
    Liquid,
}

struct Sprite {
    rect: IRect,
    pix: Pixmap,
    z: (u8, u64),
    /// what was last drawn, to skip redraws that would look the same
    sig: Vec<f32>,
    looks: u64,
}

struct Buf {
    buffer: Buffer,
    /// areas changed since this buffer was last drawn
    stale: Vec<IRect>,
}

/// What the app tells the overlay about one frame.
pub struct FrameOpts {
    pub blur: bool,
    /// draw nothing (paused / a fullscreen app)
    pub hidden: bool,
    /// clicks pass through everything
    pub clickthrough: bool,
    /// extra areas that must take input (the figure menu)
    pub extra_input: Vec<IRect>,
    /// the whole screen takes input (a menu is open: clicking elsewhere closes it)
    pub modal: bool,
}

pub struct Overlay {
    pub conn: Connection,
    pub qh: QueueHandle<Main>,
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pub layer: LayerSurface,
    pool: SlotPool,
    bufs: Vec<Buf>,
    pub width: u32,
    pub height: u32,
    pub configured: bool,
    pointer: Option<ThemedPointer>,
    cursor_icon: Option<CursorIcon>,
    pub frame_pending: bool,
    pub last_commit: Instant,
    frame: Option<Pixmap>,
    sprites: HashMap<Key, Sprite>,
    sprite_h: f32,
    input: Vec<IRect>,
    fig_regions: HashMap<u32, (Vec<f32>, Vec<IRect>)>,
    pub behind: bool,
    was_hidden: bool,
    /// set when the overlay must redraw everything (resize)
    full_damage: bool,
    pub menu: Option<crate::app::Menu>,
    pub stats: RenderStats,
    frame_no: u64,
}

#[derive(Default, Clone, Copy)]
pub struct RenderStats {
    pub sprites_drawn: usize,
    pub draw_ms: f32,
    pub composite_ms: f32,
    pub copy_ms: f32,
    pub damage_px: u64,
}

pub struct Main {
    pub app: App,
    pub ov: Overlay,
}

impl Overlay {
    pub fn new(conn: Connection, globals: &GlobalList, qh: &QueueHandle<Main>, behind: bool) -> Overlay {
        let compositor = CompositorState::bind(globals, qh).expect("wl_compositor is not available");
        let layer_shell = LayerShell::bind(globals, qh).expect("the compositor has no layer-shell (needs KDE Plasma / wlroots)");
        let shm = Shm::bind(globals, qh).expect("wl_shm is not available");
        let surface = compositor.create_surface(qh);
        let layer = layer_shell.create_layer_surface(qh, surface, if behind { Layer::Bottom } else { Layer::Top }, Some("stickmenrs"), None);
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_exclusive_zone(-1);
        layer.set_size(0, 0);
        // no input anywhere until there are figures
        if let Ok(r) = Region::new(&compositor) {
            layer.wl_surface().set_input_region(Some(r.wl_region()));
        }
        layer.commit();
        let pool = SlotPool::new(1920 * 1080 * 4, &shm).expect("failed to create a shm pool");
        Overlay {
            conn,
            qh: qh.clone(),
            registry_state: RegistryState::new(globals),
            seat_state: SeatState::new(globals, qh),
            output_state: OutputState::new(globals, qh),
            compositor,
            shm,
            layer,
            pool,
            bufs: Vec::new(),
            width: 0,
            height: 0,
            configured: false,
            pointer: None,
            cursor_icon: None,
            frame_pending: false,
            last_commit: Instant::now(),
            frame: None,
            sprites: HashMap::new(),
            sprite_h: 0.0,
            input: Vec::new(),
            fig_regions: HashMap::new(),
            behind,
            was_hidden: false,
            full_damage: true,
            menu: None,
            stats: RenderStats::default(),
            frame_no: 0,
        }
    }

    pub fn set_behind(&mut self, behind: bool) {
        if behind != self.behind {
            self.behind = behind;
            self.layer.set_layer(if behind { Layer::Bottom } else { Layer::Top });
            self.layer.commit();
        }
    }

    pub fn set_cursor(&mut self, icon: CursorIcon) {
        if self.cursor_icon == Some(icon) {
            return;
        }
        if let Some(p) = &self.pointer {
            if p.set_cursor(&self.conn, icon).is_ok() {
                self.cursor_icon = Some(icon);
            }
        }
    }

    /// Can we present a new frame now?
    pub fn ready(&self) -> bool {
        self.configured && (!self.frame_pending || self.last_commit.elapsed().as_millis() > 100)
    }

    // ---------------------------------------------------------------- render
    pub fn render(&mut self, w: &World, opts: &FrameOpts) {
        if !self.configured || self.width == 0 {
            return;
        }
        let (sw, sh) = (self.width as i32, self.height as i32);
        let screen: IRect = (0, 0, sw, sh);
        if self.frame.as_ref().map(|f| (f.width(), f.height())) != Some((self.width, self.height)) {
            self.frame = Pixmap::new(self.width, self.height);
            self.full_damage = true;
            for b in self.bufs.iter_mut() {
                b.stale.push(screen);
            }
        }
        if (self.sprite_h - w.h).abs() > 0.01 {
            self.sprite_h = w.h;
            self.sprites.retain(|k, _| !matches!(k, Key::Struct(_)));
        }
        let t0 = Instant::now();
        self.frame_no += 1;
        let mut damage: Vec<IRect> = Vec::new();
        if self.full_damage {
            damage.push(screen);
            self.full_damage = false;
        }
        let hidden = opts.hidden;
        if hidden != self.was_hidden {
            self.was_hidden = hidden;
            damage.push(screen);
        }

        // --- which sprites exist this frame and which need drawing
        struct Job<'a> {
            key: Key,
            rect: IRect,
            /// the sprite's previous pixmap, reused when the size is unchanged
            pix: Option<Pixmap>,
            z: (u8, u64),
            sig: Vec<f32>,
            looks: u64,
            what: What<'a>,
        }
        enum What<'a> {
            Fig(&'a Figure),
            Eff(&'a crate::world::Effect),
            Struct(&'a crate::structures::Structure),
            Toy(&'a crate::toys::Toy),
            Liquid,
            Menu,
        }
        let mut jobs: Vec<Job> = Vec::new();
        let mut alive: HashSet<Key> = HashSet::new();
        let q = |x0: f32, y0: f32, x1: f32, y1: f32| -> IRect {
            let (x, y) = (x0.floor() as i32, y0.floor() as i32);
            let ww = (((x1 - x as f32).ceil() as i32) + 15) / 16 * 16;
            let hh = (((y1 - y as f32).ceil() as i32) + 15) / 16 * 16;
            (x, y, ww.max(1), hh.max(1))
        };
        if !hidden {
            for (i, s) in w.structures.iter().enumerate() {
                let key = Key::Struct(s.id.clone());
                let (x0, y0, x1, y1) = crate::render_struct::structure_bounds(s, w.h, w.floor.y);
                let rect = q(x0, y0, x1, y1);
                let looks = s.version;
                alive.insert(key.clone());
                let need = self.sprites.get(&key).map(|sp| sp.looks != looks || sp.rect != rect).unwrap_or(true);
                if need {
                    jobs.push(Job { key, rect, pix: None, z: (0, i as u64), sig: Vec::new(), looks, what: What::Struct(s) });
                } else if let Some(sp) = self.sprites.get_mut(&key) {
                    sp.z = (0, i as u64);
                }
            }
            for (i, f) in w.figs().enumerate() {
                if !f.has_pts || f.stowed.is_some() {
                    continue;
                }
                let key = Key::Fig(f.id);
                let (x0, y0, x1, y1) = f.bbox;
                let rect = q(x0, y0, x1, y1);
                alive.insert(key.clone());
                let sig: Vec<f32> = f.pts.iter().flat_map(|p| [p.0, p.1]).collect();
                let looks = fig_looks(f, opts.blur);
                let animating = f.say_t > 0.0 || f.sleeping || f.dizzy_t > 0.0 || (f.shake && f.freeze > 0.0) || f.burning > 0.0;
                let need = match self.sprites.get(&key) {
                    None => true,
                    Some(sp) => {
                        sp.rect != rect || animating || sp.looks != looks
                            || sp.sig.iter().zip(sig.iter()).any(|(a, b)| (a - b).abs() > 0.35)
                    }
                };
                if need {
                    jobs.push(Job { key, rect, pix: None, z: (1, i as u64), sig, looks, what: What::Fig(f) });
                } else if let Some(sp) = self.sprites.get_mut(&key) {
                    sp.z = (1, i as u64);
                }
            }
            if let Some((x0, y0, x1, y1)) = w.toys.drops_bounds() {
                let key = Key::Liquid;
                let rect = q(x0, y0, x1, y1);
                alive.insert(key.clone());
                let looks = w.toys.drops_version;
                let lava = w.toys.drops.iter().any(|d| d.kind == crate::toys::Liquid::Lava);
                let need = self.sprites.get(&key).map(|sp| sp.looks != looks || sp.rect != rect || (lava && self.frame_no % 3 == 0)).unwrap_or(true);
                if need {
                    jobs.push(Job { key, rect, pix: None, z: (2, 0), sig: Vec::new(), looks, what: What::Liquid });
                }
            }
            for t in &w.toys.items {
                let key = Key::Toy(t.id);
                let (x0, y0, x1, y1) = t.bounds();
                let rect = q(x0, y0, x1, y1);
                alive.insert(key.clone());
                let looks = t.version;
                let need = self.sprites.get(&key).map(|sp| sp.looks != looks || sp.rect != rect).unwrap_or(true);
                if need {
                    jobs.push(Job { key, rect, pix: None, z: (2, t.id as u64 + 1), sig: Vec::new(), looks, what: What::Toy(t) });
                } else if let Some(sp) = self.sprites.get_mut(&key) {
                    sp.z = (2, t.id as u64 + 1);
                }
            }
            for e in &w.effects {
                let key = Key::Eff(e.id);
                let r = render::effect_extent(e).ceil() + 2.0;
                let rect = q(e.x - r, e.y - r, e.x + r, e.y + r);
                alive.insert(key.clone());
                jobs.push(Job { key, rect, pix: None, z: (3, e.id), sig: Vec::new(), looks: 0, what: What::Eff(e) });
            }
            if let Some(m) = &self.menu {
                let key = Key::Eff(u64::MAX);
                alive.insert(key.clone());
                let looks = m.version;
                let need = self.sprites.get(&key).map(|sp| sp.looks != looks || sp.rect != m.rect).unwrap_or(true);
                if need {
                    jobs.push(Job { key, rect: m.rect, pix: None, z: (4, 0), sig: Vec::new(), looks, what: What::Menu });
                }
            }
        }

        // hand each job its old pixmap (and damage where it was)
        let mut old_rects: Vec<IRect> = Vec::with_capacity(jobs.len());
        for j in jobs.iter_mut() {
            if let Some(old) = self.sprites.remove(&j.key) {
                old_rects.push(old.rect);
                if (old.pix.width() as i32, old.pix.height() as i32) == (j.rect.2, j.rect.3) {
                    j.pix = Some(old.pix);
                }
            }
        }
        damage.extend(old_rects);

        // --- draw the changed sprites, all at once on every core
        let menu = self.menu.clone();
        let blur = opts.blur;
        let crowd = w.count() > 2000;
        let mut drawn: Vec<(Key, Sprite)> = jobs
            .into_par_iter()
            .filter_map(|j| {
                let (rx, ry, rw, rh) = j.rect;
                let mut pix = match j.pix {
                    Some(mut p) => {
                        p.fill(tiny_skia::Color::TRANSPARENT);
                        p
                    }
                    None => Pixmap::new(rw as u32, rh as u32)?,
                };
                let (ox, oy) = (-rx as f32, -ry as f32);
                {
                    let mut pm = pix.as_mut();
                    match j.what {
                        What::Fig(f) => {
                            let shake = if f.shake && f.freeze > 0.0 {
                                (crate::util::uni(-0.05, 0.05) * f.h, crate::util::uni(-0.03, 0.03) * f.h)
                            } else {
                                (0.0, 0.0)
                            };
                            render::draw_figure(&mut pm, f, ox, oy, blur, shake, crowd)
                        }
                        What::Eff(e) => render::draw_effect(&mut pm, e, ox, oy),
                        What::Struct(s) => crate::render_struct::draw_structure(&mut pm, s, ox, oy, w.h, w.floor.y),
                        What::Toy(t) => crate::render_toys::draw_toy(&mut pm, t, ox, oy),
                        What::Liquid => crate::render_toys::draw_drops(&mut pm, &w.toys.drops, ox, oy, w.clock as f32),
                        What::Menu => {
                            if let Some(m) = &menu {
                                m.draw(&mut pm, ox, oy)
                            }
                        }
                    }
                }
                Some((j.key, Sprite { rect: j.rect, pix, z: j.z, sig: j.sig, looks: j.looks }))
            })
            .collect();
        self.stats.sprites_drawn = drawn.len();
        for (key, sp) in drawn.drain(..) {
            damage.push(sp.rect);
            self.sprites.insert(key, sp);
        }
        let gone: Vec<Key> = self.sprites.keys().filter(|k| !alive.contains(*k)).cloned().collect();
        for k in gone {
            if let Some(sp) = self.sprites.remove(&k) {
                damage.push(sp.rect);
            }
        }
        let t1 = Instant::now();
        self.stats.draw_ms = (t1 - t0).as_secs_f32() * 1000.0;

        // --- input region (figures you can grab, the menu)
        self.update_input(w, opts);

        if damage.is_empty() {
            return;
        }
        let damage: Vec<IRect> = merge_rects(damage.into_iter().filter_map(|r| inter(r, screen)).collect());
        self.stats.damage_px = damage.iter().map(|r| (r.2 * r.3) as u64).sum();

        // --- composite the damaged areas, in parallel bands of rows
        let mut order: Vec<&Sprite> = self.sprites.values().collect();
        order.sort_by_key(|s| s.z);
        let frame = self.frame.as_mut().unwrap();
        let stride = self.width as usize * 4;
        const BAND: usize = 16;
        // which sprites touch which band (kept in z order), so a band only looks at its own
        let nbands = (self.height as usize).div_ceil(BAND);
        let mut in_band: Vec<Vec<u32>> = vec![Vec::new(); nbands];
        for (k, sp) in order.iter().enumerate() {
            let b0 = (sp.rect.1.max(0) as usize) / BAND;
            let b1 = (((sp.rect.1 + sp.rect.3).max(0) as usize).div_ceil(BAND)).min(nbands);
            for b in b0..b1 {
                in_band[b].push(k as u32);
            }
        }
        frame.data_mut().par_chunks_mut(stride * BAND).enumerate().for_each(|(bi, band)| {
            let by0 = (bi * BAND) as i32;
            let brows = (band.len() / stride) as i32;
            let band_rect = (0, by0, sw, brows);
            for &d in &damage {
                let Some(r) = inter(d, band_rect) else { continue };
                for y in r.1..r.1 + r.3 {
                    let row = &mut band[(y - by0) as usize * stride..][..stride];
                    row[r.0 as usize * 4..(r.0 + r.2) as usize * 4].fill(0);
                }
                for &k in &in_band[bi] {
                    let sp = order[k as usize];
                    let Some(c) = inter(r, sp.rect) else { continue };
                    let spw = sp.pix.width() as usize * 4;
                    let src = sp.pix.data();
                    for y in c.1..c.1 + c.3 {
                        let srow = &src[(y - sp.rect.1) as usize * spw..][..spw];
                        let s = &srow[(c.0 - sp.rect.0) as usize * 4..(c.0 - sp.rect.0 + c.2) as usize * 4];
                        let row = &mut band[(y - by0) as usize * stride..][..stride];
                        let dd = &mut row[c.0 as usize * 4..(c.0 + c.2) as usize * 4];
                        blend_over(dd, s);
                    }
                }
            }
        });
        let t2 = Instant::now();
        self.stats.composite_ms = (t2 - t1).as_secs_f32() * 1000.0;

        // --- copy into a free shm buffer (BGRA), damage, commit
        let free = self.bufs.iter().position(|b| b.buffer.canvas(&mut self.pool).is_some());
        let bi = match free {
            Some(i) => i,
            None => {
                if self.bufs.len() >= 3 {
                    // the compositor holds them all; keep the damage for next time
                    for b in self.bufs.iter_mut() {
                        b.stale.extend(damage.iter().cloned());
                    }
                    return;
                }
                let (buffer, _) = match self.pool.create_buffer(sw, sh, sw * 4, wl_shm::Format::Argb8888) {
                    Ok(b) => b,
                    Err(_) => return,
                };
                self.bufs.push(Buf { buffer, stale: vec![screen] });
                self.bufs.len() - 1
            }
        };
        let mut todo = std::mem::take(&mut self.bufs[bi].stale);
        todo.extend(damage.iter().cloned());
        let todo = merge_rects(todo.into_iter().filter_map(|r| inter(r, screen)).collect());
        for (i, b) in self.bufs.iter_mut().enumerate() {
            if i != bi {
                b.stale.extend(damage.iter().cloned());
            }
        }
        let src = self.frame.as_ref().unwrap().data();
        let buf = &self.bufs[bi].buffer;
        if let Some(canvas) = buf.canvas(&mut self.pool) {
            canvas.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
                let y = y as i32;
                for r in &todo {
                    if y < r.1 || y >= r.1 + r.3 {
                        continue;
                    }
                    let a = r.0 as usize * 4;
                    let b = (r.0 + r.2) as usize * 4;
                    let s = &src[y as usize * stride + a..y as usize * stride + b];
                    let d = &mut row[a..b];
                    for (dp, sp) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                        dp[0] = sp[2];
                        dp[1] = sp[1];
                        dp[2] = sp[0];
                        dp[3] = sp[3];
                    }
                }
            });
        }
        let surf = self.layer.wl_surface();
        for r in &todo {
            surf.damage_buffer(r.0, r.1, r.2, r.3);
        }
        surf.frame(&self.qh, FrameCallbackData(surf.clone()));
        if buf.attach_to(surf).is_ok() {
            self.layer.commit();
            self.frame_pending = true;
            self.last_commit = Instant::now();
        }
        self.stats.copy_ms = t2.elapsed().as_secs_f32() * 1000.0;
    }

    fn update_input(&mut self, w: &World, opts: &FrameOpts) {
        let mut rects: Vec<IRect> = Vec::new();
        if opts.modal {
            rects.push((0, 0, self.width as i32, self.height as i32));
        } else if !opts.hidden {
            if !opts.clickthrough {
                let mut keep = HashSet::new();
                for t in &w.toys.items {
                    rects.extend(t.grab_rects());
                }
                for f in w.figs() {
                    if !f.has_pts || f.stowed.is_some() {
                        continue;
                    }
                    keep.insert(f.id);
                    let sig: Vec<f32> = f.pts.iter().flat_map(|p| [p.0, p.1]).collect();
                    let e = self.fig_regions.entry(f.id).or_insert_with(|| (Vec::new(), Vec::new()));
                    if e.0.len() != sig.len() || e.0.iter().zip(sig.iter()).any(|(a, b)| (a - b).abs() > 0.35) {
                        *e = (sig, hit_rects(f));
                    }
                    rects.extend(e.1.iter().cloned());
                }
                self.fig_regions.retain(|id, _| keep.contains(id));
            }
            rects.extend(opts.extra_input.iter().cloned());
            if rects.len() > 1500 {
                rects = grid_region(&rects, self.width as i32, self.height as i32);
            }
        }
        if rects != self.input {
            if let Ok(r) = Region::new(&self.compositor) {
                for x in &rects {
                    r.add(x.0, x.1, x.2, x.3);
                }
                self.layer.wl_surface().set_input_region(Some(r.wl_region()));
                // takes effect with the next commit; make sure there is one
                if !self.frame_pending {
                    self.layer.commit();
                }
            }
            self.input = rects;
        }
    }

    /// Which figure (topmost) is under a point.
    pub fn figure_at(&self, w: &World, x: f32, y: f32) -> Option<u32> {
        let mut found = None;
        for f in w.figs() {
            if f.stowed.is_some() {
                continue;
            }
            if let Some((_, rs)) = self.fig_regions.get(&f.id) {
                let (xi, yi) = (x as i32, y as i32);
                if rs.iter().any(|r| xi >= r.0 && xi < r.0 + r.2 && yi >= r.1 && yi < r.1 + r.3) {
                    found = Some(f.id);
                }
            }
        }
        found
    }
}

fn fig_looks(f: &Figure, blur: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.color.hash(&mut h);
    f.tool.hash(&mut h);
    blur.hash(&mut h);
    if f.say_t > 0.0 {
        f.say_text.hash(&mut h);
    }
    ((f.burn_dose * 30.0) as i64).hash(&mut h);
    f.ghosts.len().hash(&mut h);
    (f.h as i64).hash(&mut h);
    ((f.h * 10.0) as i64).hash(&mut h);
    h.finish()
}

/// Clickable area: a box around each limb and the head, not the whole figure.
pub fn hit_rects(f: &Figure) -> Vec<IRect> {
    let (pts, h) = (&f.pts, f.h);
    let pad = P::LINE * h * 0.5 + 5.0;
    let mut out = Vec::with_capacity(10);
    for (a, b) in crate::figure::BODY_SEGS {
        let ((x0, y0), (x1, y1)) = (pts[a], pts[b]);
        out.push(((x0.min(x1) - pad) as i32, (y0.min(y1) - pad) as i32, ((x1 - x0).abs() + 2.0 * pad) as i32, ((y1 - y0).abs() + 2.0 * pad) as i32));
    }
    let (hx, hy) = pts[P::HEAD];
    let r = P::HEAD_R * h + 5.0;
    out.push(((hx - r) as i32, (hy - r) as i32, (2.0 * r) as i32, (2.0 * r) as i32));
    out
}

/// With crowds, thousands of small rectangles would flood the compositor every
/// frame. Snap them to an 8 px grid and send horizontal runs merged down
/// columns instead: a few hundred rectangles at most.
fn grid_region(rects: &[IRect], sw: i32, sh: i32) -> Vec<IRect> {
    const C: i32 = 8;
    let (gw, gh) = ((sw + C - 1) / C, (sh + C - 1) / C);
    let mut cells = vec![false; (gw * gh) as usize];
    for r in rects {
        let (x0, y0) = ((r.0 / C).max(0), (r.1 / C).max(0));
        let (x1, y1) = (((r.0 + r.2 + C - 1) / C).min(gw), ((r.1 + r.3 + C - 1) / C).min(gh));
        for y in y0..y1 {
            let row = (y * gw) as usize;
            cells[row + x0 as usize..row + x1.max(x0) as usize].fill(true);
        }
    }
    let mut out: Vec<IRect> = Vec::new();
    let mut open: Vec<(i32, i32, usize)> = Vec::new(); // runs of the previous row: (x0, x1, index in out)
    for y in 0..gh {
        let row = &cells[(y * gw) as usize..((y + 1) * gw) as usize];
        let mut runs = Vec::new();
        let mut x = 0;
        while x < gw {
            if row[x as usize] {
                let s = x;
                while x < gw && row[x as usize] {
                    x += 1;
                }
                runs.push((s, x));
            } else {
                x += 1;
            }
        }
        let mut next = Vec::with_capacity(runs.len());
        for (a, b) in runs {
            if let Some(&(_, _, i)) = open.iter().find(|o| o.0 == a && o.1 == b) {
                out[i].3 += C;
                next.push((a, b, i));
            } else {
                out.push((a * C, y * C, (b - a) * C, C));
                next.push((a, b, out.len() - 1));
            }
        }
        open = next;
    }
    out
}

/// Premultiplied "source over".
#[inline]
fn blend_over(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = s[3] as u32;
        if sa == 0 {
            continue;
        }
        if sa == 255 {
            d.copy_from_slice(s);
            continue;
        }
        let ia = 255 - sa;
        for i in 0..4 {
            d[i] = (s[i] as u32 + (d[i] as u32 * ia + 127) / 255).min(255) as u8;
        }
    }
}

// ------------------------------------------------------------------ handlers
impl CompositorHandler for Main {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.ov.frame_pending = false;
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Main {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.ov.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Main {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.app.quit = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, cfg: LayerSurfaceConfigure, _: u32) {
        let (w, h) = cfg.new_size;
        let (w, h) = (if w == 0 { 1920 } else { w }, if h == 0 { 1080 } else { h });
        if w != self.ov.width || h != self.ov.height {
            self.ov.width = w;
            self.ov.height = h;
            self.ov.full_damage = true;
            self.app.world.set_screen((0.0, 0.0, w as f32, h as f32));
        }
        self.ov.configured = true;
        self.ov.frame_pending = false;
    }
}

impl SeatHandler for Main {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.ov.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Pointer && self.ov.pointer.is_none() {
            let surface = self.ov.compositor.create_surface(qh);
            if let Ok(p) = self.ov.seat_state.get_pointer_with_theme::<Main, ()>(qh, &seat, self.ov.shm.wl_shm(), surface, ThemeSpec::default()) {
                self.ov.pointer = Some(p);
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Pointer {
            if let Some(p) = self.ov.pointer.take() {
                p.pointer().release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Main {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            if &e.surface != self.ov.layer.wl_surface() {
                continue;
            }
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            match e.kind {
                PointerEventKind::Enter { .. } => {
                    self.ov.cursor_icon = None;
                    let icon = if self.app.dragging() { CursorIcon::Grabbing } else if self.ov.menu.is_some() { CursorIcon::Default } else { CursorIcon::Grab };
                    self.ov.set_cursor(icon);
                    self.app.pointer_motion(&mut self.ov, x, y);
                }
                PointerEventKind::Leave { .. } => self.app.pointer_leave(&mut self.ov),
                PointerEventKind::Motion { .. } => self.app.pointer_motion(&mut self.ov, x, y),
                PointerEventKind::Press { button, .. } => self.app.pointer_press(&mut self.ov, x, y, button),
                PointerEventKind::Release { button, .. } => self.app.pointer_release(&mut self.ov, x, y, button),
                PointerEventKind::Axis { .. } => {}
            }
        }
    }
}

impl ShmHandler for Main {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.ov.shm
    }
}

impl ProvidesRegistryState for Main {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.ov.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_dispatch2!(Main);
delegate_registry!(Main);
