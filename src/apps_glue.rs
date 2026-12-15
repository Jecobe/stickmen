//! Glue between the app (settings, commands, frames) and apps.rs's AppBridge.
use serde_json::Value;

use crate::apps::{self, AppBridge, FREQS};
use crate::config::Config;
use crate::world::World;

pub fn configure(w: &mut World, cfg: &Config) {
    let ab = &mut w.apps;
    ab.enabled = cfg.apps_enabled;
    ab.ui = cfg.apps_ui;
    ab.chat = cfg.apps_chat;
    ab.freq = if FREQS.iter().any(|(n, _)| *n == cfg.apps_freq) { cfg.apps_freq.clone() } else { "Sometimes".into() };
    ab.set_mode(&cfg.apps_mode);
    if let Some(l) = &cfg.apps_allow {
        ab.allow = l.clone();
    }
    if let Some(l) = &cfg.apps_block {
        ab.block = Some(l.clone());
    }
    ab.schedule(false);
}

pub fn save_config(w: &World, cfg: &mut Config) {
    let ab = &w.apps;
    cfg.apps_enabled = ab.enabled;
    cfg.apps_ui = ab.ui;
    cfg.apps_chat = ab.chat;
    cfg.apps_freq = ab.freq.clone();
    cfg.apps_mode = ab.mode.clone();
    cfg.apps_allow = Some(ab.allow.clone());
    cfg.apps_block = Some(ab.block.clone().unwrap_or_default());
}

/// Once per frame, before `World::step`.
pub fn poll(w: &mut World) {
    AppBridge::poll(w);
}

pub fn state_json(w: &World) -> Value {
    w.apps.state_json()
}

/// `try-apps`, `try-app <desktop-id>`, `rescan-apps`
pub fn command(w: &mut World, head: &str, rest: &str) -> String {
    match head {
        "try-apps" => if apps::try_apps(w) { "ok" } else { "nobody free right now" }.into(),
        "try-app" if !rest.trim().is_empty() => {
            if apps::try_app(w, rest) { "ok" } else { "nobody free right now" }.into()
        }
        "try-app" => "usage: try-app <desktop-id>".into(),
        "rescan-apps" => {
            w.apps.rescan();
            "ok".into()
        }
        _ => "?".into(),
    }
}

/// `set apps|apps_ui|apps_chat 0|1`, `set apps_freq <name>`,
/// `set apps_mode whitelist|blacklist`, `set app_checked <desktop-id> 0|1`
pub fn set(w: &mut World, key: &str, val: &str) -> String {
    let on = |v: &str| matches!(v, "1" | "true" | "on" | "yes");
    let ab = &mut w.apps;
    match key {
        "apps" => ab.set_enabled(on(val)),
        "apps_ui" => ab.ui = on(val),
        "apps_chat" => ab.chat = on(val),
        "apps_freq" => {
            if !ab.set_freq(val) {
                return format!("unknown frequency; try one of: {}", FREQS.map(|f| f.0).join(", "));
            }
        }
        "apps_mode" => ab.set_mode(val),
        "app_checked" => {
            let (id, flag) = val.rsplit_once(' ').unwrap_or((val, "1"));
            ab.set_checked(id.trim(), on(flag.trim()));
        }
        _ => return "?".into(),
    }
    "ok".into()
}

pub fn shutdown(w: &mut World) {
    w.apps.shutdown();
}
