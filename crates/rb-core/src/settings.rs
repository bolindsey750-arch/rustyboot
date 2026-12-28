use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub accent: [u8; 3],
    pub glass: bool,
    pub ui_scale: f32,
    pub verify: bool,
    pub show_external: bool,
    pub notifications: bool,
    pub prevent_sleep: bool,
    pub iso_dir: PathBuf,
    pub connections: usize,
    pub check_downloads: bool,
    pub windows: crate::unattend::Options,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::Dark,
            accent: [255, 106, 26],
            glass: true,
            ui_scale: 1.0,
            verify: true,
            show_external: false,
            notifications: true,
            prevent_sleep: true,
            iso_dir: crate::util::default_iso_dir(),
            connections: 8,
            check_downloads: true,
            windows: Default::default(),
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read(crate::util::data_dir().join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let d = crate::util::data_dir();
        let _ = std::fs::create_dir_all(&d);
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let tmp = d.join("settings.json.tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, d.join("settings.json"));
            }
        }
    }
}
