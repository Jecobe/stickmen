//! Drawing buildings with tiny-skia (ported from render.py: draw_structure,
//! _draw_part, _partial, _stroke, _poly). Same look as the QPainter version:
//! builder-coloured lines with a contrasting outline, faint dashed blueprint
//! for what's still to build, Qt's darker()/lighter() colour shades.
use std::f32::consts::PI;

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Rect, Stroke, StrokeDash, Transform};

use crate::poses as P;
use crate::structures::{self as S, Geo, Part, PartKind, Structure};
use crate::util::P2;

// ---------------------------------------------------------------- colours
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Col {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Col {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Col {
        Col { r, g, b, a }
    }

    /// "#rrggbb" (or "#rgb"); anything else is orange.
    pub fn hex(s: &str) -> Col {
        let h = s.trim().trim_start_matches('#');
        let v = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
        let parsed = match h.len() {
            6 => v(0, 2).zip(v(2, 2)).zip(v(4, 2)).map(|((r, g), b)| (r, g, b)),
            3 => v(0, 1).zip(v(1, 1)).zip(v(2, 1)).map(|((r, g), b)| (r * 17, g * 17, b * 17)),
            _ => None,
        };
        let (r, g, b) = parsed.unwrap_or((0xff, 0x8a, 0x1f));
        Col { r, g, b, a: 255 }
    }

    pub fn alpha(self, a: u8) -> Col {
        Col { a, ..self }
    }

    /// QColor::lightness(): HSL lightness, 0..255.
    pub fn lightness(self) -> i32 {
        let mx = self.r.max(self.g).max(self.b) as i32;
        let mn = self.r.min(self.g).min(self.b) as i32;
        (mx + mn) / 2
    }

    fn to_hsv(self) -> (f32, f32, f32) {
        let (r, g, b) = (self.r as f32 / 255.0, self.g as f32 / 255.0, self.b as f32 / 255.0);
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let d = mx - mn;
        if d <= 1e-6 {
            return (0.0, 0.0, mx);
        }
        let s = d / mx;
        let h = if mx == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if mx == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0, s, mx)
    }

    fn from_hsv(h: f32, s: f32, v: f32, a: u8) -> Col {
        let c = v * s;
        let hp = (h / 60.0).rem_euclid(6.0);
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r, g, b) = match hp as i32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        let q = |u: f32| ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Col { r: q(r), g: q(g), b: q(b), a }
    }

    /// QColor::darker(f): HSV value / (f / 100).
    pub fn darker(self, f: f32) -> Col {
        if f <= 0.0 {
            return self;
        }
        if f < 100.0 {
            return self.lighter(10000.0 / f);
        }
        let (h, s, v) = self.to_hsv();
        Col::from_hsv(h, s, v * 100.0 / f, self.a)
    }

    /// QColor::lighter(f): HSV value * f / 100; past full brightness it
    /// desaturates instead.
    pub fn lighter(self, f: f32) -> Col {
        if f <= 0.0 {
            return self;
        }
        if f < 100.0 {
            return self.darker(10000.0 / f);
        }
        let (h, mut s, mut v) = self.to_hsv();
        v = v * f / 100.0;
        if v > 1.0 {
            s = (s - (v - 1.0)).max(0.0);
            v = 1.0;
        }
        Col::from_hsv(h, s, v, self.a)
    }
}

/// render.outline_for: dark outline around light colours, light around dark.
pub fn outline_for(c: Col) -> Col {
    if c.lightness() > 80 { Col::rgba(0, 0, 0, 120) } else { Col::rgba(255, 255, 255, 150) }
}

// ------------------------------------------------------------- primitives
/// A painter: the pixmap plus a global opacity (QPainter::setOpacity).
struct Pt<'a, 'b> {
    pm: &'a mut PixmapMut<'b>,
    opacity: f32,
}

fn polyline(pts: &[P2], close: bool) -> Option<Path> {
    if pts.len() < 2 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for p in &pts[1..] {
        pb.line_to(p.0, p.1);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

impl Pt<'_, '_> {
    fn paint(&self, c: Col) -> Option<Paint<'static>> {
        let a = (c.a as f32 * self.opacity).round().clamp(0.0, 255.0) as u8;
        if a == 0 {
            return None;
        }
        let mut p = Paint::default();
        p.set_color_rgba8(c.r, c.g, c.b, a);
        p.anti_alias = true;
        Some(p)
    }

    fn stroke_path(&mut self, path: &Path, c: Col, width: f32, cap: LineCap, join: LineJoin, dash: Option<StrokeDash>) {
        let Some(paint) = self.paint(c) else { return };
        let st = Stroke { width, line_cap: cap, line_join: join, dash, ..Stroke::default() };
        self.pm.stroke_path(path, &paint, &st, Transform::identity(), None);
    }

    /// A round-capped pen (render._pen).
    fn pen(&mut self, path: &Path, c: Col, width: f32) {
        self.stroke_path(path, c, width, LineCap::Round, LineJoin::Round, None);
    }

    fn fill(&mut self, path: &Path, c: Col) {
        let Some(paint) = self.paint(c) else { return };
        self.pm.fill_path(path, &paint, FillRule::EvenOdd, Transform::identity(), None);
    }

    /// render._stroke: an outlined line along pts.
    fn stroke(&mut self, pts: &[P2], col: Col, outl: Col, lw: f32) {
        let Some(path) = polyline(pts, false) else { return };
        self.pen(&path, outl, lw + 2.2);
        self.pen(&path, col, lw);
    }

    /// QPainter::drawPolygon with an optional brush and pen.
    fn polygon(&mut self, pts: &[P2], brush: Option<Col>, pen: Option<(Col, f32)>) {
        let Some(path) = polyline(pts, true) else { return };
        if let Some(b) = brush {
            self.fill(&path, b);
        }
        if let Some((c, w)) = pen {
            self.pen(&path, c, w);
        }
    }

    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, brush: Option<Col>, pen: Option<(Col, f32)>) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let Some(r) = Rect::from_ltrb(cx - rx, cy - ry, cx + rx, cy + ry) else { return };
        let Some(path) = PathBuilder::from_oval(r) else { return };
        if let Some(b) = brush {
            self.fill(&path, b);
        }
        if let Some((c, w)) = pen {
            self.pen(&path, c, w);
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, brush: Option<Col>, pen: Option<(Col, f32)>) {
        self.polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)], brush, pen);
    }
}

/// render._partial: the first fraction u of a polyline.
fn partial(pts: &[P2], u: f32) -> Vec<P2> {
    if u >= 1.0 || pts.is_empty() {
        return pts.to_vec();
    }
    let segs: Vec<(P2, P2, f32)> = pts.windows(2).map(|w| (w[0], w[1], ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())).collect();
    let mut d = u * segs.iter().map(|s| s.2).sum::<f32>();
    let mut out = vec![pts[0]];
    for (a, b, l) in segs {
        if d >= l {
            out.push(b);
            d -= l;
        } else {
            let k = if l != 0.0 { d / l } else { 0.0 };
            out.push((a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k));
            break;
        }
    }
    out
}

fn closed(pts: &[P2]) -> Vec<P2> {
    let mut q = pts.to_vec();
    if let Some(&p0) = pts.first() {
        q.push(p0);
    }
    q
}

// ------------------------------------------------------------------ drawing
/// Drawing box of a building in world px: (x0, y0, x1, y1).
pub fn structure_bounds(s: &Structure, h: f32, floor_y: f32) -> (f32, f32, f32, f32) {
    s.bounds_at(h, floor_y)
}

/// Draw building `s`; world point (x, y) lands at (x + ox, y + oy).
pub fn draw_structure(pm: &mut PixmapMut, s: &Structure, ox: f32, oy: f32, h: f32, floor_y: f32) {
    let mut p = Pt { pm, opacity: 1.0 };
    let col = Col::hex(&s.color);
    let outl = outline_for(col);
    let lw = P::LINE * h * 0.55;

    if let Some(deb) = &s.debris {
        p.opacity = (1.0 - (s.debris_t - 1.0).max(0.0) / 0.8).max(0.0);
        for d in deb {
            let (c, sn) = (d.a.cos() * d.hl, d.a.sin() * d.hl);
            p.stroke(&[(d.x - c + ox, d.y - sn + oy), (d.x + c + ox, d.y + sn + oy)], col, outl, lw);
        }
        return;
    }

    let g = s.geo_at(h, floor_y);
    let wp = |q: P2| {
        let (x, y) = g.w(q);
        (x + ox, y + oy)
    };

    // unbuilt parts show as a faint dashed blueprint while it's going up
    if !s.done() {
        let ghost = col.alpha(90);
        let w = (lw * 0.25).max(1.5);
        for st in &s.steps[s.cur..] {
            for part in &st.parts {
                for (a, b) in S::part_segments(part) {
                    let Some(path) = polyline(&[wp(a), wp(b)], false) else { continue };
                    // Qt DashLine: 4 on, 2 off (in pen widths), square caps
                    p.stroke_path(&path, ghost, w, LineCap::Square, LineJoin::Bevel, StrokeDash::new(vec![4.0 * w, 2.0 * w], 0.0));
                }
            }
        }
    }

    for (i, st) in s.steps.iter().enumerate() {
        if i > s.cur || (i == s.cur && (s.done() || s.prog <= 0.0)) {
            break;
        }
        let u = if i < s.cur { 1.0 } else { (s.prog / st.work).min(1.0) };
        for part in &st.parts {
            draw_part(&mut p, s, &g, part, u, (ox, oy), col, outl, lw, h);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_part(p: &mut Pt, s: &Structure, g: &Geo, part: &Part, u: f32, off: P2, col: Col, outl: Col, lw: f32, h: f32) {
    let wp = |q: P2| {
        let (x, y) = g.w(q);
        (x + off.0, y + off.1)
    };
    let ws = |pts: &[P2]| pts.iter().map(|&q| wp(q)).collect::<Vec<P2>>();
    let pts = &part.pts;
    let a8 = |a: f32| a.clamp(0.0, 255.0) as u8; // Python int(): truncates
    use PartKind::*;
    match part.kind {
        Line => p.stroke(&ws(&partial(pts, u)), col, outl, lw),
        Plank => p.stroke(&ws(&partial(pts, u)), col.darker(115.0), outl, lw * 1.6),
        Fill => {
            let c = col.alpha(a8(part.alpha.unwrap_or(40.0) * u));
            p.polygon(&ws(pts), Some(c), None);
        }
        Poly => {
            let c = col.darker(140.0).alpha(a8(part.alpha.unwrap_or(140.0) * u));
            p.polygon(&ws(pts), Some(c), None);
            p.stroke(&ws(&partial(&closed(pts), u)), col, outl, lw);
            if part.chimney && u >= 1.0 && !s.occupants.is_empty() {
                let (x0, y0) = wp(((pts[1].0 + pts[2].0) / 2.0, pts[1].1));
                for i in 0..3 {
                    let v = (s.t * 0.35 + i as f32 / 3.0) % 1.0;
                    let c = Col::rgba(235, 235, 235, a8(150.0 * (v * PI).sin()));
                    let r = (0.06 + 0.12 * v) * h;
                    p.ellipse(x0 + (v * 5.0 + i as f32).sin() * 0.1 * h + v * 0.2 * h, y0 - v * 1.1 * h, r, r, Some(c), None);
                }
            }
        }
        Hatch => {
            if u >= 1.0 {
                p.stroke(&[wp(pts[0]), wp(pts[1])], col.lighter(130.0), outl, lw * 0.8);
            }
        }
        Ladder => {
            let ((x, y0), (_, y1)) = (pts[0], pts[1]);
            let y1u = y0 + (y1 - y0) * u;
            let c = col.lighter(115.0);
            for dx in [-0.12, 0.12] {
                p.stroke(&[wp((x + dx, y0)), wp((x + dx, y1u))], c, outl, lw * 0.7);
            }
            let n = (((y1 - y0).abs() / 0.3) as usize).max(1);
            for i in 1..=n {
                let y = y0 + (y1 - y0) * i as f32 / n as f32;
                if (y - y1u) * (y1 - y0) > 0.001 {
                    break;
                }
                p.stroke(&[wp((x - 0.12, y)), wp((x + 0.12, y))], c, outl, lw * 0.6);
            }
        }
        Door => {
            let (x, y) = pts[0];
            let side = part.side as f32;
            let open = s.doors[if part.side > 0 { 1 } else { 0 }];
            let c = col.darker(160.0).alpha(a8(220.0 * u));
            if open < 0.05 {
                p.stroke(&[wp((x, y)), wp((x, y - 1.0 * u))], c, outl, lw * 1.8);
            } else {
                let wd = 0.55 * (open * PI / 2.0).sin() * side;
                let quad = [wp((x, y)), wp((x, y - 1.0)), wp((x + wd, y - 1.05)), wp((x + wd, y + 0.05))];
                p.polygon(&quad, Some(c), Some((outl, 2.0)));
                let (kx, ky) = wp((x + wd * 0.8, y - 0.5));
                p.ellipse(kx, ky, 0.035 * h, 0.035 * h, Some(Col::rgba(255, 210, 60, 255)), None);
            }
        }
        Window => {
            let ((x, y), r) = (pts[0], part.size / 2.0);
            let sky = Col::rgba(150, 205, 255, a8(120.0 * u));
            p.polygon(&ws(&[(x - r, y - r), (x + r, y - r), (x + r, y + r), (x - r, y + r)]), Some(sky), None);
            let bx = [(x - r, y - r), (x + r, y - r), (x + r, y + r), (x - r, y + r), (x - r, y - r)];
            p.stroke(&ws(&partial(&bx, u)), col, outl, lw * 0.7);
            if u >= 1.0 {
                p.stroke(&[wp((x, y - r)), wp((x, y + r))], col, outl, lw * 0.5);
                p.stroke(&[wp((x - r, y)), wp((x + r, y))], col, outl, lw * 0.5);
            }
        }
        Picture => {
            let ((x, y), r) = (pts[0], part.size / 2.0);
            let bx = [(x - r, y - r * 0.8), (x + r, y - r * 0.8), (x + r, y + r * 0.8), (x - r, y + r * 0.8), (x - r, y - r * 0.8)];
            p.stroke(&ws(&partial(&bx, u)), col.darker(130.0), outl, lw * 0.6);
            if u >= 1.0 {
                let m = [(x - r * 0.7, y + r * 0.5), (x - r * 0.2, y - r * 0.3), (x + r * 0.15, y + r * 0.2), (x + r * 0.45, y - r * 0.1), (x + r * 0.7, y + r * 0.5)];
                p.stroke(&ws(&m), Col::rgba(90, 180, 90, 255), outl, lw * 0.35);
            }
        }
        Bed => {
            let ((x0, y0), (x1, y1)) = (pts[0], pts[1]);
            let c = col.alpha(a8(110.0 * u));
            p.polygon(&ws(&[(x0, y0), (x1, y0), (x1, y0 + 0.12), (x0, y0 + 0.12)]), Some(c), None);
            let dk = col.darker(130.0);
            p.stroke(&[wp((x0, y1)), wp((x0, y0 - 0.15 * u))], dk, outl, lw);
            p.stroke(&[wp((x1, y1)), wp((x1, y0 + 0.1))], dk, outl, lw);
            p.stroke(&ws(&partial(&[(x0, y0), (x1, y0)], u)), dk, outl, lw);
            if u >= 1.0 {
                let (cx, cy) = wp((x0 + 0.17 * if x1 > x0 { 1.0 } else { -1.0 }, y0 - 0.05));
                p.ellipse(cx, cy, 0.13 * h, 0.06 * h, Some(Col::rgba(245, 245, 245, 230)), Some((outl, 1.5)));
            }
        }
        Table => {
            let ((x0, y0), (x1, y1)) = (pts[0], pts[1]);
            let dk = col.darker(120.0);
            p.stroke(&ws(&partial(&[(x0, y0), (x1, y0)], u)), dk, outl, lw * 1.2);
            p.stroke(&[wp((x0 + 0.08, y0)), wp((x0 + 0.08, y0 + (y1 - y0) * u))], dk, outl, lw * 0.8);
            p.stroke(&[wp((x1 - 0.08, y0)), wp((x1 - 0.08, y0 + (y1 - y0) * u))], dk, outl, lw * 0.8);
            if u >= 1.0 {
                // the mug (QPainter::drawRect with int coordinates)
                let (mx, my) = wp(((x0 + x1) / 2.0 + 0.1, y0 - 0.08));
                let t = |v: f32| v.trunc();
                p.rect(t(mx - 0.04 * h), t(my - 0.03 * h), t(0.08 * h), t(0.1 * h), Some(Col::rgba(255, 255, 255, 230)), Some((outl, 1.5)));
            }
        }
        Chair => {
            let (x, y) = pts[0];
            let dk = col.darker(120.0);
            p.stroke(&[wp((x - 0.12, y)), wp((x + 0.12, y))], dk, outl, lw);
            p.stroke(&[wp((x - 0.1, y)), wp((x - 0.1, y + 0.3 * u))], dk, outl, lw * 0.7);
            p.stroke(&[wp((x + 0.1, y)), wp((x + 0.1, y + 0.3 * u))], dk, outl, lw * 0.7);
            p.stroke(&[wp((x - 0.12, y)), wp((x - 0.12, y - 0.35 * u))], dk, outl, lw * 0.7);
        }
        Flag => {
            let (x, y) = pts[0];
            let n = 8;
            let (mut top, mut bot) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
            for i in 0..=n {
                let v = i as f32 / n as f32;
                let wave = (s.t * 6.0 - v * 4.0).sin() * 0.06 * v;
                top.push(wp((x + 0.55 * v * u, y + wave)));
                bot.push(wp((x + 0.55 * v * u, y + 0.32 * (1.0 - v) + wave)));
            }
            bot.reverse();
            top.extend(bot);
            p.polygon(&top, Some(col.lighter(110.0)), Some((outl, 1.5)));
        }
        Bolt => {
            let (x, y) = wp(pts[0]);
            let r = 0.06 * h * u;
            p.ellipse(x, y, r, r, Some(col.lighter(120.0)), Some((outl, 1.5)));
        }
        Swing => {
            let (px, py) = pts[0];
            let lr = S::SWING_LEN * u;
            let a = s.swing_a;
            let fl = s.flip;
            let (sx, sy) = (px + a.sin() * lr * fl, py + a.cos() * lr);
            p.stroke(&[wp((px, py)), wp((sx, sy))], Col::rgba(60, 50, 40, 220), outl, lw * 0.35);
            if u >= 1.0 {
                let (ca, sa) = (a.cos(), a.sin());
                let hw = 0.2;
                p.stroke(&[wp((sx - ca * hw * fl, sy + sa * hw)), wp((sx + ca * hw * fl, sy - sa * hw))], col.darker(120.0), outl, lw * 1.4);
            }
        }
        Slide => {
            let q = ws(&partial(pts, u));
            if let Some(path) = polyline(&q, false) {
                p.pen(&path, outl, lw * 2.6 + 2.2);
                p.pen(&path, col.lighter(115.0), lw * 2.6);
                p.pen(&path, Col::rgba(255, 255, 255, 90), lw * 0.6);
            }
        }
    }
}
