# Stickmen

Stick figures that live on your KDE Plasma desktop. They walk along the
taskbar, climb and jump between window title bars, ride along when you drag a
window (and fall off when you close it), spar with each other, build houses,
mess with your cursor, and get very upset when you throw them around.

## Inspiration

This project is a love letter to **[Alan Becker](https://www.youtube.com/@alanbecker)**
and his *Animator vs. Animation* series, where a stick figure comes alive on a
computer screen and fights back against the person using it. The motion here
(snappy wind-ups, held strikes, squash and stretch, bowed limbs, speed smears)
was tuned by studying the timing of those videos.

Stickmen is an independent fan project. It is not affiliated with or endorsed by
Alan Becker, and it uses no characters, art, sound or footage from his work:
the figures are original, coloured stick figures drawn entirely in code.

## Features

- **They live on your desktop.** Window title bars are platforms: figures
  walk, jump, climb window edges, sit on edges and drop off. Drag a window and
  they ride it; close it and they fall.
- **Hand-animated feel.** Springy poses with overshoot, turning through a front
  view, idle weight shifts and glances, head lag, squash and stretch, bowed
  limbs and motion smears (motion blur can be turned off).
- **Real physics.** Verlet ragdolls for throws, big hits and falls; they tumble,
  hit the floor and get back up.
- **Fighting.** Figures spar with footwork, jabs, crosses, kicks, uppercuts,
  blocks and flying kicks, with hit-stop on impact. How often is a setting.
- **You can grab them.** Pick one up by any limb, swing it around and throw it.
  Double-click for a flip, poke them, or push them around with the mouse.
- **They hold a grudge.** A hidden anger meter rises when you poke, swing,
  throw or slam them. Angry figures glare, punch at your cursor and try to grab it.
- **They grab your cursor** (opt-in). They can catch the real mouse pointer and
  drag or toss it around, then let go the moment you move it yourself. This
  uses the XDG RemoteDesktop portal (KDE asks for permission once) and only
  sends relative pointer motion, never clicks or keys.
- **Buildings.** They build a house (doors, bed, table, attic, roof), a lookout
  tower, a slide and a swing piece by piece with a hammer, help each other, and
  then play in them.
- **Toys.** Wrecking ball; a cannon you load by dropping balls, explosives or
  stick figures onto it; beach balls; explosives with fuses and chain
  reactions; a torch that sets figures on fire (burning figures panic and crumble
  to ash); buckets of lava and water that pour, pool and flow off edges. Water
  puts out fires and turns lava to stone.
- **The Giant.** Summon a stick figure ten times everyone's size that hunts the
  others down with sweeping kicks and ground-shaking stomps.
- **Knobs.** Size (5 to 140 px), gravity (0.05× to 4×), how often they fight and
  build, up to 10,000 figures, in front of or behind your windows,
  click-through mode, start on login.
- **Apps and typing** (opt-in, off by default). A figure can stomp the start
  button to open an app from a list you choose, then read the app's buttons
  and text boxes over AT-SPI and use them. By default they only type into their
  own notepad. In chat apps they only ever type a draft, and they never press
  Enter, Send, Delete, Save, Buy or Log out.

## Requirements

- KDE Plasma 6 on Wayland. Stickmen draws on a wlr-layer-shell surface, and a
  small KWin script tells it where windows and the cursor are.
- Rust 1.85 or newer (edition 2024) to build.
- `xdg-desktop-portal-kde` for cursor grabbing, and the AT-SPI accessibility bus
  for the apps feature. Both are standard on Plasma.

## Install

The easiest way is the AppImage from the
[Releases](https://github.com/Jecobe/stickmen/releases) page. It runs on any
distro with Plasma 6 (glibc 2.35 or newer):

```sh
chmod +x Stickmen-*-x86_64.AppImage
./Stickmen-*-x86_64.AppImage
```

"Start on login" in the settings works with the AppImage too.

To build from source:

```sh
git clone https://github.com/Jecobe/stickmen.git
cd stickmen
./install.sh        # builds a release binary and adds "Stickmen" to your app launcher
```

Or run it straight from the build:

```sh
cargo build --release
./target/release/stickmen-rs
```

Command line:

| | |
|---|---|
| `stickmen-rs` | start (if it's already running, open the settings) |
| `stickmen-rs --add red` | add a figure to the running instance (`--add giant` for the Giant) |
| `stickmen-rs --settings` | open the settings window |
| `stickmen-rs --quit` | quit the running instance |
| `stickmen-rs --sim 1000` | headless benchmark |

## Using it

- **Tray icon:** left-click for settings, middle-click to add a figure. The
  menu has figures, fighting, buildings, toys, gravity and the main switches.
- **Settings window:** Stick figures, Behavior, Buildings, Toys, Apps & typing.
- **Figures:** drag to carry and throw, double-click for a flip, right-click for
  a menu (wave, dance, sit, dash, build, colour, remove…).
- **Toys:** drag to move or throw, right-click to remove.
  - Cannon: drag the barrel to aim and click to fire.
  - Explosive: click to light the fuse.
  - Buckets: hold one to pour it.
  - Wrecking ball: pull it back and let go.

Settings are kept in `~/.config/stickmen-rs/config.json`.

Everything the tray and settings window do also goes through a D-Bus method, which
is handy for scripting:

```sh
gdbus call --session -d local.stickmenrs -o / -m local.stickmenrs.Feed.command "toy cannon"
gdbus call --session -d local.stickmenrs -o / -m local.stickmenrs.Feed.command "set gravity 0.3"
gdbus call --session -d local.stickmenrs -o / -m local.stickmenrs.Feed.command fps
```

The full command list is in [DESIGN.md](DESIGN.md).

## How it's built

Stickmen is written in Rust with no GUI toolkit for the overlay. It draws
straight into Wayland shared-memory buffers:

- **Rendering:** every figure, building and toy is a sprite redrawn only when it
  would look different. Changed sprites are drawn in parallel on all cores with
  [tiny-skia](https://github.com/linebender/tiny-skia), changed areas are
  composited in parallel bands, and only changed pixels are sent to the compositor.
- **Simulation:** each frame runs behaviour serially (figures interact), then
  springs, ragdolls and collisions for every figure in parallel with
  [rayon](https://github.com/rayon-rs/rayon).
- **Behaviour:** what a figure does is written as Rust `async fn`s, where each
  `.await` is one frame.
- **Desktop integration:** a KWin script streams window and cursor positions
  over D-Bus ([zbus](https://github.com/dbus2/zbus)). The tray uses
  [ksni](https://github.com/iovxw/ksni), cursor control uses
  [ashpd](https://github.com/bilelmoussaoui/ashpd), and the settings window
  and notepad use [egui](https://github.com/emilk/egui).

Roughly, on one machine: 1,000 figures at 60 fps, and about 0.04 ms of
simulation per frame for 100 figures. See [DESIGN.md](DESIGN.md) for the
architecture.

`python/` holds the original prototype (Python + PySide6/QML), kept for reference.

## Privacy

Stickmen makes no network connections.
- **KWin script:** only reads window positions, titles of its own windows, and
  the cursor position.
- **Cursor grabbing:** off unless you turn it on, and it only moves the pointer.
- **Apps feature:** off unless you turn it on. It only touches apps the figures
  opened themselves, and the apps you allow.

## License

GPL-3.0. See [LICENSE](LICENSE).
