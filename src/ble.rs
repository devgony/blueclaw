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
use futures_lite::future::poll_once;
use futures_lite::{Stream, StreamExt};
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
/// How long `probe` waits for the first reading of every characteristic.
const FIRST_READINGS: Duration = Duration::from_secs(5);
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
    Unavailable {
        reason: String,
    },
    Connected {
        id: String,
        name: String,
    },
    Disconnected {
        id: String,
    },
    /// A half's battery percentage as ZMK reports it. `live` tells a
    /// notification from the reading taken on connecting.
    Level {
        id: String,
        source: Source,
        raw: u8,
        live: bool,
    },
    /// From the firmware module. `None` for a format this build does not
    /// know, or for a state whose changes the keyboard does not notify.
    Module {
        id: String,
        state: Option<module::State>,
        live: bool,
    },
    /// From the firmware module: the profile this host is bonded on.
    HostProfile {
        id: String,
        profile: Option<u8>,
    },
    /// The keyboard notified a value it had already sent: nothing changed,
    /// but it is in use.
    Heard {
        id: String,
    },
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Battery {
    source: Source,
    characteristic: Characteristic,
}

/// What this app reads from one device.
struct Gatt {
    /// `Err` when the Device Information Service could not be read.
    manufacturer: Result<Option<Vec<u8>>>,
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
    /// An error when the manufacturer is the only way to tell and it could
    /// not be read: the device is neither accepted nor written off.
    fn is_zmk(&self) -> Result<bool> {
        let relays_a_half = self
            .batteries
            .iter()
            .any(|battery| battery.source != Source::Central);
        let has_module = self.state.is_some();
        match &self.manufacturer {
            Ok(manufacturer) => Ok(is_zmk(manufacturer.as_deref(), relays_a_half, has_module)),
            Err(_) if relays_a_half || has_module => Ok(true),
            Err(error) => Err(format!("cannot read the manufacturer: {error}").into()),
        }
    }

    /// How many characteristics `watch_all` takes a first reading of.
    fn readings(&self) -> usize {
        self.batteries.len()
            + usize::from(self.state.is_some())
            + usize::from(self.host_profile.is_some())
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
/// UUID as the central's. A service or level that cannot be read is left out
/// rather than taking the others down with it.
async fn batteries(device: &Device) -> Result<Vec<Battery>> {
    let mut found = Vec::new();
    for service in device.discover_services_with_uuid(BATTERY).await? {
        let characteristics = match service
            .discover_characteristics_with_uuid(BATTERY_LEVEL)
            .await
        {
            Ok(characteristics) => characteristics,
            Err(error) => {
                eprintln!(
                    "blueclaw: {}: skipping a battery service: {error}",
                    device.id()
                );
                continue;
            }
        };
        for characteristic in characteristics {
            match source_of(&characteristic).await {
                Ok(source) => found.push(Battery {
                    source,
                    characteristic,
                }),
                Err(error) => eprintln!(
                    "blueclaw: {}: skipping a battery level: {error}",
                    device.id()
                ),
            }
        }
    }
    found.sort_by_key(|battery| battery.source);
    Ok(found)
}

async fn manufacturer(device: &Device) -> Result<Option<Vec<u8>>> {
    for service in device
        .discover_services_with_uuid(DEVICE_INFORMATION)
        .await?
    {
        let first = service
            .discover_characteristics_with_uuid(MANUFACTURER_NAME_STRING)
            .await?
            .into_iter()
            .next();
        if let Some(characteristic) = first {
            return Ok(Some(characteristic.read().await?));
        }
    }
    Ok(None)
}

/// The firmware module's `state` and `host_profile` characteristics, if the
/// keyboard has the module.
async fn module_characteristics(
    device: &Device,
) -> Result<(Option<Characteristic>, Option<Characteristic>)> {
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
    let manufacturer = manufacturer(device).await;
    // The module is an extra: failing to read it must not hide the batteries.
    let (state, host_profile) = module_characteristics(device)
        .await
        .unwrap_or_else(|error| {
            eprintln!(
                "blueclaw: {}: cannot read the firmware module: {error}",
                device.id()
            );
            (None, None)
        });
    Ok(Gatt {
        manufacturer,
        batteries,
        state,
        host_profile,
    })
}

/// The percentage ZMK reports, or `None` for a malformed value.
fn level(value: &[u8]) -> Option<u8> {
    match value {
        [percent] if *percent <= 100 => Some(*percent),
        _ => None,
    }
}

/// Follows one characteristic of keyboard `id`: subscribes, then reads it,
/// then passes on every value that differs from the one before. `decode`
/// turns a value into an event and is told whether it arrived as a
/// notification.
///
/// Subscribing comes first so that a change right after the read is not
/// missed. The task returns whether a notification ever arrived: a
/// subscription that stops after delivering means the session is over, one
/// that never delivered leaves the reading it took.
///
/// `unfollowed` is for a value that is wrong to show once it cannot be
/// followed: it is sent in place of a reading the keyboard will not notify
/// changes of, and after one whose notifications stopped before any arrived.
fn watch(
    tasks: &mut JoinSet<bool>,
    id: String,
    what: String,
    characteristic: Characteristic,
    events: mpsc::UnboundedSender<Event>,
    unfollowed: Option<Event>,
    decode: impl Fn(&[u8], bool) -> Option<Event> + Send + 'static,
) {
    tasks.spawn(async move {
        let updates = match characteristic.notify().await {
            Ok(updates) => Some(updates),
            Err(error) => {
                eprintln!("blueclaw: {id}: {what}: no notifications: {error}");
                None
            }
        };
        let first = match characteristic.read().await {
            Ok(value) => Some(value),
            Err(error) => {
                eprintln!("blueclaw: {id}: {what}: cannot read: {error}");
                None
            }
        };
        relay(&id, first, updates, &events, unfollowed, decode).await
    });
}

/// The part of [`watch`] that comes after subscribing and reading: `first` is
/// the reading, if it could be taken, and `updates` the notifications, if the
/// keyboard agreed to send them.
async fn relay<E>(
    id: &str,
    first: Option<Vec<u8>>,
    updates: Option<impl Stream<Item = std::result::Result<Vec<u8>, E>> + Unpin>,
    events: &mpsc::UnboundedSender<Event>,
    unfollowed: Option<Event>,
    decode: impl Fn(&[u8], bool) -> Option<Event>,
) -> bool {
    let reading = first.as_deref().and_then(|value| decode(value, false));
    let Some(mut updates) = updates else {
        if let Some(event) = unfollowed.or(reading) {
            let _ = events.send(event);
        }
        return false;
    };
    if let Some(event) = reading {
        let _ = events.send(event);
    }
    let mut last = first;

    // Notifications that queued up during the read are older than its
    // answer or repeat it. Only the last of them can be news, and the
    // ones before it must not be replayed after the reading.
    let mut queued = None;
    while let Some(Some(Ok(value))) = poll_once(updates.next()).await {
        queued = Some(value);
    }
    let mut delivered = queued.is_some();
    if let Some(value) = queued
        && last.as_ref() != Some(&value)
    {
        if let Some(event) = decode(&value, true) {
            let _ = events.send(event);
        }
        last = Some(value);
    }

    while let Some(Ok(value)) = updates.next().await {
        delivered = true;
        // ZMK repeats itself; only changes are worth redrawing for.
        let event = if last.as_ref() == Some(&value) {
            Some(Event::Heard { id: id.to_owned() })
        } else {
            let event = decode(&value, true);
            last = Some(value);
            event
        };
        if let Some(event) = event
            && events.send(event).is_err()
        {
            break;
        }
    }
    if !delivered && let Some(event) = unfollowed {
        let _ = events.send(event);
    }
    delivered
}

/// Starts a task per characteristic of keyboard `id`.
fn watch_all(
    tasks: &mut JoinSet<bool>,
    id: &str,
    gatt: Gatt,
    events: &mpsc::UnboundedSender<Event>,
) {
    for Battery {
        source,
        characteristic,
    } in gatt.batteries
    {
        let owner = id.to_owned();
        watch(
            tasks,
            id.to_owned(),
            source.to_string(),
            characteristic,
            events.clone(),
            None,
            move |value, live| {
                level(value).map(|raw| Event::Level {
                    id: owner.clone(),
                    source,
                    raw,
                    live,
                })
            },
        );
    }
    if let Some(characteristic) = gatt.state {
        let owner = id.to_owned();
        watch(
            tasks,
            id.to_owned(),
            "module state".into(),
            characteristic,
            events.clone(),
            // The layer and the output change by the second.
            Some(Event::Module {
                id: owner.clone(),
                state: None,
                live: false,
            }),
            move |value, live| {
                Some(Event::Module {
                    id: owner.clone(),
                    state: module::State::decode(value),
                    live,
                })
            },
        );
    }
    if let Some(characteristic) = gatt.host_profile {
        let (owner, events) = (id.to_owned(), events.clone());
        // Read once, next to the others: a slow answer must not hold up the batteries.
        tasks.spawn(async move {
            match characteristic.read().await {
                Ok(value) => {
                    let _ = events.send(Event::HostProfile {
                        id: owner,
                        profile: module::host_profile(&value),
                    });
                }
                Err(error) => eprintln!("blueclaw: {owner}: cannot read the host profile: {error}"),
            }
            false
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
    let gatt = discover(device).await?;
    if !gatt.is_zmk()? {
        return Ok(Session::NotAKeyboard);
    }

    let id = device.id().to_string();
    let name = device.name_async().await.unwrap_or_default();
    sink(Event::Connected {
        id: id.clone(),
        name,
    });

    let (events, mut updates) = mpsc::unbounded_channel();
    let mut tasks = JoinSet::new();
    watch_all(&mut tasks, &id, gatt, &events);
    drop(events);

    let mut listening = true;
    loop {
        tokio::select! {
            Some(event) = updates.recv() => sink(event),
            Some(stopped) = tasks.join_next() => {
                if matches!(stopped, Ok(true)) {
                    return Ok(Session::Over);
                }
            }
            change = connection.next(), if listening => match change {
                Some(ConnectionEvent::Disconnected) => return Ok(Session::Over),
                Some(ConnectionEvent::Connected) => {}
                // No more connection events; the monitor's poll still
                // notices a keyboard that is gone.
                None => listening = false,
            },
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
    // Devices with a running follower, and devices found not to be
    // keyboards, for as long as the OS lists them as connected.
    let mut following: HashMap<_, tokio::task::AbortHandle> = HashMap::new();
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
                following.retain(|id, follower| {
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
                    let follower = followers.spawn(async move { follow(&adapter, &device, &sink).await });
                    following.insert(id, follower);
                }
            }
            Some(finished) = followers.join_next_with_id() => {
                let (task, session) = match finished {
                    Ok((task, session)) => (task, Some(session)),
                    // The follower panicked, or the poll above stopped it.
                    Err(error) => (error.id(), None),
                };
                // A follower the poll retired is no longer on record, and its
                // keyboard may already have a new one.
                let Some(id) = following.iter().find(|(_, follower)| follower.id() == task).map(|(id, _)| id.clone())
                else {
                    continue;
                };
                following.remove(&id);
                match session {
                    Some(Ok(Session::NotAKeyboard)) => {
                        ignored.insert(id);
                        continue;
                    }
                    Some(Ok(Session::Over)) | None => {}
                    // Not written off: the next poll tries again.
                    Some(Err(error)) => eprintln!("blueclaw: {id}: {error}"),
                }
                sink(Event::Disconnected { id: id.to_string() });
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
                sink(Event::Unavailable {
                    reason: error.to_string(),
                });
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// Whether `event` is the reading a watcher takes on connecting.
fn is_first_reading(event: &Event) -> bool {
    matches!(
        event,
        Event::Level { live: false, .. }
            | Event::Module { live: false, .. }
            | Event::HostProfile { .. }
    )
}

/// Prints what every connected device with a battery exposes, then the
/// keyboards' readings and their notifications for `watch`: the same reads
/// the tray app does, for bug reports.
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
    let mut awaited = 0;
    for device in &devices {
        let name = device
            .name_async()
            .await
            .unwrap_or_else(|_| "(unnamed)".into());
        println!("{name}  [{}]", device.id());
        adapter.connect_device(device).await?;

        for service in device.discover_services().await? {
            println!("  service {}", service.uuid());
        }
        let gatt = discover(device).await?;
        match &gatt.manufacturer {
            Ok(manufacturer) => println!(
                "  manufacturer: {:?}",
                manufacturer.as_deref().map(String::from_utf8_lossy)
            ),
            Err(error) => println!("  manufacturer: cannot read: {error}"),
        }
        for battery in &gatt.batteries {
            println!("  battery: {}", battery.source);
        }
        match gatt.is_zmk() {
            Ok(true) => {
                awaited += gatt.readings();
                watch_all(&mut tasks, &name, gatt, &events);
            }
            Ok(false) => println!("  not a ZMK keyboard: the tray ignores it"),
            Err(error) => println!("  {error}: the tray retries"),
        }
    }
    drop(events);

    // The first readings come before the clock starts, so that `probe 0`
    // still prints them.
    let first = tokio::time::sleep(FIRST_READINGS);
    tokio::pin!(first);
    while awaited > 0 {
        tokio::select! {
            _ = &mut first => break,
            update = updates.recv() => match update {
                Some(event) => {
                    awaited -= usize::from(is_first_reading(&event));
                    println!("{event:?}");
                }
                None => return Ok(()),
            },
        }
    }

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

    const STATE: [u8; 4] = [1, 2, 0, 3];

    fn module_event(state: Option<module::State>, live: bool) -> Event {
        Event::Module {
            id: "kbd".into(),
            state,
            live,
        }
    }

    /// Runs `relay` on a module `state` reading and the notifications after
    /// it, which then end: whether any arrived, and the events sent.
    fn relayed(
        updates: Option<Vec<std::result::Result<Vec<u8>, ()>>>,
        unfollowed: Option<Event>,
    ) -> (bool, Vec<Event>) {
        let (events, mut sent) = mpsc::unbounded_channel();
        let delivered = futures_lite::future::block_on(relay(
            "kbd",
            Some(STATE.to_vec()),
            updates.map(futures_lite::stream::iter),
            &events,
            unfollowed,
            |value, live| Some(module_event(module::State::decode(value), live)),
        ));
        let sent = std::iter::from_fn(|| sent.try_recv().ok()).collect();
        (delivered, sent)
    }

    #[test]
    fn a_reading_that_cannot_be_followed_is_kept_or_taken_back_as_asked() {
        let state = module::State::decode(&STATE);
        assert!(state.is_some());
        let reading = module_event(state, false);
        let unknown = module_event(None, false);

        // Asked for nothing (a battery level): the reading stays.
        assert_eq!(relayed(None, None), (false, vec![reading.clone()]));
        // The keyboard refused to notify: `unknown` instead, and still one
        // event, which `probe` counts among the first readings.
        assert_eq!(
            relayed(None, Some(unknown.clone())),
            (false, vec![unknown.clone()])
        );
        // Notifications that stop before any arrived take the reading back.
        assert_eq!(
            relayed(Some(vec![Err(())]), Some(unknown.clone())),
            (false, vec![reading.clone(), unknown.clone()])
        );

        // One that arrived makes the stop the end of the session instead. A
        // failure queued before it (macOS repeats a failed read there) does
        // not end the watch.
        let changed = [1, 2, 0, 4];
        let news = module_event(module::State::decode(&changed), true);
        assert_eq!(
            relayed(Some(vec![Err(()), Ok(changed.to_vec())]), Some(unknown)),
            (true, vec![reading, news])
        );
    }

    #[test]
    fn level_rejects_values_zmk_cannot_send() {
        assert_eq!(level(&[87]), Some(87));
        assert_eq!(level(&[101]), None);
        assert_eq!(level(&[]), None);
        assert_eq!(level(&[50, 0]), None);
    }
}
