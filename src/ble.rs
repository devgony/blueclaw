//! BLE access to keyboards the OS is already connected to.
//!
//! Nothing here scans or pairs: the keyboard is a HID device the OS owns, and
//! this only reads the GATT services next to it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bluest::btuuid::characteristics::{BATTERY_LEVEL, MANUFACTURER_NAME_STRING};
use bluest::btuuid::descriptors::CHARACTERISTIC_USER_DESCRIPTION;
use bluest::btuuid::services::{BATTERY, DEVICE_INFORMATION};
use bluest::{Adapter, Characteristic, ConnectionEvent, Device};
use futures_lite::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::battery::Source;
use crate::module;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// How often the OS is asked which keyboards are connected. This is a local
/// query, not a radio scan.
const POLL: Duration = Duration::from_secs(5);
/// Pause before talking to the adapter again after it failed.
const RETRY: Duration = Duration::from_secs(30);
/// What ZMK puts in the Device Information Service unless a build overrides
/// it.
const ZMK_MANUFACTURER: &[u8] = b"ZMK Project";

/// What the monitor reports. `id` names a keyboard for as long as the OS
/// keeps it paired.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Bluetooth can be used.
    Available,
    /// Bluetooth is off, or the app may not use it.
    Unavailable { reason: String },
    Connected { id: String, name: String },
    Disconnected { id: String },
    /// A half's battery percentage as ZMK reports it. `live` tells a
    /// notification from the reading taken on connecting.
    Level { id: String, source: Source, raw: u8, live: bool },
    /// From the firmware module. `None` for a format this build does not
    /// know.
    Module { id: String, state: Option<module::State>, live: bool },
    /// From the firmware module: the profile this host is bonded on.
    HostProfile { id: String, profile: Option<u8> },
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Battery {
    source: Source,
    characteristic: Characteristic,
}

/// What this app reads from one device.
struct Gatt {
    manufacturer: Option<Vec<u8>>,
    batteries: Vec<Battery>,
    /// The firmware module's characteristics.
    state: Option<Characteristic>,
    host_profile: Option<Characteristic>,
}

/// Whether a device is a ZMK keyboard. Any BLE device with a battery, a mouse
/// for one, shows up next to the keyboards, and ZMK's percentage scale does
/// not apply to it. A build that renames the manufacturer is still known by
/// its relayed half or by the firmware module.
fn is_zmk(manufacturer: Option<&[u8]>, relays_a_half: bool, has_module: bool) -> bool {
    manufacturer == Some(ZMK_MANUFACTURER) || relays_a_half || has_module
}

impl Gatt {
    fn is_zmk(&self) -> bool {
        let relays_a_half = self.batteries.iter().any(|battery| battery.source != Source::Central);
        is_zmk(self.manufacturer.as_deref(), relays_a_half, self.state.is_some())
    }
}

/// ZMK labels every relayed level "Peripheral N" in its user description; the
/// central's own level carries no such label.
fn source_from_label(label: &[u8]) -> Source {
    label
        .strip_prefix(b"Peripheral ")
        .and_then(|index| std::str::from_utf8(index).ok())
        .and_then(|index| index.trim_end_matches('\0').parse().ok())
        .map_or(Source::Central, Source::Peripheral)
}

async fn source_of(characteristic: &Characteristic) -> Result<Source> {
    for descriptor in characteristic.discover_descriptors().await? {
        if descriptor.uuid() == CHARACTERISTIC_USER_DESCRIPTION {
            return Ok(source_from_label(&descriptor.read().await?));
        }
    }
    Ok(Source::Central)
}

/// Every Battery Level characteristic of `device`, across all of its Battery
/// Services: ZMK exposes the relayed halves in a second service with the same
/// UUID as the central's. A level that cannot be identified is left out
/// rather than taking the others down with it.
async fn batteries(device: &Device) -> Result<Vec<Battery>> {
    let mut found = Vec::new();
    for service in device.discover_services_with_uuid(BATTERY).await? {
        for characteristic in service.discover_characteristics_with_uuid(BATTERY_LEVEL).await? {
            match source_of(&characteristic).await {
                Ok(source) => found.push(Battery { source, characteristic }),
                Err(error) => eprintln!("blueclaw: {}: skipping a battery level: {error}", device.id()),
            }
        }
    }
    found.sort_by_key(|battery| battery.source);
    Ok(found)
}

async fn manufacturer(device: &Device) -> Result<Option<Vec<u8>>> {
    for service in device.discover_services_with_uuid(DEVICE_INFORMATION).await? {
        for characteristic in service.discover_characteristics_with_uuid(MANUFACTURER_NAME_STRING).await? {
            return Ok(Some(characteristic.read().await?));
        }
    }
    Ok(None)
}

/// The firmware module's `state` and `host_profile` characteristics, if the
/// keyboard has the module.
async fn module_characteristics(device: &Device) -> Result<(Option<Characteristic>, Option<Characteristic>)> {
    let (mut state, mut host_profile) = (None, None);
    for service in device.discover_services_with_uuid(module::SERVICE).await? {
        for characteristic in service.discover_characteristics().await? {
            match characteristic.uuid() {
                uuid if uuid == module::STATE => state = Some(characteristic),
                uuid if uuid == module::HOST_PROFILE => host_profile = Some(characteristic),
                _ => {}
            }
        }
    }
    Ok((state, host_profile))
}

async fn discover(device: &Device) -> Result<Gatt> {
    let batteries = batteries(device).await?;
    // The name and the module are extras: failing to read them must not hide
    // the batteries.
    let manufacturer = manufacturer(device).await.unwrap_or_else(|error| {
        eprintln!("blueclaw: {}: cannot read the manufacturer: {error}", device.id());
        None
    });
    let (state, host_profile) = module_characteristics(device).await.unwrap_or_else(|error| {
        eprintln!("blueclaw: {}: cannot read the firmware module: {error}", device.id());
        (None, None)
    });
    Ok(Gatt { manufacturer, batteries, state, host_profile })
}

/// The percentage ZMK reports, or `None` for a malformed value.
fn level(value: &[u8]) -> Option<u8> {
    match value {
        [percent] if *percent <= 100 => Some(*percent),
        _ => None,
    }
}

/// Follows one characteristic: subscribes, then reads it, then passes on
/// every value that differs from the one before. `decode` turns a value into
/// an event and is told whether it arrived as a notification.
///
/// Subscribing comes first so that a change right after the read is not
/// missed. The task returns whether notifications ever flowed: a subscription
/// that stops after working means the session is over, one that never worked
/// leaves the reading it took.
fn watch(
    tasks: &mut JoinSet<bool>,
    label: String,
    characteristic: Characteristic,
    events: mpsc::UnboundedSender<Event>,
    decode: impl Fn(&[u8], bool) -> Option<Event> + Send + 'static,
) {
    tasks.spawn(async move {
        let mut updates = match characteristic.notify().await {
            Ok(updates) => Some(updates),
            Err(error) => {
                eprintln!("blueclaw: {label}: no notifications: {error}");
                None
            }
        };
        let mut last = match characteristic.read().await {
            Ok(value) => {
                if let Some(event) = decode(&value, false) {
                    let _ = events.send(event);
                }
                Some(value)
            }
            Err(error) => {
                eprintln!("blueclaw: {label}: cannot read: {error}");
                None
            }
        };
        let Some(updates) = &mut updates else {
            return false;
        };
        while let Some(Ok(value)) = updates.next().await {
            // ZMK repeats itself; only changes are worth waking the tray for.
            if last.as_ref() == Some(&value) {
                continue;
            }
            if let Some(event) = decode(&value, true)
                && events.send(event).is_err()
            {
                break;
            }
            last = Some(value);
        }
        true
    });
}

fn watch_all(tasks: &mut JoinSet<bool>, id: &str, gatt: Gatt, events: &mpsc::UnboundedSender<Event>) {
    for Battery { source, characteristic } in gatt.batteries {
        let owner = id.to_owned();
        watch(tasks, format!("{id}: {source}"), characteristic, events.clone(), move |value, live| {
            level(value).map(|raw| Event::Level { id: owner.clone(), source, raw, live })
        });
    }
    if let Some(characteristic) = gatt.state {
        let owner = id.to_owned();
        watch(tasks, format!("{id}: module state"), characteristic, events.clone(), move |value, live| {
            Some(Event::Module { id: owner.clone(), state: module::State::decode(value), live })
        });
    }
}

/// How a device's session ended.
enum Session {
    /// The keyboard disconnected or stopped answering.
    Over,
    /// The device is not a ZMK keyboard: nothing was reported about it.
    NotAKeyboard,
}

/// Reports one keyboard's state until it disconnects.
async fn follow(adapter: &Adapter, device: &Device, sink: &Sink) -> Result<Session> {
    adapter.connect_device(device).await?;
    // Listening before the reads below, so that a disconnect during them is
    // not missed.
    let mut connection = adapter.device_connection_events(device).await?;
    let mut gatt = discover(device).await?;
    if !gatt.is_zmk() {
        return Ok(Session::NotAKeyboard);
    }

    let id = device.id().to_string();
    let name = device.name_async().await.unwrap_or_default();
    sink(Event::Connected { id: id.clone(), name });

    if let Some(characteristic) = gatt.host_profile.take() {
        match characteristic.read().await {
            Ok(value) => sink(Event::HostProfile { id: id.clone(), profile: module::host_profile(&value) }),
            Err(error) => eprintln!("blueclaw: {id}: cannot read the host profile: {error}"),
        }
    }
    let (events, mut updates) = mpsc::unbounded_channel();
    let mut tasks = JoinSet::new();
    watch_all(&mut tasks, &id, gatt, &events);
    drop(events);

    loop {
        tokio::select! {
            Some(event) = updates.recv() => sink(event),
            Some(stopped) = tasks.join_next() => {
                if matches!(stopped, Ok(true)) {
                    return Ok(Session::Over);
                }
            }
            Some(ConnectionEvent::Disconnected) = connection.next() => return Ok(Session::Over),
            // Nothing left to listen to.
            else => return Ok(Session::Over),
        }
    }
}

/// Follows every connected keyboard until the adapter fails. Dropping the
/// returned future stops every follower with it.
async fn monitor(sink: &Sink) -> Result<()> {
    let adapter = Adapter::default().await?;
    let mut followers = JoinSet::new();
    // Devices with a follower, and devices found not to be keyboards, for as
    // long as the OS lists them as connected.
    let mut following = HashMap::new();
    let mut ignored = HashSet::new();
    let mut available = None;
    let mut poll = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                let now = adapter.is_available().await?;
                if available != Some(now) {
                    available = Some(now);
                    sink(if now {
                        Event::Available
                    } else {
                        // The adapter does not tell a radio that is off from an app without permission.
                        Event::Unavailable { reason: "Bluetooth is off or not allowed for blueclaw".into() }
                    });
                }
                let devices = if now { adapter.connected_devices_with_services(&[BATTERY]).await? } else { Vec::new() };

                // The OS list is the truth: a follower can miss a disconnect.
                let connected: HashSet<_> = devices.iter().map(Device::id).collect();
                following.retain(|id, follower: &mut tokio::task::AbortHandle| {
                    let stays = connected.contains(id);
                    if !stays {
                        follower.abort();
                        sink(Event::Disconnected { id: id.to_string() });
                    }
                    stays
                });
                ignored.retain(|id| connected.contains(id));

                for device in devices {
                    let id = device.id();
                    if following.contains_key(&id) || ignored.contains(&id) {
                        continue;
                    }
                    let (adapter, sink) = (adapter.clone(), sink.clone());
                    let follower = followers.spawn({
                        let id = id.clone();
                        async move { (id, follow(&adapter, &device, &sink).await) }
                    });
                    following.insert(id, follower);
                }
            }
            Some(finished) = followers.join_next() => {
                // An aborted follower was already reported as disconnected.
                let Ok((id, session)) = finished else {
                    continue;
                };
                following.remove(&id);
                match session {
                    Ok(Session::NotAKeyboard) => {
                        ignored.insert(id);
                    }
                    Ok(Session::Over) => sink(Event::Disconnected { id: id.to_string() }),
                    Err(error) => {
                        eprintln!("blueclaw: {id}: {error}");
                        sink(Event::Disconnected { id: id.to_string() });
                    }
                }
            }
        }
    }
}

/// Runs the monitor on the calling thread, forever. Every event goes to
/// `sink`, which must not block.
pub fn run(sink: impl Fn(Event) + Send + Sync + 'static) -> ! {
    let sink: Sink = Arc::new(sink);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a timer-only runtime needs no OS resources");
    runtime.block_on(async {
        loop {
            if let Err(error) = monitor(&sink).await {
                sink(Event::Unavailable { reason: error.to_string() });
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// Prints what every connected device with a battery exposes, then the
/// keyboards' notifications for `watch`: the same reads the tray app does,
/// for bug reports.
pub async fn probe(watch: Duration) -> Result<()> {
    let adapter = Adapter::default().await?;
    adapter.wait_available().await?;

    let devices = adapter.connected_devices_with_services(&[BATTERY]).await?;
    if devices.is_empty() {
        println!("no connected device exposes a Battery Service");
        return Ok(());
    }

    let (events, mut updates) = mpsc::unbounded_channel();
    let mut tasks = JoinSet::new();
    for device in &devices {
        let name = device.name_async().await.unwrap_or_else(|_| "(unnamed)".into());
        println!("{name}  [{}]", device.id());
        adapter.connect_device(device).await?;

        for service in device.discover_services().await? {
            println!("  service {}", service.uuid());
        }
        let mut gatt = discover(device).await?;
        let manufacturer = gatt.manufacturer.as_deref().map(String::from_utf8_lossy);
        println!("  manufacturer: {manufacturer:?}");
        for battery in &gatt.batteries {
            println!("  battery: {}", battery.source);
        }
        if !gatt.is_zmk() {
            println!("  not a ZMK keyboard: the tray ignores it");
            continue;
        }
        if let Some(characteristic) = gatt.host_profile.take() {
            match characteristic.read().await {
                Ok(value) => println!("  module host profile: {:?}", module::host_profile(&value)),
                Err(error) => println!("  module host profile: cannot read: {error}"),
            }
        }
        watch_all(&mut tasks, &name, gatt, &events);
    }
    drop(events);

    println!("watching for {}s", watch.as_secs());
    let deadline = tokio::time::sleep(watch);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return Ok(()),
            update = updates.recv() => match update {
                Some(event) => println!("{event:?}"),
                None => return Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_map_to_sources() {
        assert_eq!(source_from_label(b"Peripheral 0"), Source::Peripheral(0));
        assert_eq!(source_from_label(b"Peripheral 1\0"), Source::Peripheral(1));
        assert_eq!(source_from_label(b"Left"), Source::Central);
        assert_eq!(source_from_label(b"Peripheral x"), Source::Central);
    }

    #[test]
    fn only_zmk_keyboards_are_followed() {
        assert!(is_zmk(Some(b"ZMK Project"), false, false));
        // A mouse with a battery.
        assert!(!is_zmk(Some(b"Logitech"), false, false));
        assert!(!is_zmk(None, false, false));
        // A ZMK build with its own manufacturer name.
        assert!(is_zmk(Some(b"Acme"), true, false));
        assert!(is_zmk(None, false, true));
    }

    #[test]
    fn level_rejects_values_zmk_cannot_send() {
        assert_eq!(level(&[87]), Some(87));
        assert_eq!(level(&[101]), None);
        assert_eq!(level(&[]), None);
        assert_eq!(level(&[50, 0]), None);
    }
}
