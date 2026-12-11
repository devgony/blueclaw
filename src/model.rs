//! What the tray shows, worked out from BLE events, settings and the reading
//! log. Nothing here touches the tray or Bluetooth.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;

use crate::battery::{self, Sample, Source};
use crate::ble::Event;
use crate::config::{self, Config, Thresholds};
use crate::history::History;
use crate::icon::Icon;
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
    /// When it last connected or sent a notification, as a position among all
    /// such moments: the keyboard with the latest one is the one shown.
    active: u64,
}

impl Keyboard {
    fn is_split(&self) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source, Source::Peripheral(_)))
    }
}

pub struct Model {
    config: Config,
    /// Where the settings are saved; `None` when the file there must not be
    /// overwritten.
    config_path: Option<PathBuf>,
    history: History,
    /// Connected keyboards by id.
    keyboards: BTreeMap<String, Keyboard>,
    /// Why Bluetooth cannot be used, while it cannot.
    blocked: Option<String>,
    /// Counts connections and notifications, to order them.
    moments: u64,
}

/// A change the user asks for from the menu. Commands about one keyboard name
/// it: the keyboard on display can change while its menu is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Always show this keyboard, or with `None` the one active last.
    Pin(Option<String>),
    /// Show these batteries of the keyboard on the left and right claws.
    SetSides {
        id: String,
        left: Source,
        right: Source,
    },
    ToggleCorrection {
        id: String,
    },
    ToggleShowLayer,
    SetThresholds(Thresholds),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub pinned: bool,
}

/// The menu entries about the keyboard on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardMenu {
    pub id: String,
    /// The batteries on the left and right claws.
    pub sides: (Source, Source),
    /// Every way to put two of the keyboard's batteries on the claws; empty
    /// when it has only one.
    pub layouts: Vec<(Source, Source)>,
    pub correction: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// Status lines, not clickable.
    pub lines: Vec<String>,
    /// The connected keyboards, when there is more than one to choose from.
    pub keyboards: Vec<Choice>,
    pub keyboard: Option<KeyboardMenu>,
    pub show_layer: bool,
    pub thresholds: Thresholds,
    /// The shown keyboard reports no second half: point at the firmware
    /// options that turn it on.
    pub setup_hint: bool,
}

impl Menu {
    /// Whether this menu has the rows of `shown` and differs from it at most
    /// in what its status lines say.
    pub fn same_rows(&self, shown: &Self) -> bool {
        // Every field, so that a new one cannot be left out.
        let Self {
            lines,
            keyboards,
            keyboard,
            show_layer,
            thresholds,
            setup_hint,
        } = self;
        lines.len() == shown.lines.len()
            && *keyboards == shown.keyboards
            && *keyboard == shown.keyboard
            && *show_layer == shown.show_layer
            && *thresholds == shown.thresholds
            && *setup_hint == shown.setup_hint
    }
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
    pub fn new(config: Config, config_path: Option<PathBuf>, history: History) -> Self {
        Self {
            config,
            config_path,
            history,
            keyboards: BTreeMap::new(),
            blocked: None,
            moments: 0,
        }
    }

    /// Takes in what the BLE monitor reported at `now` (unix seconds).
    pub fn apply(&mut self, event: Event, now: u64) {
        self.moments += 1;
        let moment = self.moments;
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
                    active: moment,
                };
                self.keyboards.insert(id, keyboard);
            }
            Event::Disconnected { id } => {
                self.keyboards.remove(&id);
            }
            Event::Level {
                id,
                source,
                raw,
                live,
            } => {
                let Some(keyboard) = self.keyboards.get_mut(&id) else {
                    return;
                };
                if live {
                    keyboard.active = moment;
                }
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
            Event::Module { id, state, live } => {
                if let Some(keyboard) = self.keyboards.get_mut(&id) {
                    keyboard.state = state;
                    if live {
                        keyboard.active = moment;
                    }
                }
            }
            Event::HostProfile { id, profile } => {
                if let Some(keyboard) = self.keyboards.get_mut(&id) {
                    keyboard.host_profile = profile;
                }
            }
            Event::Heard { id } => {
                if let Some(keyboard) = self.keyboards.get_mut(&id) {
                    keyboard.active = moment;
                }
            }
        }
    }

    /// Applies a menu command and saves the settings. The change holds for
    /// this run even when it cannot be saved.
    pub fn run(&mut self, command: Command) -> io::Result<()> {
        match command {
            Command::Pin(id) => self.config.pinned = id,
            Command::ToggleShowLayer => self.config.show_layer = !self.config.show_layer,
            Command::SetThresholds(thresholds) => self.config.thresholds = thresholds,
            Command::SetSides { id, left, right } => {
                let settings = self.config.keyboards.entry(id).or_default();
                (settings.left, settings.right) = (left, right);
            }
            Command::ToggleCorrection { id } => {
                let settings = self.config.keyboards.entry(id).or_default();
                settings.correction = !settings.correction;
            }
        }
        match &self.config_path {
            Some(path) => self.config.save(path),
            None => Err(io::Error::other(
                "the settings file could not be read, so it is left as it is",
            )),
        }
    }

    /// The keyboard on display: the pinned one while it is connected,
    /// otherwise the one that connected or notified last.
    fn shown(&self) -> Option<(&str, &Keyboard)> {
        let pinned = self
            .config
            .pinned
            .as_deref()
            .and_then(|id| self.keyboards.get_key_value(id));
        pinned
            .or_else(|| {
                self.keyboards
                    .iter()
                    .max_by_key(|(_, keyboard)| keyboard.active)
            })
            .map(|(id, keyboard)| (id.as_str(), keyboard))
    }

    /// The charge to show for a reading of this keyboard.
    fn percent(settings: config::Keyboard, raw: u8) -> u8 {
        if settings.correction {
            battery::corrected(raw, settings.cutoff_mv)
        } else {
            raw
        }
    }

    fn half_line(
        &self,
        id: &str,
        keyboard: &Keyboard,
        label: &str,
        source: Source,
        now: u64,
    ) -> (Option<u8>, String) {
        let Some(&raw) = keyboard.levels.get(&source) else {
            return (None, format!("{label}: no reading"));
        };
        let settings = self.config.keyboard(id);
        let percent = Self::percent(settings, raw);
        let outlook = battery::outlook(self.history.samples(id, source), |raw| {
            Self::percent(settings, raw)
        });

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
        (Some(percent), line)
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
            let status = self
                .blocked
                .clone()
                .unwrap_or_else(|| "No keyboard connected".into());
            return View {
                icon: Icon::Offline,
                tooltip: format!("blueclaw — {status}"),
                menu: Menu {
                    lines: vec![status],
                    keyboards,
                    keyboard: None,
                    show_layer: self.config.show_layer,
                    thresholds: self.config.thresholds,
                    setup_hint: false,
                },
            };
        };

        let settings = self.config.keyboard(id);
        let (left, right) = (settings.left, settings.right);
        let (left_percent, left_line) = self.half_line(id, keyboard, "Left", left, now);
        let (right_percent, right_line) = self.half_line(id, keyboard, "Right", right, now);
        let focus = keyboard
            .state
            .map(|state| (state, module::focus(state, keyboard.host_profile)));
        // Only the host receiving BLE input gets live layer notifications.
        let live_layer = match focus {
            Some((state, Focus::Here)) => Some(state.layer),
            _ => None,
        };
        // The selected BLE slot can change even with USB active or no output.
        // A missing host-profile reading is not evidence of a mismatch.
        let icon = match (focus, keyboard.host_profile) {
            (Some((state, _)), Some(host)) if state.profile != host => {
                Icon::OtherProfile(state.profile)
            }
            _ => Icon::Battery {
                left: left_percent,
                right: right_percent,
                thresholds: self.config.thresholds,
                layer: live_layer.filter(|&layer| self.config.show_layer && layer != 0),
            },
        };

        let mut lines = vec![keyboard.name.clone(), left_line, right_line];
        if let Some((state, focus)) = focus {
            let profile = state.profile;
            let slot_hint = if profile == 0 { " (first slot)" } else { "" };
            let route = match focus {
                Focus::Here => "typing on this device",
                Focus::Elsewhere => "typing on another device",
                Focus::Unknown => "Bluetooth output; this device’s slot is unknown",
                Focus::Usb => "typing over USB",
                Focus::Nowhere => "no output connected",
            };
            lines.push(format!(
                "Selected Bluetooth profile {profile}{slot_hint} — {route}"
            ));
        }
        if let Some(layer) = live_layer {
            let meaning = if layer == 0 { "base" } else { "highest active" };
            lines.push(format!("Layer {layer} ({meaning})"));
        }

        let short =
            |percent: Option<u8>| percent.map_or_else(|| "–".to_owned(), |p| format!("{p}%"));
        let mut tooltip = format!(
            "{} — L {} · R {}",
            keyboard.name,
            short(left_percent),
            short(right_percent)
        );
        match icon {
            Icon::OtherProfile(profile) => {
                tooltip.push_str(&format!(" · profile {profile} selected"))
            }
            Icon::Battery {
                layer: Some(layer), ..
            } => tooltip.push_str(&format!(" · layer {layer}")),
            _ => {}
        }

        // The usual pair is on offer even before the relayed half is seen: a
        // keyboard whose central half is the right one needs it to swap.
        let batteries: BTreeSet<Source> = keyboard
            .sources
            .iter()
            .copied()
            .chain([Source::Central, Source::Peripheral(0)])
            .collect();
        let layouts = batteries
            .iter()
            .flat_map(|&left| batteries.iter().map(move |&right| (left, right)))
            .filter(|(left, right)| left != right)
            .collect();
        View {
            icon,
            tooltip,
            menu: Menu {
                lines,
                keyboards,
                keyboard: Some(KeyboardMenu {
                    id: id.to_owned(),
                    sides: (left, right),
                    layouts,
                    correction: settings.correction,
                }),
                show_layer: self.config.show_layer,
                thresholds: self.config.thresholds,
                setup_hint: !keyboard.is_split(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Model {
        let directory =
            std::env::temp_dir().join(format!("blueclaw-model-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let history = History::load(directory.join("history.tsv")).unwrap();
        Model::new(
            Config::default(),
            Some(directory.join("config.toml")),
            history,
        )
    }

    fn connect(model: &mut Model, id: &str) {
        model.apply(
            Event::Connected {
                id: id.into(),
                name: id.to_uppercase(),
            },
            0,
        );
    }

    /// The reading taken on connecting.
    fn read(model: &mut Model, id: &str, source: Source, raw: u8) {
        model.apply(
            Event::Level {
                id: id.into(),
                source,
                raw,
                live: false,
            },
            0,
        );
    }

    fn notify(model: &mut Model, id: &str, source: Source, raw: u8) {
        model.apply(
            Event::Level {
                id: id.into(),
                source,
                raw,
                live: true,
            },
            0,
        );
    }

    fn battery(left: Option<u8>, right: Option<u8>, layer: Option<u8>) -> Icon {
        Icon::Battery {
            left,
            right,
            thresholds: Thresholds::default(),
            layer,
        }
    }

    const P0: Source = Source::Peripheral(0);
    const P1: Source = Source::Peripheral(1);

    #[test]
    fn nothing_connected_is_the_offline_icon() {
        let mut model = model("offline");
        assert_eq!(model.view(0).icon, Icon::Offline);
        assert_eq!(model.view(0).menu.lines, ["No keyboard connected"]);

        connect(&mut model, "kbd");
        model.apply(
            Event::Unavailable {
                reason: "Bluetooth is off".into(),
            },
            0,
        );
        assert_eq!(model.view(0).icon, Icon::Offline);
        assert_eq!(model.view(0).menu.lines, ["Bluetooth is off"]);
        model.apply(Event::Available, 0);
        assert_eq!(model.view(0).menu.lines, ["No keyboard connected"]);
    }

    #[test]
    fn central_is_left_and_the_relayed_half_right_until_told_otherwise() {
        let mut model = model("sides");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        read(&mut model, "kbd", P0, 0);
        // The relayed half has no reading yet, but it is still the right claw.
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert!(!view.menu.setup_hint);
        assert_eq!(view.menu.lines[2], "Right: no reading");

        notify(&mut model, "kbd", P0, 40);
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), Some(18), None));
        assert_eq!(view.tooltip, "KBD — L 100% · R 18%");
        assert_eq!(view.menu.lines[2], "Right: 18% (ZMK 40%)");
        let keyboard = view.menu.keyboard.unwrap();
        assert_eq!(keyboard.sides, (Source::Central, P0));
        assert_eq!(
            keyboard.layouts,
            [(Source::Central, P0), (P0, Source::Central)]
        );

        model
            .run(Command::SetSides {
                id: "kbd".into(),
                left: P0,
                right: Source::Central,
            })
            .unwrap();
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(18), Some(100), None));
    }

    #[test]
    fn an_unused_relay_slot_does_not_displace_the_central_half() {
        // Firmware configured for two peripherals with only one in use.
        let mut model = model("slots");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        read(&mut model, "kbd", P0, 100);
        read(&mut model, "kbd", P1, 0);
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), Some(100), None));
        assert_eq!(view.menu.keyboard.unwrap().layouts.len(), 6);

        // Behind a dongle the user puts the two relayed halves on the claws.
        notify(&mut model, "kbd", P1, 40);
        model
            .run(Command::SetSides {
                id: "kbd".into(),
                left: P0,
                right: P1,
            })
            .unwrap();
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), Some(18), None));
    }

    #[test]
    fn a_keyboard_without_a_second_half_gets_the_setup_hint() {
        let mut model = model("hint");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        let view = model.view(0);
        assert!(view.menu.setup_hint);
        assert_eq!(view.icon, battery(Some(100), None, None));
        // The usual pair can still be swapped, for a central half on the right.
        assert_eq!(
            view.menu.keyboard.unwrap().layouts,
            [(Source::Central, P0), (P0, Source::Central)]
        );
        model
            .run(Command::SetSides {
                id: "kbd".into(),
                left: P0,
                right: Source::Central,
            })
            .unwrap();
        let view = model.view(0);
        assert_eq!(view.icon, battery(None, Some(100), None));
    }

    #[test]
    fn correction_can_be_turned_off_per_keyboard_and_is_saved() {
        let mut model = model("correction");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 40);
        assert_eq!(model.view(0).icon, battery(Some(18), None, None));

        model
            .run(Command::ToggleCorrection { id: "kbd".into() })
            .unwrap();
        assert_eq!(model.view(0).icon, battery(Some(40), None, None));
        assert_eq!(model.view(0).menu.lines[1], "Left: 40%");
        let saved = Config::load(model.config_path.as_ref().unwrap()).unwrap();
        assert!(!saved.keyboard("kbd").correction);
        assert!(saved.keyboard("other").correction);
    }

    #[test]
    fn the_keyboard_active_last_is_shown_unless_one_is_pinned() {
        let mut model = model("choice");
        connect(&mut model, "sweep");
        connect(&mut model, "urchin");
        for keyboard in ["urchin", "sweep"] {
            read(&mut model, keyboard, Source::Central, 100);
            read(&mut model, keyboard, P0, 100);
        }
        // Readings taken on connecting are not activity: the last to connect shows.
        assert_eq!(model.view(0).menu.lines[0], "URCHIN");
        assert_eq!(model.view(0).menu.keyboards.len(), 2);

        notify(&mut model, "sweep", P0, 99);
        assert_eq!(model.view(0).menu.lines[0], "SWEEP");

        // A layer change counts as much as a battery one.
        let layer = module::State::decode(&[1, 2, 0, 1]);
        model.apply(
            Event::Module {
                id: "urchin".into(),
                state: layer,
                live: true,
            },
            0,
        );
        assert_eq!(model.view(0).menu.lines[0], "URCHIN");
        // So does a notification that repeats what the keyboard said before.
        model.apply(Event::Heard { id: "sweep".into() }, 0);
        assert_eq!(model.view(0).menu.lines[0], "SWEEP");
        model.apply(
            Event::Heard {
                id: "urchin".into(),
            },
            0,
        );

        model.run(Command::Pin(Some("sweep".into()))).unwrap();
        notify(&mut model, "urchin", P0, 98);
        let view = model.view(0);
        assert_eq!(view.menu.lines[0], "SWEEP");
        assert!(
            view.menu
                .keyboards
                .iter()
                .all(|choice| choice.pinned == (choice.id == "sweep"))
        );

        model.apply(Event::Disconnected { id: "sweep".into() }, 0);
        assert_eq!(model.view(0).menu.lines[0], "URCHIN");
    }

    #[test]
    fn a_setting_goes_to_the_keyboard_whose_menu_was_open() {
        let mut model = model("target");
        connect(&mut model, "sweep");
        connect(&mut model, "urchin");
        let open = model.view(0).menu.keyboard.unwrap().id;
        assert_eq!(open, "urchin");
        // Another keyboard takes over the display before the click lands.
        notify(&mut model, "sweep", Source::Central, 90);
        model.run(Command::ToggleCorrection { id: open }).unwrap();
        let saved = Config::load(model.config_path.as_ref().unwrap()).unwrap();
        assert!(!saved.keyboard("urchin").correction);
        assert!(saved.keyboard("sweep").correction);
    }

    fn module_state(model: &mut Model, bytes: [u8; 4], host_profile: Option<u8>) {
        model.apply(
            Event::HostProfile {
                id: "kbd".into(),
                profile: host_profile,
            },
            0,
        );
        model.apply(
            Event::Module {
                id: "kbd".into(),
                state: module::State::decode(&bytes),
                live: true,
            },
            0,
        );
    }

    #[test]
    fn a_layer_key_changes_what_a_status_line_says_and_no_row() {
        let mut model = model("rows");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        module_state(&mut model, [1, 2, 0, 0], Some(0));
        let base = model.view(0).menu;

        module_state(&mut model, [1, 2, 0, 1], Some(0));
        let raised = model.view(0).menu;
        assert_ne!(raised, base);
        assert!(raised.same_rows(&base));

        // Typing elsewhere takes the layer line away.
        module_state(&mut model, [1, 2, 1, 1], Some(0));
        assert!(!model.view(0).menu.same_rows(&raised));
        // A setting changes the mark on its row.
        module_state(&mut model, [1, 2, 0, 1], Some(0));
        model.run(Command::ToggleShowLayer).unwrap();
        assert!(!model.view(0).menu.same_rows(&raised));
    }

    #[test]
    fn the_module_adds_the_layer_and_where_the_keyboard_types() {
        let mut model = model("module");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);

        // Keymap layer 1 and BT_SEL 0 keep those same numbers in the tray.
        module_state(&mut model, [1, 2, 0, 1], Some(0));
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, Some(1)));
        assert_eq!(
            &view.menu.lines[3..],
            [
                "Selected Bluetooth profile 0 (first slot) — typing on this device",
                "Layer 1 (highest active)",
            ]
        );
        assert_eq!(view.tooltip, "KBD — L 100% · R – · layer 1");

        // The base layer is still named in the menu, but gets no badge.
        module_state(&mut model, [1, 2, 0, 0], Some(0));
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert_eq!(view.menu.lines[4], "Layer 0 (base)");

        // Typing to the host on profile 1: this host only watches.
        module_state(&mut model, [1, 2, 1, 2], Some(0));
        let view = model.view(0);
        assert_eq!(view.icon, Icon::OtherProfile(1));
        assert_eq!(view.tooltip, "KBD — L 100% · R – · profile 1 selected");
        assert_eq!(
            &view.menu.lines[3..],
            ["Selected Bluetooth profile 1 — typing on another device"]
        );

        // Plugged in: keys go over USB even though this host's profile is selected.
        module_state(&mut model, [1, 1, 0, 2], Some(0));
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert_eq!(
            &view.menu.lines[3..],
            ["Selected Bluetooth profile 0 (first slot) — typing over USB"]
        );

        // A format from newer firmware: battery only.
        module_state(&mut model, [9, 2, 0, 2], Some(0));
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert_eq!(view.menu.lines.len(), 3);
    }

    #[test]
    fn the_layer_can_be_hidden() {
        let mut model = model("layer");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        module_state(&mut model, [1, 2, 0, 3], Some(0));
        assert_eq!(model.view(0).icon, battery(Some(100), None, Some(3)));
        model.run(Command::ToggleShowLayer).unwrap();
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert!(!view.menu.show_layer);
        assert_eq!(view.menu.lines[4], "Layer 3 (highest active)");
        module_state(&mut model, [1, 2, 0, 3], Some(1));
        assert_eq!(
            model.view(0).icon,
            Icon::OtherProfile(0),
            "the layer setting does not hide the profile"
        );
    }

    #[test]
    fn a_late_host_read_and_route_changes_update_the_badge_without_reconnecting() {
        let mut model = model("profile-switch");
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 100);
        let active = module::State::decode(&[1, 2, 12, 4]);
        model.apply(
            Event::Module {
                id: "kbd".into(),
                state: active,
                live: true,
            },
            0,
        );
        let view = model.view(0);
        assert_eq!(view.icon, battery(Some(100), None, None));
        assert_eq!(
            &view.menu.lines[3..],
            ["Selected Bluetooth profile 12 — Bluetooth output; this device’s slot is unknown"]
        );
        model.apply(
            Event::HostProfile {
                id: "kbd".into(),
                profile: Some(0),
            },
            0,
        );
        assert_eq!(model.view(0).icon, Icon::OtherProfile(12));

        for (transport, route) in [(0, "no output connected"), (1, "typing over USB")] {
            module_state(&mut model, [1, transport, 3, 4], Some(0));
            let view = model.view(0);
            assert_eq!(
                view.icon,
                Icon::OtherProfile(3),
                "selected slot is known even without BLE output"
            );
            assert_eq!(
                &view.menu.lines[3..],
                [format!("Selected Bluetooth profile 3 — {route}")]
            );
            module_state(&mut model, [1, transport, 0, 4], Some(0));
            assert_eq!(model.view(0).icon, battery(Some(100), None, None));
        }
        module_state(&mut model, [1, 2, 0, 4], Some(0));
        assert_eq!(model.view(0).icon, battery(Some(100), None, Some(4)));
        model.apply(Event::Disconnected { id: "kbd".into() }, 0);
        assert_eq!(model.view(0).icon, Icon::Offline);
        connect(&mut model, "kbd");
        assert_eq!(model.view(0).icon, battery(None, None, None));
    }

    #[test]
    fn thresholds_apply_to_live_readings_and_persist_even_when_set_offline() {
        let mut model = model("thresholds");
        let custom = Thresholds::new(35, 15).unwrap();
        model.run(Command::SetThresholds(custom)).unwrap();
        assert_eq!(model.view(0).menu.thresholds, custom);
        connect(&mut model, "kbd");
        read(&mut model, "kbd", Source::Central, 40);
        assert_eq!(
            model.view(0).icon,
            Icon::Battery {
                left: Some(18),
                right: None,
                thresholds: custom,
                layer: None
            }
        );
        let changed = Thresholds::new(30, 20).unwrap();
        model.run(Command::SetThresholds(changed)).unwrap();
        assert_eq!(
            model.view(0).icon,
            Icon::Battery {
                left: Some(18),
                right: None,
                thresholds: changed,
                layer: None
            }
        );
        assert_eq!(
            Config::load(model.config_path.as_ref().unwrap())
                .unwrap()
                .thresholds,
            changed
        );
    }

    #[test]
    fn history_turns_into_charging_and_days_left() {
        let mut model = model("outlook");
        connect(&mut model, "kbd");
        model
            .run(Command::ToggleCorrection { id: "kbd".into() })
            .unwrap();
        let level = |raw| Event::Level {
            id: "kbd".into(),
            source: Source::Central,
            raw,
            live: true,
        };
        model.apply(level(60), 0);
        model.apply(level(50), 2 * DAY);
        assert_eq!(
            model.view(2 * DAY).menu.lines[1],
            "Left: 50% — about 10 days left"
        );

        // One reading up is not a charge yet; the next one settles it.
        model.apply(level(58), 2 * DAY + 60);
        assert!(!model.view(2 * DAY + 60).menu.lines[1].contains("charging"));
        model.apply(level(70), 2 * DAY + 120);
        let view = model.view(2 * DAY + 120);
        assert_eq!(view.icon, battery(Some(70), None, None));
        assert_eq!(view.menu.lines[1], "Left: 70% — charging");

        model.apply(level(66), 3 * DAY);
        assert_eq!(
            model.view(5 * DAY).menu.lines[1],
            "Left: 66% — charged 2 days ago"
        );
    }
}
