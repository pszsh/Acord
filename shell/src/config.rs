use std::collections::BTreeMap;
use std::path::PathBuf;

use acord_viewport::editor::{OpenPlace, Opened};
use acord_viewport::palette::Tint;

pub struct Config {
    path: PathBuf,
    data: BTreeMap<String, String>,
}

impl Config {
    pub fn load() -> Config {
        let dir = acord_dir();
        let _ = std::fs::create_dir_all(dir.join("notes"));
        let path = dir.join("config.json");
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Config { path, data }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.data.insert(key.to_string(), value.to_string());
        if let Ok(json) = serde_json::to_string_pretty(&self.data) {
            let _ = std::fs::write(&self.path, json);
        }
    }

    fn get(&self, key: &str, default: &'static str) -> &str {
        self.data.get(key).map(String::as_str).unwrap_or(default)
    }

    pub fn theme_mode(&self) -> &str {
        self.get("themeMode", "auto")
    }

    pub fn line_indicator(&self) -> &str {
        self.get("lineIndicatorMode", "on")
    }

    pub fn unsaved_on_quit(&self) -> &str {
        self.get("unsavedOnQuit", "ask")
    }

    pub fn side_pane(&self) -> &str {
        self.get("sidePane", "right")
    }

    pub fn view_shows(&self) -> &str {
        self.get("viewShows", "live")
    }

    pub fn escape_reaches_live(&self) -> bool {
        self.get("escapeReachesLive", "true") != "false"
    }

    pub fn open_in(&self, opened: Opened) -> OpenPlace {
        opened.place(self.get(opened.key(), ""))
    }

    pub fn tests_inline(&self) -> bool {
        self.get("saplingTestsInline", "false") == "true"
    }

    pub fn macros_wait_for_enter(&self) -> bool {
        self.get("macrosWaitForEnter", "false") == "true"
    }

    pub fn find_highlight(&self) -> Tint {
        Tint::from_name(self.get("findHighlight", "peach")).unwrap_or(Tint::Peach)
    }

    pub fn search_highlight(&self) -> Tint {
        Tint::from_name(self.get("searchHighlight", "yellow")).unwrap_or(Tint::Yellow)
    }

    pub fn gutter_rainbow(&self) -> bool {
        self.get("gutterRainbow", "true") != "false"
    }

    pub fn auto_pair_flags(&self) -> u8 {
        self.get("autoPairFlags", "63").parse().unwrap_or(63)
    }

    pub fn recent(&self) -> Vec<PathBuf> {
        let kept: Vec<String> = serde_json::from_str(self.get("recent", "[]")).unwrap_or_default();
        kept.into_iter().map(PathBuf::from).collect()
    }

    pub fn set_recent(&mut self, recent: &[PathBuf]) {
        let kept: Vec<&str> = recent.iter().filter_map(|path| path.to_str()).collect();
        self.set("recent", &serde_json::to_string(&kept).expect("a list of strings is JSON"));
    }

    pub fn notes_dir(&self) -> PathBuf {
        acord_setup::record::notes_dir_from(self.data.get(acord_setup::record::NOTES_SETTING).map(String::as_str))
    }
}

fn acord_dir() -> PathBuf {
    acord_core::persist::acord_dir()
}
