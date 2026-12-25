//! What the user chose, stored as TOML in the per-user config directory.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::curve::Curve;
use crate::protocol::Rgb;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// The chosen colour.
    #[default]
    Solid,
    /// All colours in turn, for as long as the program runs.
    Rainbow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardLight {
    pub on: bool,
    pub color: [u8; 3],
    /// Percent.
    pub brightness: u8,
    #[serde(default)]
    pub effect: Effect,
}

impl KeyboardLight {
    pub fn rgb(&self) -> Rgb {
        let [r, g, b] = self.color;
        Rgb(r, g, b)
    }
}

impl Default for KeyboardLight {
    fn default() -> Self {
        Self {
            on: true,
            color: [255, 255, 255],
            brightness: 100,
            effect: Effect::Solid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FanMode {
    /// The firmware decides.
    #[default]
    Auto,
    /// Fixed speed per fan.
    Manual,
    /// Follow the user's curves.
    Curve,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanSettings {
    pub mode: FanMode,
    pub cpu_percent: u8,
    pub gpu_percent: u8,
    pub cpu_curve: Curve,
    pub gpu_curve: Curve,
}

impl Default for FanSettings {
    fn default() -> Self {
        Self {
            mode: FanMode::Auto,
            cpu_percent: 60,
            gpu_percent: 60,
            cpu_curve: Curve::default(),
            gpu_curve: Curve::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` until the user picks something, so that starting the app never
    /// changes a light it was not asked to change.
    pub keyboard: Option<KeyboardLight>,
    pub fans: FanSettings,
}

impl Settings {
    pub fn path() -> Result<PathBuf> {
        let dirs = ProjectDirs::from("", "", "ControlCenterP15");
        let dirs = dirs.context("no home directory")?;
        Ok(dirs.config_dir().join("settings.toml"))
    }

    /// Missing file means defaults; a broken file is an error, not a reset.
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("{} is not valid", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let write = || -> Result<()> {
            fs::create_dir_all(path.parent().context("no parent directory")?)?;
            let temporary = path.with_extension("toml.new");
            fs::write(&temporary, toml::to_string_pretty(self)?)?;
            fs::rename(&temporary, path)?;
            Ok(())
        };
        write().with_context(|| format!("cannot save {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Point;

    #[test]
    fn survives_a_save_and_load() {
        let dir = std::env::temp_dir().join(format!("ccp15-{}-settings", std::process::id()));
        let path = dir.join("settings.toml");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());

        let mut settings = Settings {
            keyboard: Some(KeyboardLight {
                on: false,
                color: [1, 2, 3],
                brightness: 40,
                effect: Effect::Rainbow,
            }),
            ..Settings::default()
        };
        settings.fans.mode = FanMode::Curve;
        let point = Point {
            temp_c: 60,
            percent: 45,
        };
        settings.fans.cpu_curve.move_point(1, point);
        settings.save(&path).unwrap();
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);

        fs::write(&path, "fans = 3").unwrap();
        assert!(Settings::load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fills_in_missing_values() {
        let settings: Settings = toml::from_str("[fans]\nmode = \"manual\"").unwrap();
        assert_eq!(settings.fans.mode, FanMode::Manual);
        assert_eq!(settings.fans.cpu_curve, Curve::default());
        assert_eq!(settings.keyboard, None);
    }

    #[test]
    fn reads_a_file_from_before_there_were_effects() {
        let old = "[keyboard]\non = true\ncolor = [160, 0, 255]\nbrightness = 100";
        let settings: Settings = toml::from_str(old).unwrap();
        assert_eq!(settings.keyboard.unwrap().effect, Effect::Solid);
    }
}
