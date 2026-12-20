//! Bluetooth: BlueZ по системной шине (`org.bluez`). Опроса нет: список
//! объектов читается один раз (`GetManagedObjects`), дальше — только
//! сигналы `InterfacesAdded`, `InterfacesRemoved` и `PropertiesChanged`.
//! Нет BlueZ — модуль пуст, а поток ждёт появления имени по
//! `NameOwnerChanged`.
//!
//! Вся работа с шиной — в своём потоке: панели он присылает готовое
//! состояние ([`Changed`]), от панели получает просьбы ([`Ask`]).

use std::{
    collections::{BTreeMap, HashMap},
    sync::mpsc::{Sender as StdSender, channel},
};

use mercurius::shell::Sender;
use tracing::{debug, info, warn};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::tray_view::Entry;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";

/// Какая шина: настоящая системная или сессионная (для проверки с
/// поддельным BlueZ).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    System,
    #[allow(dead_code)]
    Session,
}

impl Bus {
    fn connect(self) -> zbus::Result<Connection> {
        match self {
            Bus::System => Connection::system(),
            Bus::Session => Connection::session(),
        }
    }
}

/// Адаптер: путь на шине и включён ли.
#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    pub path: String,
    pub powered: bool,
}

/// Устройство.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub path: String,
    pub alias: String,
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    /// Заряд, проценты (`Battery1`), если устройство его сообщает.
    pub battery: Option<u8>,
}

/// Всё, что панели нужно знать о Bluetooth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub adapter: Option<Adapter>,
    pub devices: Vec<Device>,
}

/// Панели: состояние сейчас.
pub struct Changed(pub State);

/// От панели.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Подключить устройство по пути.
    Connect(String),
    Disconnect(String),
    /// Включить или выключить адаптер.
    Power(bool),
}

type Props = HashMap<String, OwnedValue>;
/// Путь объекта → интерфейс → свойства: то, что отдаёт ObjectManager.
type Objects = BTreeMap<String, HashMap<String, Props>>;

fn text(props: &Props, name: &str) -> String {
    match props.get(name).map(|v| &**v) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    }
}

fn flag(props: &Props, name: &str) -> bool {
    matches!(props.get(name).map(|v| &**v), Some(Value::Bool(true)))
}

impl State {
    /// Состояние из объектов BlueZ: первый адаптер и устройства под ним.
    fn from_objects(objects: &Objects) -> State {
        let adapter = objects.iter().find_map(|(path, ifaces)| {
            let props = ifaces.get(ADAPTER)?;
            Some(Adapter {
                path: path.clone(),
                powered: flag(props, "Powered"),
            })
        });
        let Some(adapter) = adapter else {
            return State::default();
        };
        let prefix = format!("{}/", adapter.path);
        let devices = objects
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .filter_map(|(path, ifaces)| {
                let props = ifaces.get(DEVICE)?;
                let battery = match ifaces
                    .get(BATTERY)
                    .and_then(|b| b.get("Percentage"))
                    .map(|v| &**v)
                {
                    Some(Value::U8(p)) => Some(*p),
                    _ => None,
                };
                let alias = match text(props, "Alias") {
                    a if a.is_empty() => text(props, "Name"),
                    a => a,
                };
                Some(Device {
                    path: path.clone(),
                    alias,
                    icon: text(props, "Icon"),
                    paired: flag(props, "Paired"),
                    connected: flag(props, "Connected"),
                    battery,
                })
            })
            .collect();
        State {
            adapter: Some(adapter),
            devices,
        }
    }

    /// Подключённые устройства.
    pub fn connected(&self) -> Vec<&Device> {
        self.devices.iter().filter(|d| d.connected).collect()
    }

    /// Текст ячейки на панели: `None` — адаптера нет, ячейки не видно.
    /// Иначе (включён ли, текст): пусто, если ничего не подключено; число,
    /// если подключённых несколько; имя (и заряд) единственного.
    pub fn bar_text(&self, max_alias: usize) -> Option<(bool, String)> {
        let adapter = self.adapter.as_ref()?;
        if !adapter.powered {
            return Some((false, String::new()));
        }
        let connected = self.connected();
        let text = match connected.as_slice() {
            [] => String::new(),
            [one] => {
                let alias = shorten(&one.alias, max_alias);
                match one.battery {
                    Some(p) => format!("{alias} {p}%"),
                    None => alias,
                }
            }
            many => many.len().to_string(),
        };
        Some((true, text))
    }

    /// Пункты меню сопряжённых устройств и просьбы к ним: `id` пункта —
    /// номер в списке просьб. Внизу — «выключить/включить адаптер».
    pub fn menu(&self) -> (Vec<Entry>, Vec<Ask>) {
        let mut entries = Vec::new();
        let mut asks = Vec::new();
        let Some(adapter) = &self.adapter else {
            return (entries, asks);
        };
        fn push(
            entries: &mut Vec<Entry>,
            asks: &mut Vec<Ask>,
            label: String,
            toggle: Option<bool>,
            ask: Ask,
        ) {
            entries.push(Entry {
                id: asks.len() as i32,
                label,
                enabled: true,
                separator: false,
                toggle,
                children: Vec::new(),
            });
            asks.push(ask);
        }
        if adapter.powered {
            for d in self.devices.iter().filter(|d| d.paired) {
                let label = match d.battery {
                    Some(p) => format!("{} · {p}%", d.alias),
                    None => d.alias.clone(),
                };
                let ask = if d.connected {
                    Ask::Disconnect(d.path.clone())
                } else {
                    Ask::Connect(d.path.clone())
                };
                push(&mut entries, &mut asks, label, Some(d.connected), ask);
            }
        }
        if !entries.is_empty() {
            entries.push(Entry {
                id: -1,
                label: String::new(),
                enabled: false,
                separator: true,
                toggle: None,
                children: Vec::new(),
            });
        }
        let label = if adapter.powered {
            "выключить адаптер"
        } else {
            "включить адаптер"
        };
        push(
            &mut entries,
            &mut asks,
            label.into(),
            None,
            Ask::Power(!adapter.powered),
        );
        (entries, asks)
    }
}

/// Длинное имя — с многоточием.
fn shorten(alias: &str, max: usize) -> String {
    if alias.chars().count() <= max {
        return alias.into();
    }
    let head: String = alias.chars().take(max.saturating_sub(1)).collect();
    format!("{head}…")
}

/// Внутри потока: просьбы панели и новости с шины.
enum Event {
    Ask(Ask),
    /// BlueZ появился или пропал с шины.
    Owner(bool),
    Added(String, HashMap<String, Props>),
    Removed(String, Vec<String>),
    Changed(String, String, Props, Vec<String>),
}

/// Запустить поток Bluetooth; состояние — панели.
pub fn start(sender: Sender, bus: Bus) -> StdSender<Ask> {
    run_with(
        bus,
        Box::new(move |state| {
            let _ = sender.send(Box::new(Changed(state)));
        }),
    )
}

/// То же, но состояние отдаётся функции — так его видит и проверка.
fn run_with(bus: Bus, notify: Box<dyn Fn(State) + Send>) -> StdSender<Ask> {
    let (asks, from_bar) = channel::<Ask>();
    let (events, rx) = channel::<Event>();
    let forward = events.clone();
    std::thread::Builder::new()
        .name("bluetooth-asks".into())
        .spawn(move || {
            for ask in from_bar {
                if forward.send(Event::Ask(ask)).is_err() {
                    return;
                }
            }
        })
        .ok();
    std::thread::Builder::new()
        .name("bluetooth".into())
        .spawn(move || {
            if let Err(e) = run(bus, events, rx, notify) {
                warn!("bluetooth: {e:#}");
            }
        })
        .ok();
    asks
}

fn run(
    bus: Bus,
    events: StdSender<Event>,
    rx: std::sync::mpsc::Receiver<Event>,
    notify: Box<dyn Fn(State) + Send>,
) -> zbus::Result<()> {
    let conn = bus.connect()?;
    // Сначала подписка, потом чтение: ничего не потеряется между ними.
    listen(&conn, &events)?;
    let mut objects = Objects::new();
    let mut last: Option<State> = None;
    let publish = |objects: &Objects, last: &mut Option<State>| {
        let state = State::from_objects(objects);
        if last.as_ref() != Some(&state) {
            *last = Some(state.clone());
            notify(state);
        }
    };
    if let Some(all) = managed_objects(&conn) {
        objects = all;
    }
    publish(&objects, &mut last);
    for event in rx {
        match event {
            Event::Owner(true) => {
                info!("bluetooth: BlueZ на шине");
                objects = managed_objects(&conn).unwrap_or_default();
            }
            Event::Owner(false) => {
                info!("bluetooth: BlueZ ушёл с шины");
                objects.clear();
            }
            Event::Added(path, ifaces) => {
                let entry = objects.entry(path).or_default();
                for (name, props) in ifaces {
                    entry.entry(name).or_default().extend(props);
                }
            }
            Event::Removed(path, ifaces) => {
                if let Some(entry) = objects.get_mut(&path) {
                    for name in &ifaces {
                        entry.remove(name);
                    }
                    if entry.is_empty() {
                        objects.remove(&path);
                    }
                }
            }
            Event::Changed(path, iface, changed, invalidated) => {
                if let Some(props) = objects.get_mut(&path).and_then(|i| i.get_mut(&iface)) {
                    props.extend(changed);
                    for name in invalidated {
                        props.remove(&name);
                    }
                }
            }
            Event::Ask(ask) => {
                call(&conn, ask);
                continue;
            }
        }
        publish(&objects, &mut last);
    }
    Ok(())
}

/// Просьба панели — вызовом BlueZ. Подключение бывает долгим, поэтому
/// каждый вызов — в своём потоке, чтобы не держать новости.
fn call(conn: &Connection, ask: Ask) {
    let conn = conn.clone();
    std::thread::Builder::new()
        .name("bluetooth-call".into())
        .spawn(move || {
            let result = match &ask {
                Ask::Connect(path) => {
                    conn.call_method(Some(BLUEZ), path.as_str(), Some(DEVICE), "Connect", &())
                }
                Ask::Disconnect(path) => {
                    conn.call_method(Some(BLUEZ), path.as_str(), Some(DEVICE), "Disconnect", &())
                }
                Ask::Power(on) => match adapter_path(&conn) {
                    Some(path) => conn.call_method(
                        Some(BLUEZ),
                        path.as_str(),
                        Some(PROPERTIES),
                        "Set",
                        &(ADAPTER, "Powered", Value::from(*on)),
                    ),
                    None => return,
                },
            };
            if let Err(e) = result {
                debug!("bluetooth: {ask:?}: {e}");
            }
        })
        .ok();
}

fn adapter_path(conn: &Connection) -> Option<String> {
    let all = managed_objects(conn)?;
    all.iter()
        .find(|(_, ifaces)| ifaces.contains_key(ADAPTER))
        .map(|(path, _)| path.clone())
}

/// Все объекты BlueZ разом; `None` — BlueZ нет на шине.
fn managed_objects(conn: &Connection) -> Option<Objects> {
    let reply = conn
        .call_method(Some(BLUEZ), "/", Some(OBJECTS), "GetManagedObjects", &())
        .ok()?;
    let all: HashMap<OwnedObjectPath, HashMap<String, Props>> = reply.body().deserialize().ok()?;
    Some(
        all.into_iter()
            .map(|(path, ifaces)| (path.to_string(), ifaces))
            .collect(),
    )
}

/// Сигналы с шины — в очередь потока.
fn listen(conn: &Connection, events: &StdSender<Event>) -> zbus::Result<()> {
    let owner = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, BLUEZ)?
        .build();
    let objects = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)?
        .interface(OBJECTS)?
        .build();
    let props = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .build();
    for rule in [owner, objects, props] {
        let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
        let events = events.clone();
        std::thread::Builder::new()
            .name("bluetooth-signals".into())
            .spawn(move || {
                for msg in iter.flatten() {
                    let Some(event) = signal(&msg) else { continue };
                    if events.send(event).is_err() {
                        return;
                    }
                }
            })
            .ok();
    }
    Ok(())
}

fn signal(msg: &zbus::Message) -> Option<Event> {
    let header = msg.header();
    let member = header.member()?.to_string();
    let path = header.path().map(|p| p.to_string()).unwrap_or_default();
    let body = msg.body();
    match member.as_str() {
        "NameOwnerChanged" => {
            let (_name, _old, new) = body.deserialize::<(String, String, String)>().ok()?;
            Some(Event::Owner(!new.is_empty()))
        }
        "InterfacesAdded" => {
            let (path, ifaces) = body
                .deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
                .ok()?;
            Some(Event::Added(path.to_string(), ifaces))
        }
        "InterfacesRemoved" => {
            let (path, ifaces) = body.deserialize::<(OwnedObjectPath, Vec<String>)>().ok()?;
            Some(Event::Removed(path.to_string(), ifaces))
        }
        "PropertiesChanged" => {
            let (iface, changed, invalidated) =
                body.deserialize::<(String, Props, Vec<String>)>().ok()?;
            Some(Event::Changed(path, iface, changed, invalidated))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(alias: &str, paired: bool, connected: bool, battery: Option<u8>) -> Device {
        Device {
            path: format!("/org/bluez/hci0/dev_{alias}"),
            alias: alias.into(),
            icon: "audio-headset".into(),
            paired,
            connected,
            battery,
        }
    }

    fn state(powered: bool, devices: Vec<Device>) -> State {
        State {
            adapter: Some(Adapter {
                path: "/org/bluez/hci0".into(),
                powered,
            }),
            devices,
        }
    }

    #[test]
    fn no_adapter_hides_module() {
        assert_eq!(State::default().bar_text(16), None);
        assert!(State::default().menu().0.is_empty());
    }

    #[test]
    fn off_adapter_is_faint_and_empty() {
        let s = state(false, vec![device("A", true, true, None)]);
        assert_eq!(s.bar_text(16), Some((false, String::new())));
    }

    #[test]
    fn bar_text_by_connected_count() {
        let none = state(true, vec![device("A", true, false, None)]);
        assert_eq!(none.bar_text(16), Some((true, String::new())));
        let one = state(true, vec![device("Buds", true, true, Some(80))]);
        assert_eq!(one.bar_text(16), Some((true, "Buds 80%".into())));
        let plain = state(true, vec![device("Mouse", true, true, None)]);
        assert_eq!(plain.bar_text(16), Some((true, "Mouse".into())));
        let two = state(
            true,
            vec![
                device("A", true, true, None),
                device("B", true, true, Some(10)),
            ],
        );
        assert_eq!(two.bar_text(16), Some((true, "2".into())));
        let long = state(
            true,
            vec![device("Очень длинное имя наушников", true, true, None)],
        );
        assert_eq!(long.bar_text(8), Some((true, "Очень д…".into())));
    }

    #[test]
    fn menu_lists_paired_and_power() {
        let s = state(
            true,
            vec![
                device("Buds", true, true, Some(55)),
                device("Mouse", true, false, None),
                device("Stranger", false, false, None),
            ],
        );
        let (entries, asks) = s.menu();
        let labels: Vec<_> = entries.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, ["Buds · 55%", "Mouse", "", "выключить адаптер"]);
        assert_eq!(entries[0].toggle, Some(true));
        assert_eq!(asks[0], Ask::Disconnect("/org/bluez/hci0/dev_Buds".into()));
        assert_eq!(asks[1], Ask::Connect("/org/bluez/hci0/dev_Mouse".into()));
        assert_eq!(asks[2], Ask::Power(false));
        // id пункта — номер в списке просьб.
        assert_eq!(entries[3].id, 2);
    }

    #[test]
    fn menu_of_off_adapter_only_turns_on() {
        let s = state(false, vec![device("Buds", true, false, None)]);
        let (entries, asks) = s.menu();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "включить адаптер");
        assert_eq!(asks, vec![Ask::Power(true)]);
    }
}

/// Проверка с поддельным `org.bluez` на сессионной шине.
///
/// Запуск:
/// `nix develop .#alchemist -c dbus-run-session -- cargo test -p mercurius -- --ignored bluetooth`
#[cfg(test)]
mod bus_tests {
    use std::{
        sync::{
            Arc, Mutex,
            mpsc::{Receiver, RecvTimeoutError},
        },
        time::{Duration, Instant},
    };

    use zbus::{fdo::ObjectManager, object_server::SignalEmitter};

    use super::*;

    const HCI: &str = "/org/bluez/hci0";
    const DEV: &str = "/org/bluez/hci0/dev_AA";

    struct FakeAdapter {
        powered: bool,
    }

    #[zbus::interface(name = "org.bluez.Adapter1")]
    impl FakeAdapter {
        #[zbus(property)]
        fn powered(&self) -> bool {
            self.powered
        }
        #[zbus(property)]
        fn set_powered(&mut self, on: bool) {
            self.powered = on;
        }
    }

    struct FakeDevice {
        connected: bool,
        calls: Arc<Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.bluez.Device1")]
    impl FakeDevice {
        #[zbus(property)]
        fn alias(&self) -> String {
            "Buds".into()
        }
        #[zbus(property)]
        fn icon(&self) -> String {
            "audio-headset".into()
        }
        #[zbus(property)]
        fn paired(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn connected(&self) -> bool {
            self.connected
        }
        async fn connect(&mut self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
            self.calls.lock().unwrap().push("Connect".into());
            self.connected = true;
            let _ = self.connected_changed(&emitter).await;
        }
        async fn disconnect(&mut self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
            self.calls.lock().unwrap().push("Disconnect".into());
            self.connected = false;
            let _ = self.connected_changed(&emitter).await;
        }
    }

    struct FakeBattery;

    #[zbus::interface(name = "org.bluez.Battery1")]
    impl FakeBattery {
        #[zbus(property)]
        fn percentage(&self) -> u8 {
            77
        }
    }

    fn wait(rx: &Receiver<State>, ok: impl Fn(&State) -> bool) -> State {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(s) if ok(&s) => return s,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => panic!("состояние не дождались"),
                Err(e) => panic!("{e}"),
            }
        }
    }

    #[test]
    #[ignore = "нужна сессионная шина: dbus-run-session"]
    fn fake_bluez_reaches_the_bar() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let server = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name(BLUEZ)
            .unwrap()
            .serve_at("/", ObjectManager)
            .unwrap()
            .serve_at(HCI, FakeAdapter { powered: true })
            .unwrap()
            .serve_at(
                DEV,
                FakeDevice {
                    connected: false,
                    calls: calls.clone(),
                },
            )
            .unwrap()
            .serve_at(DEV, FakeBattery)
            .unwrap()
            .build()
            .unwrap();

        let (tx, rx) = channel::<State>();
        let asks = run_with(
            Bus::Session,
            Box::new(move |s| {
                let _ = tx.send(s);
            }),
        );

        // Устройство и заряд видны сразу.
        let s = wait(&rx, |s| s.devices.len() == 1);
        assert_eq!(s.devices[0].alias, "Buds");
        assert_eq!(s.devices[0].battery, Some(77));
        assert!(!s.devices[0].connected);
        assert!(s.adapter.as_ref().is_some_and(|a| a.powered));

        // Connect доходит, а смена Connected приходит сигналом.
        asks.send(Ask::Connect(DEV.into())).unwrap();
        wait(&rx, |s| s.devices.first().is_some_and(|d| d.connected));
        assert_eq!(calls.lock().unwrap().as_slice(), ["Connect"]);

        // Смена со стороны BlueZ (отключили на самом устройстве).
        let iface = server
            .object_server()
            .interface::<_, FakeDevice>(DEV)
            .unwrap();
        iface.get_mut().connected = false;
        let emitter = iface.signal_emitter().clone();
        zbus::block_on(iface.get().connected_changed(&emitter)).unwrap();
        wait(&rx, |s| s.devices.first().is_some_and(|d| !d.connected));

        // Адаптер выключается через Properties.Set.
        asks.send(Ask::Power(false)).unwrap();
        wait(&rx, |s| s.adapter.as_ref().is_some_and(|a| !a.powered));
    }
}
