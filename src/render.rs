//! Drawing figures, effects and text into tiny-skia pixmaps (ported from render.py).
use std::f32::consts::PI;
use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, OutlineCurve};
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::figure::{Figure, SEG_BEND};
use crate::poses::{self as P, Pts, P2};
use crate::world::{EffKind, Effect};

pub const BACK: [&[usize]; 2] = [&[P::HIP, P::BKNEE, P::BFOOT], &[P::SH, P::BELBOW, P::BHAND]];
pub const FRONT: [&[usize]; 3] = [&[P::HIP, P::NECKJ], &[P::HIP, P::FKNEE, P::FFOOT], &[P::SH, P::FELBOW, P::FHAND]];

// ------------------------------------------------------------------ colours
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub fn parse(s: &str) -> Rgba {
        let h = s.trim_start_matches('#');
        let v = u32::from_str_radix(h, 16).unwrap_or(0xff8a1f);
        Rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
    }
    pub fn a(self, a: u8) -> Rgba {
        Rgba(self.0, self.1, self.2, a)
    }
    pub fn color(self) -> Color {
        Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
    /// QColor::lightness()
    pub fn lightness(self) -> i32 {
        let mx = self.0.max(self.1).max(self.2) as i32;
        let mn = self.0.min(self.1).min(self.2) as i32;
        (mx + mn) / 2
    }
    fn hsv(self) -> (f32, f32, f32) {
        let (r, g, b) = (self.0 as f32 / 255.0, self.1 as f32 / 255.0, self.2 as f32 / 255.0);
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let d = mx - mn;
        let h = if d == 0.0 {
            0.0
        } else if mx == r {
            60.0 * (((g - b) / d).rem_euclid(6.0))
        } else if mx == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        let s = if mx == 0.0 { 0.0 } else { d / mx };
        (h, s, mx)
    }
    fn from_hsv(h: f32, s: f32, v: f32, a: u8) -> Rgba {
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
        let m = v - c;
        let (r, g, b) = match (h / 60.0) as i32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let f = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgba(f(r), f(g), f(b), a)
    }
    /// QColor::darker(factor)
    pub fn darker(self, factor: f32) -> Rgba {
        let (h, s, v) = self.hsv();
        Rgba::from_hsv(h, s, v * 100.0 / factor, self.3)
    }
    /// QColor::lighter(factor)
    pub fn lighter(self, factor: f32) -> Rgba {
        let (h, mut s, v) = self.hsv();
        let mut v = v * factor / 100.0;
        if v > 1.0 {
            s = (s - (v - 1.0)).max(0.0);
            v = 1.0;
        }
        Rgba::from_hsv(h, s, v, self.3)
    }
}

pub fn outline_for(c: Rgba) -> Rgba {
    if c.lightness() > 80 { Rgba(0, 0, 0, 120) } else { Rgba(255, 255, 255, 150) }
}

pub fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(c.color());
    p.anti_alias = true;
    p
}

pub fn stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

pub fn circle(pm: &mut PixmapMut, x: f32, y: f32, r: f32, c: Rgba) {
    if let Some(path) = PathBuilder::from_circle(x, y, r.max(0.1)) {
        pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

pub fn ellipse(pm: &mut PixmapMut, x: f32, y: f32, rx: f32, ry: f32, c: Rgba) {
    if let Some(r) = tiny_skia::Rect::from_xywh(x - rx, y - ry, 2.0 * rx, 2.0 * ry) {
        if let Some(path) = PathBuilder::from_oval(r) {
            pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }
}

pub fn line(pm: &mut PixmapMut, a: P2, b: P2, c: Rgba, w: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint(c), &stroke(w), Transform::identity(), None);
    }
}

// ------------------------------------------------------------------ bodies
/// A limb as connected curves: each bone a quadratic bowed sideways by its bend.
fn chain_path(pb: &mut PathBuilder, pts: &Pts, chain: &[usize], bends: Option<&[f32; 9]>, ox: f32, oy: f32) {
    let (x0, y0) = pts[chain[0]];
    pb.move_to(x0 + ox, y0 + oy);
    for w in chain.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ((ax, ay), (bx, by)) = (pts[a], pts[b]);
        let off = bends
            .and_then(|bs| SEG_BEND.iter().position(|&(p, q, _)| p == a && q == b).map(|i| bs[i]))
            .unwrap_or(0.0);
        if off.abs() < 0.3 {
            pb.line_to(bx + ox, by + oy);
            continue;
        }
        let (dx, dy) = (bx - ax, by - ay);
        let l = (dx * dx + dy * dy).sqrt().max(1.0);
        let cx = (ax + bx) * 0.5 - dy / l * off * 2.0 + ox;
        let cy = (ay + by) * 0.5 + dx / l * off * 2.0 + oy;
        pb.quad_to(cx, cy, bx + ox, by + oy);
    }
}

pub fn draw_body(pm: &mut PixmapMut, pts: &Pts, h: f32, color: Rgba, ox: f32, oy: f32, bends: Option<&[f32; 9]>, alpha: f32) {
    draw_body_lod(pm, pts, h, color, ox, oy, bends, alpha, false)
}

/// `crowd`: thousands on screen — skip the outline pass (a third of the work per figure).
#[allow(clippy::too_many_arguments)]
pub fn draw_body_lod(pm: &mut PixmapMut, pts: &Pts, h: f32, color: Rgba, ox: f32, oy: f32, bends: Option<&[f32; 9]>, alpha: f32, crowd: bool) {
    // tiny figures (down to 5 px) keep visible lines and a head, with a thinner outline
    let lw = (P::LINE * h).max(1.2);
    let edge = 2.6f32.min(0.35 * h).max(0.8);
    let ac = |c: Rgba| c.a((c.3 as f32 * alpha) as u8);
    let col = color;
    let back = col.darker(135.0);
    let outl = outline_for(col);
    let (hx, hy) = (pts[P::HEAD].0 + ox, pts[P::HEAD].1 + oy);
    let hr = (P::HEAD_R * h).max(1.1);
    // one path for the outline so overlapping strokes don't darken twice
    if !crowd {
        let mut pb = PathBuilder::new();
        for ch in BACK.iter().chain(FRONT.iter()) {
            chain_path(&mut pb, pts, ch, bends, ox, oy);
        }
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &paint(ac(outl)), &stroke(lw + edge), Transform::identity(), None);
        }
        circle(pm, hx, hy, hr + edge / 2.0, ac(outl));
    }
    for (chains, c) in [(&BACK[..], back), (&FRONT[..], col)] {
        let mut pb = PathBuilder::new();
        for ch in chains {
            chain_path(&mut pb, pts, ch, bends, ox, oy);
        }
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &paint(ac(c)), &stroke(lw), Transform::identity(), None);
        }
    }
    circle(pm, hx, hy, hr, ac(col));
}

fn star(pb: &mut PathBuilder, cx: f32, cy: f32, ro: f32, ri: f32, n: usize, rot: f32) {
    for i in 0..n * 2 {
        let r = if i % 2 == 0 { ro } else { ri };
        let a = rot + i as f32 * PI / n as f32;
        let (x, y) = (cx + a.cos() * r, cy + a.sin() * r);
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
}

// ------------------------------------------------------------------ text
fn font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut cands: Vec<String> = Vec::new();
        if let Ok(out) = std::process::Command::new("fc-match").args(["-f", "%{file}", "sans:bold"]).output() {
            let s = String::from_utf8_lossy(&out.stdout).to_string();
            if !s.is_empty() {
                cands.push(s);
            }
        }
        for p in [
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/TTF/VeraBd.ttf",
        ] {
            cands.push(p.into());
        }
        cands.iter().find_map(|p| std::fs::read(p).ok().and_then(|d| FontVec::try_from_vec(d).ok()))
    })
    .as_ref()
}

/// Bold text with a dark outline, centred on x, sitting on y.
pub fn text(pm: &mut PixmapMut, s: &str, x: f32, y: f32, px: f32, fill: Rgba, alpha: u8) {
    let Some((path, minx, maxx, maxy)) = text_path(s, px) else { return };
    let tr = Transform::from_translate(x - (minx + maxx) / 2.0, y - maxy);
    pm.stroke_path(&path, &paint(Rgba(20, 20, 20, alpha)), &stroke((px * 0.14).max(2.0)), tr, None);
    pm.fill_path(&path, &paint(fill.a(alpha)), FillRule::Winding, tr, None);
}

/// Plain text starting at x, baseline at y (menus).
pub fn text_left(pm: &mut PixmapMut, s: &str, x: f32, y: f32, px: f32, fill: Rgba) {
    let Some((path, _, _, _)) = text_path(s, px) else { return };
    pm.fill_path(&path, &paint(fill), FillRule::Winding, Transform::from_translate(x, y), None);
}

/// Glyph outlines as one path (origin at the start of the baseline) and its x
/// extent and lowest point.
fn text_path(s: &str, px: f32) -> Option<(tiny_skia::Path, f32, f32, f32)> {
    let font = font()?;
    let upem = font.units_per_em().unwrap_or(1000.0);
    let sc = px.max(6.0) / upem;
    let mut pb = PathBuilder::new();
    let mut pen = 0.0f32;
    let (mut minx, mut maxx, mut maxy) = (f32::MAX, f32::MIN, f32::MIN);
    for ch in s.chars() {
        let gid = font.glyph_id(ch);
        if let Some(o) = font.outline(gid) {
            let mut last: Option<(f32, f32)> = None;
            let tp = |p: ab_glyph::Point| (pen + p.x * sc, -p.y * sc);
            for c in &o.curves {
                let (start, end) = match c {
                    OutlineCurve::Line(a, b) => (tp(*a), tp(*b)),
                    OutlineCurve::Quad(a, _, b) => (tp(*a), tp(*b)),
                    OutlineCurve::Cubic(a, _, _, b) => (tp(*a), tp(*b)),
                };
                if last.map(|l| (l.0 - start.0).abs() > 0.01 || (l.1 - start.1).abs() > 0.01).unwrap_or(true) {
                    if last.is_some() {
                        pb.close();
                    }
                    pb.move_to(start.0, start.1);
                }
                match c {
                    OutlineCurve::Line(_, _) => pb.line_to(end.0, end.1),
                    OutlineCurve::Quad(_, q, _) => {
                        let q = tp(*q);
                        pb.quad_to(q.0, q.1, end.0, end.1)
                    }
                    OutlineCurve::Cubic(_, c1, c2, _) => {
                        let (c1, c2) = (tp(*c1), tp(*c2));
                        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1)
                    }
                }
                minx = minx.min(start.0).min(end.0);
                maxx = maxx.max(start.0).max(end.0);
                maxy = maxy.max(start.1).max(end.1);
                last = Some(end);
            }
            if last.is_some() {
                pb.close();
            }
        }
        pen += font.h_advance_unscaled(gid) * sc;
    }
    let path = pb.finish()?;
    Some((path, minx, maxx, maxy.max(0.0)))
}

// ------------------------------------------------------------------ figures
/// Smears behind fast-moving fists, feet and heads.
fn draw_trails(pm: &mut PixmapMut, f: &Figure, ox: f32, oy: f32) {
    let h = f.h;
    if f.trail.len() < 3 {
        return;
    }
    let col = Rgba::parse(&f.color);
    let lw = P::LINE * h;
    // TRAIL_J order: fhand, bhand, ffoot, bfoot, head, hip
    let hip_i = 5;
    for j in 0..5 {
        let path: Vec<P2> = f.trail.iter().map(|fr| fr[j]).collect();
        let rel: Vec<P2> = f.trail.iter().map(|fr| (fr[j].0 - fr[hip_i].0, fr[j].1 - fr[hip_i].1)).collect();
        let dist: f32 = rel.windows(2).map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt()).sum();
        if dist < 0.45 * h {
            continue;
        }
        let n = path.len() - 1;
        for i in 0..n {
            let u = (i + 1) as f32 / n as f32;
            let a = (110.0 * u * ((dist - 0.45 * h) / (0.6 * h)).min(1.0)) as u8;
            let w = lw * (0.35 + 0.65 * u) * if j == 4 { 1.6 } else { 1.0 };
            line(pm, (path[i].0 + ox, path[i].1 + oy), (path[i + 1].0 + ox, path[i + 1].1 + oy), col.a(a), w);
        }
    }
}

pub fn draw_tool(pm: &mut PixmapMut, f: &Figure, ox: f32, oy: f32) {
    if f.tool != Some("hammer") {
        return;
    }
    let h = f.h;
    let ((ex, ey), (hx, hy)) = (f.pts[P::FELBOW], f.pts[P::FHAND]);
    let (dx, dy) = (hx - ex, hy - ey);
    let l = (dx * dx + dy * dy).sqrt().max(1.0);
    let (ux, uy) = (dx / l, dy / l);
    let (ax, ay) = (hx + ox, hy + oy);
    let (bx, by) = (ax + ux * 0.2 * h, ay + uy * 0.2 * h);
    let (nx, ny) = (-uy, ux);
    line(pm, (ax, ay), (bx, by), Rgba(30, 20, 10, 170), P::LINE * h * 0.45 + 2.0);
    line(pm, (ax, ay), (bx, by), Rgba(150, 105, 60, 255), P::LINE * h * 0.45);
    let hw = 0.075 * h;
    let (p0, p1) = ((bx - nx * hw, by - ny * hw), (bx + nx * hw * 0.6, by + ny * hw * 0.6));
    line(pm, p0, p1, Rgba(30, 30, 30, 190), P::LINE * h * 0.9 + 2.0);
    line(pm, p0, p1, Rgba(150, 155, 165, 255), P::LINE * h * 0.9);
}

/// Draw a figure; world point (x, y) lands at (x + ox, y + oy).
pub fn draw_figure(pm: &mut PixmapMut, f: &Figure, ox: f32, oy: f32, blur: bool, shake: (f32, f32), crowd: bool) {
    if !f.has_pts {
        return;
    }
    let h = f.h;
    let mut col = Rgba::parse(&f.color);
    if f.burn_dose > 0.0 {
        // charred as it burns
        let k = f.burn_dose.min(1.0) * 0.85;
        let mixc = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k) as u8;
        col = Rgba(mixc(col.0, 34), mixc(col.1, 28), mixc(col.2, 26), 255);
    }
    if blur && !crowd {
        for (i, g) in f.ghosts.iter().enumerate() {
            draw_body(pm, g, h, col, ox, oy, None, 0.18 + 0.1 * i as f32);
        }
        draw_trails(pm, f, ox, oy);
    }
    let (ox, oy) = (ox + shake.0, oy + shake.1);
    draw_body_lod(pm, &f.pts, h, col, ox, oy, Some(&f.bends), 1.0, crowd);
    draw_tool(pm, f, ox, oy);
    if f.burning > 0.0 {
        for (k, j) in [P::HEAD, P::FHAND, P::BHAND, P::HIP, P::FKNEE, P::BKNEE, P::NECKJ].iter().enumerate() {
            let (jx, jy) = f.pts[*j];
            let size = (0.3 * h).max(6.0) * if *j == P::HEAD { 1.3 } else { 1.0 };
            crate::render_toys::flame(pm, jx + ox, jy + oy + size * 0.2, size, f.t, k as f32 * 1.7 + f.id as f32);
        }
    }
    let (hx, hy) = (f.pts[P::HEAD].0 + ox, f.pts[P::HEAD].1 + oy);
    if f.dizzy_t > 0.0 {
        for i in 0..3 {
            let a = f.t * 5.0 + i as f32 * 2.0 * PI / 3.0;
            let mut pb = PathBuilder::new();
            star(&mut pb, hx + a.cos() * 0.26 * h, hy - 0.2 * h + a.sin() * 0.07 * h, 0.06 * h, 0.025 * h, 5, a);
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint(Rgba(255, 215, 40, 255)), FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&path, &paint(Rgba(90, 60, 0, 200)), &stroke(1.0), Transform::identity(), None);
            }
        }
    }
    if f.sleeping {
        for i in 0..3 {
            let u = (f.t * 0.45 + i as f32 / 3.0).rem_euclid(1.0);
            text(pm, "z", hx + (0.15 + 0.3 * u) * h, hy - (0.12 + 0.6 * u) * h, (0.16 + 0.14 * u) * h, Rgba(255, 255, 255, 255), (255.0 * (u * PI).sin()) as u8);
        }
    }
    if let (true, Some(s)) = (f.say_t > 0.0, f.say_text) {
        let alpha = (255.0 * (f.say_t / 0.2).min(1.0)) as u8;
        let fill = match s {
            "?" => Rgba(255, 255, 255, 255),
            "#!" | "@#!" => Rgba(255, 90, 74, 255),
            _ => Rgba(255, 225, 74, 255),
        };
        text(pm, s, hx, hy - 0.2 * h, 0.42 * h, fill, alpha);
    }
}

// ------------------------------------------------------------------ effects
pub fn effect_extent(e: &Effect) -> f32 {
    match e.kind {
        EffKind::Boom => e.size * 1.4,
        EffKind::Ash => e.size * 1.1,
        _ => e.size * 0.9,
    }
}

pub fn draw_effect(pm: &mut PixmapMut, e: &Effect, ox: f32, oy: f32) {
    let u = (e.t / e.dur).min(1.0);
    let (x, y, s) = (e.x + ox, e.y + oy, e.size);
    match e.kind {
        EffKind::Impact => {
            let r = s * (0.22 + 0.38 * (1.0 - (1.0 - u).powi(3)));
            let a = (255.0 * (1.0 - u).powf(0.6)) as u8;
            let mut pb = PathBuilder::new();
            star(&mut pb, x, y, r, r * 0.42, 8, e.angle);
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint(Rgba(255, 255, 255, a)), FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&path, &paint(Rgba(255, 120, 20, a)), &stroke((s * 0.03).max(1.5)), Transform::identity(), None);
            }
            let mut pb = PathBuilder::new();
            star(&mut pb, x, y, r * 0.55, r * 0.25, 8, e.angle + 0.2);
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint(Rgba(255, 230, 80, a)), FillRule::Winding, Transform::identity(), None);
            }
        }
        EffKind::Spark => {
            let a = (255.0 * (1.0 - u)) as u8;
            for i in 0..6 {
                let ang = e.angle + i as f32 * PI / 3.0;
                let (r0, r1) = (s * (0.08 + 0.2 * u), s * (0.18 + 0.32 * u));
                line(pm, (x + ang.cos() * r0, y + ang.sin() * r0), (x + ang.cos() * r1, y + ang.sin() * r1), Rgba(220, 240, 255, a), (s * 0.035).max(1.5));
            }
        }
        EffKind::Dust => {
            let a = (170.0 * (1.0 - u)) as u8;
            for i in [-2.0f32, -1.0, 1.0, 2.0] {
                let cx = x + i * s * 0.16 * (0.4 + u);
                let cy = y - s * 0.05 - u * s * 0.08;
                let r = s * 0.05 * (1.0 + u * 1.6) * if i.abs() == 1.0 { 1.2 } else { 0.9 };
                circle(pm, cx, cy, r, Rgba(200, 200, 200, a));
            }
        }
        EffKind::Boom => {
            // fireball growing and fading, smoke ring, flying sparks
            let r = s * (0.2 + 0.6 * (1.0 - (1.0 - u).powi(3)));
            let a = (1.0 - u).powf(0.8);
            circle(pm, x, y, r * 1.15, Rgba(70, 60, 55, (140.0 * a) as u8));
            circle(pm, x, y, r, Rgba(255, 120, 20, (230.0 * a) as u8));
            circle(pm, x, y, r * 0.66, Rgba(255, 200, 60, (240.0 * a) as u8));
            circle(pm, x, y, r * 0.33, Rgba(255, 250, 210, (250.0 * a) as u8));
            for i in 0..10 {
                let ang = e.angle + i as f32 * PI / 5.0;
                let (r0, r1) = (s * (0.3 + 0.7 * u), s * (0.4 + 0.9 * u));
                line(pm, (x + ang.cos() * r0, y + ang.sin() * r0), (x + ang.cos() * r1, y + ang.sin() * r1), Rgba(255, 220, 90, (255.0 * a) as u8), (s * 0.03).max(1.5));
            }
        }
        EffKind::Ash => {
            let a = (200.0 * (1.0 - u)) as u8;
            for i in 0..14 {
                let ang = e.angle * 7.0 + i as f32 * 0.9;
                let spread = s * 0.35 * (0.3 + u) * (0.5 + 0.5 * (ang * 3.0).sin().abs());
                let px = x + ang.cos() * spread;
                let py = y + s * 0.6 * u * u + (ang * 1.7).sin() * s * 0.1;
                circle(pm, px, py, (s * 0.035).max(1.5), Rgba(70, 66, 64, a));
            }
        }
        EffKind::Steam => {
            let a = (150.0 * (1.0 - u)) as u8;
            for i in 0..4 {
                let px = x + (e.angle * 5.0 + i as f32 * 1.6).sin() * s * 0.2;
                let py = y - u * s * 0.8 - i as f32 * s * 0.08;
                circle(pm, px, py, s * (0.08 + 0.12 * u), Rgba(235, 235, 240, a));
            }
        }
        EffKind::Poof => {
            let a = (170.0 * (1.0 - u)) as u8;
            for i in 0..9 {
                let ang = e.angle + i as f32 * 2.0 * PI / 9.0;
                let d = s * (0.1 + 0.35 * u);
                let r = s * (0.12 + 0.1 * u);
                circle(pm, x + ang.cos() * d, y + ang.sin() * d * 0.8, r, Rgba(240, 240, 240, a));
            }
        }
    }
}

/// A little waving stick figure (RGBA, premultiplied) for icons.
pub fn icon_pixmap(color: &str, size: u32) -> tiny_skia::Pixmap {
    let mut pm = tiny_skia::Pixmap::new(size, size).unwrap();
    let h = size as f32 * 0.86;
    let pts = P::fk(&P::wave(0.6), h, 1.0);
    let xs: Vec<f32> = pts.iter().map(|p| p.0).collect();
    let ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
    let (mnx, mxx) = (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max));
    let (mny, mxy) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
    let ox = size as f32 / 2.0 - (mnx + mxx) / 2.0;
    let oy = size as f32 / 2.0 - (mny - P::HEAD_R * h + mxy + P::LINE * h / 2.0) / 2.0;
    draw_body(&mut pm.as_mut(), &pts, h, Rgba::parse(color), ox, oy, None, 1.0);
    pm
}
