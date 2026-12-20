//! Трей: значки программ по StatusNotifierItem (KDE, libappindicator —
//! Telegram, Steam, Discord, nm-applet и прочие). Панель сама становится
//! «сторожем» (`org.kde.StatusNotifierWatcher`), у которого программы
//! регистрируют значки; если сторож уже есть — только читает у него.
//!
//! Вся работа с шиной — в своём потоке: панели он присылает готовый список
//! значков ([`Items`]) и разобранное меню ([`MenuReady`]), от панели
//! получает просьбы ([`Ask`]): щелчок, колесо, открыть меню, пункт меню.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender as StdSender, channel},
    },
};

use mercurius::shell::Sender;
use tracing::{debug, info, warn};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator},
    message::Type,
    zvariant::{OwnedValue, Value},
};

use super::menu::Entry;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

/// Значок программы, как его прислала программа.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// «шина/путь» — по нему панель просит что-то сделать.
    pub key: String,
    pub title: String,
    /// Passive (можно не показывать), Active, NeedsAttention.
    pub status: String,
    pub icon_name: String,
    /// Своя папка значков программы.
    pub theme_path: String,
    /// Картинка, если имени нет: ширина, высота, RGBA (умножено на
    /// прозрачность) — самая подходящая к `size`.
    pub pixmap: Option<(u32, u32, Vec<u8>)>,
    pub menu: Option<String>,
    /// Щелчок — показать меню, а не «открыть программу».
    pub item_is_menu: bool,
}

/// Панели: значки сейчас.
pub struct Items(pub Vec<Item>);

/// Панели: меню значка `key`, можно показывать.
pub struct MenuReady {
    pub key: String,
    pub entries: Vec<Entry>,
}

/// От панели.
#[derive(Debug)]
pub enum Ask {
    /// Левая кнопка: x, y на экране.
    Activate(String, i32, i32),
    /// Средняя кнопка.
    Secondary(String, i32, i32),
    /// Правая кнопка: меню — прислать [`MenuReady`]; меню нет — пусть
    /// программа покажет своё.
    Context(String, i32, i32),
    Scroll(String, i32),
    /// Пункт меню выбран.
    Clicked(String, i32),
}

/// Внутри потока: кроме просьб панели — новости с шины.
enum Event {
    Ask(Ask),
    /// Программа зарегистрировала значок: шина отправителя и что прислала.
    Registered(String, String),
    /// Значок прислал сигнал (NewIcon…): от кого.
    Changed(String),
    /// Имя ушло с шины.
    Gone(String),
}

/// Сторож — если панель сама им стала.
struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
    events: StdSender<Event>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let _ = self.events.send(Event::Registered(sender, service));
    }

    fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().map(|i| i.clone()).unwrap_or_default()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

/// Запустить поток трея. `size` — размер значка на панели, точки: из
/// картинок программы берётся ближайшая.
pub fn start(sender: Sender, size: u32) -> StdSender<Ask> {
    let (asks, from_bar) = channel::<Ask>();
    let (events, rx) = channel::<Event>();
    // Просьбы панели — в общую очередь потока.
    let forward = events.clone();
    std::thread::Builder::new()
        .name("tray-asks".into())
        .spawn(move || {
            for ask in from_bar {
                if forward.send(Event::Ask(ask)).is_err() {
                    return;
                }
            }
        })
        .ok();
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            if let Err(e) = run(sender, events, rx, size) {
                warn!("трей: {e:#}");
            }
        })
        .ok();
    asks
}

fn run(bar: Sender, events: StdSender<Event>, rx: Receiver<Event>, size: u32) -> zbus::Result<()> {
    let registered = Arc::new(Mutex::new(Vec::new()));
    let watcher = Watcher {
        items: registered.clone(),
        events: events.clone(),
    };
    let (conn, own) = match zbus::blocking::connection::Builder::session()?
        .name(WATCHER)?
        .serve_at(WATCHER_PATH, watcher)?
        .build()
    {
        Ok(conn) => {
            info!("трей: сторож значков — панель");
            (conn, true)
        }
        Err(e) => {
            info!("трей: сторож уже есть ({e}), читаю у него");
            (Connection::session()?, false)
        }
    };
    let mut tray = Tray {
        conn: conn.clone(),
        own,
        registered,
        items: Vec::new(),
        size,
        bar,
    };
    listen(&conn, events.clone(), own)?;
    if own {
        tray.signal("StatusNotifierHostRegistered", &());
    } else {
        tray.adopt_existing();
    }
    for event in rx {
        match event {
            Event::Registered(sender, service) => tray.register(&sender, &service),
            Event::Changed(sender) => tray.refresh_from(&sender),
            Event::Gone(name) => tray.gone(&name),
            Event::Ask(ask) => tray.ask(ask),
        }
    }
    Ok(())
}

/// Сигналы с шины — в очередь потока: от значков, о новых и ушедших
/// именах, от чужого сторожа.
fn listen(conn: &Connection, events: StdSender<Event>, own: bool) -> zbus::Result<()> {
    let item_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(ITEM)?
        .build();
    let owner_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .build();
    let mut rules = vec![item_rule, owner_rule];
    if !own {
        rules.push(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .interface(WATCHER)?
                .build(),
        );
    }
    for rule in rules {
        let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
        let events = events.clone();
        std::thread::Builder::new()
            .name("tray-signals".into())
            .spawn(move || {
                for msg in iter.flatten() {
                    let header = msg.header();
                    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                    let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
                    let event = match member.as_str() {
                        "NameOwnerChanged" => {
                            let Ok((name, _old, new)) =
                                msg.body().deserialize::<(String, String, String)>()
                            else {
                                continue;
                            };
                            if !new.is_empty() {
                                continue;
                            }
                            Event::Gone(name)
                        }
                        "StatusNotifierItemRegistered" => {
                            let Ok(service) = msg.body().deserialize::<String>() else {
                                continue;
                            };
                            // У чужого сторожа — «шина/путь» или просто шина.
                            match service.split_once('/') {
                                Some((bus, path)) => {
                                    Event::Registered(bus.into(), format!("/{path}"))
                                }
                                None => Event::Registered(service.clone(), service),
                            }
                        }
                        "StatusNotifierItemUnregistered" => {
                            let Ok(service) = msg.body().deserialize::<String>() else {
                                continue;
                            };
                            let bus = service.split('/').next().unwrap_or("").to_string();
                            Event::Gone(bus)
                        }
                        m if m.starts_with("New") => Event::Changed(sender),
                        _ => continue,
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                }
            })
            .ok();
    }
    Ok(())
}

struct Tray {
    conn: Connection,
    own: bool,
    /// Что сторож отдаёт другим: «шина/путь».
    registered: Arc<Mutex<Vec<String>>>,
    /// Значки и чья уникальная шина за каждым (сигналы приходят от неё).
    items: Vec<(Item, String)>,
    size: u32,
    bar: Sender,
}

impl Tray {
    fn signal(&self, name: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
        if !self.own {
            return;
        }
        if let Err(e) = self
            .conn
            .emit_signal(None::<&str>, WATCHER_PATH, WATCHER, name, body)
        {
            debug!("трей: сигнал {name}: {e}");
        }
    }

    fn push(&self) {
        let items = self.items.iter().map(|(i, _)| i.clone()).collect();
        let _ = self.bar.send(Box::new(Items(items)));
        if let Ok(mut registered) = self.registered.lock() {
            *registered = self.items.iter().map(|(i, _)| i.key.clone()).collect();
        }
    }

    /// Значки, что уже были у чужого сторожа.
    fn adopt_existing(&mut self) {
        let reply = self.conn.call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(WATCHER, "RegisteredStatusNotifierItems"),
        );
        let Ok(reply) = reply else { return };
        let Ok(value) = reply.body().deserialize::<OwnedValue>() else {
            return;
        };
        let list: Vec<String> = match &*value {
            Value::Array(a) => a
                .inner()
                .iter()
                .filter_map(|v| match v {
                    Value::Str(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let _ = self.conn.call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(WATCHER),
            "RegisterStatusNotifierHost",
            &(format!("org.kde.StatusNotifierHost-{}", std::process::id()),),
        );
        for service in list {
            match service.split_once('/') {
                Some((bus, path)) => self.register(bus, &format!("/{path}")),
                None => self.register(&service, &service),
            }
        }
    }

    /// Программа `sender` прислала `service`: имя на шине (значок по пути
    /// /StatusNotifierItem) или путь (значок на её же шине).
    fn register(&mut self, sender: &str, service: &str) {
        let (bus, path) = if service.starts_with('/') {
            (sender.to_string(), service.to_string())
        } else {
            (service.to_string(), "/StatusNotifierItem".to_string())
        };
        let key = format!("{bus}{path}");
        let owner = self.owner(&bus).unwrap_or_else(|| bus.clone());
        match self.fetch(&key, &bus, &path) {
            Some(item) => {
                debug!(key, "трей: значок");
                self.items.retain(|(i, _)| i.key != key);
                self.items.push((item, owner));
                self.push();
                self.signal("StatusNotifierItemRegistered", &(key,));
            }
            None => debug!(key, "трей: значок не прочитать"),
        }
    }

    fn owner(&self, bus: &str) -> Option<String> {
        if bus.starts_with(':') {
            return Some(bus.into());
        }
        self.conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &(bus,),
            )
            .ok()?
            .body()
            .deserialize::<String>()
            .ok()
    }

    fn refresh_from(&mut self, sender: &str) {
        let mut changed = false;
        for i in 0..self.items.len() {
            if self.items[i].1 != sender {
                continue;
            }
            let key = self.items[i].0.key.clone();
            let (bus, path) = split_key(&key);
            if let Some(item) = self.fetch(&key, bus, path)
                && item != self.items[i].0
            {
                self.items[i].0 = item;
                changed = true;
            }
        }
        if changed {
            self.push();
        }
    }

    fn gone(&mut self, name: &str) {
        let before = self.items.len();
        let gone: Vec<String> = self
            .items
            .iter()
            .filter(|(i, owner)| owner == name || split_key(&i.key).0 == name)
            .map(|(i, _)| i.key.clone())
            .collect();
        self.items
            .retain(|(i, owner)| owner != name && split_key(&i.key).0 != name);
        if self.items.len() != before {
            self.push();
            for key in gone {
                self.signal("StatusNotifierItemUnregistered", &(key,));
            }
        }
    }

    /// Свойства значка — разом.
    fn fetch(&self, key: &str, bus: &str, path: &str) -> Option<Item> {
        let reply = self
            .conn
            .call_method(
                Some(bus),
                path,
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &(ITEM,),
            )
            .ok()?;
        let props: HashMap<String, OwnedValue> = reply.body().deserialize().ok()?;
        let text = |name: &str| -> String {
            match props.get(name).map(|v| &**v) {
                Some(Value::Str(s)) => s.to_string(),
                _ => String::new(),
            }
        };
        let status = text("Status");
        let attention = status == "NeedsAttention";
        let icon_name = if attention && !text("AttentionIconName").is_empty() {
            text("AttentionIconName")
        } else {
            text("IconName")
        };
        let pixmap = props
            .get(if attention {
                "AttentionIconPixmap"
            } else {
                "IconPixmap"
            })
            .or_else(|| props.get("IconPixmap"))
            .and_then(|v| best_pixmap(v, self.size));
        let menu = match props.get("Menu").map(|v| &**v) {
            Some(Value::ObjectPath(p)) if p.as_str() != "/" => Some(p.to_string()),
            _ => None,
        };
        let item_is_menu = matches!(
            props.get("ItemIsMenu").map(|v| &**v),
            Some(Value::Bool(true))
        );
        let title = match text("Title") {
            t if t.is_empty() => text("Id"),
            t => t,
        };
        Some(Item {
            key: key.into(),
            title,
            status,
            icon_name,
            theme_path: text("IconThemePath"),
            pixmap,
            menu,
            item_is_menu,
        })
    }

    fn call(
        &self,
        key: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> bool {
        let (bus, path) = split_key(key);
        match self
            .conn
            .call_method(Some(bus), path, Some(ITEM), method, body)
        {
            Ok(_) => true,
            Err(e) => {
                debug!("трей: {method} у {key}: {e}");
                false
            }
        }
    }

    fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().map(|(i, _)| i).find(|i| i.key == key)
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Activate(key, x, y) => {
                let menu_first = self
                    .item(&key)
                    .is_some_and(|i| i.item_is_menu && i.menu.is_some());
                if menu_first || !self.call(&key, "Activate", &(x, y)) {
                    self.open_menu(&key, x, y);
                }
            }
            Ask::Secondary(key, x, y) => {
                self.call(&key, "SecondaryActivate", &(x, y));
            }
            Ask::Context(key, x, y) => self.open_menu(&key, x, y),
            Ask::Scroll(key, delta) => {
                self.call(&key, "Scroll", &(delta, "vertical"));
            }
            Ask::Clicked(key, id) => {
                let Some(menu) = self.item(&key).and_then(|i| i.menu.clone()) else {
                    return;
                };
                let (bus, _) = split_key(&key);
                let time = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as u32);
                let data = Value::from(0i32);
                if let Err(e) = self.conn.call_method(
                    Some(bus),
                    menu.as_str(),
                    Some(MENU),
                    "Event",
                    &(id, "clicked", data, time),
                ) {
                    debug!("трей: пункт {id} у {key}: {e}");
                }
            }
        }
    }

    /// Меню значка — своё (dbusmenu), а нет его — пусть программа покажет.
    fn open_menu(&mut self, key: &str, x: i32, y: i32) {
        let Some(menu) = self.item(key).and_then(|i| i.menu.clone()) else {
            self.call(key, "ContextMenu", &(x, y));
            return;
        };
        let mut lazy = Vec::new();
        let mut entries = self.layout(key, &menu, 0, &mut lazy);
        // Подменю, которые программа заполняет только перед показом
        // (children-display = submenu, а детей нет): спросить их заранее,
        // на пару уровней вглубь.
        for _ in 0..3 {
            if lazy.is_empty() {
                break;
            }
            for id in std::mem::take(&mut lazy) {
                let children = self.layout(key, &menu, id, &mut lazy);
                if let Some(e) = find_mut(&mut entries, id) {
                    e.children = children;
                }
            }
        }
        if entries.is_empty() {
            self.call(key, "ContextMenu", &(x, y));
            return;
        }
        let _ = self.bar.send(Box::new(MenuReady {
            key: key.into(),
            entries,
        }));
    }

    /// Пункты под пунктом `parent` меню (0 — корень, само меню) — со всеми
    /// уровнями, какие программа отдаёт сразу. Перед этим — AboutToShow:
    /// программа обновляет пункты. Пустые подменю, которые она заполнит
    /// только перед показом, — в `lazy`.
    fn layout(&self, key: &str, menu: &str, parent: i32, lazy: &mut Vec<i32>) -> Vec<Entry> {
        let (bus, _) = split_key(key);
        let _ = self
            .conn
            .call_method(Some(bus), menu, Some(MENU), "AboutToShow", &(parent,));
        let reply = self.conn.call_method(
            Some(bus),
            menu,
            Some(MENU),
            "GetLayout",
            &(parent, -1i32, Vec::<String>::new()),
        );
        // (u(ia{sv}av)): сам `parent` не пункт, нужны его дети.
        let parsed = reply.and_then(|r| {
            r.body()
                .deserialize::<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))>()
        });
        match parsed {
            Ok((_, (_, _, children))) => children.iter().filter_map(|c| entry(c, lazy)).collect(),
            Err(e) => {
                debug!("трей: меню {key} ({parent}): {e}");
                Vec::new()
            }
        }
    }
}

/// Пункт `id` где угодно в дереве.
fn find_mut(entries: &mut [Entry], id: i32) -> Option<&mut Entry> {
    for e in entries {
        if e.id == id {
            return Some(e);
        }
        if let Some(found) = find_mut(&mut e.children, id) {
            return Some(found);
        }
    }
    None
}

/// «:1.42/org/ayatana/NotificationItem/x» → шина и путь.
fn split_key(key: &str) -> (&str, &str) {
    match key.find('/') {
        Some(i) => (&key[..i], &key[i..]),
        None => (key, "/StatusNotifierItem"),
    }
}

/// Пункт меню из (ia{sv}av), с детьми. Подменю без детей, которое
/// программа заполнит перед показом, — его id в `lazy`.
fn entry(value: &Value, lazy: &mut Vec<i32>) -> Option<Entry> {
    let s = match value {
        Value::Value(inner) => return entry(inner, lazy),
        Value::Structure(s) => s,
        _ => return None,
    };
    let fields = s.fields();
    let id = match fields.first()? {
        Value::I32(id) => *id,
        _ => return None,
    };
    let mut label = String::new();
    let (mut enabled, mut visible, mut separator) = (true, true, false);
    let (mut toggle_type, mut toggle_state) = (String::new(), -1);
    let mut submenu = false;
    if let Some(Value::Dict(props)) = fields.get(1) {
        for (k, v) in props.iter() {
            let (Value::Str(k), v) = (k, v) else { continue };
            let v = match v {
                Value::Value(inner) => &**inner,
                v => v,
            };
            match (k.as_str(), v) {
                ("label", Value::Str(s)) => label = mnemonic(s),
                ("enabled", Value::Bool(b)) => enabled = *b,
                ("visible", Value::Bool(b)) => visible = *b,
                ("type", Value::Str(s)) => separator = s.as_str() == "separator",
                ("toggle-type", Value::Str(s)) => toggle_type = s.to_string(),
                ("toggle-state", Value::I32(n)) => toggle_state = *n,
                ("children-display", Value::Str(s)) => submenu = s.as_str() == "submenu",
                _ => {}
            }
        }
    }
    if !visible {
        return None;
    }
    let children: Vec<Entry> = match fields.get(2) {
        Some(Value::Array(a)) => a.inner().iter().filter_map(|c| entry(c, lazy)).collect(),
        _ => Vec::new(),
    };
    if submenu && children.is_empty() {
        lazy.push(id);
    }
    Some(Entry {
        id,
        label,
        enabled,
        separator,
        toggle: (!toggle_type.is_empty()).then_some(toggle_state == 1),
        children,
    })
}

/// «_Открыть» → «Открыть», «__» → «_».
fn mnemonic(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Из a(iiay) — картинка ближе всего к `size` (лучше больше, чем меньше):
/// ARGB в сетевом порядке → RGBA, умноженный на прозрачность.
fn best_pixmap(value: &Value, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    let value = match value {
        Value::Value(inner) => &**inner,
        v => v,
    };
    let Value::Array(list) = value else {
        return None;
    };
    let mut best: Option<(u32, u32, &[Value])> = None;
    for v in list.inner() {
        let Value::Structure(s) = v else { continue };
        let f = s.fields();
        let (Some(Value::I32(w)), Some(Value::I32(h)), Some(Value::Array(data))) =
            (f.first(), f.get(1), f.get(2))
        else {
            continue;
        };
        let (w, h) = (*w as u32, *h as u32);
        if w == 0 || h == 0 || data.inner().len() != (w * h * 4) as usize {
            continue;
        }
        let fit = |s: u32| if s >= size { s - size } else { (size - s) * 3 };
        if best.is_none_or(|(bw, _, _)| fit(w) < fit(bw)) {
            best = Some((w, h, data.inner()));
        }
    }
    let (w, h, data) = best?;
    let bytes: Vec<u8> = data
        .iter()
        .map(|v| match v {
            Value::U8(b) => *b,
            _ => 0,
        })
        .collect();
    Some((w, h, argb_to_rgba(&bytes)))
}

fn argb_to_rgba(argb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(argb.len());
    for px in argb.chunks_exact(4) {
        let (a, r, g, b) = (px[0], px[1], px[2], px[3]);
        let pre = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        out.extend_from_slice(&[pre(r), pre(g), pre(b), a]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_split_into_bus_and_path() {
        assert_eq!(
            split_key(":1.42/org/ayatana/NotificationItem/x"),
            (":1.42", "/org/ayatana/NotificationItem/x")
        );
        assert_eq!(
            split_key("org.kde.StatusNotifierItem-1-1/StatusNotifierItem"),
            ("org.kde.StatusNotifierItem-1-1", "/StatusNotifierItem")
        );
    }

    /// Пункт dbusmenu (ia{sv}av), как его присылает программа.
    fn node(
        id: i32,
        props: &[(&str, Value<'static>)],
        children: Vec<Value<'static>>,
    ) -> Value<'static> {
        let props: HashMap<String, Value> = props
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        let children: Vec<Value> = children
            .into_iter()
            .map(|c| Value::Value(Box::new(c)))
            .collect();
        Value::from((id, props, zbus::zvariant::Array::from(children)))
    }

    #[test]
    fn menu_tree_keeps_submenus_and_finds_lazy_ones() {
        let open = node(1, &[("label", Value::from("_Открыть"))], Vec::new());
        let hidden = node(2, &[("visible", Value::from(false))], Vec::new());
        let more = node(
            3,
            &[
                ("label", Value::from("Ещё")),
                ("children-display", Value::from("submenu")),
            ],
            vec![node(
                4,
                &[
                    ("toggle-type", Value::from("checkmark")),
                    ("toggle-state", Value::from(1i32)),
                ],
                Vec::new(),
            )],
        );
        // Подменю, которое программа заполнит перед показом.
        let lazy_one = node(
            5,
            &[
                ("label", Value::from("Недавние")),
                ("children-display", Value::from("submenu")),
            ],
            Vec::new(),
        );
        let mut lazy = Vec::new();
        let entries: Vec<Entry> = [open, hidden, more, lazy_one]
            .iter()
            .filter_map(|v| entry(v, &mut lazy))
            .collect();
        let ids: Vec<i32> = entries.iter().map(|e| e.id).collect();
        assert_eq!(ids, [1, 3, 5], "невидимый пропущен");
        assert_eq!(entries[0].label, "Открыть");
        assert_eq!(entries[1].children.len(), 1);
        assert_eq!(entries[1].children[0].toggle, Some(true));
        assert_eq!(lazy, [5]);
        // Детей подставляют по id, где бы пункт ни был.
        let mut entries = entries;
        find_mut(&mut entries, 4).unwrap().label = "Вид".into();
        assert_eq!(entries[1].children[0].label, "Вид");
        assert!(find_mut(&mut entries, 42).is_none());
    }

    #[test]
    fn labels_and_pixels() {
        assert_eq!(mnemonic("_Открыть"), "Открыть");
        assert_eq!(mnemonic("a__b"), "a_b");
        // Полупрозрачный красный: ARGB → RGBA, умноженный.
        assert_eq!(argb_to_rgba(&[128, 255, 0, 0]), vec![128, 0, 0, 128]);
    }
}
