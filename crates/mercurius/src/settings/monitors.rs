//! Раздел «Мониторы»: `[outputs]` Alchemist. Что есть — из `alchemist msg
//! outputs`, выбор — в Соли Alchemist, `outputs.<монитор>.<ключ>`.
//!
//! Режим и масштаб даются на пробу: не подтвердили за [`TRIAL`] секунд —
//! вернётся прежнее. Иначе с чёрного экрана настройки было бы не достать.

use std::{any::Any, collections::BTreeSet, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    layout::Group,
    paint::Painter,
    shell::Shell,
    text::TextStyle,
    ui::Ui,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
    widgets::{Button, Label, TextInput, Toggle},
};
use serde::Deserialize;
use serde_json::{Value, json};
use vello_cpu::kurbo::{Point, Rect, Shape, Stroke, Vec2};

use super::{
    RECHECK, Settings, Snapshot,
    animations::{Line, Store, line_view, set_toggle},
    widgets::{Locked, Pick},
};

/// Начало имён виджетов раздела: `out:DP-3:scale`.
pub const PREFIX: &str = "out:";
pub const MAP: &str = "out:map";
const ROOT: &str = "outputs";
/// Сколько секунд ждать «Оставить».
const TRIAL: u32 = 15;
const SCALES: [f64; 9] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];
/// По этим словам раздел находит поиск.
const WORDS: &str = "мониторы экран разрешение режим частота герц масштаб место \
                     поворот включён выключить переменная vrr freesync модель";
/// Повороты, против часовой стрелки: значение конфига и подпись.
const TURNS: [(&str, &str); 8] = [
    ("normal", "обычно"),
    ("90", "90°"),
    ("180", "180°"),
    ("270", "270°"),
    ("flipped", "зеркально"),
    ("flipped-90", "зеркально, 90°"),
    ("flipped-180", "зеркально, 180°"),
    ("flipped-270", "зеркально, 270°"),
];

/// Монитор, как его описал Alchemist.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Monitor {
    pub name: String,
    /// Производитель и модель; пусто — монитор не назвался.
    #[serde(default)]
    pub model: String,
    /// Под каким именем он в `[outputs]`: разъём или модель.
    #[serde(default)]
    key: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    transform: String,
    /// `None` — переменной частоты монитор не умеет.
    #[serde(default)]
    vrr: Option<bool>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub modes: Vec<String>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub config: Option<Value>,
}

fn yes() -> bool {
    true
}

#[derive(Default)]
pub enum Known {
    #[default]
    Idle,
    Loading,
    Ready(Vec<Monitor>),
    Down(String),
}

/// Выбор на пробу: что было и сколько осталось.
struct Trial {
    key: String,
    /// Прежнее в Соли; `None` — ничего не было.
    before: Option<Value>,
    left: u32,
}

#[derive(Default)]
pub struct State {
    pub known: Known,
    /// Раскрытый список: имя его строки.
    open: Option<String>,
    trial: Option<Trial>,
}

#[cfg(test)]
impl State {
    pub fn open_for_test(&mut self, row: &str) {
        self.open = Some(row.into());
    }
}

/// Ответ потока, который спрашивал Alchemist.
pub struct Reply(Result<Vec<Monitor>, String>);

fn ask() -> Result<Vec<Monitor>, String> {
    let reply = crate::alchemist::request(&json!("outputs")).map_err(|e| format!("{e:#}"))?;
    serde_json::from_value(reply).map_err(|e| format!("ответ не разобрать: {e}"))
}

/// `2560x1440@239.97` → `("2560x1440", 239.97)`.
fn split(mode: &str) -> Option<(&str, f64)> {
    let (size, hz) = mode.split_once('@')?;
    Some((size, hz.parse().ok()?))
}

fn hertz(hz: f64) -> String {
    // 59,94 и 60 — разные частоты, а 239,97 никто так не зовёт.
    let near = (hz - hz.round()).abs() < 0.04;
    let text = if near {
        format!("{hz:.0}")
    } else {
        format!("{hz:.2}").replace('.', ",")
    };
    format!("{text} Гц")
}

fn percent(scale: f64) -> String {
    format!("{} %", (scale * 100.0).round())
}

impl Monitor {
    /// Разрешения, большие впереди.
    fn sizes(&self) -> Vec<&str> {
        let mut sizes: Vec<&str> = Vec::new();
        for (size, _) in self.modes.iter().filter_map(|m| split(m)) {
            if !sizes.contains(&size) {
                sizes.push(size);
            }
        }
        let area = |size: &str| {
            let (w, h) = size.split_once('x')?;
            Some(w.parse::<u64>().ok()? * h.parse::<u64>().ok()?)
        };
        sizes.sort_by_key(|size| std::cmp::Reverse(area(size)));
        sizes
    }

    /// Режимы нынешнего разрешения, быстрые впереди.
    fn rates(&self) -> Vec<(&str, f64)> {
        let Some((now, _)) = self.mode.as_deref().and_then(split) else {
            return Vec::new();
        };
        let mut rates: Vec<(&str, f64)> = (self.modes.iter())
            .filter_map(|mode| {
                let (size, hz) = split(mode)?;
                (size == now).then_some((mode.as_str(), hz))
            })
            .collect();
        rates.sort_by(|a, b| b.1.total_cmp(&a.1));
        rates
    }

    /// Частота словами; две близкие с одной подписью — точными числами.
    fn rate_label(&self, hz: f64) -> String {
        let label = hertz(hz);
        let rates = self.rates();
        let same = rates.iter().filter(|(_, other)| hertz(*other) == label);
        if same.count() > 1 {
            format!("{hz} Гц").replace('.', ",")
        } else {
            label
        }
    }

    /// Подпись и значение каждого варианта строки.
    fn options(&self, row: &str) -> Vec<(String, Value)> {
        match row {
            "size" => (self.sizes().into_iter())
                .map(|size| (size.replace('x', " × "), json!(size)))
                .collect(),
            "rate" => (self.rates().into_iter())
                .map(|(mode, hz)| (self.rate_label(hz), json!(mode)))
                .collect(),
            "scale" => {
                let mut scales = SCALES.to_vec();
                if !scales.contains(&self.scale) {
                    scales.push(self.scale);
                    scales.sort_by(f64::total_cmp);
                }
                (scales.into_iter())
                    .map(|scale| (percent(scale), json!(scale)))
                    .collect()
            }
            "transform" => (TURNS.iter())
                .map(|(value, label)| ((*label).to_owned(), json!(value)))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Имя таблицы в `[outputs]`. Старый Alchemist его не говорит.
    fn key(&self) -> &str {
        if self.key.is_empty() {
            &self.name
        } else {
            &self.key
        }
    }

    /// Что стоит сейчас, той же подписью, что в списке.
    fn now(&self, row: &str) -> String {
        let mode = self.mode.as_deref().and_then(split);
        match row {
            "size" => mode.map_or("—".into(), |(size, _)| size.replace('x', " × ")),
            "rate" => mode.map_or("—".into(), |(_, hz)| self.rate_label(hz)),
            "transform" => (TURNS.iter())
                .find(|(value, _)| *value == self.transform)
                .map_or(TURNS[0].1, |(_, label)| label)
                .to_owned(),
            _ => percent(self.scale),
        }
    }

    fn rect(&self) -> Rect {
        let at = Point::new(self.x.into(), self.y.into());
        Rect::from_origin_size(at, (f64::from(self.width), f64::from(self.height)))
    }
}

/// Ключ Соли, который пишет строка: разрешение и частота — один режим.
fn field(row: &str) -> &str {
    match row {
        "size" | "rate" => "mode",
        other => other,
    }
}

/// `1920, 0` или `1920 0`.
fn typed_place(text: &str) -> Option<(i32, i32)> {
    let mut parts = text
        .split([',', ' ', ';'])
        .filter(|part| !part.is_empty())
        .map(str::parse);
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(x)), Some(Ok(y)), None) => Some((x, y)),
        _ => None,
    }
}

/// Куда встанет монитор, если отпустить его в `rect`: вплотную к соседу и
/// ни на кого не заходя — иначе мышь между ними не перейдёт. Края рядом
/// (`near`) выравниваются.
fn attach(rect: Rect, others: &[Rect], near: f64) -> Point {
    let (w, h) = (rect.width(), rect.height());
    // Вдоль стороны: свой край к краю соседа, середина к середине или как
    // отпустили, но хотя бы на четверть рядом.
    let along = |at: f64, size: f64, from: f64, to: f64| {
        let size_other = to - from;
        let touch = size.min(size_other) / 4.0;
        let at = at.clamp(from - size + touch, to - touch);
        [from, to - size, from + (size_other - size) / 2.0]
            .into_iter()
            .filter(|edge| (edge - at).abs() <= near)
            .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
            .unwrap_or(at)
    };
    let mut best: Option<(f64, Point)> = None;
    for o in others {
        let y = along(rect.y0, h, o.y0, o.y1);
        let x = along(rect.x0, w, o.x0, o.x1);
        for at in [
            Point::new(o.x1, y),
            Point::new(o.x0 - w, y),
            Point::new(x, o.y1),
            Point::new(x, o.y0 - h),
        ] {
            let placed = Rect::from_origin_size(at, (w, h));
            let free = others.iter().all(|o| {
                let cross = placed.intersect(*o);
                cross.width() < 1.0 || cross.height() < 1.0
            });
            let far = at.distance(rect.origin());
            if free && best.is_none_or(|(best, _)| far < best) {
                best = Some((far, at));
            }
        }
    }
    best.map_or(rect.origin(), |(_, at)| at)
}

impl Settings {
    /// Спросить мониторы, в своём потоке. Прежний ответ остаётся на экране,
    /// пока нет нового.
    pub(super) fn fetch_monitors(&mut self, shell: &mut Shell, after: Option<Duration>) {
        if !matches!(self.monitors.known, Known::Ready(_)) {
            self.monitors.known = Known::Loading;
        }
        let sender = shell.sender();
        let spawned = std::thread::Builder::new()
            .name("settings-monitors".into())
            .spawn(move || {
                if let Some(delay) = after {
                    std::thread::sleep(delay);
                }
                let _ = sender.send(Box::new(Reply(ask())));
            });
        if let Err(e) = spawned {
            self.monitors.known = Known::Down(e.to_string());
        }
    }

    pub(super) fn monitors_reply(&mut self, reply: Reply) {
        self.monitors.known = match reply.0 {
            Ok(list) => Known::Ready(list),
            Err(why) => Known::Down(why),
        };
    }

    /// Нашёл ли поиск мониторы.
    pub(super) fn monitors_found(&self) -> bool {
        let query = self.query.trim().to_lowercase();
        !query.is_empty()
            && match &self.monitors.known {
                Known::Ready(list) => {
                    WORDS.contains(&query)
                        || (list.iter()).any(|m| {
                            m.name.to_lowercase().contains(&query)
                                || m.model.to_lowercase().contains(&query)
                        })
                }
                _ => false,
            }
    }

    pub(super) fn monitors_view(&self, ui: &mut Ui, snap: &Snapshot) {
        let list = match &self.monitors.known {
            Known::Ready(list) => list,
            Known::Down(why) => {
                ui.push(Label::new("out:wait", "Alchemist не отвечает").faint());
                let why = Label::new("out:why", why).style(TextStyle::LABEL);
                ui.push(why.faint().shrink());
                ui.push(Button::new("out:refresh", "Обновить").label_style());
                return;
            }
            _ => {
                ui.push(Label::new("out:wait", "Спрашиваю Alchemist…").faint());
                return;
            }
        };
        if let Some(trial) = &self.monitors.trial {
            // Кнопки — под вопросом: на повёрнутом мониторе окно узкое, а их
            // должно быть видно.
            let text = format!("Оставить? Вернётся через {} с", trial.left);
            ui.push(Label::new("out:trial", &text).strong().shrink());
            ui.group(Group::row().shrinkable().gap(12.0), |ui| {
                ui.push(Button::new("out:keep", "Оставить").label_style());
                ui.push(Button::new("out:revert", "Вернуть").label_style());
            });
        }
        let lit: Vec<&Monitor> = list.iter().filter(|m| m.enabled).collect();
        if lit.len() > 1 {
            let boxes: Vec<_> = lit.iter().map(|m| (m.name.clone(), m.rect())).collect();
            ui.push_kept(MonitorMap::new(boxes.clone()));
            if let Some(map) = ui.get_mut::<MonitorMap>(MAP) {
                map.set(boxes);
            }
            let hint = "мониторы можно перетащить";
            ui.push(Label::new("out:hint", hint).style(TextStyle::LABEL).faint());
        }
        for monitor in list {
            let inside = Group::column().shrinkable().gap(0.0);
            // Последний горящий не выключить.
            let last = monitor.enabled && lit.len() < 2;
            ui.group(inside, |ui| self.monitor_view(ui, snap, monitor, last));
        }
    }

    fn monitor_view(&self, ui: &mut Ui, snap: &Snapshot, monitor: &Monitor, last: bool) {
        let name = &monitor.name;
        let title = if monitor.model.is_empty() {
            name.clone()
        } else {
            format!("{name} · {}", monitor.model)
        };
        ui.push(
            Label::new(&format!("{PREFIX}{name}"), &title)
                .style(TextStyle::LABEL)
                .muted(),
        );
        let salt = (snap.windows.as_ref())
            .and_then(|w| w.get(ROOT)?.get(monitor.key()))
            .filter(|salt| salt.is_object());
        for (row, title, about) in [
            ("enabled", "Включён", "Выключенный отдаёт окна соседу"),
            ("size", "Разрешение", "Частота — самая высокая для него"),
            ("rate", "Частота", "Сколько кадров в секунду"),
            ("scale", "Масштаб", "Крупнее или мельче всё сразу"),
            ("transform", "Поворот", "Против часовой стрелки"),
            ("vrr", "Переменная частота", "Кадр виден, как только готов"),
            ("position", "Место", "Левый верхний угол: x, y"),
        ] {
            let shown = match row {
                "enabled" => !last,
                "vrr" => monitor.enabled && monitor.vrr.is_some(),
                _ => monitor.enabled,
            };
            if !shown {
                continue;
            }
            let field = field(row);
            let id = format!("{PREFIX}{name}:{row}");
            let salted = salt.is_some_and(|s| s.get(field).is_some());
            let config = (monitor.config.as_ref()).and_then(|c| c.get(field));
            let help = match (salted, config) {
                (false, _) => about.to_owned(),
                (true, None) => "в конфиге не задано".into(),
                (true, Some(was)) => format!("в конфиге {}", written(was)),
            };
            let lock = self.lock_of(Store::Alchemist, &path(&[monitor.key(), field]));
            let line = Line {
                id: &id,
                name: title,
                help: &help,
                // Частота — часть того же режима: ↺ у него один.
                salted: salted && row != "rate",
                lock: lock.as_deref(),
            };
            line_view(ui, self.narrow, line, |ui, locked| {
                if row == "enabled" || row == "vrr" {
                    let on = if row == "vrr" {
                        monitor.vrr == Some(true)
                    } else {
                        monitor.enabled
                    };
                    if locked {
                        let text = if on { "вкл" } else { "выкл" };
                        ui.push(Locked::new(&format!("{id}:locked"), text, None));
                        return;
                    }
                    ui.push_kept(Toggle::new(&id, title, on));
                    set_toggle(ui, &id, on);
                    return;
                }
                if row == "position" {
                    let text = format!("{}, {}", monitor.x, monitor.y);
                    if locked {
                        ui.push(Locked::new(&format!("{id}:locked"), &text, None));
                        return;
                    }
                    let field = format!("{id}={text}");
                    ui.push_kept(TextInput::new(&field, "0, 0").style(TextStyle::MONO));
                    if let Some(input) = ui.get_mut::<TextInput>(&field)
                        && input.text().is_empty()
                    {
                        input.set_text(&text);
                    }
                    return;
                }
                let options = monitor.options(row);
                let now = monitor.now(row);
                if locked {
                    ui.push(Locked::new(&format!("{id}:locked"), &now, None));
                    return;
                }
                // Один вариант — выбирать не из чего.
                if options.len() < 2 {
                    let only = Label::new(&format!("{id}:only"), &now);
                    ui.push(only.style(TextStyle::MONO).muted());
                    return;
                }
                let family = ui.theme.font.family.clone();
                // Список — столбиком под своим полем.
                ui.group(Group::column().gap(4.0), |ui| {
                    let pick = format!("{id}:pick");
                    ui.push(Pick::new(&pick, &now, &family, true, false));
                    if self.monitors.open.as_ref() != Some(&id) {
                        return;
                    }
                    for (i, (label, _)) in options.iter().enumerate() {
                        let option = format!("{id}:opt:{i}");
                        let chosen = *label == now;
                        ui.push(Pick::new(&option, label, &family, false, chosen));
                    }
                });
            });
        }
        // Записан в файлах — там его имя и меняют: выбор отсюда их таблицу
        // не перенесёт.
        if monitor.model.is_empty() || monitor.config.is_some() {
            return;
        }
        let id = format!("{PREFIX}{name}:by-model");
        let line = Line {
            id: &id,
            name: "Узнавать по модели",
            help: "Настройки — за монитором, а не за разъёмом",
            salted: false,
            lock: None,
        };
        line_view(ui, self.narrow, line, |ui, _| {
            let on = monitor.key() != name;
            ui.push_kept(Toggle::new(&id, "Узнавать по модели", on));
            set_toggle(ui, &id, on);
        });
    }

    /// Переписать выбор под другое имя: по модели или по разъёму.
    fn rename_monitor(&mut self, monitor: &Monitor, by_model: bool) {
        let to = if by_model {
            &monitor.model
        } else {
            &monitor.name
        };
        let from = monitor.key();
        if to == from {
            return;
        }
        // Проба помнит прежнее имя: вернуть её было бы некуда.
        self.monitors.trial = None;
        let mut values = match self.salted_output(&path(&[from])) {
            Some(Value::Object(values)) => values,
            _ => Default::default(),
        };
        // Хоть что-то: иначе имени в [outputs] не будет и его не узнают.
        values.entry("enabled").or_insert(json!(monitor.enabled));
        for (field, value) in values {
            self.put_to(Store::Alchemist, &path(&[to, &field]), value);
            if !self.status.is_empty() {
                return;
            }
        }
        self.forget_in(Store::Alchemist, &path(&[from]));
    }

    /// Ответ виджета раздела. `true` — перестроить сразу.
    pub(super) fn monitors_response(
        &mut self,
        shell: &mut Shell,
        id: &str,
        response: Response,
    ) -> bool {
        match (id, &response) {
            ("out:refresh", Response::Clicked) => {
                self.monitors.known = Known::Idle;
                self.fetch_monitors(shell, None);
                return true;
            }
            ("out:keep", Response::Clicked) => {
                self.monitors.trial = None;
                return true;
            }
            ("out:revert", Response::Clicked) => {
                self.end_trial();
                self.fetch_monitors(shell, Some(RECHECK));
                return true;
            }
            (MAP, Response::Submitted(text)) => {
                if let Some((name, at)) = text.split_once('=')
                    && let Some(at) = typed_place(at)
                {
                    self.place(name, at);
                    self.fetch_monitors(shell, Some(RECHECK));
                }
                return true;
            }
            _ => {}
        }
        let Some((name, rest)) = id[PREFIX.len()..].split_once(':') else {
            return false;
        };
        let row = rest.split([':', '=']).next().unwrap_or(rest);
        let Known::Ready(list) = &self.monitors.known else {
            return false;
        };
        let Some(monitor) = list.iter().find(|m| m.name == name).cloned() else {
            return false;
        };
        let line = format!("{PREFIX}{name}:{row}");
        let key = path(&[monitor.key(), field(row)]);
        match response {
            Response::Toggled(on) if row == "by-model" => self.rename_monitor(&monitor, on),
            Response::Toggled(on) => self.try_out(shell, &key, Some(json!(on)), true),
            Response::Clicked if rest.ends_with(":forget") => {
                self.try_out(shell, &key, None, field(row) != "position");
            }
            Response::Clicked if rest.ends_with(":pick") => {
                let open = self.monitors.open.take();
                self.monitors.open = (open.as_ref() != Some(&line)).then_some(line);
                return true;
            }
            Response::Clicked => {
                let at = rest.rsplit_once(":opt:").and_then(|(_, i)| i.parse().ok());
                let options = monitor.options(row);
                let Some((label, value)) = at.and_then(|i: usize| options.get(i)) else {
                    return false;
                };
                self.monitors.open = None;
                if *label != monitor.now(row) {
                    self.try_out(shell, &key, Some(value.clone()), true);
                }
            }
            Response::Submitted(text) => match typed_place(&text) {
                Some(at) => self.place(name, at),
                None => self.status = format!("«{text}» — не место: нужно два числа, 1920, 0"),
            },
            _ => return false,
        }
        self.fetch_monitors(shell, Some(RECHECK));
        true
    }

    /// Записать выбор; `ask` — на пробу.
    fn try_out(&mut self, shell: &mut Shell, key: &str, value: Option<Value>, ask: bool) {
        // Тот же ключ ещё на пробе — вернуться надо к подтверждённому, а не
        // к прошлой пробе. Другой ключ: раз выбирают дальше, экран видно.
        let same = self.monitors.trial.take().filter(|t| t.key == key);
        let before = match same {
            Some(trial) => trial.before,
            None => self.salted_output(key),
        };
        match value {
            Some(value) => self.put_to(Store::Alchemist, key, value),
            None => self.forget_in(Store::Alchemist, key),
        }
        if ask && self.status.is_empty() {
            self.monitors.trial = Some(Trial {
                key: key.to_owned(),
                before,
                left: TRIAL,
            });
            if !self.monitors_ticking {
                self.monitors_ticking = true;
                shell.after(Duration::from_secs(1), super::TICK);
            }
        }
    }

    fn salted_output(&self, key: &str) -> Option<Value> {
        let values = self.alchemist.as_ref()?.unlocked().ok()?;
        (sal::parse_key(key).ok()?.iter())
            .try_fold(&values, |v, part| v.get(part))
            .cloned()
    }

    /// Прошла секунда пробы.
    pub(super) fn trial_tick(&mut self, shell: &mut Shell) {
        self.monitors_ticking = false;
        let Some(trial) = &mut self.monitors.trial else {
            return;
        };
        trial.left = trial.left.saturating_sub(1);
        if trial.left == 0 {
            self.end_trial();
            self.fetch_monitors(shell, Some(RECHECK));
        } else {
            self.monitors_ticking = true;
            shell.after(Duration::from_secs(1), super::TICK);
        }
    }

    /// Не подтвердили (или закрыли окно) — вернуть, что было.
    pub(super) fn end_trial(&mut self) {
        let Some(trial) = self.monitors.trial.take() else {
            return;
        };
        match trial.before {
            Some(value) => self.put_to(Store::Alchemist, &trial.key, value),
            None => self.forget_in(Store::Alchemist, &trial.key),
        }
    }

    /// Поставить монитор. Остальным без своего места записать нынешнее:
    /// иначе они разъехались бы сами.
    fn place(&mut self, name: &str, at: (i32, i32)) {
        let Known::Ready(list) = &mut self.monitors.known else {
            return;
        };
        let mut writes = Vec::new();
        for monitor in list.iter_mut().filter(|m| m.enabled) {
            let key = path(&[monitor.key(), "position"]);
            if monitor.name == name {
                (monitor.x, monitor.y) = at;
                writes.insert(0, (key, at));
            } else if (monitor.config.as_ref()).is_none_or(|c| c.get("position").is_none()) {
                writes.push((key, (monitor.x, monitor.y)));
            }
        }
        for (i, (key, (x, y))) in writes.into_iter().enumerate() {
            if let Some(at) = self.lock_of(Store::Alchemist, &key) {
                if i == 0 {
                    self.status = format!("место закреплено в {at}");
                    return;
                }
                continue;
            }
            self.put_to(Store::Alchemist, &key, json!([x, y]));
            if !self.status.is_empty() {
                return;
            }
        }
    }

    pub(super) fn forget_monitors(&mut self) {
        self.monitors.trial = None;
        self.forget_in(Store::Alchemist, ROOT);
    }
}

/// Ключ Соли внутри `[outputs]`; в модели бывают пробелы.
fn path(parts: &[&str]) -> String {
    sal::key(&[&[ROOT], parts].concat())
}

/// Значение из конфига словами.
fn written(value: &Value) -> String {
    match value {
        Value::String(text) => text.replace('x', " × ").replace('@', " · "),
        Value::Array(list) => {
            let parts: Vec<String> = list.iter().map(Value::to_string).collect();
            parts.join(", ")
        }
        other => other.as_f64().map_or(other.to_string(), percent),
    }
}

/// Карта: мониторы в своих пропорциях, их двигают мышью. Точное место — в
/// строке «Место», ею же пользуются с клавиатуры.
struct MonitorMap {
    boxes: Vec<(String, Rect)>,
    /// Который тащат, где его взяли и где он сейчас.
    drag: Option<(usize, Point, Rect)>,
    hover: Option<usize>,
}

const MAP_HEIGHT: f64 = 220.0;

impl MonitorMap {
    fn new(boxes: Vec<(String, Rect)>) -> Self {
        Self {
            boxes,
            drag: None,
            hover: None,
        }
    }

    fn set(&mut self, boxes: Vec<(String, Rect)>) {
        let names = |boxes: &[(String, Rect)]| -> BTreeSet<String> {
            boxes.iter().map(|(name, _)| name.clone()).collect()
        };
        if names(&boxes) != names(&self.boxes) {
            self.drag = None;
            self.hover = None;
        }
        // Пока тащат, порядок и места — те, с которых начали.
        if self.drag.is_none() {
            self.boxes = boxes;
        }
    }

    /// Масштаб карты и сдвиг: точка экрана = `p * scale + shift`. Поля —
    /// чтобы было куда тащить.
    fn view(&self, rect: Rect) -> (f64, Vec2) {
        let all = (self.boxes.iter().map(|(_, r)| *r)).reduce(|a, b| a.union(b));
        let all = all.unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
        let room = |size: f64, all: f64| size * 0.6 / all.max(1.0);
        let scale = room(rect.width(), all.width()).min(room(rect.height(), all.height()));
        let shift = rect.center().to_vec2() - all.center().to_vec2() * scale;
        (scale, shift)
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        let (scale, shift) = self.view(rect);
        let p = ((p.to_vec2() - shift) / scale).to_point();
        self.boxes.iter().position(|(_, r)| r.contains(p))
    }

    /// Куда встанет тот, которого тащат.
    fn target(&self, scale: f64) -> Option<(usize, Point)> {
        let (i, _, now) = self.drag?;
        let others: Vec<Rect> = (self.boxes.iter().enumerate())
            .filter(|(at, _)| *at != i)
            .map(|(_, (_, r))| *r)
            .collect();
        Some((i, attach(now, &others, 10.0 / scale)))
    }
}

impl Widget for MonitorMap {
    fn kind(&self) -> &'static str {
        "monitors"
    }
    fn id(&self) -> &str {
        MAP
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (240.0, MAP_HEIGHT)
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        painter.stroke(rect.inset(-0.5), radius, 1.0, c.line);
        let (scale, shift) = self.view(rect);
        let shown = |r: Rect| {
            Rect::from_origin_size(
                (r.origin().to_vec2() * scale + shift).to_point(),
                (r.width() * scale, r.height() * scale),
            )
            .inset(-2.0)
        };
        if let Some((i, at)) = self.target(scale) {
            let target = shown(Rect::from_origin_size(at, self.boxes[i].1.size()));
            let dashed = Stroke::new(1.0).with_dashes(0.0, [3.0, 3.0]);
            painter.clipped(rect, |painter| {
                painter.stroke_path(&target.to_path(0.1), dashed, c.accent);
            });
        }
        for (i, (name, area)) in self.boxes.iter().enumerate() {
            let dragged = self.drag.filter(|(of, ..)| *of == i).map(|(.., now)| now);
            let place = shown(dragged.unwrap_or(*area));
            let active = dragged.is_some() || self.hover == Some(i);
            let (fill, line) = if active {
                (c.surface_hover, c.accent)
            } else {
                (c.surface, c.line_strong)
            };
            painter.clipped(rect, |painter| {
                painter.fill(place, radius, fill);
                painter.stroke(place.inset(-0.5), radius, 1.0, line);
            });
            let title = cx.styled(name, TextStyle::BODY, c.text_strong);
            let size = format!("{} × {}", area.width(), area.height());
            let size = cx.styled(&size, TextStyle::TAG, c.text_muted);
            let height = f64::from(title.height() + size.height());
            painter.clipped(place.intersect(rect), |painter| {
                let y = place.center().y - height / 2.0;
                let x = |width: f32| place.center().x - f64::from(width) / 2.0;
                painter.text(&title, x(title.width()), y);
                let under = y + f64::from(title.height());
                painter.text(&size, x(size.width()), under);
            });
        }
    }
    fn input(&mut self, _: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let (scale, _) = self.view(rect);
        match input {
            Input::Enter(p) => self.hover = self.at(rect, p),
            Input::Leave => self.hover = None,
            Input::Press(p) => {
                self.drag = self.at(rect, p).map(|i| (i, p, self.boxes[i].1));
            }
            Input::Move(p) => {
                if let Some((i, from, now)) = &mut self.drag {
                    *now = self.boxes[*i].1 + (p - *from) / scale;
                } else {
                    self.hover = self.at(rect, p);
                }
            }
            Input::Release(_) => {
                let target = self.target(scale);
                self.drag = None;
                let (i, at) = target?;
                let (name, area) = &mut self.boxes[i];
                let at = at.round();
                if at != area.origin() {
                    *area = Rect::from_origin_size(at, area.size());
                    return Some(Response::Submitted(format!("{name}={}, {}", at.x, at.y)));
                }
            }
            Input::Scroll(_) => return None,
        }
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn tracks_motion(&self) -> bool {
        true
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Image);
        let names: Vec<&str> = self.boxes.iter().map(|(name, _)| name.as_str()).collect();
        node.set_label(format!("Расположение мониторов: {}", names.join(", ")));
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn sample() -> Known {
        Known::Ready(
            serde_json::from_value(json!([
                {"name": "DP-3", "model": "GSM 27GR75Q", "key": "DP-3", "enabled": true,
                 "transform": "normal", "vrr": false, "mode": "2560x1440@239.97", "scale": 1.0,
                 "modes": ["2560x1440@59.951", "2560x1440@239.97", "1920x1080@60", "1920x1080@59.94"],
                 "x": 0, "y": 0, "width": 2560, "height": 1440,
                 "config": {"mode": "2560x1440@240", "position": [0, 0]}},
                {"name": "HDMI-A-1", "mode": "1920x1080@60", "modes": ["1920x1080@60"],
                 "scale": 1.1, "x": -1920, "y": 0, "width": 1746, "height": 982},
                {"name": "DP-1", "model": "DEL U2720Q", "key": "DEL U2720Q", "enabled": false,
                 "transform": "90", "scale": 1.0, "x": 0, "y": 0, "width": 0, "height": 0},
            ]))
            .unwrap(),
        )
    }

    #[test]
    fn modes_are_split_into_size_and_rate() {
        let Known::Ready(list) = sample() else {
            unreachable!()
        };
        assert_eq!(list[0].sizes(), ["2560x1440", "1920x1080"]);
        let rates: Vec<String> = (list[0].options("rate").into_iter())
            .map(|(label, _)| label)
            .collect();
        assert_eq!(rates, ["240 Гц", "59,95 Гц"]);
        assert_eq!(list[0].now("rate"), "240 Гц");
        assert_eq!(hertz(59.94), "59,94 Гц");
        // Близкие частоты не сливаются: иначе вторую не выбрать.
        let mut close = list[1].clone();
        close.modes.push("1920x1080@59.97".into());
        let labels: Vec<String> = (close.options("rate").into_iter())
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["60 Гц", "59,97 Гц"]);
        assert_eq!(close.now("rate"), labels[0]);
        // Свой масштаб из конфига — тоже в списке.
        assert!(list[1].options("scale").iter().any(|(l, _)| l == "110 %"));
    }

    #[test]
    fn monitor_is_kept_by_connector_or_model() {
        let Known::Ready(list) = sample() else {
            unreachable!()
        };
        let keys: Vec<&str> = list.iter().map(Monitor::key).collect();
        // Второй — от Alchemist, который ещё не называл `key`.
        assert_eq!(keys, ["DP-3", "HDMI-A-1", "DEL U2720Q"]);
        assert!(list[1].enabled && !list[2].enabled);
        assert_eq!(list[2].now("transform"), "90°");
        assert_eq!(list[1].now("transform"), "обычно");
        assert_eq!(path(&["DP-3", "mode"]), "outputs.DP-3.mode");
        let key = path(&["DEL U2720Q", "mode"]);
        let parts = sal::parse_key(&key).unwrap();
        assert_eq!(parts, ["outputs", "DEL U2720Q", "mode"]);
    }

    #[test]
    fn place_is_typed_with_comma_or_space() {
        assert_eq!(typed_place("1920, 0"), Some((1920, 0)));
        assert_eq!(typed_place(" -1920 40 "), Some((-1920, 40)));
        assert_eq!(typed_place("1920"), None);
        assert_eq!(typed_place("1, 2, 3"), None);
        assert_eq!(typed_place("слева"), None);
    }

    #[test]
    fn dropped_monitor_touches_its_neighbor() {
        let big = Rect::new(0.0, 0.0, 2560.0, 1440.0);
        let small = |x: f64, y: f64| Rect::from_origin_size((x, y), (1920.0, 1080.0));
        // Почти вровень с верхним краем — вровень.
        assert_eq!(
            attach(small(2700.0, 30.0), &[big], 60.0),
            Point::new(2560.0, 0.0)
        );
        // Далеко от краёв — на той высоте, где отпустили.
        assert_eq!(
            attach(small(2700.0, 700.0), &[big], 60.0),
            Point::new(2560.0, 700.0)
        );
        // Бросили поверх — встал рядом, не заходя.
        let at = attach(small(-300.0, 100.0), &[big], 60.0);
        assert!(small(at.x, at.y).intersect(big).area() < 1.0, "{at:?}");
        // Место справа занято — встал не на соседа.
        let row = [big, small(2560.0, 0.0)];
        let at = attach(small(2600.0, 0.0), &row, 60.0);
        assert!(
            row.iter()
                .all(|o| small(at.x, at.y).intersect(*o).area() < 1.0)
        );
        assert_eq!(attach(small(5.0, 5.0), &[], 60.0), Point::new(5.0, 5.0));
    }
}
