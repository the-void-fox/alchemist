//! Раздел «Звук»: громкость выходов, входов и каждой программы, где кому
//! играть, режимы звуковых карт. Всё это помнит сам WirePlumber, поэтому в
//! Соль не пишется; в Соли — только указатель громкости (`osd.toml`),
//! обычными строками.

use std::{sync::mpsc, time::Duration};

use mercurius::{
    layout::Group,
    shell::{Shell, SurfaceId},
    text::TextStyle,
    ui::Ui,
    widget::Response,
    widgets::{Button, Label, Progress, Slider, Toggle},
};

use super::{
    Section, Settings, Snapshot,
    animations::{Line, line_view, set_toggle},
    widgets::Pick,
};
use crate::audio::{
    check,
    graph::{self, Ask, Card, Device, Graph, Stream},
    listen::Listener,
};

/// Начало имён виджетов раздела: `snd:<serial>:volume`.
pub const PREFIX: &str = "snd:";
/// По этим словам раздел находит поиск.
const WORDS: &str = "звук громкость динамики колонки наушники микрофон выход вход программы";
/// Новости приходят пачками: перестроить окно раз на пачку.
const GATHER: Duration = Duration::from_millis(40);
/// Столько после своей перемены верить ей, а не PipeWire: он ещё досылает
/// прежние значения.
const OWN: Duration = Duration::from_millis(600);

/// Уровень проверяемого входа: чей и какой.
pub struct Level(u64, f64);

/// Новый граф или почему его нет.
pub struct News(Result<Graph, String>);

#[derive(Default)]
pub struct State {
    /// Слушаем, только пока раздел на экране.
    listener: Option<Listener>,
    asks: Option<mpsc::Sender<Ask>>,
    /// То, что показано.
    known: Option<Result<Graph, String>>,
    /// Пришло, пока верим своему.
    waiting: Option<Result<Graph, String>>,
    /// Когда меняли сами.
    touched: Option<Duration>,
    /// Таймер перестройки заведён.
    pending: bool,
    /// Какой вход проверяют: его уровень слушаем, только пока просят.
    checked: Option<(u64, Listener)>,
    /// Раскрытый список: имя его строки.
    open: Option<String>,
}

/// Общее у устройства и программы.
struct Knob<'a> {
    serial: u64,
    name: &'a str,
    percent: u32,
    muted: bool,
    strong: bool,
}

impl Graph {
    /// Громкость и «без звука» узла.
    fn level(&mut self, serial: u64) -> Option<(u32, &mut u32, &mut bool)> {
        let devices = (self.outputs.iter_mut()).chain(&mut self.inputs);
        let device = (devices.into_iter())
            .find(|d| d.serial == serial)
            .map(|d| (d.id, &mut d.percent, &mut d.muted));
        device.or_else(|| {
            (self.streams.iter_mut())
                .find(|s| s.serial == serial)
                .map(|s| (s.id, &mut s.percent, &mut s.muted))
        })
    }

    /// Куда программа может играть (или откуда писать).
    fn places(&self, stream: &Stream) -> &[Device] {
        if stream.records {
            &self.inputs
        } else {
            &self.outputs
        }
    }

    /// Показать перемену сразу, не дожидаясь PipeWire, и сказать, о чём его
    /// просить. `max` — предел громкости.
    fn change(&mut self, serial: u64, what: &str, response: &Response, max: u32) -> Vec<Ask> {
        match (what, response) {
            ("volume", Response::Changed(share)) => {
                let Some((id, percent, muted)) = self.level(serial) else {
                    return Vec::new();
                };
                let to = (share * f64::from(max)).round() as u32;
                let louder = to > *percent;
                *percent = to;
                let mut asks = vec![Ask::Volume(id, to, max)];
                // Громче — значит и звук включить, как у колеса на панели.
                if louder && *muted {
                    *muted = false;
                    asks.push(Ask::Mute(id, false));
                }
                asks
            }
            ("on", Response::Toggled(on)) => {
                let Some((id, _, muted)) = self.level(serial) else {
                    return Vec::new();
                };
                *muted = !on;
                vec![Ask::Mute(id, !on)]
            }
            ("default", Response::Clicked) => {
                for list in [&mut self.outputs, &mut self.inputs] {
                    if let Some(id) = list.iter().find(|d| d.serial == serial).map(|d| d.id) {
                        for d in list.iter_mut() {
                            d.default = d.id == id;
                        }
                        return vec![Ask::Default(id)];
                    }
                }
                Vec::new()
            }
            (what, Response::Clicked) => {
                let Some(at) = what.strip_prefix("opt:").and_then(|at| at.parse().ok()) else {
                    return Vec::new();
                };
                self.pick(serial, at)
            }
            _ => Vec::new(),
        }
    }

    /// Выбран пункт списка: место программы или режим карты.
    fn pick(&mut self, serial: u64, at: usize) -> Vec<Ask> {
        if let Some(card) = self.cards.iter_mut().find(|c| c.serial == serial) {
            return match card.profiles.get(at) {
                Some((index, _)) if card.profile != Some(*index) => {
                    card.profile = Some(*index);
                    vec![Ask::Profile(card.id, *index)]
                }
                _ => Vec::new(),
            };
        }
        let Some(n) = self.streams.iter().position(|s| s.serial == serial) else {
            return Vec::new();
        };
        // Первый пункт — «по умолчанию».
        let target = match at.checked_sub(1) {
            None => None,
            Some(at) => match self.places(&self.streams[n]).get(at) {
                Some(device) => Some(device.serial),
                None => return Vec::new(),
            },
        };
        let stream = &mut self.streams[n];
        if stream.target == target {
            return Vec::new();
        }
        stream.target = target;
        vec![Ask::Target(stream.id, target)]
    }
}

impl State {
    fn checking(&self, serial: u64) -> bool {
        matches!(&self.checked, Some((at, _)) if *at == serial)
    }

    /// Пришли новости. `true` — пора завести таймер перестройки.
    fn news(&mut self, news: Result<Graph, String>) -> bool {
        self.waiting = Some(news);
        !std::mem::replace(&mut self.pending, true)
    }

    /// Таймер: показать новости. Если рано — через сколько ещё раз.
    fn settle(&mut self, now: Duration) -> Option<Duration> {
        if let Some(touched) = self.touched {
            let left = (touched + OWN).saturating_sub(now);
            if !left.is_zero() {
                return Some(left);
            }
            self.touched = None;
        }
        self.pending = false;
        if let Some(news) = self.waiting.take() {
            // Проверяемый вход вынули — слушать нечего.
            if let (Some((serial, _)), Ok(graph)) = (&self.checked, &news)
                && !graph.inputs.iter().any(|d| d.serial == *serial)
            {
                self.checked = None;
            }
            self.known = Some(news);
        }
        None
    }
}

impl Settings {
    /// Нашёл ли поиск звук.
    pub(super) fn sound_found(&self) -> bool {
        let query = self.query.trim().to_lowercase();
        if query.chars().count() < 3 {
            return false;
        }
        let named = |name: &str| name.to_lowercase().contains(&query);
        WORDS.contains(&query)
            || matches!(&self.sound.known, Some(Ok(g))
                if g.outputs.iter().chain(&g.inputs).any(|d| named(&d.name))
                    || g.streams.iter().any(|s| named(&s.name)))
    }

    /// Слушать PipeWire, только пока раздел на экране.
    pub(super) fn sound_follow(&mut self, shell: &Shell) {
        let shown = self.freeze.is_none()
            && if self.query.trim().is_empty() {
                self.section == Section::Sound
            } else {
                self.sound_found()
            };
        match (shown, self.sound.listener.is_some()) {
            (true, false) => {
                let sender = shell.sender();
                self.sound.listener = Some(graph::watch(move |news| {
                    let _ = sender.send(Box::new(News(news)));
                }));
            }
            (false, true) => {
                self.sound.listener = None;
                self.sound.open = None;
                // Ушли из раздела — микрофон больше не слушаем.
                self.sound.checked = None;
            }
            _ => {}
        }
    }

    pub(super) fn sound_news(&mut self, shell: &mut Shell, news: News) {
        if self.sound.news(news.0) {
            shell.after(GATHER, super::SOUND);
        }
    }

    /// Уровень входа — прямо в полоску, окно не перестраивается.
    pub(super) fn sound_level(&self, shell: &mut Shell, Level(serial, level): Level) {
        if self.sound.checking(serial)
            && let Some(ui) = self.window.and_then(|window| shell.ui(window))
            && let Some(bar) = ui.get_mut::<Progress>(&format!("{PREFIX}{serial}:level"))
        {
            bar.set(level);
        }
    }

    /// `true` — перестроить окно.
    pub(super) fn sound_tick(&mut self, shell: &mut Shell) -> bool {
        match self.sound.settle(shell.now()) {
            Some(left) => {
                shell.after(left, super::SOUND);
                false
            }
            None => true,
        }
    }

    pub(super) fn sound_view(&self, ui: &mut Ui, snap: &Snapshot) {
        let graph = match &self.sound.known {
            Some(Ok(graph)) => graph,
            Some(Err(why)) => {
                ui.push(Label::new("snd-wait", "Звука нет").faint());
                let why = Label::new("snd-why", why).style(TextStyle::LABEL);
                ui.push(why.faint().shrink());
                return;
            }
            None => {
                ui.push(Label::new("snd-wait", "Спрашиваю PipeWire…").faint());
                return;
            }
        };
        let max = volume_max(snap);
        for (id, title, devices) in [
            ("snd-out", "выход", &graph.outputs),
            ("snd-in", "вход", &graph.inputs),
        ] {
            group(ui, id, title, devices.is_empty(), |ui| {
                for d in devices {
                    let input = id == "snd-in";
                    let check = match (input, self.sound.checking(d.serial)) {
                        (false, _) => Check::Tone,
                        (true, on) => Check::Level(on),
                    };
                    device_view(ui, d, devices.len() > 1, max, check);
                }
            });
        }
        let none = graph.streams.is_empty();
        group(ui, "snd-apps", "программы", none, |ui| {
            for stream in &graph.streams {
                self.stream_view(ui, graph, stream, max);
            }
        });
        // Карта с одним режимом — выбирать не из чего.
        let cards: Vec<&Card> = (graph.cards.iter())
            .filter(|card| card.profiles.len() > 1)
            .collect();
        if !cards.is_empty() {
            group(ui, "snd-cards", "звуковые карты", false, |ui| {
                for card in cards {
                    self.card_view(ui, card);
                }
            });
        }
    }

    fn stream_view(&self, ui: &mut Ui, graph: &Graph, stream: &Stream, max: u32) {
        let id = format!("{PREFIX}{}", stream.serial);
        let places = graph.places(stream);
        let knob = Knob {
            serial: stream.serial,
            name: &stream.name,
            percent: stream.percent,
            muted: stream.muted,
            strong: false,
        };
        let title = match (stream.records, stream.title.as_str()) {
            (false, title) => title.to_owned(),
            (true, "") => "пишет звук".into(),
            (true, title) => format!("пишет звук · {title}"),
        };
        knob_view(ui, knob, max, |ui| {
            if !title.is_empty() {
                let title = Label::new(&format!("{id}:title"), &title);
                ui.push(title.muted().shrink());
            }
        });
        // Место одно — выбирать не из чего.
        if places.len() > 1 && !stream.fixed {
            let mut options = vec!["по умолчанию".to_owned()];
            options.extend(places.iter().map(|d| d.name.clone()));
            let now = (places.iter())
                .position(|d| Some(d.serial) == stream.target)
                .map_or(0, |at| at + 1);
            ui.group(Group::row().shrinkable().inset(0.0, 6.0), |ui| {
                let text = if stream.records {
                    "Откуда пишет"
                } else {
                    "Где играет"
                };
                let label = Label::new(&format!("{id}:where"), text);
                ui.push(label.muted().shrink()).spacer();
                self.pick_view(ui, &id, &options, Some(now));
            });
        }
        ui.separator();
    }

    fn card_view(&self, ui: &mut Ui, card: &Card) {
        let id = format!("{PREFIX}{}", card.serial);
        let options: Vec<String> = card.profiles.iter().map(|(_, name)| name.clone()).collect();
        let now = (card.profiles.iter()).position(|(index, _)| Some(*index) == card.profile);
        let line = Line {
            id: &id,
            name: &card.name,
            help: "Какие гнёзда и каналы работают",
            salted: false,
            lock: None,
        };
        line_view(ui, self.narrow, line, |ui, _| {
            self.pick_view(ui, &id, &options, now);
        });
    }

    /// Поле со списком: столбиком под собой, когда раскрыто.
    fn pick_view(&self, ui: &mut Ui, id: &str, options: &[String], now: Option<usize>) {
        let family = ui.theme.font.family.clone();
        ui.group(Group::column().gap(4.0), |ui| {
            let text = now.map_or("—", |at| options[at].as_str());
            ui.push(Pick::new(&format!("{id}:pick"), text, &family, true, false));
            if self.sound.open.as_deref() != Some(id) {
                return;
            }
            for (i, option) in options.iter().enumerate() {
                let name = format!("{id}:opt:{i}");
                ui.push(Pick::new(&name, option, &family, false, now == Some(i)));
            }
        });
    }

    /// Ответ виджета раздела. `true` — перестроить сразу.
    pub(super) fn sound_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        response: Response,
    ) -> bool {
        let Some((line, what)) = id[PREFIX.len()..].split_once(':') else {
            return false;
        };
        let Ok(serial) = line.parse::<u64>() else {
            return false;
        };
        if what == "pick" && response == Response::Clicked {
            let line = format!("{PREFIX}{line}");
            let open = self.sound.open.take();
            self.sound.open = (open.as_ref() != Some(&line)).then_some(line);
            return true;
        }
        if what == "check" && response == Response::Clicked {
            return self.sound_check(shell, serial);
        }
        let max = volume_max(&self.snapshot());
        let Some(Ok(graph)) = &mut self.sound.known else {
            return false;
        };
        let asks = graph.change(serial, what, &response, max);
        let percent = graph
            .level(serial)
            .map(|(_, percent, muted)| (*percent, *muted));
        if !asks.is_empty() {
            self.sound.touched = Some(shell.now());
            let worker = self.sound.asks.get_or_insert_with(graph::worker);
            for ask in asks {
                let _ = worker.send(ask);
            }
        }
        // Пока тянут, окно не перестраивать: хватит числа и выключателя.
        if what == "volume" {
            if let (Some(ui), Some((percent, muted))) = (shell.ui(surface), percent) {
                if let Some(label) = ui.get_mut::<Label>(&format!("{PREFIX}{line}:value")) {
                    label.set_text(percent.to_string());
                }
                set_toggle(ui, &format!("{PREFIX}{line}:on"), !muted);
            }
            return false;
        }
        if what.starts_with("opt:") {
            self.sound.open = None;
        }
        true
    }
}

impl Settings {
    /// Щелчок по «Проверить»: выход — сыграть, вход — слушать или хватит.
    fn sound_check(&mut self, shell: &Shell, serial: u64) -> bool {
        let Some(Ok(graph)) = &self.sound.known else {
            return false;
        };
        if graph.outputs.iter().any(|d| d.serial == serial) {
            check::play(serial);
            return false;
        }
        let was = self.sound.checking(serial);
        self.sound.checked = None;
        if !was && graph.inputs.iter().any(|d| d.serial == serial) {
            let sender = shell.sender();
            let listener = check::level(serial, move |level| {
                let _ = sender.send(Box::new(Level(serial, level)));
            });
            self.sound.checked = Some((serial, listener));
        }
        true
    }
}

/// Что проверяет кнопка устройства.
enum Check {
    /// Пробный звук.
    Tone,
    /// Уровень; слушают ли сейчас.
    Level(bool),
}

/// Предел громкости — тот же, что у клавиш.
fn volume_max(snap: &Snapshot) -> u32 {
    let max = snap.roles.get("osd.volume-max");
    let max = max.and_then(toml::Value::as_integer).unwrap_or(100);
    max.clamp(1, 400) as u32
}

fn group(ui: &mut Ui, id: &str, title: &str, empty: bool, inside: impl FnOnce(&mut Ui)) {
    ui.group(Group::column().shrinkable().gap(0.0), |ui| {
        ui.push(Label::new(id, title).style(TextStyle::LABEL).muted());
        if empty {
            ui.group(Group::row().inset(0.0, 12.0), |ui| {
                ui.push(Label::new(&format!("{id}-none"), "нет").faint());
            });
            ui.separator();
        }
        inside(ui);
    });
}

fn device_view(ui: &mut Ui, d: &Device, choose: bool, max: u32, check: Check) {
    let knob = Knob {
        serial: d.serial,
        name: &d.name,
        percent: d.percent,
        muted: d.muted,
        strong: d.default,
    };
    knob_view(ui, knob, max, |ui| {
        ui.spacer();
        let id = format!("{PREFIX}{}", d.serial);
        if d.default {
            let chosen = Label::new(&format!("{id}:chosen"), "по умолчанию");
            ui.push(chosen.style(TextStyle::LABEL).muted());
        } else if choose {
            ui.push(Button::new(&format!("{id}:default"), "Выбрать").label_style());
        }
        let text = match check {
            Check::Level(true) => "Хватит",
            _ => "Проверить",
        };
        ui.push(Button::new(&format!("{id}:check"), text).label_style());
    });
    if let Check::Level(true) = check {
        let id = format!("{PREFIX}{}:level", d.serial);
        ui.group(Group::row().shrinkable().inset(0.0, 8.0).gap(12.0), |ui| {
            let hint = Label::new(&format!("{id}:hint"), "Скажите что-нибудь");
            ui.push(hint.muted());
            ui.push_kept(Progress::new(&id, "Уровень входа", 0.0));
        });
    }
    ui.separator();
}

/// Имя (и что рядом с ним), под ним — выключатель звука и ползунок во всю
/// ширину.
fn knob_view(ui: &mut Ui, knob: Knob, max: u32, beside: impl FnOnce(&mut Ui)) {
    let id = format!("{PREFIX}{}", knob.serial);
    let share = f64::from(knob.percent) / f64::from(max);
    ui.group(
        Group::column().shrinkable().inset(0.0, 12.0).gap(6.0),
        |ui| {
            // Высота — как с кнопкой: иначе строки прыгали бы при выборе.
            let height = f64::from(ui.theme.font.size) + ui.theme.shape.padding * 2.0;
            let head = Group::row().shrinkable().gap(12.0).height(height);
            ui.group(head, |ui| {
                let mut name = Label::new(&format!("{id}:name"), knob.name).shrink();
                name.set_strong(knob.strong);
                ui.push(name);
                beside(ui);
            });
            ui.group(Group::row().shrinkable().gap(12.0), |ui| {
                let on = format!("{id}:on");
                ui.push_kept(Toggle::new(
                    &on,
                    &format!("{} — звук", knob.name),
                    !knob.muted,
                ));
                set_toggle(ui, &on, !knob.muted);
                let volume = format!("{id}:volume");
                let label = format!("{} — громкость", knob.name);
                ui.push_kept(Slider::new(&volume, &label, share));
                if let Some(slider) = ui.get_mut::<Slider>(&volume) {
                    slider.set_value(share);
                    // Дорожка длиннее 100 %: где они.
                    slider.set_mark((max > 100).then(|| 100.0 / f64::from(max)));
                }
                let value = Label::new(&format!("{id}:value"), &knob.percent.to_string());
                ui.push(value.style(TextStyle::MONO).strong().reserve("000"));
            });
        },
    );
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn device(id: u32, name: &str, default: bool, percent: u32) -> Device {
        Device {
            id,
            serial: u64::from(id) + 100,
            name: name.into(),
            default,
            percent,
            muted: false,
        }
    }

    fn graph() -> Graph {
        let stream = |id: u32, records: bool| Stream {
            id,
            serial: u64::from(id) + 100,
            name: "Программа с длинным именем".into(),
            title: "Очень длинное название песни, которое в строку не помещается никак — live"
                .into(),
            records,
            fixed: false,
            percent: 50,
            muted: true,
            target: None,
        };
        Graph {
            outputs: vec![
                device(1, "Встроенное аудио Аналоговый стерео", true, 25),
                device(
                    2,
                    "Navi 21/23 HDMI/DP Audio Controller Digital Stereo (HDMI 5) [MPG 275CQRXF]",
                    false,
                    140,
                ),
            ],
            inputs: vec![device(3, "USB PnP Audio Device Моно", true, 53)],
            streams: vec![stream(4, false), stream(5, true)],
            cards: vec![Card {
                id: 6,
                serial: 106,
                name: "Navi 21/23 HDMI/DP Audio Controller".into(),
                profile: Some(3),
                profiles: vec![
                    (0, "Выключено".into()),
                    (
                        3,
                        "Цифровой стерео (IEC958) выход + Аналоговый стерео вход".into(),
                    ),
                ],
            }],
        }
    }

    pub fn sample() -> State {
        State {
            known: Some(Ok(graph())),
            open: Some("snd:104".into()),
            ..State::default()
        }
    }

    #[test]
    fn volume_follows_the_limit_and_louder_unmutes() {
        let mut g = graph();
        let asks = g.change(104, "volume", &Response::Changed(0.2), 150);
        assert_eq!(asks, [Ask::Volume(4, 30, 150)], "тише — звук как был");
        let asks = g.change(104, "volume", &Response::Changed(0.4), 150);
        assert_eq!(asks, [Ask::Volume(4, 60, 150), Ask::Mute(4, false)]);
        assert_eq!((g.streams[0].percent, g.streams[0].muted), (60, false));
        let asks = g.change(101, "on", &Response::Toggled(false), 100);
        assert_eq!(asks, [Ask::Mute(1, true)]);
        let gone = g.change(999, "volume", &Response::Changed(0.4), 100);
        assert!(gone.is_empty());
    }

    #[test]
    fn default_changes_only_among_its_own() {
        let mut g = graph();
        let asks = g.change(102, "default", &Response::Clicked, 100);
        assert_eq!(asks, [Ask::Default(2)]);
        assert!(!g.outputs[0].default && g.outputs[1].default && g.inputs[0].default);
    }

    #[test]
    fn list_picks_a_place_or_a_profile() {
        let mut g = graph();
        let mut click = |serial: u64, at: &str| g.change(serial, at, &Response::Clicked, 100);
        assert_eq!(click(104, "opt:2"), [Ask::Target(4, Some(102))]);
        assert!(click(104, "opt:2").is_empty(), "уже там");
        assert_eq!(click(104, "opt:0"), [Ask::Target(4, None)]);
        assert!(click(104, "opt:9").is_empty());
        // Кто пишет, выбирает из входов.
        assert_eq!(click(105, "opt:1"), [Ask::Target(5, Some(103))]);
        assert_eq!(click(106, "opt:0"), [Ask::Profile(6, 0)]);
        assert!(click(106, "opt:0").is_empty());
    }

    #[test]
    fn own_change_is_not_overwritten_by_late_news() {
        let at = Duration::from_millis;
        let mut state = sample();
        assert!(state.news(Ok(Graph::default())));
        assert!(!state.news(Ok(Graph::default())), "таймер уже заведён");
        state.touched = Some(at(1000));
        assert_eq!(state.settle(at(1100)), Some(at(500)));
        assert!(matches!(&state.known, Some(Ok(g)) if !g.outputs.is_empty()));
        assert_eq!(state.settle(at(1600)), None);
        assert!(matches!(&state.known, Some(Ok(g)) if g.outputs.is_empty()));
        assert!(state.news(Err("нет".into())));
    }
}
