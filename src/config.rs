//! User settings, kept in a TOML file the user may also edit by hand.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::battery::{CUTOFF_RANGE_MV, DEFAULT_CUTOFF_MV, Source};

/// Battery percentages at or below which the claws turn yellow or red.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Thresholds {
    warning: u8,
    critical: u8,
}

impl Thresholds {
    pub fn new(warning: u8, critical: u8) -> Option<Self> {
        (critical < warning && warning <= 100).then_some(Self { warning, critical })
    }

    pub fn warning(self) -> u8 {
        self.warning
    }

    pub fn critical(self) -> u8 {
        self.critical
    }
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            warning: 20,
            critical: 10,
        }
    }
}

impl<'de> Deserialize<'de> for Thresholds {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A bad threshold pair must not fall back to defaults for the rest of the file.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Settings {
            Percentages {
                warning: Option<i64>,
                critical: Option<i64>,
            },
            Invalid(serde::de::IgnoredAny),
        }

        let defaults = Self::default();
        let (warning, critical) = match Settings::deserialize(deserializer)? {
            Settings::Percentages { warning, critical } => (warning, critical),
            Settings::Invalid(_invalid) => return Ok(defaults),
        };
        let warning = u8::try_from(warning.unwrap_or(defaults.warning.into()));
        let critical = u8::try_from(critical.unwrap_or(defaults.critical.into()));
        Ok(match (warning, critical) {
            (Ok(warning), Ok(critical)) => Self::new(warning, critical).unwrap_or(defaults),
            _ => defaults,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Id of the keyboard to show when several are connected.
    pub pinned: Option<String>,
    /// Draw the active layer on the icon (needs the firmware module).
    pub show_layer: bool,
    /// Global battery color thresholds for every keyboard.
    pub thresholds: Thresholds,
    /// Settings per keyboard id.
    pub keyboards: BTreeMap<String, Keyboard>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pinned: None,
            show_layer: true,
            thresholds: Thresholds::default(),
            keyboards: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
    /// The battery shown on the left claw: `central` or `peripheralN`.
    pub left: Source,
    /// The battery shown on the right claw.
    pub right: Source,
    /// Convert ZMK's voltage-based percentage to charge on a LiPo curve. Off
    /// for boards with a fuel gauge, which already report charge.
    pub correction: bool,
    /// Voltage shown as 0% when `correction` is on.
    pub cutoff_mv: u16,
}

impl Default for Keyboard {
    /// ZMK's usual split: the left half is the central one and relays the
    /// right half.
    fn default() -> Self {
        Self {
            left: Source::Central,
            right: Source::Peripheral(0),
            correction: true,
            cutoff_mv: DEFAULT_CUTOFF_MV,
        }
    }
}

impl Config {
    /// Reads the settings at `path`; a file that does not exist yet means
    /// defaults.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Reads the settings at `path` for an app that saves them back there,
    /// falling back to defaults when the file cannot be used. Returns the
    /// settings and whether saving is safe.
    ///
    /// A file that does not parse is first moved aside, as
    /// `config.invalid-<now>.toml`, so that saving does not destroy what the
    /// user wrote. When it cannot be moved, or cannot be read at all, saving
    /// is not safe.
    pub fn load_for_editing(path: &Path, now: u64) -> (Self, bool) {
        let error = match Self::load(path) {
            Ok(config) => return (config, true),
            Err(error) => error,
        };
        eprintln!("blueclaw: ignoring {}: {error}", path.display());
        if error.kind() != io::ErrorKind::InvalidData {
            return (Self::default(), false);
        }
        let aside = path.with_extension(format!("invalid-{now}.toml"));
        match fs::rename(path, &aside) {
            Ok(()) => {
                eprintln!("blueclaw: kept it as {}", aside.display());
                (Self::default(), true)
            }
            Err(error) => {
                eprintln!("blueclaw: cannot move it aside, settings will not be saved: {error}");
                (Self::default(), false)
            }
        }
    }

    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut config: Self = toml::from_str(text)?;
        for keyboard in config.keyboards.values_mut() {
            keyboard.cutoff_mv = keyboard
                .cutoff_mv
                .clamp(*CUTOFF_RANGE_MV.start(), *CUTOFF_RANGE_MV.end());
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
/// per-user directories. The log names the user's devices and when they were
/// used, so it stays on this machine rather than in a roaming profile.
pub fn paths() -> Option<(PathBuf, PathBuf)> {
    let config = dirs::config_dir()?.join("blueclaw").join("config.toml");
    let history = dirs::data_local_dir()?.join("blueclaw").join("history.tsv");
    Some((config, history))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("blueclaw-config-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory.join("config.toml")
    }

    #[test]
    fn a_partial_file_keeps_defaults_for_the_rest() {
        let config =
            Config::parse("[keyboards.abc]\nleft = \"peripheral0\"\nright = \"central\"\n")
                .unwrap();
        assert!(config.show_layer);
        assert_eq!(config.pinned, None);
        assert_eq!(
            (config.thresholds.warning(), config.thresholds.critical()),
            (20, 10)
        );
        assert_eq!(
            config.keyboard("abc"),
            Keyboard {
                left: Source::Peripheral(0),
                right: Source::Central,
                ..Keyboard::default()
            }
        );
        assert_eq!(config.keyboard("unknown"), Keyboard::default());
        assert!(Config::parse("[keyboards.abc]\nleft = \"left\"\n").is_err());
    }

    #[test]
    fn a_partial_threshold_table_uses_the_other_default() {
        let warning = Config::parse("[thresholds]\nwarning = 27\n")
            .unwrap()
            .thresholds;
        assert_eq!((warning.warning(), warning.critical()), (27, 10));
        let critical = Config::parse("[thresholds]\ncritical = 0\n")
            .unwrap()
            .thresholds;
        assert_eq!((critical.warning(), critical.critical()), (20, 0));
    }

    #[test]
    fn thresholds_require_distinct_ordered_percentages() {
        assert!(Thresholds::new(1, 0).is_some());
        assert!(Thresholds::new(100, 99).is_some());
        for (warning, critical) in [(0, 0), (20, 20), (20, 21), (101, 99), (255, 0)] {
            assert_eq!(Thresholds::new(warning, critical), None);
        }
    }

    #[test]
    fn invalid_thresholds_do_not_discard_other_settings() {
        let existing = "pinned = \"a\"\nshow_layer = false\n[keyboards.a]\ncorrection = false\n";
        let expected = Config::parse(existing).unwrap();
        for invalid in [
            "warning = -1",
            "critical = -1",
            "warning = 101",
            "warning = 276",
            "critical = 10.5",
            "warning = 10",
            "warning = 15\ncritical = 16",
        ] {
            let text = format!("{existing}[thresholds]\n{invalid}\n");
            assert_eq!(Config::parse(&text).unwrap(), expected, "{invalid}");
        }
    }

    #[test]
    fn cutoff_outside_the_curve_is_pulled_in() {
        let config =
            Config::parse("[keyboards.a]\ncutoff_mv = 4500\n[keyboards.b]\ncutoff_mv = 100\n")
                .unwrap();
        assert_eq!(config.keyboard("a").cutoff_mv, *CUTOFF_RANGE_MV.end());
        assert_eq!(config.keyboard("b").cutoff_mv, *CUTOFF_RANGE_MV.start());
    }

    #[test]
    fn saved_settings_load_back() {
        let path = scratch("saved");
        let mut config = Config {
            pinned: Some("DD:D6".into()),
            show_layer: false,
            thresholds: Thresholds::new(37, 12).unwrap(),
            ..Config::default()
        };
        config.keyboards.insert(
            "DD:D6".into(),
            Keyboard {
                left: Source::Peripheral(1),
                right: Source::Peripheral(0),
                correction: false,
                cutoff_mv: 3500,
            },
        );
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
    }

    #[test]
    fn a_missing_file_is_defaults() {
        let path = scratch("missing");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        assert_eq!(
            Config::load_for_editing(&path, 1),
            (Config::default(), true)
        );
    }

    #[test]
    fn a_broken_file_is_kept_aside_instead_of_overwritten() {
        let path = scratch("broken");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "pinned = [").unwrap();
        assert_eq!(
            Config::load(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let (config, writable) = Config::load_for_editing(&path, 7);
        assert_eq!((&config, writable), (&Config::default(), true));
        config.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(path.with_file_name("config.invalid-7.toml")).unwrap(),
            "pinned = ["
        );

        // A second broken file does not replace the first one kept.
        fs::write(&path, "pinned = {").unwrap();
        assert!(Config::load_for_editing(&path, 8).1);
        assert_eq!(
            fs::read_to_string(path.with_file_name("config.invalid-7.toml")).unwrap(),
            "pinned = ["
        );
        assert_eq!(
            fs::read_to_string(path.with_file_name("config.invalid-8.toml")).unwrap(),
            "pinned = {"
        );
    }

    #[test]
    fn a_file_that_cannot_be_moved_aside_is_not_saved_over() {
        let path = scratch("stuck");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "pinned = [").unwrap();
        // The name it would be kept under is taken by a directory with something in it.
        fs::create_dir_all(
            path.with_file_name("config.invalid-7.toml")
                .join("occupied"),
        )
        .unwrap();
        assert_eq!(
            Config::load_for_editing(&path, 7),
            (Config::default(), false)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "pinned = [");
    }
}
