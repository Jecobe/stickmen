//! Settings, kept in ~/.config/stickmen-rs/config.json.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub crew: Vec<String>,
    pub size_px: u32,
    pub fight: String,
    pub blur: bool,
    pub gravity: f32,
    pub behind: bool,
    pub cursor_fun: bool,
    pub push: bool,
    pub clickthrough: bool,
    pub cursor_grab: bool,
    pub cursor_idle: f32,
    pub cursor_gap: f32,
    pub cursor_token: Option<String>,
    pub build: String,
    pub max_buildings: usize,
    pub build_kinds: Vec<String>,
    pub structures: Vec<serde_json::Value>,
    pub apps_enabled: bool,
    pub apps_ui: bool,
    pub apps_chat: bool,
    pub apps_freq: String,
    pub apps_mode: String,
    pub apps_allow: Option<Vec<String>>,
    pub apps_block: Option<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            crew: vec!["Orange".into(), "Blue".into(), "Green".into()],
            size_px: 72,
            fight: "Sometimes".into(),
            blur: true,
            gravity: 1.0,
            behind: false,
            cursor_fun: true,
            push: false,
            clickthrough: false,
            cursor_grab: false,
            cursor_idle: 2.5,
            cursor_gap: 30.0,
            cursor_token: None,
            build: "Sometimes".into(),
            max_buildings: 3,
            build_kinds: crate::structures::KINDS.iter().map(|s| s.to_string()).collect(),
            structures: Vec::new(),
            apps_enabled: false,
            apps_ui: false,
            apps_chat: false,
            apps_freq: "Sometimes".into(),
            apps_mode: "whitelist".into(),
            apps_allow: None,
            apps_block: None,
        }
    }
}

pub fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("stickmen-rs")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

impl Config {
    pub fn load() -> Config {
        std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = path().with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, path());
            }
        }
    }
}
