//! The stick figures' notepad: a small window they type into. Started by
//! stickmen-rs (apps.rs) with its stdin and stdout piped.
//!
//! stdin, one command per line:
//!   `#type <json string>`  append it ('\u0008' deletes the last character)
//!   `#load <json string>`  replace the page (text the user wrote earlier)
//!   `#clear`               empty page
//!   `quit` / `#quit`       exit (so does end of input)
//!   anything else          appended as a line of text
//! stdout:
//!   `edited`               the user typed in it (sent once)
//!   `text <json string>`   the page, when the user closes the window
use std::io::{BufRead, Write};
use std::sync::{Arc, OnceLock, mpsc};

use eframe::egui;

const TITLE: &str = "Stickmen Notepad";

enum Cmd {
    Type(String),
    Load(String),
    Clear,
}

fn parse(line: &str) -> Option<Cmd> {
    let json = |s: &str| serde_json::from_str::<String>(s.trim()).ok();
    if let Some(s) = line.strip_prefix("#type ") {
        json(s).map(Cmd::Type)
    } else if let Some(s) = line.strip_prefix("#load ") {
        json(s).map(Cmd::Load)
    } else if line == "#clear" {
        Some(Cmd::Clear)
    } else {
        Some(Cmd::Type(format!("{line}\n")))
    }
}

struct Notepad {
    text: String,
    rx: mpsc::Receiver<Cmd>,
    /// the user changed the page (not just the figures)
    edited: bool,
    reported: bool,
}

impl Notepad {
    fn apply(&mut self, c: Cmd) {
        match c {
            Cmd::Type(s) => {
                for ch in s.chars() {
                    if ch == '\u{8}' {
                        self.text.pop();
                    } else {
                        self.text.push(ch);
                    }
                }
            }
            Cmd::Load(s) => {
                self.text = s;
                self.edited = true;
                self.reported = true; // they know already
            }
            Cmd::Clear => {
                self.text.clear();
                self.edited = false;
            }
        }
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

impl eframe::App for Notepad {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok(c) = self.rx.try_recv() {
            self.apply(c);
        }
        let font = egui::FontId::monospace(17.0);
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .font(font)
                        .hint_text("(the stick figures write here)")
                        .desired_width(f32::INFINITY)
                        .min_size(ui.available_size())
                        .frame(egui::Frame::NONE),
                );
                if r.changed() {
                    self.edited = true;
                    if !self.reported {
                        self.reported = true;
                        say("edited");
                    }
                }
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // closed by the user: hand the page back so it can come back next time
        if !self.text.is_empty() {
            say(&format!("text {}", serde_json::to_string(&self.text).unwrap()));
        }
    }
}

/// A little orange stick figure.
fn icon() -> egui::IconData {
    let n = 64usize;
    let segs: [((f32, f32), (f32, f32)); 5] = [
        ((32.0, 22.0), (32.0, 42.0)),
        ((32.0, 27.0), (19.0, 37.0)),
        ((32.0, 27.0), (45.0, 18.0)),
        ((32.0, 42.0), (22.0, 59.0)),
        ((32.0, 42.0), (43.0, 59.0)),
    ];
    let seg_d = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = dx * dx + dy * dy;
        let u = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0);
        ((p.0 - a.0 - u * dx).powi(2) + (p.1 - a.1 - u * dy).powi(2)).sqrt()
    };
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let mut d = segs.iter().map(|(a, b)| seg_d(p, *a, *b) - 2.6).fold(f32::MAX, f32::min);
            d = d.min(((p.0 - 32.0).powi(2) + (p.1 - 12.5).powi(2)).sqrt() - 7.5);
            let a = (0.5 - d).clamp(0.0, 1.0);
            let i = (y * n + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[0xff, 0x8a, 0x1f, (a * 255.0) as u8]);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

fn main() {
    // Read stdin from the start (even before the window exists): lines wait in
    // the channel, and the window is woken up for each one once it's there.
    let (tx, rx) = mpsc::channel();
    let ctx: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let ctx2 = ctx.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line == "quit" || line == "#quit" {
                break;
            }
            if let Some(c) = parse(&line) {
                if tx.send(c).is_err() {
                    break;
                }
                if let Some(c) = ctx2.get() {
                    c.request_repaint();
                }
            }
        }
        std::process::exit(0); // stdin closed (stickmen-rs went away) or told to
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id("stickmen-rs-notepad")
            .with_inner_size([540.0, 340.0])
            .with_icon(icon()),
        ..Default::default()
    };
    let r = eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            let _ = ctx.set(cc.egui_ctx.clone());
            Ok(Box::new(Notepad { text: String::new(), rx, edited: false, reported: false }))
        }),
    );
    if let Err(e) = r {
        eprintln!("stickmen-rs-notepad: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol() {
        let (_tx, rx) = mpsc::channel();
        let mut n = Notepad { text: String::new(), rx, edited: false, reported: false };
        for l in [r#"#type "h""#, r#"#type "x""#, r#"#type "\b""#, r#"#type "i\n""#, "plain line", r#"#type "\u0008!""#]
        {
            n.apply(parse(l).unwrap());
        }
        assert_eq!(n.text, "hi\nplain line!");
        assert!(!n.edited);
        n.apply(parse(r#"#load "kept""#).unwrap());
        assert_eq!(n.text, "kept");
        assert!(n.edited);
        n.apply(parse("#clear").unwrap());
        assert_eq!(n.text, "");
        assert!(parse("#type not-json").is_none());
    }
}
