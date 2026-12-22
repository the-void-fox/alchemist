//! Плеер: что играет в программах с MPRIS (`org.mpris.MediaPlayer2.*`) —
//! Firefox, mpv, Spotify, Lollypop и прочие. Общий у панели и экрана
//! блокировки.
//!
//! Вся работа с шиной — в своём потоке и без опроса: список плееров берётся
//! один раз при старте, дальше — сигналы `NameOwnerChanged` (плеер пришёл,
//! ушёл), `PropertiesChanged` (песня, пауза) и `Seeked` (перемотали).
//! Программе поток присылает готовое [`Playing`] (что показать и из каких
//! плееров выбрать), от неё получает просьбы [`Ask`].

use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, Sender as StdSender, channel},
    time::{Duration, Instant},
};

use mercurius::shell::Sender;
use tracing::{debug, warn};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator},
    message::Type,
    zvariant::OwnedValue,
};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";

/// Панели: что показывать и из каких плееров выбирать.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Playing {
    /// Показанный плеер; `None` — плееров нет.
    pub now: Option<Now>,
    /// Все плееры — для меню выбора.
    pub players: Vec<Choice>,
}

/// Плеер в меню выбора.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// Имя на шине: по нему просят показать этот плеер ([`Ask::Pick`]).
    pub name: String,
    /// Как назвать: `Identity` плеера («Firefox», «mpv»).
    pub label: String,
    pub now: Now,
    /// Он сейчас на панели.
    pub shown: bool,
}

/// Выбранный плеер, как он сейчас.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Now {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Длина песни (`mpris:length`), если плеер её знает.
    #[cfg_attr(not(feature = "lock-media"), allow(dead_code))]
    pub length: Option<Duration>,
    /// Где была песня и когда это спросили: дальше, пока играет, время
    /// идёт само — плееры не сообщают о каждой секунде.
    #[cfg_attr(not(feature = "lock-media"), allow(dead_code))]
    pub position: Option<(Duration, Instant)>,
}

/// От панели.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    PlayPause,
    Next,
    Previous,
    /// Показывать этот плеер (имя на шине), пока другой не начнёт играть.
    #[cfg_attr(not(feature = "bar-media"), allow(dead_code))]
    Pick(String),
}

/// Внутри потока.
enum Event {
    Ask(Ask),
    /// Имя на шине появилось или ушло: имя, новый владелец (пусто — ушло).
    Name(String, String),
    /// Плеер с этой уникальной шиной прислал сигнал свойств.
    Changed(String),
}

/// Плеер, как его знает поток.
#[derive(Clone, Debug, PartialEq, Default)]
struct Player {
    /// Имя на шине, `org.mpris.MediaPlayer2.mpv`.
    name: String,
    /// Уникальная шина: сигналы приходят от неё.
    owner: String,
    /// Как назвать в меню.
    label: String,
    now: Now,
    /// Когда начал играть или был выбран: больше — свежее. 0 — не играл.
    stamp: u64,
}

/// Какой плеер показывать: выбранный рукой (`pinned`), иначе тот, что
/// играет; играют несколько или никто — начавший играть последним.
/// Одинаково свежие — первый в списке.
fn pick(players: &[Player], pinned: Option<&str>) -> Option<usize> {
    if let Some(i) = pinned.and_then(|n| players.iter().position(|p| p.name == n)) {
        return Some(i);
    }
    let key = |p: &Player| (p.now.playing, p.stamp);
    let mut best: Option<usize> = None;
    for (i, p) in players.iter().enumerate() {
        if best.is_none_or(|b| key(p) > key(&players[b])) {
            best = Some(i);
        }
    }
    best
}

/// Имя плеера, если он сам не назвался: `org.mpris.MediaPlayer2.firefox.instance_1_2`
/// → «firefox».
fn short_name(bus: &str) -> String {
    let rest = bus.strip_prefix(PREFIX).unwrap_or(bus);
    rest.split('.').next().unwrap_or(rest).to_string()
}

/// Микросекунды MPRIS (`mpris:length`, `Position`) — во время. Плееры шлют
/// их то `x`, то `t`; отрицательное — не знает.
fn micros(value: &OwnedValue) -> Option<Duration> {
    let us = i64::try_from(value.try_clone().ok()?).ok().or_else(|| {
        u64::try_from(value.try_clone().ok()?)
            .ok()
            .and_then(|v| i64::try_from(v).ok())
    })?;
    u64::try_from(us).ok().map(Duration::from_micros)
}

/// Название и исполнитель из свойства `Metadata`.
fn parse_metadata(meta: &HashMap<String, OwnedValue>) -> (String, String) {
    let title = meta
        .get("xesam:title")
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_default();
    // Исполнители — массив строк; кто-то шлёт одну строку.
    let artist = meta
        .get("xesam:artist")
        .and_then(|v| {
            let v = v.try_clone().ok()?;
            Vec::<String>::try_from(v.try_clone().ok()?)
                .ok()
                .map(|a| a.join(", "))
                .or_else(|| String::try_from(v).ok())
        })
        .unwrap_or_default();
    (title, artist)
}

/// Запустить поток плееров.
pub fn start(sender: Sender) -> StdSender<Ask> {
    let (asks, from_bar) = channel::<Ask>();
    let (events, rx) = channel::<Event>();
    let forward = events.clone();
    std::thread::Builder::new()
        .name("media-asks".into())
        .spawn(move || {
            for ask in from_bar {
                if forward.send(Event::Ask(ask)).is_err() {
                    return;
                }
            }
        })
        .ok();
    std::thread::Builder::new()
        .name("media".into())
        .spawn(move || {
            let push = move |playing: Playing| {
                let _ = sender.send(Box::new(playing));
            };
            if let Err(e) = run(push, events, rx) {
                warn!("плеер: {e:#}");
            }
        })
        .ok();
    asks
}

fn run(push: impl Fn(Playing), events: StdSender<Event>, rx: Receiver<Event>) -> zbus::Result<()> {
    let conn = Connection::session()?;
    listen(&conn, events)?;
    let mut media = Media {
        conn,
        players: Vec::new(),
        counter: 0,
        pinned: None,
        shown: None,
    };
    for name in media.list_names() {
        media.add(&name);
    }
    media.report(&push);
    for event in rx {
        match event {
            Event::Name(name, owner) => {
                if owner.is_empty() {
                    media.players.retain(|p| p.name != name);
                    if media.pinned.as_deref() == Some(name.as_str()) {
                        media.pinned = None;
                    }
                } else {
                    media.add(&name);
                }
            }
            Event::Changed(owner) => media.refresh(&owner),
            Event::Ask(ask) => media.ask(ask),
        }
        media.report(&push);
    }
    Ok(())
}

/// Сигналы с шины — в очередь потока.
fn listen(conn: &Connection, events: StdSender<Event>) -> zbus::Result<()> {
    let owner_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(DBUS)?
        .interface(DBUS)?
        .member("NameOwnerChanged")?
        .build();
    let props_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PROPS)?
        .member("PropertiesChanged")?
        .path(PATH)?
        .build();
    // Перемотали: место в песне — новое.
    let seek_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PLAYER)?
        .member("Seeked")?
        .path(PATH)?
        .build();
    for rule in [owner_rule, props_rule, seek_rule] {
        let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
        let events = events.clone();
        std::thread::Builder::new()
            .name("media-signals".into())
            .spawn(move || {
                for msg in iter.flatten() {
                    let header = msg.header();
                    let event = if header.member().is_some_and(|m| m == "NameOwnerChanged") {
                        let Ok((name, _old, new)) =
                            msg.body().deserialize::<(String, String, String)>()
                        else {
                            continue;
                        };
                        if !name.starts_with(PREFIX) {
                            continue;
                        }
                        Event::Name(name, new)
                    } else {
                        let Some(sender) = header.sender() else {
                            continue;
                        };
                        Event::Changed(sender.to_string())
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

struct Media {
    conn: Connection,
    players: Vec<Player>,
    /// Счётчик для `stamp`.
    counter: u64,
    /// Плеер, выбранный рукой: показывается, пока другой не начнёт играть.
    pinned: Option<String>,
    /// Что отправили панели в прошлый раз.
    shown: Option<Playing>,
}

impl Media {
    fn list_names(&self) -> Vec<String> {
        self.conn
            .call_method(
                Some(DBUS),
                "/org/freedesktop/DBus",
                Some(DBUS),
                "ListNames",
                &(),
            )
            .ok()
            .and_then(|r| r.body().deserialize::<Vec<String>>().ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|n| n.starts_with(PREFIX))
            .collect()
    }

    fn owner(&self, name: &str) -> Option<String> {
        self.conn
            .call_method(
                Some(DBUS),
                "/org/freedesktop/DBus",
                Some(DBUS),
                "GetNameOwner",
                &(name,),
            )
            .ok()?
            .body()
            .deserialize::<String>()
            .ok()
    }

    /// Свойства плеера по имени или уникальной шине: (название, исполнитель,
    /// играет).
    fn fetch(&self, bus: &str) -> Option<Now> {
        let reply = self
            .conn
            .call_method(Some(bus), PATH, Some(PROPS), "GetAll", &(PLAYER,))
            .ok()?;
        let props: HashMap<String, OwnedValue> = reply.body().deserialize().ok()?;
        let playing = props
            .get("PlaybackStatus")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .is_some_and(|s| s == "Playing");
        let meta = props
            .get("Metadata")
            .and_then(|v| HashMap::<String, OwnedValue>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        let (title, artist) = parse_metadata(&meta);
        let length = meta.get("mpris:length").and_then(micros);
        let position = (props.get("Position").and_then(micros)).map(|p| (p, Instant::now()));
        Some(Now {
            title,
            artist,
            playing,
            length,
            position,
        })
    }

    fn stamp(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    /// Как плеер себя называет (`Identity`): «Firefox», «mpv».
    fn identity(&self, bus: &str) -> Option<String> {
        let reply = self
            .conn
            .call_method(Some(bus), PATH, Some(PROPS), "Get", &(ROOT, "Identity"))
            .ok()?;
        let value: OwnedValue = reply.body().deserialize().ok()?;
        String::try_from(value)
            .ok()
            .filter(|s| !s.trim().is_empty())
    }

    fn add(&mut self, name: &str) {
        let (Some(owner), Some(now)) = (self.owner(name), self.fetch(name)) else {
            debug!("плеер: {name} не прочитать");
            return;
        };
        self.players.retain(|p| p.name != name);
        let stamp = if now.playing { self.stamp() } else { 0 };
        let label = self.identity(name).unwrap_or_else(|| short_name(name));
        debug!(name, label, "плеер");
        self.players.push(Player {
            name: name.into(),
            owner,
            label,
            now,
            stamp,
        });
    }

    fn refresh(&mut self, owner: &str) {
        let Some(i) = self.players.iter().position(|p| p.owner == owner) else {
            return;
        };
        let Some(now) = self.fetch(owner) else { return };
        let started = now.playing && !self.players[i].now.playing;
        if started {
            let stamp = self.stamp();
            self.players[i].stamp = stamp;
            self.pinned = None;
        }
        self.players[i].now = now;
    }

    fn ask(&mut self, ask: Ask) {
        let method = match ask {
            Ask::PlayPause => "PlayPause",
            Ask::Next => "Next",
            Ask::Previous => "Previous",
            Ask::Pick(name) => {
                if self.players.iter().any(|p| p.name == name) {
                    self.pinned = Some(name);
                }
                return;
            }
        };
        let Some(i) = pick(&self.players, self.pinned.as_deref()) else {
            return;
        };
        let name = &self.players[i].name;
        if let Err(e) = self
            .conn
            .call_method(Some(name.as_str()), PATH, Some(PLAYER), method, &())
        {
            debug!("плеер: {method} у {name}: {e}");
        }
    }

    /// Что показать и из чего выбрать.
    fn playing(&self) -> Playing {
        let shown = pick(&self.players, self.pinned.as_deref());
        Playing {
            now: shown.map(|i| self.players[i].now.clone()),
            players: (self.players.iter().enumerate())
                .map(|(i, p)| Choice {
                    name: p.name.clone(),
                    label: p.label.clone(),
                    now: p.now.clone(),
                    shown: Some(i) == shown,
                })
                .collect(),
        }
    }

    /// Панели — только если что-то поменялось.
    fn report(&mut self, push: &impl Fn(Playing)) {
        let playing = self.playing();
        if self.shown.as_ref() != Some(&playing) {
            self.shown = Some(playing.clone());
            push(playing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    fn player(name: &str, playing: bool, stamp: u64) -> Player {
        Player {
            name: name.into(),
            owner: name.into(),
            label: name.into(),
            now: Now {
                playing,
                ..Now::default()
            },
            stamp,
        }
    }

    #[test]
    fn micros_from_either_type() {
        let owned = |v: Value| OwnedValue::try_from(v).unwrap();
        assert_eq!(
            micros(&owned(Value::from(2_500_000i64))),
            Some(Duration::from_millis(2500))
        );
        assert_eq!(
            micros(&owned(Value::from(1_000_000u64))),
            Some(Duration::from_secs(1))
        );
        assert_eq!(micros(&owned(Value::from(-1i64))), None);
        assert_eq!(micros(&owned(Value::from("1"))), None);
    }

    #[test]
    fn names_without_identity() {
        assert_eq!(short_name("org.mpris.MediaPlayer2.mpv"), "mpv");
        assert_eq!(
            short_name("org.mpris.MediaPlayer2.firefox.instance_1_23"),
            "firefox"
        );
    }

    #[test]
    fn metadata_parses_artist_list_and_plain() {
        let mut meta = HashMap::new();
        let owned = |v: Value| OwnedValue::try_from(v).unwrap();
        meta.insert("xesam:title".to_string(), owned(Value::from("Песня")));
        meta.insert(
            "xesam:artist".to_string(),
            owned(Value::from(vec!["А".to_string(), "Б".to_string()])),
        );
        assert_eq!(parse_metadata(&meta), ("Песня".into(), "А, Б".into()));
        meta.insert("xesam:artist".to_string(), owned(Value::from("Один")));
        assert_eq!(parse_metadata(&meta), ("Песня".into(), "Один".into()));
        assert_eq!(
            parse_metadata(&HashMap::new()),
            (String::new(), String::new())
        );
    }

    #[test]
    fn pick_prefers_playing_then_latest() {
        assert_eq!(pick(&[], None), None);
        // Играет один из двух.
        let a = player("a", false, 0);
        let b = player("b", true, 1);
        assert_eq!(pick(&[a.clone(), b.clone()], None), Some(1));
        // Играют оба — позже начавший.
        let c = player("c", true, 2);
        assert_eq!(pick(&[c.clone(), b.clone()], None), Some(0));
        // Позже начавший встал на паузу, а другой играет — играющий.
        let c2 = player("c", false, 2);
        assert_eq!(pick(&[c2, b], None), Some(1));
        // Никто не играет — последний игравший.
        let b2 = player("b", false, 1);
        assert_eq!(pick(&[a.clone(), b2.clone()], None), Some(1));
        // Никто не играл — первый.
        assert_eq!(pick(&[a.clone(), player("z", false, 0)], None), Some(0));
        // Выбранный рукой — вне очереди; пропавший выбор не считается.
        assert_eq!(pick(&[a.clone(), c], Some("a")), Some(0));
        assert_eq!(pick(&[a, b2], Some("нет")), Some(1));
    }

    /// Поддельный плеер на сессионной шине.
    struct Fake {
        toggled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Fake {
        fn play_pause(&self) {
            self.toggled
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        #[zbus(property)]
        fn playback_status(&self) -> String {
            "Playing".into()
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, Value<'static>> {
            HashMap::from([
                ("xesam:title".to_string(), Value::from("Песня")),
                (
                    "xesam:artist".to_string(),
                    Value::from(vec!["Группа".to_string()]),
                ),
            ])
        }
    }

    /// Нужна сессионная шина, поэтому по умолчанию пропущен. Запуск:
    /// `nix develop .#alchemist -c dbus-run-session -- cargo test -p mercurius -- --ignored media`
    #[test]
    #[ignore = "нужна сессионная шина D-Bus"]
    fn finds_fake_player_and_forwards_play_pause() {
        use std::{sync::atomic::Ordering, time::Duration};
        let toggled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let name = format!("{PREFIX}mercurius_test_{}", std::process::id());
        let _service = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name(name.as_str())
            .unwrap()
            .serve_at(
                PATH,
                Fake {
                    toggled: toggled.clone(),
                },
            )
            .unwrap()
            .build()
            .unwrap();

        let (shown, shown_rx) = channel::<Playing>();
        let (events, rx) = channel::<Event>();
        let thread_events = events.clone();
        std::thread::spawn(move || {
            let _ = run(
                move |playing| {
                    let _ = shown.send(playing);
                },
                thread_events,
                rx,
            );
        });
        let playing = shown_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("поток что-то прислал");
        let found = playing.now.expect("плеер найден");
        // Свой Identity поддельный не назвал — имя из имени на шине.
        let me = (playing.players.iter())
            .find(|p| p.name == name)
            .expect("в списке выбора");
        assert!(me.shown);
        assert_eq!(me.label, format!("mercurius_test_{}", std::process::id()));
        assert_eq!(found.title, "Песня");
        assert_eq!(found.artist, "Группа");
        assert!(found.playing);

        events.send(Event::Ask(Ask::PlayPause)).unwrap();
        for _ in 0..50 {
            if toggled.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("PlayPause не дошёл до плеера");
    }
}
