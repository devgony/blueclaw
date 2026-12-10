//! BLE access to keyboards the OS is already connected to.
//!
//! Nothing here scans or pairs: the keyboard is a HID device the OS owns, and
//! this only reads the GATT services next to it.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bluest::btuuid::characteristics::BATTERY_LEVEL;
use bluest::btuuid::descriptors::CHARACTERISTIC_USER_DESCRIPTION;
use bluest::btuuid::services::BATTERY;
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
    /// A half's battery percentage as ZMK reports it.
    Level { id: String, source: Source, raw: u8 },
    /// From the firmware module. `None` for a format this build does not
    /// know.
    Module { id: String, state: Option<module::State> },
    /// From the firmware module: the profile this host is bonded on.
    HostProfile { id: String, profile: Option<u8> },
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Battery {
    source: Source,
    characteristic: Characteristic,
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
/// UUID as the central's.
async fn batteries(device: &Device) -> Result<Vec<Battery>> {
    let mut found = Vec::new();
    for service in device.discover_services_with_uuid(BATTERY).await? {
        for characteristic in service.discover_characteristics_with_uuid(BATTERY_LEVEL).await? {
            let source = source_of(&characteristic).await?;
            found.push(Battery { source, characteristic });
        }
    }
    found.sort_by_key(|battery| battery.source);
    Ok(found)
}

/// The percentage ZMK reports, or `None` for a malformed value.
fn level(value: &[u8]) -> Option<u8> {
    match value {
        [percent] if *percent <= 100 => Some(*percent),
        _ => None,
    }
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

/// Sends `decode` of every notification of `characteristic` to `events` until
/// the keyboard stops notifying.
fn forward(
    tasks: &mut JoinSet<()>,
    characteristic: Characteristic,
    events: mpsc::UnboundedSender<Event>,
    decode: impl Fn(&[u8]) -> Option<Event> + Send + 'static,
) {
    tasks.spawn(async move {
        let Ok(mut updates) = characteristic.notify().await else {
            return;
        };
        while let Some(Ok(value)) = updates.next().await {
            if let Some(event) = decode(&value)
                && events.send(event).is_err()
            {
                return;
            }
        }
    });
}

/// Reports the firmware module's state now and as it changes, if the
/// keyboard has the module.
async fn follow_module(
    device: &Device,
    id: &str,
    sink: &Sink,
    tasks: &mut JoinSet<()>,
    events: &mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let (state, host_profile) = module_characteristics(device).await?;
    if let Some(characteristic) = host_profile {
        let profile = module::host_profile(&characteristic.read().await?);
        sink(Event::HostProfile { id: id.to_owned(), profile });
    }
    if let Some(characteristic) = state {
        let event = {
            let id = id.to_owned();
            move |value: &[u8]| Some(Event::Module { id: id.clone(), state: module::State::decode(value) })
        };
        if let Some(event) = event(&characteristic.read().await?) {
            sink(event);
        }
        forward(tasks, characteristic, events.clone(), event);
    }
    Ok(())
}

/// Reports one keyboard's state until it disconnects.
async fn follow(adapter: &Adapter, device: &Device, sink: &Sink) -> Result<()> {
    adapter.connect_device(device).await?;
    let id = device.id().to_string();
    let name = device.name_async().await.unwrap_or_default();
    sink(Event::Connected { id: id.clone(), name });

    let (events, mut updates) = mpsc::unbounded_channel();
    let mut tasks = JoinSet::new();

    for Battery { source, characteristic } in batteries(device).await? {
        let event = {
            let id = id.clone();
            move |value: &[u8]| level(value).map(|raw| Event::Level { id: id.clone(), source, raw })
        };
        if let Some(event) = event(&characteristic.read().await?) {
            sink(event);
        }
        forward(&mut tasks, characteristic, events.clone(), event);
    }

    // The module is an extra: a keyboard whose module cannot be read still
    // shows its batteries.
    if let Err(error) = follow_module(device, &id, sink, &mut tasks, &events).await {
        eprintln!("blueclaw: {id}: cannot read the firmware module: {error}");
    }
    drop(events);

    let mut connection = adapter.device_connection_events(device).await?;
    loop {
        tokio::select! {
            update = updates.recv() => match update {
                Some(event) => sink(event),
                // Every subscription ended: the keyboard is gone.
                None => return Ok(()),
            },
            Some(ConnectionEvent::Disconnected) = connection.next() => return Ok(()),
        }
    }
}

/// Follows every connected keyboard until the adapter fails.
async fn monitor(sink: &Sink) -> Result<()> {
    let adapter = Adapter::default().await?;
    if !adapter.is_available().await? {
        // The adapter does not tell a radio that is off from an app without permission.
        sink(Event::Unavailable { reason: "Bluetooth is off or not allowed for blueclaw".into() });
        adapter.wait_available().await?;
    }
    sink(Event::Available);

    let (done, mut finished) = mpsc::unbounded_channel();
    let mut followed = HashSet::new();
    let mut poll = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                for device in adapter.connected_devices_with_services(&[BATTERY]).await? {
                    let id = device.id();
                    if !followed.insert(id.clone()) {
                        continue;
                    }
                    let (adapter, sink, done) = (adapter.clone(), sink.clone(), done.clone());
                    tokio::spawn(async move {
                        if let Err(error) = follow(&adapter, &device, &sink).await {
                            eprintln!("blueclaw: {id}: {error}");
                        }
                        sink(Event::Disconnected { id: id.to_string() });
                        let _ = done.send(id);
                    });
                }
            }
            Some(id) = finished.recv() => {
                followed.remove(&id);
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

/// Prints what the connected keyboards expose, then their notifications for
/// `watch`: the same reads the tray app does, for bug reports.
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
        for Battery { source, characteristic } in batteries(device).await? {
            let value = characteristic.read().await?;
            println!("  {source}: {:?}  (raw {value:?})", level(&value));
            let id = name.clone();
            forward(&mut tasks, characteristic, events.clone(), move |value| {
                level(value).map(|raw| Event::Level { id: id.clone(), source, raw })
            });
        }
        let (state, host_profile) = module_characteristics(device).await?;
        if let Some(characteristic) = host_profile {
            println!("  module host profile: {:?}", module::host_profile(&characteristic.read().await?));
        }
        if let Some(characteristic) = state {
            println!("  module state: {:?}", module::State::decode(&characteristic.read().await?));
            let id = name.clone();
            forward(&mut tasks, characteristic, events.clone(), move |value| {
                Some(Event::Module { id: id.clone(), state: module::State::decode(value) })
            });
        }
    }
    drop(events);

    println!("watching notifications for {}s", watch.as_secs());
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
    fn level_rejects_values_zmk_cannot_send() {
        assert_eq!(level(&[87]), Some(87));
        assert_eq!(level(&[101]), None);
        assert_eq!(level(&[]), None);
        assert_eq!(level(&[50, 0]), None);
    }
}
