//! Stickmen (Rust): stick figures that live on your KDE Plasma (Wayland) desktop.
//!
//!   stickmen-rs               start (or, if already running, open the settings)
//!   stickmen-rs --add red     add a figure to the running instance
//!   stickmen-rs --quit        quit the running instance
//!   stickmen-rs --settings    open the settings window
//!   stickmen-rs --sim [n]     headless benchmark
mod act;
mod app;
mod apps;
mod apps_glue;
mod behave;
mod config;
mod dbus;
mod figure;
mod modes;
mod overlay;
mod play;
mod portal;
mod poses;
mod render;
mod render_struct;
mod structures;
mod toys;
mod render_toys;
mod tray;
mod util;
mod world;

use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::calloop::{
    channel,
    timer::{TimeoutAction, Timer},
    EventLoop,
};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::{globals::registry_queue_init, Connection};

use app::{App, Msg};
use overlay::{Main, Overlay};

const FEED_JS: &str = include_str!("../kwin/feed.js");

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |s: &str| args.iter().position(|a| a == s);
    if let Some(i) = arg("--render-test") {
        render_test(args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(5.0), args.get(i + 2).cloned().unwrap_or("/tmp/rt.png".into()));
        return;
    }
    if arg("--toy-test").is_some() {
        toy_test();
        return;
    }
    if arg("--anger-test").is_some() {
        anger_test();
        return;
    }
    if let Some(i) = arg("--sim") {
        sim(args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(100));
        return;
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");

    // talk to a running instance instead of starting a second one
    let forward = if let Some(i) = arg("--add") {
        Some(format!("add {}", args.get(i + 1).cloned().unwrap_or_default()))
    } else if arg("--quit").is_some() {
        Some("quit".to_string())
    } else if arg("--settings").is_some() {
        Some("settings".to_string())
    } else {
        None
    };
    match &forward {
        Some(cmd) => {
            if let Some(r) = rt.block_on(dbus::ask_running(cmd)) {
                println!("stickmen-rs: {r}");
                return;
            }
            if cmd == "quit" || cmd.starts_with("add") {
                println!("stickmen-rs: not running");
                return;
            }
        }
        None => {
            if rt.block_on(dbus::ask_running("show")).is_some() {
                return;
            }
        }
    }

    let cfg = config::Config::load();
    let conn = Connection::connect_to_env().expect("not running under Wayland");
    let (globals, queue) = registry_queue_init::<Main>(&conn).expect("wayland registry");
    let qh = queue.handle();
    let mut event_loop: EventLoop<Main> = EventLoop::try_new().expect("event loop");
    let ov = Overlay::new(conn.clone(), &globals, &qh, cfg.behind);
    let world = world::World::new((0.0, 0.0, 1920.0, 1080.0), cfg.size_px as f32);
    let app = App::new(cfg, world, rt.handle().clone());
    let mut main = Main { app, ov };
    WaylandSource::new(conn, queue).insert(event_loop.handle()).expect("wayland source");

    let (tx, rx) = channel::channel::<Msg>();
    event_loop
        .handle()
        .insert_source(rx, |ev, _, m: &mut Main| {
            if let channel::Event::Msg(msg) = ev {
                m.app.handle(&mut m.ov, msg);
            }
        })
        .expect("channel");

    // D-Bus service + the KWin script that feeds it
    let script = write_feed_script();
    match rt.block_on(dbus::serve(tx.clone())) {
        Ok(c) => {
            if let Err(e) = rt.block_on(dbus::load_kwin_script(&c, &script)) {
                eprintln!("stickmen-rs: KWin scripting not reachable ({e}); figures will stay on the floor.");
            }
            main.app.dbus = Some(c);
        }
        Err(e) => eprintln!("stickmen-rs: D-Bus service failed: {e}"),
    }
    main.app.portal = Some(portal::spawn(rt.handle(), tx.clone()));
    if main.app.world.grab_enabled {
        main.app.set_grab(true);
    }
    let txt = tx.clone();
    main.app.tray = Some(tray::spawn(
        rt.handle(),
        Arc::new(move |c: String| {
            let _ = txt.send(Msg::Command(c, None));
        }),
    ));
    let txs = tx.clone();
    rt.spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).unwrap();
        let mut int = signal(SignalKind::interrupt()).unwrap();
        tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        let _ = txs.send(Msg::Command("quit".into(), None));
    });

    // frames: 60 per second on a steady schedule
    let period = Duration::from_micros(16_667);
    let mut next = Instant::now();
    event_loop
        .handle()
        .insert_source(Timer::immediate(), move |_, _, m: &mut Main| {
            m.app.tick(&mut m.ov);
            next += period;
            let now = Instant::now();
            if next < now {
                next = now + Duration::from_millis(1);
            }
            TimeoutAction::ToInstant(next)
        })
        .expect("timer");
    if forward.as_deref() == Some("settings") {
        main.app.open_settings();
    }
    while !main.app.quit {
        if event_loop.dispatch(Duration::from_millis(100), &mut main).is_err() {
            break;
        }
    }
    main.app.shutdown();
}

fn write_feed_script() -> String {
    let dir = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("stickmen-rs");
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join("feed.js");
    let _ = std::fs::write(&p, FEED_JS);
    p.display().to_string()
}

/// Headless benchmark: n figures, a few windows, 60 simulated seconds.
fn sim(n: usize) {
    let mut w = world::World::new((0.0, 0.0, 1920.0, 1080.0), 72.0);
    let feed = serde_json::json!({"a": [0, 0, 1920, 1040], "w": [["A", 300, 300, 900, 600], ["B", 1000, 500, 700, 400]], "c": [900, 500]});
    w.apply_feed(&feed, 0.0);
    for i in 0..n {
        w.add_figure(app::COLORS[i % 10].1, app::COLORS[i % 10].0, None);
    }
    let dt = 1.0 / 60.0;
    let mut t = 0.0f64;
    let t0 = Instant::now();
    let mut acts = std::collections::HashMap::new();
    let frames: usize = std::env::var("SIM_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(3600);
    let mut tsum = (0.0f32, 0.0f32, 0.0f32);
    for _ in 0..frames {
        t += dt as f64;
        w.step(dt, t);
        tsum = (tsum.0 + w.timing.0, tsum.1 + w.timing.1, tsum.2 + w.timing.2);
        for f in w.figs() {
            *acts.entry(f.act_name).or_insert(0usize) += 1;
        }
    }
    let el = t0.elapsed().as_secs_f64();
    let fr = frames as f32;
    println!("{n} figures: {:.3} ms/frame (simulation only), {} threads; buildings {:.3} behaviour {:.3} physics {:.3}",
             el * 1000.0 / frames as f64, rayon::current_num_threads(), tsum.0 / fr, tsum.1 / fr, tsum.2 / fr);
    let mut v: Vec<_> = acts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    let tot: usize = v.iter().map(|x| x.1).sum();
    println!("  {}", v.iter().take(12).map(|(k, c)| format!("{} {:.0}%", if k.is_empty() { "-" } else { k }, 100.0 * *c as f64 / tot as f64)).collect::<Vec<_>>().join(", "));
}

/// Draw a few figures at size h (crowd and normal detail) into a PNG, for checking tiny sizes.
fn render_test(h: f32, out: String) {
    let mut w = world::World::new((0.0, 0.0, 400.0, 120.0), h);
    w.apply_feed(&serde_json::json!({"a": [0, 0, 400, 100]}), 0.0);
    for i in 0..8 {
        w.add_figure(app::COLORS[i].1, app::COLORS[i].0, Some(30.0 + i as f32 * 45.0));
    }
    if std::env::var("GIANT").is_ok() {
        let id = w.add_giant(Some(200.0));
        let f = w.fig(id).unwrap();
        println!("giant h {} bbox {:?} has_pts {}", f.h, f.bbox, f.has_pts);
    }
    let mut t = 0.0;
    for _ in 0..240 {
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
    }
    if let Some(f) = w.figs().find(|f| f.giant) {
        println!("after 4 s: giant h {} bbox {:?} pts0 {:?} mode {} act {}", f.h, f.bbox, f.pts[0], f.mode, f.act_name);
    }
    let mut pm = tiny_skia::Pixmap::new(400, 120).unwrap();
    pm.fill(tiny_skia::Color::from_rgba8(40, 44, 52, 255));
    for (i, f) in w.figs().enumerate() {
        render::draw_figure(&mut pm.as_mut(), f, 0.0, 0.0, true, (0.0, 0.0), i >= 4);
    }
    pm.save_png(&out).unwrap();
    println!("saved {out}");
}

/// Poke, swing and throw one figure into the floor; print its anger and what it does after.
fn anger_test() {
    let mut w = world::World::new((0.0, 0.0, 1920.0, 1080.0), 72.0);
    w.apply_feed(&serde_json::json!({"a": [0, 0, 1920, 1040], "w": [], "c": [900, 900]}), 0.0);
    let id = w.add_figure("#ff8a1f", "Orange", Some(900.0));
    let mut t = 0.0;
    let mut run = |w: &mut world::World, secs: f32, t: &mut f64| {
        for _ in 0..(secs * 60.0) as usize {
            *t += 1.0 / 60.0;
            w.step(1.0 / 60.0, *t);
        }
    };
    run(&mut w, 2.0, &mut t);
    let a = |w: &world::World| w.fig(id).map(|f| (f.anger, f.act_name)).unwrap();
    println!("start: {:?}", a(&w));
    for _ in 0..2 {
        w.with_fig(id, |f, w| f.poke(w));
        run(&mut w, 0.5, &mut t);
    }
    println!("after 2 pokes: {:?}", a(&w));
    // grab, swing hard for 1.5 s, then hurl it at the floor
    w.with_fig(id, |f, _| { let p = f.pts[poses::HIP]; f.grab(poses::NECKJ, p); });
    let mut gx = 900.0;
    for i in 0..90 {
        gx += if (i / 10) % 2 == 0 { 40.0 } else { -40.0 };
        if let Some(f) = w.fig_mut(id) { f.grip_pos = (gx, 500.0); }
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
    }
    println!("after swinging: {:?}", a(&w));
    w.fig_mut(id).unwrap().release(400.0, 2800.0);
    run(&mut w, 3.0, &mut t);
    println!("after being slammed down: {:?}", a(&w));
    let mut seen = std::collections::BTreeMap::new();
    for _ in 0..(20 * 60) {
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
        *seen.entry(w.fig(id).unwrap().act_name).or_insert(0) += 1;
    }
    println!("next 20 s, frames per activity: {seen:?}");
    println!("anger after 20 s: {:.2}", a(&w).0);
    run(&mut w, 60.0, &mut t);
    println!("anger after another minute: {:.2}", a(&w).0);
}

/// Exercise the giant, the toys and the liquid headlessly.
fn toy_test() {
    use toys::{Kind, Liquid};
    let mut w = world::World::new((0.0, 0.0, 1920.0, 1080.0), 72.0);
    w.apply_feed(&serde_json::json!({"a": [0, 0, 1920, 1040], "w": [["A", 300, 500, 700, 400]], "c": [100, 100]}), 0.0);
    w.fight = "Never".into();
    for i in 0..30 {
        w.add_figure(app::COLORS[i % 10].1, app::COLORS[i % 10].0, None);
    }
    let mut t = 0.0f64;
    let run = |w: &mut world::World, secs: f32, t: &mut f64| {
        for _ in 0..(secs * 60.0) as usize {
            *t += 1.0 / 60.0;
            w.step(1.0 / 60.0, *t);
            for f in w.figs() {
                assert!(f.pts.iter().all(|p| p.0.is_finite() && p.1.is_finite()), "non-finite figure {}", f.name);
            }
        }
    };
    run(&mut w, 3.0, &mut t);
    // the giant
    let gid = w.add_giant(Some(960.0));
    let mut flung = 0;
    for _ in 0..(12 * 60) {
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
        flung = flung.max(w.figs().filter(|f| f.mode == modes::RAG && !f.giant).count());
    }
    let g = w.fig(gid).unwrap();
    println!("giant: h {:.0} px, act {}, most small figures flying at once: {}", g.h, g.act_name, flung);
    w.remove_figure(gid);
    run(&mut w, 4.0, &mut t);
    // the torch: hold it against a figure's head
    let n0 = w.count();
    let mut tb = std::mem::take(&mut w.toys);
    let torch = tb.spawn(Kind::Torch, &w);
    w.toys = tb;
    let victim = w.figs().find(|f| f.mode == modes::GROUND).map(|f| f.id).unwrap();
    for _ in 0..20 {
        let (hx, hy) = w.fig(victim).map(|f| f.pts[poses::HEAD]).unwrap_or((0.0, 0.0));
        if let Some(tt) = w.toys.get_mut(torch) {
            tt.held = true;
            tt.x = hx;
            tt.y = hy + 46.0;
        }
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
    }
    let burning = w.figs().filter(|f| f.burning > 0.0).count();
    if let Some(tt) = w.toys.get_mut(torch) {
        tt.held = false;
        tt.x = 1800.0;
    }
    run(&mut w, 6.0, &mut t);
    println!("torch: {burning} on fire after touching; figures {} -> {} (burnt up: {})", n0, w.count(), w.figures_died);
    // lava poured on the floor
    let mut tb = std::mem::take(&mut w.toys);
    let lava = tb.spawn(Kind::Lava, &w);
    w.toys = tb;
    for i in 0..150 {
        if let Some(tt) = w.toys.get_mut(lava) {
            tt.held = true;
            tt.x = 700.0 + i as f32 * 2.0;
            tt.y = 900.0;
            tt.vx = 120.0;
        }
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
    }
    if let Some(tt) = w.toys.get_mut(lava) {
        tt.held = false;
    }
    run(&mut w, 4.0, &mut t);
    let ld = w.toys.drops.iter().filter(|d| d.kind == Liquid::Lava).count();
    let resting = w.toys.drops.iter().filter(|d| d.rest).count();
    println!("lava: {} drops, {} resting; figures burning now {}, burnt up so far {}", ld, resting, w.figs().filter(|f| f.burning > 0.0).count(), w.figures_died);
    // water on top of it
    let mut tb = std::mem::take(&mut w.toys);
    let water = tb.spawn(Kind::Water, &w);
    w.toys = tb;
    for i in 0..150 {
        if let Some(tt) = w.toys.get_mut(water) {
            tt.held = true;
            tt.x = 700.0 + i as f32 * 2.0;
            tt.y = 880.0;
            tt.vx = 120.0;
        }
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
    }
    if let Some(tt) = w.toys.get_mut(water) {
        tt.held = false;
    }
    run(&mut w, 3.0, &mut t);
    let count = |k: Liquid, w: &world::World| w.toys.drops.iter().filter(|d| d.kind == k).count();
    println!("after water: lava {} water {} stone {}", count(Liquid::Lava, &w), count(Liquid::Water, &w), count(Liquid::Stone, &w));
    // a cannon loaded with two bombs, a ball and a figure
    let mut tb = std::mem::take(&mut w.toys);
    let cannon = tb.spawn(Kind::Cannon, &w);
    for k in [Kind::Bomb, Kind::Bomb, Kind::Ball] {
        let id = tb.spawn(k, &w);
        let toy = toys::take(&mut tb, id).unwrap();
        tb.load_cannon(cannon, toys::Load::Toy(toy));
    }
    w.toys = tb;
    let passenger = w.figs().find(|f| f.mode == modes::GROUND && !f.giant).map(|f| f.id).unwrap();
    w.toys.load_cannon(cannon, toys::Load::Fig(passenger));
    if let Some(f) = w.fig_mut(passenger) {
        f.stop("stowed");
        f.mode = modes::RAG;
        f.stowed = Some(cannon);
    }
    run(&mut w, 2.0, &mut t);
    let mut tb = std::mem::take(&mut w.toys);
    tb.fire(cannon, &mut w);
    w.toys = tb;
    let mut booms = 0;
    for _ in 0..(5 * 60) {
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
        booms += w.effects.iter().filter(|e| e.kind == world::EffKind::Boom && e.t < 0.02).count();
    }
    let p = w.fig(passenger).map(|f| (f.mode, f.stowed.is_some(), f.x as i32));
    println!("cannon: {booms} explosions; passenger (mode, still inside, x): {p:?}; toys left {}", w.toys.items.len());
    // wrecking ball
    let mut tb = std::mem::take(&mut w.toys);
    tb.spawn(Kind::Wrecker, &w);
    w.toys = tb;
    let before = w.figs().filter(|f| f.mode == modes::RAG).count();
    let mut most = before;
    for _ in 0..(8 * 60) {
        t += 1.0 / 60.0;
        w.step(1.0 / 60.0, t);
        most = most.max(w.figs().filter(|f| f.mode == modes::RAG).count());
    }
    println!("wrecking ball: up to {most} figures flying (was {before})");
    // gravity extremes
    for gv in [0.1f32, 4.0] {
        w.gravity = gv;
        run(&mut w, 5.0, &mut t);
        let air = w.figs().filter(|f| f.mode != modes::GROUND).count();
        println!("gravity {gv}: {} of {} not on the ground", air, w.count());
    }
    w.gravity = 1.0;
    println!("ok: {} figures, {} toys, {} drops", w.count(), w.toys.items.len(), w.toys.drops.len());
}
