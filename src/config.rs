//! Config file (`~/.config/hyperscreen/config.toml`) and persisted state.

use crate::color::Look;
use crate::schedule::{Slot, TimeOfDay};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Seconds to fade when a slot starts or ends.
    #[serde(default = "default_fade")]
    pub fade_secs: f64,
    #[serde(default, rename = "slot")]
    pub slots: Vec<Slot>,
}

fn default_fade() -> f64 {
    3.0
}

impl Default for Config {
    fn default() -> Self {
        Config {
            fade_secs: default_fade(),
            slots: vec![Slot {
                start: TimeOfDay(20 * 60),
                end: TimeOfDay(7 * 60),
                temperature: 4500,
                brightness: 90,
            }],
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        let cfg: Config = toml::from_str(text).context("invalid config")?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Change fields of slot `index` (0-based). All-or-nothing: an invalid result leaves the slot untouched.
    pub fn edit_slot(&mut self, index: usize, patch: SlotPatch) -> Result<()> {
        let Some(current) = self.slots.get(index) else {
            bail!("no slot {} (there are {})", index + 1, self.slots.len());
        };
        let updated = Slot {
            start: patch.start.unwrap_or(current.start),
            end: patch.end.unwrap_or(current.end),
            temperature: patch.temperature.unwrap_or(current.temperature),
            brightness: patch.brightness.unwrap_or(current.brightness),
        };
        updated.validate()?;
        self.slots[index] = updated;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if !(0.0..=60.0).contains(&self.fade_secs) {
            bail!("fade_secs must be between 0 and 60");
        }
        for s in &self.slots {
            s.validate()?;
        }
        Ok(())
    }

    /// Load the config; a missing file yields the default (and is written out so it can be edited).
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text).with_context(|| path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Config::default();
                cfg.save(path)?;
                Ok(cfg)
            }
            Err(e) => Err(e).with_context(|| path.display().to_string()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Fields to change on an existing slot; `None` keeps the current value.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotPatch {
    pub start: Option<TimeOfDay>,
    pub end: Option<TimeOfDay>,
    pub temperature: Option<u32>,
    pub brightness: Option<u8>,
}

/// What the daemon is currently doing. Persisted so `off` survives restarts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Mode {
    /// Follow the schedule.
    Auto,
    /// Fixed look, until `auto`.
    Manual { look: Look },
    /// Filter disabled.
    Off,
}

pub fn load_mode(path: &Path) -> Mode {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Mode>(&t).ok())
        .map(|m| match m {
            Mode::Manual { look } => Mode::Manual {
                look: Look::new(look.temperature as i64, look.brightness as i64),
            },
            other => other,
        })
        .unwrap_or(Mode::Auto)
}

pub fn save_mode(path: &Path, mode: &Mode) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(mode) {
        let _ = std::fs::write(path, text);
    }
}

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback),
    }
}

pub fn config_path() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", ".config").join("hyperscreen/config.toml")
}

pub fn state_path() -> PathBuf {
    env_dir("XDG_STATE_HOME", ".local/state").join("hyperscreen/state.json")
}

pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("hyperscreen.sock"),
        _ => PathBuf::from("/tmp").join(format!(
            "hyperscreen-{}.sock",
            std::env::var("USER").unwrap_or_default()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_roundtrips() {
        let cfg = Config::default();
        cfg.validate().unwrap();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            text.contains("[[slot]]") && text.contains("start = \"20:00\""),
            "{text}"
        );
        assert_eq!(Config::parse(&text).unwrap(), cfg);
    }

    #[test]
    fn parses_hand_written_config() {
        let cfg = Config::parse(
            "fade_secs = 1.5\n[[slot]]\nstart = \"22:30\"\nend = \"06:00\"\ntemperature = 3500\nbrightness = 70\n",
        )
        .unwrap();
        assert_eq!(cfg.fade_secs, 1.5);
        assert_eq!(cfg.slots[0].start, TimeOfDay(22 * 60 + 30));
    }

    #[test]
    fn empty_config_means_no_slots() {
        let cfg = Config::parse("").unwrap();
        assert!(cfg.slots.is_empty());
        assert_eq!(cfg.fade_secs, 3.0);
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(Config::parse(
            "[[slot]]\nstart=\"25:00\"\nend=\"06:00\"\ntemperature=4000\nbrightness=80\n"
        )
        .is_err());
        assert!(Config::parse(
            "[[slot]]\nstart=\"20:00\"\nend=\"06:00\"\ntemperature=100\nbrightness=80\n"
        )
        .is_err());
        assert!(Config::parse("fade_secs = 500").is_err());
    }

    #[test]
    fn load_creates_default_when_missing_and_save_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg, Config::default());
        assert!(path.exists());
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn edit_slot_changes_only_given_fields() {
        let mut cfg = Config::default();
        cfg.edit_slot(
            0,
            SlotPatch {
                brightness: Some(60),
                end: Some(TimeOfDay(6 * 60)),
                ..Default::default()
            },
        )
        .unwrap();
        let s = &cfg.slots[0];
        assert_eq!(
            (s.start, s.end, s.temperature, s.brightness),
            (TimeOfDay(20 * 60), TimeOfDay(6 * 60), 4500, 60)
        );
    }

    #[test]
    fn edit_slot_is_all_or_nothing_and_checks_index() {
        let mut cfg = Config::default();
        let before = cfg.clone();
        assert!(cfg
            .edit_slot(
                0,
                SlotPatch {
                    temperature: Some(50),
                    ..Default::default()
                }
            )
            .is_err());
        assert!(cfg
            .edit_slot(
                0,
                SlotPatch {
                    end: Some(TimeOfDay(20 * 60)),
                    ..Default::default()
                }
            )
            .is_err());
        assert!(cfg.edit_slot(3, SlotPatch::default()).is_err());
        assert_eq!(cfg, before);
    }

    #[test]
    fn mode_persists_and_bad_state_falls_back_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        assert_eq!(load_mode(&path), Mode::Auto);
        save_mode(&path, &Mode::Off);
        assert_eq!(load_mode(&path), Mode::Off);
        let m = Mode::Manual {
            look: Look::new(3000, 60),
        };
        save_mode(&path, &m);
        assert_eq!(load_mode(&path), m);
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(load_mode(&path), Mode::Auto);
    }
}
