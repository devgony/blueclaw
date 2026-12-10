//! What the tray shows, worked out from BLE events, settings and the reading
//! log. Nothing here touches the tray or Bluetooth.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;

use crate::battery::{self, Sample, Source};
use crate::ble::Event;
use crate::config::{self, Config};
use crate::history::History;
use crate::icon::{Body, Claw, Icon};
use crate::module::{self, Focus};

const DAY: u64 = 24 * 60 * 60;

struct Keyboard {
    name: String,
    /// Every battery the keyboard exposes, whether it has a reading or not.
    sources: BTreeSet<Source>,
    /// Latest percentage, as ZMK reports it, of the batteries that have one.
    levels: BTreeMap<Source, u8>,
    /// From the firmware module.
    state: Option<module::State>,
    host_profile: Option<u8>,
    /// Position of its last reading among all readings: the keyboard heard
    /// from most recently is the one shown.
    heard: u64,
}

impl Keyboard {
    fn is_split(&self) -> bool {
        self.sources.iter().any(|source| matches!(source, Source::Peripheral(_)))
    }

    /// The batteries shown on the left and right claws. A keyboard behind a
    /// dongle has two relayed halves; otherwise the central half is one side
    /// and the relayed half the other.
    fn sides(&self, swap: bool) -> (Source, Source) {
        let mut relayed = self.sources.iter().filter(|source| matches!(source, Source::Peripheral(_)));
        let sides = match (relayed.next(), relayed.next()) {
            (Some(&first), Some(&second)) => (first, second),
            (first, _) => (Source::Central, first.copied().unwrap_or(Source::Peripheral(0))),
        };
        if swap { (sides.1, sides.0) } else { sides }
    }
}

pub struct Model {
    config: Config,
    config_path: PathBuf,
    history: History,
    /// Connected keyboards by id.
    keyboards: BTreeMap<String, Keyboard>,
    /// Why Bluetooth cannot be used, while it cannot.
    blocked: Option<String>,
    readings: u64,
}

/// A change the user asks for from the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Always show this keyboard, or with `None` the one heard from last.
    Pin(Option<String>),
    ToggleSwapSides,
    ToggleCorrection,
    ToggleShowLayer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// Status lines, not clickable.
    pub lines: Vec<String>,
    /// The connected keyboards, when there is more than one to choose from.
    pub keyboards: Vec<Choice>,
    /// `(swap_sides, correction)` of the shown keyboard.
    pub settings: Option<(bool, bool)>,
    pub show_layer: bool,
    /// The shown keyboard reports no second half: point at the firmware
    /// options that turn it on.
    pub setup_hint: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub icon: Icon,
    pub tooltip: String,
    pub menu: Menu,
}

fn days_left(days: f32) -> String {
    match days.round() as u32 {
        0 => "less than a day left".into(),
        1 => "about 1 day left".into(),
        days => format!("about {days} days left"),
    }
}

fn charged(at: u64, now: u64) -> String {
    match now.saturating_sub(at) / DAY {
        0 => "charged today".into(),
        1 => "charged yesterday".into(),
        days => format!("charged {days} days ago"),
    }
}

impl Model {
    pub fn new(config: Config, config_path: PathBuf, history: History) -> Self {
        Self { config, config_path, history, keyboards: BTreeMap::new(), blocked: None, readings: 0 }
    }

    /// Takes in what the BLE monitor reported at `now` (unix seconds).
    pub fn apply(&mut self, event: Event, now: u64) {
        match event {
            Event::Available => self.blocked = None,
            Event::Unavailable { reason } => {
                self.blocked = Some(reason);
                self.keyboards.clear();
            }
            Event::Connected { id, name } => {
                let keyboard = Keyboard {
                    name,
                    sources: BTreeSet::new(),
                    levels: BTreeMap::new(),
                    state: None,
                    host_profile: None,
                    heard: 0,
                };
                self.keyboards.insert(id, keyboard);
            }
            Event::Disconnected { id } => {
                self.keyboards.remove(&id);
            }
            Event::Level { id, source, raw } => {
                let Some(keyboard) = self.keyboards.get_mut(&id) else {
                    return;
                };
                self.readings += 1;
                keyboard.heard = self.readings;
                keyboard.sources.insert(source);
                // The central answers 0 for a half it has not heard from yet.
                if raw == 0 && source != Source::Central {
                    keyboard.levels.remove(&source);
                    return;
                }
                keyboard.levels.insert(source, raw);
                if let Err(error) = self.history.record(&id, source, Sample { at: now, raw }) {
                    eprintln!("blueclaw: cannot log the reading: {error}");
                }
            }
            Event::Module { id, state } => {
                if let Some(keyboard) = self.keyboards.get_mut(&id) {
                    keyboard.state = state;
                }
            }
            Event::HostProfile { id, profile } => {
                if let Some(keyboard) = self.keyboards.get_mut(&id) {
                    keyboard.host_profile = profile;
                }
            }
        }
    }

    /// Applies a menu command and saves the settings.
    pub fn run(&mut self, command: Command) -> io::Result<()> {
        match command {
            Command::Pin(id) => self.config.pinned = id,
            Command::ToggleShowLayer => self.config.show_layer = !self.config.show_layer,
            Command::ToggleSwapSides | Command::ToggleCorrection => {
                let Some((id, _)) = self.shown() else {
                    return Ok(());
                };
                let settings = self.config.keyboards.entry(id.to_owned()).or_default();
                if command == Command::ToggleSwapSides {
                    settings.swap_sides = !settings.swap_sides;
                } else {
                    settings.correction = !settings.correction;
                }
            }
        }
        self.config.save(&self.config_path)
    }

    /// The keyboard on display: the pinned one while it is connected,
    /// otherwise a split keyboard before anything else with a battery, and
    /// among those the one heard from last.
    fn shown(&self) -> Option<(&str, &Keyboard)> {
        let pinned = self.config.pinned.as_deref().and_then(|id| self.keyboards.get_key_value(id));
        pinned
            .or_else(|| self.keyboards.iter().max_by_key(|(_, keyboard)| (keyboard.is_split(), keyboard.heard)))
            .map(|(id, keyboard)| (id.as_str(), keyboard))
    }

    /// The charge to show for a reading of this keyboard.
    fn percent(settings: config::Keyboard, raw: u8) -> u8 {
        if settings.correction { battery::corrected(raw, settings.cutoff_mv) } else { raw }
    }

    fn half_line(&self, id: &str, keyboard: &Keyboard, label: &str, source: Source, now: u64) -> String {
        let settings = self.config.keyboard(id);
        let Some(&raw) = keyboard.levels.get(&source) else {
            return format!("{label}: no reading");
        };
        let percent = Self::percent(settings, raw);
        let outlook = battery::outlook(self.history.samples(id, source), |raw| Self::percent(settings, raw));

        let mut line = format!("{label}: {percent}%");
        if percent != raw {
            line.push_str(&format!(" (ZMK {raw}%)"));
        }
        let mut notes = Vec::new();
        if outlook.charging {
            notes.push("charging".to_owned());
        }
        notes.extend(outlook.days_left.map(days_left));
        notes.extend(outlook.charged_at.map(|at| charged(at, now)));
        if !notes.is_empty() {
            line.push_str(" — ");
            line.push_str(&notes.join(", "));
        }
        line
    }

    /// Everything the tray shows at `now` (unix seconds).
    pub fn view(&self, now: u64) -> View {
        // There is a choice to make only with more than one keyboard connected.
        let keyboards: Vec<Choice> = self
            .keyboards
            .iter()
            .filter(|_| self.keyboards.len() > 1)
            .map(|(id, keyboard)| Choice {
                id: id.clone(),
                name: keyboard.name.clone(),
                pinned: self.config.pinned.as_deref() == Some(id),
            })
            .collect();

        let Some((id, keyboard)) = self.shown() else {
            let status = self.blocked.clone().unwrap_or_else(|| "No keyboard connected".into());
            return View {
                icon: Icon::OFFLINE,
                tooltip: format!("blueclaw — {status}"),
                menu: Menu {
                    lines: vec![status],
                    keyboards,
                    settings: None,
                    show_layer: self.config.show_layer,
                    setup_hint: false,
                },
            };
        };

        let settings = self.config.keyboard(id);
        let (left, right) = keyboard.sides(settings.swap_sides);
        let claw = |source: Source| match keyboard.levels.get(&source) {
            None => Claw::Unknown,
            Some(&raw) => Claw::Level {
                percent: Self::percent(settings, raw),
                charging: battery::outlook(self.history.samples(id, source), |raw| raw).charging,
            },
        };
        let focus = keyboard.state.map(|state| (state, module::focus(state, keyboard.host_profile)));
        let icon = Icon {
            left: claw(left),
            right: claw(right),
            body: match focus {
                Some((_, Focus::Elsewhere)) => Body::Away,
                _ => Body::Normal,
            },
            layer: match focus {
                Some((state, Focus::Here)) if self.config.show_layer && state.layer > 0 => Some(state.layer),
                _ => None,
            },
        };

        let mut lines = vec![
            keyboard.name.clone(),
            self.half_line(id, keyboard, "Left", left, now),
            self.half_line(id, keyboard, "Right", right, now),
        ];
        if let Some((state, focus)) = focus {
            let profile = state.profile;
            lines.push(match focus {
                Focus::Here => format!("Profile {profile} — typing on this device"),
                Focus::Elsewhere => format!("Profile {profile} — typing on another device"),
                Focus::Usb => "Typing over USB".into(),
                Focus::Nowhere => "No output connected".into(),
            });
        }

        let short = |source: Source| match claw(source) {
            Claw::Unknown => "–".to_owned(),
            Claw::Level { percent, .. } => format!("{percent}%"),
        };
        View {
            icon,
            tooltip: format!("{} — L {} · R {}", keyboard.name, short(left), short(right)),
            menu: Menu {
                lines,
                keyboards,
                settings: Some((settings.swap_sides, settings.correction)),
                show_layer: self.config.show_layer,
                setup_hint: !keyboard.is_split(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Model {
        let directory = std::env::temp_dir().join(format!("blueclaw-model-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let history = History::load(directory.join("history.tsv")).unwrap();
        Model::new(Config::default(), directory.join("config.toml"), history)
    }

    fn connect(model: &mut Model, id: &str) {
        model.apply(Event::Connected { id: id.into(), name: id.to_uppercase() }, 0);
    }

    fn level(model: &mut Model, id: &str, source: Source, raw: u8) {
        model.apply(Event::Level { id: id.into(), source, raw }, 0);
    }

    fn claw(percent: u8) -> Claw {
        Claw::Level { percent, charging: false }
    }

    const P0: Source = Source::Peripheral(0);
    const P1: Source = Source::Peripheral(1);

    #[test]
    fn nothing_connected_is_an_offline_crab() {
        let mut model = model("offline");
        assert_eq!(model.view(0).icon, Icon::OFFLINE);
        assert_eq!(model.view(0).menu.lines, ["No keyboard connected"]);

        model.apply(Event::Unavailable { reason: "Bluetooth is off".into() }, 0);
        assert_eq!(model.view(0).menu.lines, ["Bluetooth is off"]);
        model.apply(Event::Available, 0);
        assert_eq!(model.view(0).menu.lines, ["No keyboard connected"]);
    }

    #[test]
    fn central_is_left_and_the_relayed_half_right_unless_swapped() {
        let mut model = model("sides");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 100);
        level(&mut model, "kbd", P0, 0);
        // The relayed half has no reading yet, but it is still the right claw.
        let view = model.view(0);
        assert_eq!((view.icon.left, view.icon.right), (claw(100), Claw::Unknown));
        assert!(!view.menu.setup_hint);
        assert_eq!(view.menu.lines[2], "Right: no reading");

        level(&mut model, "kbd", P0, 40);
        let view = model.view(0);
        assert_eq!((view.icon.left, view.icon.right), (claw(100), claw(18)));
        assert_eq!(view.tooltip, "KBD — L 100% · R 18%");
        assert_eq!(view.menu.lines[2], "Right: 18% (ZMK 40%)");

        model.run(Command::ToggleSwapSides).unwrap();
        let view = model.view(0);
        assert_eq!((view.icon.left, view.icon.right), (claw(18), claw(100)));
    }

    #[test]
    fn behind_a_dongle_the_two_relayed_halves_are_the_claws() {
        let mut model = model("dongle");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 100);
        level(&mut model, "kbd", P1, 100);
        level(&mut model, "kbd", P0, 0);
        let view = model.view(0);
        assert_eq!((view.icon.left, view.icon.right), (Claw::Unknown, claw(100)));
    }

    #[test]
    fn a_keyboard_without_a_second_half_gets_the_setup_hint() {
        let mut model = model("hint");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 100);
        let view = model.view(0);
        assert!(view.menu.setup_hint);
        assert_eq!((view.icon.left, view.icon.right), (claw(100), Claw::Unknown));
    }

    #[test]
    fn correction_can_be_turned_off_per_keyboard_and_is_saved() {
        let mut model = model("correction");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 40);
        assert_eq!(model.view(0).icon.left, claw(18));

        model.run(Command::ToggleCorrection).unwrap();
        assert_eq!(model.view(0).icon.left, claw(40));
        assert_eq!(model.view(0).menu.lines[1], "Left: 40%");
        let saved = Config::load(&model.config_path).unwrap();
        assert!(!saved.keyboard("kbd").correction);
        assert!(saved.keyboard("other").correction);
    }

    #[test]
    fn the_last_heard_split_keyboard_is_shown_unless_one_is_pinned() {
        let mut model = model("choice");
        connect(&mut model, "mouse");
        connect(&mut model, "sweep");
        connect(&mut model, "urchin");
        level(&mut model, "sweep", Source::Central, 100);
        level(&mut model, "sweep", P0, 100);
        level(&mut model, "urchin", Source::Central, 100);
        level(&mut model, "urchin", P0, 100);
        // A later reading from a device with a single battery does not take over.
        level(&mut model, "mouse", Source::Central, 100);
        assert_eq!(model.view(0).menu.lines[0], "URCHIN");
        assert_eq!(model.view(0).menu.keyboards.len(), 3);

        level(&mut model, "sweep", P0, 99);
        assert_eq!(model.view(0).menu.lines[0], "SWEEP");

        model.run(Command::Pin(Some("urchin".into()))).unwrap();
        level(&mut model, "sweep", P0, 98);
        let view = model.view(0);
        assert_eq!(view.menu.lines[0], "URCHIN");
        assert!(view.menu.keyboards.iter().all(|choice| choice.pinned == (choice.id == "urchin")));

        model.apply(Event::Disconnected { id: "urchin".into() }, 0);
        assert_eq!(model.view(0).menu.lines[0], "SWEEP");
    }

    fn module_state(model: &mut Model, bytes: [u8; 4], host_profile: Option<u8>) {
        model.apply(Event::HostProfile { id: "kbd".into(), profile: host_profile }, 0);
        model.apply(Event::Module { id: "kbd".into(), state: module::State::decode(&bytes) }, 0);
    }

    #[test]
    fn the_module_adds_the_layer_and_where_the_keyboard_types() {
        let mut model = model("module");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 100);

        // Typing to this host on layer 2.
        module_state(&mut model, [1, 2, 0, 2], Some(0));
        let view = model.view(0);
        assert_eq!((view.icon.body, view.icon.layer), (Body::Normal, Some(2)));
        assert_eq!(view.menu.lines[3], "Profile 0 — typing on this device");

        // The base layer is not written on the shell.
        module_state(&mut model, [1, 2, 0, 0], Some(0));
        assert_eq!(model.view(0).icon.layer, None);

        // Typing to the host on profile 1: this host only watches.
        module_state(&mut model, [1, 2, 1, 2], Some(0));
        let view = model.view(0);
        assert_eq!((view.icon.body, view.icon.layer), (Body::Away, None));
        assert_eq!(view.menu.lines[3], "Profile 1 — typing on another device");

        // Plugged in: keys go over USB even though this host's profile is selected.
        module_state(&mut model, [1, 1, 0, 2], Some(0));
        let view = model.view(0);
        assert_eq!((view.icon.body, view.icon.layer), (Body::Normal, None));
        assert_eq!(view.menu.lines[3], "Typing over USB");

        // A format from newer firmware: battery only.
        module_state(&mut model, [9, 2, 0, 2], Some(0));
        let view = model.view(0);
        assert_eq!((view.icon.body, view.icon.layer), (Body::Normal, None));
        assert_eq!(view.menu.lines.len(), 3);
    }

    #[test]
    fn the_layer_can_be_hidden() {
        let mut model = model("layer");
        connect(&mut model, "kbd");
        level(&mut model, "kbd", Source::Central, 100);
        module_state(&mut model, [1, 2, 0, 3], Some(0));
        assert_eq!(model.view(0).icon.layer, Some(3));
        model.run(Command::ToggleShowLayer).unwrap();
        assert_eq!(model.view(0).icon.layer, None);
        assert!(!model.view(0).menu.show_layer);
    }

    #[test]
    fn history_turns_into_charging_and_days_left() {
        let mut model = model("outlook");
        connect(&mut model, "kbd");
        model.run(Command::ToggleCorrection).unwrap();
        let read = |raw| Event::Level { id: "kbd".into(), source: Source::Central, raw };
        model.apply(read(60), 0);
        model.apply(read(50), 2 * DAY);
        assert_eq!(model.view(2 * DAY).menu.lines[1], "Left: 50% — about 10 days left");

        model.apply(read(58), 2 * DAY + 60);
        let view = model.view(2 * DAY + 60);
        assert_eq!(view.icon.left, Claw::Level { percent: 58, charging: true });
        assert_eq!(view.menu.lines[1], "Left: 58% — charging");

        model.apply(read(55), 3 * DAY);
        assert_eq!(model.view(5 * DAY).menu.lines[1], "Left: 55% — charged 2 days ago");
    }
}
