//! Drawing the toys and the liquid.
use std::f32::consts::PI;

use tiny_skia::{FillRule, PathBuilder, PixmapMut, Transform};

use crate::render::{circle, line, paint, stroke, text, Rgba};
use crate::toys::{Drop, Kind, Liquid, Toy, DROP_R};

fn poly(pm: &mut PixmapMut, pts: &[(f32, f32)], fill: Rgba, edge: Option<(Rgba, f32)>) {
    let mut pb = PathBuilder::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 {
            pb.move_to(p.0, p.1);
        } else {
            pb.line_to(p.0, p.1);
        }
    }
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
        if let Some((c, wd)) = edge {
            pm.stroke_path(&path, &paint(c), &stroke(wd), Transform::identity(), None);
        }
    }
}

fn rot(x: f32, y: f32, cx: f32, cy: f32, a: f32) -> (f32, f32) {
    let (c, s) = (a.cos(), a.sin());
    (cx + x * c - y * s, cy + x * s + y * c)
}

/// A flickering flame whose base is at (x, y), `size` px tall.
pub fn flame(pm: &mut PixmapMut, x: f32, y: f32, size: f32, t: f32, seed: f32) {
    let f = 0.75 + 0.25 * (t * 23.0 + seed).sin() * (t * 13.0 + seed * 2.0).cos();
    let hgt = size * f;
    let wob = (t * 17.0 + seed).sin() * size * 0.12;
    for (scale, c) in [(1.0, Rgba(255, 110, 20, 210)), (0.62, Rgba(255, 200, 60, 235)), (0.32, Rgba(255, 250, 210, 240))] {
        let (hw, hh) = (size * 0.32 * scale, hgt * scale);
        let mut pb = PathBuilder::new();
        pb.move_to(x - hw, y);
        pb.quad_to(x - hw * 1.1, y - hh * 0.55, x + wob * scale, y - hh);
        pb.quad_to(x + hw * 1.1, y - hh * 0.55, x + hw, y);
        pb.quad_to(x, y + hw * 0.8, x - hw, y);
        pb.close();
        if let Some(path) = pb.finish() {
            pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }
}

pub fn draw_toy(pm: &mut PixmapMut, t: &Toy, ox: f32, oy: f32) {
    let (x, y) = (t.x + ox, t.y + oy);
    let edge = Rgba(20, 20, 24, 200);
    match t.kind {
        Kind::Ball => {
            circle(pm, x, y, t.r + 1.5, edge);
            let cols = [Rgba(240, 60, 60, 255), Rgba(250, 250, 250, 255), Rgba(60, 130, 240, 255), Rgba(250, 210, 40, 255)];
            for k in 0..8 {
                let a0 = t.ang + k as f32 * PI / 4.0;
                let a1 = a0 + PI / 4.0;
                poly(pm, &[(x, y), (x + a0.cos() * t.r, y + a0.sin() * t.r), (x + ((a0 + a1) / 2.0).cos() * t.r * 1.02, y + ((a0 + a1) / 2.0).sin() * t.r * 1.02), (x + a1.cos() * t.r, y + a1.sin() * t.r)], cols[k % 4], None);
            }
            circle(pm, x, y, t.r * 0.22, Rgba(250, 250, 250, 255));
            circle(pm, x - t.r * 0.35, y - t.r * 0.4, t.r * 0.18, Rgba(255, 255, 255, 120));
        }
        Kind::Shot => {
            circle(pm, x, y, t.r + 1.5, Rgba(0, 0, 0, 200));
            circle(pm, x, y, t.r, Rgba(60, 62, 70, 255));
            circle(pm, x - t.r * 0.35, y - t.r * 0.35, t.r * 0.3, Rgba(150, 155, 170, 160));
        }
        Kind::Bomb => {
            circle(pm, x, y, t.r + 1.5, Rgba(0, 0, 0, 220));
            let blink = t.armed > 0.0 && ((t.t * 8.0) as i32) % 2 == 0;
            circle(pm, x, y, t.r, if blink { Rgba(110, 20, 20, 255) } else { Rgba(32, 32, 36, 255) });
            circle(pm, x - t.r * 0.35, y - t.r * 0.4, t.r * 0.25, Rgba(140, 140, 150, 150));
            // cap and fuse
            let (cx, cy) = (x + t.r * 0.45, y - t.r * 0.8);
            line(pm, (cx - 4.0, cy + 2.0), (cx + 4.0, cy - 2.0), Rgba(90, 90, 96, 255), 6.0);
            let mut pb = PathBuilder::new();
            pb.move_to(cx + 2.0, cy - 2.0);
            pb.quad_to(cx + 10.0, cy - 14.0, cx + 4.0, cy - 20.0);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &paint(Rgba(200, 170, 110, 255)), &stroke(2.0), Transform::identity(), None);
            }
            if t.fuse > 0.0 {
                let s = 4.0 + 3.0 * (t.t * 30.0).sin().abs();
                for k in 0..6 {
                    let a = k as f32 * PI / 3.0 + t.t * 9.0;
                    line(pm, (cx + 4.0, cy - 20.0), (cx + 4.0 + a.cos() * s, cy - 20.0 + a.sin() * s), Rgba(255, 220, 90, 255), 1.5);
                }
                text(pm, &format!("{:.0}", t.fuse.ceil()), x, y + 5.0, 13.0, Rgba(255, 90, 60, 255), 255);
            }
        }
        Kind::Cannon => {
            let (px, py) = (t.pivot().0 + ox, t.pivot().1 + oy);
            // barrel
            let a = t.aim;
            let b = [(-8.0f32, -11.0f32), (62.0, -9.0), (62.0, 9.0), (-8.0, 11.0)];
            let pts: Vec<(f32, f32)> = b.iter().map(|&(bx, by)| rot(bx, by, px, py, a)).collect();
            poly(pm, &pts, Rgba(58, 60, 68, 255), Some((Rgba(0, 0, 0, 200), 2.0)));
            let rim = [(56.0f32, -11.5f32), (64.0, -11.5), (64.0, 11.5), (56.0, 11.5)];
            let pts: Vec<(f32, f32)> = rim.iter().map(|&(bx, by)| rot(bx, by, px, py, a)).collect();
            poly(pm, &pts, Rgba(90, 92, 100, 255), Some((Rgba(0, 0, 0, 200), 1.5)));
            // carriage and wheel
            poly(pm, &[(x - 30.0, y + 8.0), (x + 30.0, y + 8.0), (x + 18.0, y - 12.0), (x - 18.0, y - 12.0)], Rgba(130, 84, 44, 255), Some((Rgba(40, 24, 10, 220), 2.0)));
            circle(pm, x, y + 10.0, 16.5, Rgba(30, 20, 10, 230));
            circle(pm, x, y + 10.0, 14.0, Rgba(150, 100, 52, 255));
            for k in 0..6 {
                let ka = k as f32 * PI / 3.0 + t.x * 0.05;
                line(pm, (x, y + 10.0), (x + ka.cos() * 13.0, y + 10.0 + ka.sin() * 13.0), Rgba(80, 52, 24, 255), 2.0);
            }
            circle(pm, x, y + 10.0, 3.5, Rgba(60, 60, 66, 255));
            if !t.load.is_empty() {
                text(pm, &format!("{}", t.load.len()), x, y - 20.0, 16.0, Rgba(255, 225, 74, 255), 255);
            }
        }
        Kind::Wrecker => {
            let (ax, ay) = (t.anchor.0 + ox, t.anchor.1 + oy);
            // chain links
            let (dx, dy) = (x - ax, y - ay);
            let d = (dx * dx + dy * dy).sqrt().max(1.0);
            let n = (d / 12.0) as i32;
            for k in 0..n {
                let u = (k as f32 + 0.5) / n as f32;
                let (cx, cy) = (ax + dx * u, ay + dy * u);
                let (ux, uy) = (dx / d * 5.0, dy / d * 5.0);
                let c = if k % 2 == 0 { Rgba(150, 152, 160, 255) } else { Rgba(110, 112, 120, 255) };
                line(pm, (cx - ux, cy - uy), (cx + ux, cy + uy), Rgba(0, 0, 0, 160), 5.0);
                line(pm, (cx - ux, cy - uy), (cx + ux, cy + uy), c, 3.0);
            }
            // anchor block
            poly(pm, &[(ax - 14.0, ay - 10.0), (ax + 14.0, ay - 10.0), (ax + 10.0, ay + 6.0), (ax - 10.0, ay + 6.0)], Rgba(200, 160, 40, 255), Some((Rgba(60, 40, 0, 220), 2.0)));
            // ball
            circle(pm, x, y, t.r + 2.0, Rgba(0, 0, 0, 220));
            circle(pm, x, y, t.r, Rgba(46, 48, 54, 255));
            circle(pm, x - t.r * 0.32, y - t.r * 0.38, t.r * 0.28, Rgba(130, 135, 150, 140));
            let (rx, ry) = (x - dx / d * t.r, y - dy / d * t.r);
            circle(pm, rx, ry, 6.0, Rgba(110, 112, 120, 255));
        }
        Kind::Torch => {
            let (fx, fy) = (t.flame().0 + ox, t.flame().1 + oy);
            let (bx, by) = (x - t.ang.sin() * 8.0, y + t.ang.cos() * 8.0);
            line(pm, (bx, by), (fx, fy), Rgba(40, 24, 10, 230), 9.0);
            line(pm, (bx, by), (fx, fy), Rgba(150, 96, 46, 255), 6.0);
            let (wx, wy) = (fx - (fx - bx) * 0.12, fy - (fy - by) * 0.12);
            line(pm, (wx, wy), (fx, fy), Rgba(70, 60, 50, 255), 9.0);
            if t.lit {
                flame(pm, fx, fy + 2.0, 30.0, t.t, t.id as f32);
            } else {
                for k in 0..3 {
                    let u = (t.t * 0.6 + k as f32 / 3.0).rem_euclid(1.0);
                    circle(pm, fx + (u * 9.0 + k as f32).sin() * 4.0, fy - u * 34.0, 3.0 + u * 4.0, Rgba(200, 200, 200, (110.0 * (1.0 - u)) as u8));
                }
            }
        }
        Kind::Lava | Kind::Water => {
            let a = t.ang;
            let (r, cx, cy) = (t.r, x, y);
            let body = [(-r, -r * 0.8), (r, -r * 0.8), (r * 0.75, r), (-r * 0.75, r)];
            let pts: Vec<(f32, f32)> = body.iter().map(|&(bx, by)| rot(bx, by, cx, cy, a)).collect();
            poly(pm, &pts, Rgba(150, 156, 166, 255), Some((Rgba(30, 32, 36, 220), 2.0)));
            let fill = if t.kind == Kind::Lava { Rgba(255, 110, 20, 255) } else { Rgba(70, 150, 255, 240) };
            let top = [(-r * 0.92, -r * 0.8), (r * 0.92, -r * 0.8), (r * 0.88, -r * 0.45), (-r * 0.88, -r * 0.45)];
            let pts: Vec<(f32, f32)> = top.iter().map(|&(bx, by)| rot(bx, by, cx, cy, a)).collect();
            poly(pm, &pts, fill, None);
            if t.kind == Kind::Lava {
                let (gx, gy) = rot(0.0, -r * 0.62, cx, cy, a);
                circle(pm, gx, gy, r * 0.25, Rgba(255, 230, 120, 200));
            }
            // handle
            let (h0, h1, h2) = (rot(-r, -r * 0.8, cx, cy, a), rot(0.0, -r * 1.7, cx, cy, a), rot(r, -r * 0.8, cx, cy, a));
            let mut pb = PathBuilder::new();
            pb.move_to(h0.0, h0.1);
            pb.quad_to(h1.0, h1.1, h2.0, h2.1);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &paint(Rgba(40, 40, 46, 255)), &stroke(2.5), Transform::identity(), None);
            }
            // band
            let band = [rot(-r * 0.9, r * 0.1, cx, cy, a), rot(r * 0.9, r * 0.1, cx, cy, a)];
            line(pm, band[0], band[1], Rgba(110, 116, 126, 255), 3.0);
        }
    }
}

pub fn draw_drops(pm: &mut PixmapMut, drops: &[Drop], ox: f32, oy: f32, t: f32) {
    // dark edges first, then the bodies, so neighbouring drops merge into a puddle
    for d in drops {
        let c = match d.kind {
            Liquid::Water => Rgba(20, 60, 140, 110),
            Liquid::Lava => Rgba(120, 20, 0, 220),
            Liquid::Stone => Rgba(30, 30, 32, 230),
        };
        circle(pm, d.x + ox, d.y + oy, DROP_R + 1.3, c);
    }
    for d in drops {
        let c = match d.kind {
            Liquid::Water => Rgba(80, 160, 255, 170),
            Liquid::Lava => {
                let glow = 0.5 + 0.5 * (t * 3.0 + d.x * 0.05).sin();
                Rgba(255, (90.0 + 80.0 * glow) as u8, 20, 255)
            }
            Liquid::Stone => Rgba(90, 88, 92, 255),
        };
        circle(pm, d.x + ox, d.y + oy, DROP_R, c);
    }
    for d in drops.iter().filter(|d| d.kind == Liquid::Lava) {
        circle(pm, d.x + ox - 0.8, d.y + oy - 0.8, DROP_R * 0.4, Rgba(255, 240, 160, 200));
    }
}
