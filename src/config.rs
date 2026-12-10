//! User settings, kept in a TOML file the user may also edit by hand.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::battery::{CUTOFF_RANGE_MV, DEFAULT_CUTOFF_MV};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Id of the keyboard to show when several are connected.
    pub pinned: Option<String>,
    /// Draw the active layer on the crab (needs the firmware module).
    pub show_layer: bool,
    /// Settings per keyboard id.
    pub keyboards: BTreeMap<String, Keyboard>,
}

impl Default for Config {
    fn default() -> Self {
        Self { pinned: None, show_layer: true, keyboards: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
    /// Show the halves on the opposite claws: for a keyboard whose central
    /// half is the right one.
    pub swap_sides: bool,
    /// Convert ZMK's voltage-based percentage to charge on a LiPo curve. Off
    /// for boards with a fuel gauge, which already report charge.
    pub correction: bool,
    /// Voltage shown as 0% when `correction` is on.
    pub cutoff_mv: u16,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self { swap_sides: false, correction: true, cutoff_mv: DEFAULT_CUTOFF_MV }
    }
}

impl Config {
    /// Reads the settings at `path`; a file that does not exist yet means
    /// defaults.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut config: Self = toml::from_str(text)?;
        for keyboard in config.keyboards.values_mut() {
            keyboard.cutoff_mv = keyboard.cutoff_mv.clamp(*CUTOFF_RANGE_MV.start(), *CUTOFF_RANGE_MV.end());
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(path, text)
    }

    /// Settings of the keyboard with this id; defaults if it has none yet.
    pub fn keyboard(&self, id: &str) -> Keyboard {
        self.keyboards.get(id).copied().unwrap_or_default()
    }
}

/// Where settings and the reading log live, or `None` when the OS reports no
/// per-user directories.
pub fn paths() -> Option<(PathBuf, PathBuf)> {
    let config = dirs::config_dir()?.join("blueclaw").join("config.toml");
    let history = dirs::data_dir()?.join("blueclaw").join("history.tsv");
    Some((config, history))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_file_keeps_defaults_for_the_rest() {
        let config = Config::parse("[keyboards.abc]\nswap_sides = true\n").unwrap();
        assert!(config.show_layer);
        assert_eq!(config.pinned, None);
        assert_eq!(
            config.keyboard("abc"),
            Keyboard { swap_sides: true, correction: true, cutoff_mv: DEFAULT_CUTOFF_MV }
        );
        assert_eq!(config.keyboard("unknown"), Keyboard::default());
    }

    #[test]
    fn cutoff_outside_the_curve_is_pulled_in() {
        let config = Config::parse("[keyboards.a]\ncutoff_mv = 4500\n[keyboards.b]\ncutoff_mv = 100\n").unwrap();
        assert_eq!(config.keyboard("a").cutoff_mv, *CUTOFF_RANGE_MV.end());
        assert_eq!(config.keyboard("b").cutoff_mv, *CUTOFF_RANGE_MV.start());
    }

    #[test]
    fn saved_settings_load_back() {
        let path = std::env::temp_dir()
            .join(format!("blueclaw-config-{}", std::process::id()))
            .join("config.toml");
        let mut config = Config { pinned: Some("DD:D6".into()), show_layer: false, ..Config::default() };
        config.keyboards.insert(
            "DD:D6".into(),
            Keyboard { swap_sides: true, correction: false, cutoff_mv: 3500 },
        );
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
    }

    #[test]
    fn a_missing_file_is_defaults_and_a_broken_one_is_an_error() {
        let directory = std::env::temp_dir().join(format!("blueclaw-config-missing-{}", std::process::id()));
        assert_eq!(Config::load(&directory.join("absent.toml")).unwrap(), Config::default());

        fs::create_dir_all(&directory).unwrap();
        let broken = directory.join("broken.toml");
        fs::write(&broken, "pinned = [").unwrap();
        assert_eq!(Config::load(&broken).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
