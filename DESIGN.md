# Stickmen (Rust) — design

A port of the Python/PySide6 prototype in `python/` with the same behaviour, plus
things Python couldn't do: physics on all cores (rayon), per-figure sprites
rendered in parallel, damage-tracked direct Wayland rendering (no Qt), and a
much higher figure limit.

The Python source is the spec. When porting, keep names, numbers and
behaviour the same unless this file says otherwise.

## Processes and threads

* `stickmen-rs` — the overlay app. Main thread: calloop loop with the Wayland
  connection (smithay-client-toolkit, wlr-layer-shell surface, shm buffers).
  A tokio runtime on background threads runs D-Bus (zbus), the tray (ksni),
  the cursor portal (ashpd) and AT-SPI. They talk to the main loop with
  `calloop::channel::Sender<app::Msg>`.
* `stickmen-rs-settings` — the settings window (eframe), a separate process.
  It talks to the app over D-Bus only (see protocol below).
* The figures' own notepad is a separate small window process too (see apps).

D-Bus: service `local.stickmenrs`, object `/`, interface `local.stickmenrs.Feed`,
methods `feed(s) -> i`, `command(s) -> s`, `pid() -> i`. KWin script name
`stickmenrs-feed` (kwin/feed.js). Config: `~/.config/stickmen-rs/config.json`.
This lets it run next to the Python version.

## Frame

`World::step(dt, now)`:
1. cursor bookkeeping, buildings (`Structure::step`)
2. behaviour pass, serial: for each figure `Figure::behave(dt, &mut World)` —
   timers, override poses, `behave::think` when idle, poll the activity,
   `behave::react_to_cursor`, `check_push`. The figure is **taken out of
   `world.figures`** while this runs (its slot is `None`).
3. physics pass, parallel (rayon): `Figure::physics(dt, &World)` — springs,
   ground/air/ragdoll integration, joint positions, landing. Read-only world;
   effects go to `figure.fx` and are merged after.

## Activities (the Python generators)

Activities are `async fn`s returning `()` (or a value, for helpers like
`climb_up -> bool`). `act::frame().await` == Python `yield`; calling another
activity with `.await` == `yield from`. A figure runs one at a time:
`f.start(act::boxed(some_activity(args)), "name")`.

Inside an activity, get the figure and world with `act::cx()` (or `act::fig()` /
`act::world()`). **Never hold those references across an `.await`** — fetch
them again after each await. Typical shape:

```rust
pub async fn a_walk(tx: f32, run: bool, maxt: f32) {
    let mut t = 0.0;
    loop {
        {
            let (f, _w) = act::cx();
            if f.mode != GROUND || t >= maxt || (tx - f.x).abs() < 2.0 { break; }
            // ... set f.vx, f.target, f.k
        }
        act::frame().await;
        t += act::fig().dt;
    }
}
```

Other figures are referenced by id (`FigId`); `w.fig(id)`, `w.fig_mut(id)`,
`w.with_fig(id, |o, w| ...)` (takes it out of the world so you can use `o` and
`w` together). The running figure itself is NOT in `w.figures`.

Python `try/finally` cleanup → `act::OnDrop::new(move |w: &mut World| {...})`
kept alive in the activity; it runs (on the world, by id) when the activity
finishes or is replaced.

`act::hold_opt(dur, |t| pose, HoldOpt{..})`, `hold`, `hold_k`, `hold_kz` are the
Python `hold()`. Poses are in `poses.rs` (`P::crouch(0.8)`, `P::stand(t, Style::Hips)`,
`P::walk(ph, run, stride)` …). Override poses: `f.override_pose(t, OvrPose::Fixed(p) | OvrPose::Func(fnptr), k, vx, zeta)`.

Strings that were Python `act_name`s stay the same `&'static str`s ("idle",
"walk", "spar", "build", "play", "app", "grab_cursor", …).

Platforms: `world::Plat { pid, y, x0, x1, lreal, rreal, jump, private, sid }`.
`f.plat` is the platform id String ("" when none, "floor" for the floor).
Window ids are KWin internal ids like "{…}".

## Command / state protocol

Everything that changes settings goes through `App::command(&str) -> String`
(D-Bus `command`, the tray and the settings window all use it).

`state` returns JSON:
```json
{
 "figures": [{"id": 3, "name": "Orange", "color": "#ff8a1f"}],
 "colors": [["Orange", "#ff8a1f"], ["Blue", "#2f8cff"], ...],
 "max_figures": 500,
 "size_px": 72, "size_range": [40, 140], "sizes": [["Small", 54], ["Medium", 72], ["Large", 96]],
 "fight": "Sometimes", "fight_levels": ["Never", "Rarely", "Sometimes", "Often", "All the time"],
 "blur": true, "behind": false, "cursor_fun": true, "push": false,
 "clickthrough": false, "paused": false, "autostart": false,
 "grab": {"enabled": false, "idle": 2.5, "gap": 30.0, "permission": "off|asking|ready|denied|error"},
 "build": "Sometimes", "build_levels": ["Never", "Rarely", "Sometimes", "Often"],
 "max_buildings": 3, "max_buildings_limit": 8,
 "build_kinds": ["house", "tower", "slide", "swing"],
 "kinds": [["house", "House"], ["tower", "Lookout tower"], ["slide", "Slide"], ["swing", "Swing"]],
 "buildings": [{"index": 0, "kind": "house", "name": "House", "color": "#ff8a1f", "done": true, "fraction": 1.0}],
 "apps": {"enabled": false, "ui": false, "chat": false, "freq": "Sometimes",
          "freqs": ["Rarely", "Sometimes", "Often"], "mode": "whitelist",
          "list": [{"id": "org.kde.kcalc", "name": "KCalc", "icon": "accessories-calculator", "checked": true}]}
}
```

Commands (space separated; the rest of the line is the last argument):
* `state`, `status` (debug JSON), `fps` (debug JSON)
* `settings` / `show` — open the settings window
* `add [ColorName|#rrggbb]`, `remove <id>`, `remove-all`, `count <n>`,
  `recolor <id> <ColorName>`, `act <id> <flip|wave|dance|pushups|sit|stretch|dash|build>`
* `set <key> <value>`: `size_px <int>`, `fight <level>`, `blur 0|1`, `behind 0|1`,
  `cursor_fun 0|1`, `push 0|1`, `clickthrough 0|1`, `paused 0|1`, `autostart 0|1`,
  `grab 0|1`, `grab_idle <secs>`, `grab_gap <secs>`, `build <level>`,
  `max_buildings <n>`, `build_kind <kind> 0|1`, `apps 0|1`, `apps_ui 0|1`,
  `apps_chat 0|1`, `apps_freq <name>`, `apps_mode whitelist|blacklist`,
  `app_checked <desktop-id> 0|1`
* `try-grab`, `try-apps`, `rescan-apps`, `build [kind]`, `tear <index>|all`
* `quit`
* debug: `fling`, `nudge <dx> <dy>`, `layer front|back`, `try-app <desktop-id>`

## Files

| file | what |
|---|---|
| main.rs | CLI, single instance, start |
| app.rs | App: owns World, settings, commands, save/load, glue |
| config.rs | settings file |
| util.rs, modes.rs, poses.rs | helpers, modes, skeleton + poses |
| world.rs | World, Plat, Effect, feed, frame step |
| figure.rs | Figure: physics, ragdoll, hits, pushes, held |
| act.rs | activity runtime |
| behave.rs | think() and the activities from figure.py |
| structures.rs, play.rs, render_struct.rs | buildings: logic, activities, drawing |
| apps.rs | opening apps, AT-SPI, typing, notepad |
| render.rs | drawing figures/effects/text into tiny-skia pixmaps |
| overlay.rs | Wayland layer surface, buffers, damage, input |
| dbus.rs | D-Bus service, KWin script |
| portal.rs | moving the real cursor (RemoteDesktop portal) |
| tray.rs | tray icon + menu |
| bin/settings.rs | settings window |
