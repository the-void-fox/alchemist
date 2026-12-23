//! Ручки плагинов Alchemist: строки раздела «Плагины», которые описал сам
//! плагин (`alchemist_api::Knob`). Приложение не знает ни одного плагина:
//! ключ, имя, пояснение и вид выбора приходят в `alchemist msg plugins`, а
//! выбор ложится в Соль Alchemist — `<плагин>.<ключ>`.
//!
//! Так же описывают себя модули NixOS (`sal.system` в `modules/system/sal`):
//! их ручки — в `/etc/sal/system.json`, выбор — в Соли `system`, ключ там —
//! путь опции под `custom`.
//!
//! И ядро Alchemist: ручки `[input]` из `alchemist msg input`, в Соли —
//! `input.<ключ>`.

use mercurius::{
    layout::Group,
    shell::{Shell, SurfaceId},
    text::TextStyle,
    ui::Ui,
    widget::Response,
    widgets::{Button, Choice, Label, Slider, TextInput, Toggle},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Plugins, Settings, Snapshot,
    animations::{Line, Store, line_view_with},
    rows::{decimal, snap},
    widgets::{CONTROL_W, GlyphButton, Locked},
};

/// Начало имён всех виджетов ручек: `knob:frames:ring-width`.
pub const PREFIX: &str = "knob:";
/// Заголовок свёрнутой группы: дальше — её имя.
pub const FOLD: &str = "fold:";
/// Вместо имени плагина — у ручек NixOS: у плагина такого имени не бывает.
const SYSTEM: &str = "@system";
/// У ручек `[input]` «плагин» — сама таблица: так ключ Соли выходит верным.
const INPUT: &str = "input";

/// Ручки модулей NixOS; `None` — система собрана без них.
pub fn system() -> Option<Vec<KnobInfo>> {
    let dir = std::env::var_os("SAL_LOCKS_DIR").unwrap_or_else(|| "/etc/sal".into());
    let text = std::fs::read_to_string(std::path::Path::new(&dir).join("system.json")).ok()?;
    match serde_json::from_str(&text) {
        Ok(list) => Some(parse(list)),
        Err(e) => {
            tracing::warn!("system.json: {e}");
            None
        }
    }
}

/// Где лежит ручка и под каким ключом.
fn place(owner: &str, key: &str) -> (Store, String) {
    match owner {
        SYSTEM => (Store::System, key.to_owned()),
        plugin => (Store::Alchemist, format!("{plugin}.{key}")),
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct KnobInfo {
    /// Ключ в таблице плагина; вложенный — через точку.
    pub key: String,
    #[serde(default)]
    pub group: String,
    pub name: String,
    #[serde(default)]
    pub help: String,
    pub kind: Kind,
    /// Сколько вариантов [`Kind::Flags`] должно остаться включёнными.
    #[serde(default)]
    pub min: usize,
    /// Группа длинная: её строки свёрнуты под заголовок.
    #[serde(default)]
    pub fold: bool,
    /// Ключ переключателя, без которого группа ничего не значит, и как он
    /// стоит в системе — если самого его среди ручек нет.
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default, rename = "needs-active")]
    pub needs_active: Option<bool>,
    /// Значение в самом плагине; нет — плагин решает сам (цвет из темы).
    #[serde(default)]
    pub default: Option<Value>,
    /// Что задано в файлах конфига.
    #[serde(default)]
    pub config: Option<Value>,
    /// С чем собрана система: поменяли — ждёт rebuild. У плагинов нет, у
    /// них всё сразу.
    #[serde(default)]
    pub active: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Toggle,
    Number {
        min: f64,
        max: f64,
        step: f64,
        #[serde(default)]
        unit: String,
    },
    /// Подпись и значение.
    Choice(Vec<(String, String)>),
    /// Несколько из списка; значение — список строк.
    Flags(Vec<(String, String)>),
    Color,
    Text,
}

/// Ручки из ответа. Каких настройки не понимают (Alchemist новее) — тех не
/// показывают, остальные работают.
pub fn parse(values: Vec<Value>) -> Vec<KnobInfo> {
    (values.into_iter())
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(|k: &KnobInfo| match &k.kind {
            Kind::Number { min, max, step, .. } => min < max && *step > 0.0,
            Kind::Choice(options) => !options.is_empty(),
            Kind::Flags(options) => !options.is_empty() && k.min <= options.len(),
            _ => true,
        })
        .collect()
}

impl KnobInfo {
    /// Что без Соли: конфиг, а нет в нём — сам плагин.
    fn base(&self) -> Option<&Value> {
        self.config.as_ref().or(self.default.as_ref())
    }

    fn salted<'a>(&self, salt: Option<&'a Value>, owner: &str) -> Option<&'a Value> {
        let (_, path) = place(owner, &self.key);
        path.split('.').try_fold(salt?, |v, part| v.get(part))
    }

    /// Выбор ещё не в системе.
    fn waits(&self, now: Option<&Value>) -> bool {
        self.active.is_some() && self.active.as_ref() != now
    }

    /// Плагин ждёт целое число.
    fn whole(&self) -> bool {
        (self.default.as_ref().or(self.config.as_ref())).is_some_and(|v| v.is_i64() || v.is_u64())
    }

    /// Число с ползунка — как его писать в Соль.
    fn number(&self, n: f64) -> Value {
        if self.whole() {
            json!(n.round() as i64)
        } else {
            json!(n)
        }
    }

    /// Значение словами: «в конфиге …», закреплённое.
    fn show(&self, value: Option<&Value>) -> String {
        let Some(value) = value else {
            return "само".into();
        };
        match &self.kind {
            Kind::Toggle if value.as_bool() == Some(true) => "включено".into(),
            Kind::Toggle => "выключено".into(),
            Kind::Number { unit, .. } => with_unit(value.as_f64().unwrap_or(0.0), unit),
            Kind::Choice(options) => (options.iter())
                .find(|(_, v)| value == v.as_str())
                .map_or("—".into(), |(label, _)| label.clone()),
            Kind::Flags(options) => {
                let labels: Vec<&str> = (strings(Some(value)).into_iter())
                    .map(|value| {
                        (options.iter())
                            .find(|(_, v)| v == value)
                            .map_or(value, |(label, _)| label)
                    })
                    .collect();
                if labels.is_empty() {
                    "ничего".into()
                } else {
                    labels.join(", ")
                }
            }
            Kind::Color | Kind::Text => value.as_str().unwrap_or("—").into(),
        }
    }

    /// Список после щелчка по варианту `at`: известные — в порядке
    /// описания, за ними незнакомые из `now`, чтобы не потерять.
    fn flipped(&self, now: Option<&Value>, at: usize, on: bool) -> Result<Value, String> {
        let Kind::Flags(options) = &self.kind else {
            return Err("у ручки нет списка".into());
        };
        let now = strings(now);
        let known: Vec<&str> = (options.iter().enumerate())
            .filter(|(i, (_, v))| {
                if *i == at {
                    on
                } else {
                    now.contains(&v.as_str())
                }
            })
            .map(|(_, (_, v))| v.as_str())
            .collect();
        if !on && known.len() < self.min {
            return Err(match self.min {
                1 => "Хотя бы один должен остаться включённым".into(),
                min => format!("Включёнными должны остаться не меньше {min}"),
            });
        }
        let unknown = (now.iter()).filter(|n| options.iter().all(|(_, v)| v != *n));
        Ok(json!(
            known.iter().chain(unknown).copied().collect::<Vec<_>>()
        ))
    }

    /// Подходит ли под запрос (уже строчными): имя, пояснение, группа и
    /// подписи вариантов.
    fn found(&self, query: &str) -> bool {
        let options: &[(String, String)] = match &self.kind {
            Kind::Choice(options) | Kind::Flags(options) => options,
            _ => &[],
        };
        [&self.name, &self.help, &self.group]
            .into_iter()
            .chain(options.iter().map(|(label, _)| label))
            .any(|text| text.to_lowercase().contains(query))
    }

    /// Что поле ввода пишет в Соль: `None` — пусто, вернуть как было.
    fn typed(&self, text: &str) -> Result<Option<Value>, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        if self.kind == Kind::Color && !is_color(text) {
            return Err(format!("«{text}» — не цвет: нужно #rrggbb или #rrggbbaa"));
        }
        Ok(Some(json!(text)))
    }
}

/// Включено ли то, без чего группа ничего не значит.
fn needed(knobs: &[KnobInfo], of: &KnobInfo, salt: Option<&Value>, owner: &str) -> bool {
    let Some(key) = &of.needs else {
        return true;
    };
    let known = knobs.iter().find(|k| k.key == *key);
    (known.and_then(|k| k.salted(salt, owner).or(k.base())))
        .and_then(Value::as_bool)
        .or(of.needs_active)
        .unwrap_or(true)
}

/// Строки из списка; не список — пусто.
fn strings(value: Option<&Value>) -> Vec<&str> {
    (value.and_then(Value::as_array).into_iter().flatten())
        .filter_map(Value::as_str)
        .collect()
}

/// Ручки, подходящие под запрос, без учёта регистра.
pub fn matching(knobs: &[KnobInfo], query: &str) -> Vec<KnobInfo> {
    let query = query.trim().to_lowercase();
    (knobs.iter().filter(|k| k.found(&query)))
        .cloned()
        .collect()
}

/// Цвет, как его понимает Alchemist: короткая запись `#rgb` не годится.
fn is_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

fn with_unit(n: f64, unit: &str) -> String {
    match unit {
        "" => decimal(n),
        // 10800 с никто не читает: «3 ч».
        "с" if n >= 60.0 => {
            let n = n.round() as u64;
            [(n / 3600, "ч"), (n / 60 % 60, "мин"), (n % 60, "с")]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, unit)| format!("{n} {unit}"))
                .collect::<Vec<_>>()
                .join(" ")
        }
        unit => format!("{} {unit}", decimal(n)),
    }
}

/// `knob:frames:color=…:forget` → плагин и ключ.
fn target(id: &str) -> Option<(&str, &str)> {
    let (plugin, key) = id.strip_prefix(PREFIX)?.split_once(':')?;
    let key = key.split_once('=').map_or(key, |(key, _)| key);
    Some((plugin, key.split(':').next()?))
}

impl Settings {
    /// Раздел «Система».
    pub(super) fn system_view(&self, ui: &mut Ui, snap: &Snapshot) {
        #[cfg(feature = "settings-rebuild")]
        self.rebuild_view(ui, snap);
        match self.system_knobs.as_deref() {
            Some(knobs) if !knobs.is_empty() => {
                let inside = Group::column().shrinkable().gap(0.0);
                ui.group(inside, |ui| self.knobs_view(ui, snap, SYSTEM, knobs));
            }
            _ => {
                let text = "Модули NixOS ничего не описали: нет /etc/sal/system.json";
                ui.push(Label::new("system:none", text).faint().shrink());
            }
        }
    }

    /// Сколько выбранного ещё не в системе.
    #[cfg(feature = "settings-rebuild")]
    pub(super) fn waiting_knobs(&self, snap: &Snapshot) -> usize {
        (self.system_knobs.iter().flatten())
            .filter(|k| k.waits(k.salted(snap.system.as_ref(), SYSTEM).or(k.base())))
            .count()
    }

    /// Всё, что выбрано в «Системе», — как в конфиге.
    pub(super) fn forget_system(&mut self) {
        let keys: Vec<String> = (self.system_knobs.iter().flatten())
            .map(|k| k.key.clone())
            .collect();
        let mut failed = String::new();
        for key in keys {
            self.forget_in(Store::System, &key);
            if !self.status.is_empty() {
                failed = std::mem::take(&mut self.status);
            }
        }
        self.knob_last = None;
        self.status = failed;
    }

    /// Ручки под запрос поиска: откуда и какие. Плагины — только
    /// включённые, как в своём разделе.
    pub(super) fn found_knobs(&self) -> Vec<(&str, &str, Vec<KnobInfo>)> {
        let system = (self.system_knobs.as_deref()).map(|k| ("Система", SYSTEM, k));
        let plugins = match &self.plugins {
            Plugins::Ready(list) => list.as_slice(),
            _ => &[],
        };
        let plugins = (plugins.iter())
            .filter(|p| p.enabled)
            .map(|p| (p.name.as_str(), p.name.as_str(), p.knobs.as_slice()));
        let input =
            (self.input_knobs.as_ref().ok()).map(|k| ("Клавиши и мышь", INPUT, k.as_slice()));
        (system.into_iter().chain(input).chain(plugins))
            .map(|(title, owner, knobs)| (title, owner, matching(knobs, &self.query)))
            .filter(|(_, _, knobs)| !knobs.is_empty())
            .collect()
    }

    /// Раздел «Клавиши и мышь».
    pub(super) fn input_view(&self, ui: &mut Ui, snap: &Snapshot) {
        // Ответ есть — обновлять незачем: файлы конфига и Соль видны сразу.
        if !matches!(
            (&self.plugins, &self.input_knobs),
            (Plugins::Ready(_), Ok(_))
        ) {
            ui.group(Group::row().shrinkable().gap(16.0), |ui| {
                ui.spacer();
                ui.push(Button::new("plugins:refresh", "Обновить").label_style());
            });
        }
        let (title, why) = match (&self.plugins, &self.input_knobs) {
            (Plugins::Idle | Plugins::Loading, _) => ("Спрашиваю Alchemist…", ""),
            (Plugins::Down(why), _) | (Plugins::Ready(_), Err(why)) => {
                ("Alchemist не отвечает", why.as_str())
            }
            (Plugins::Ready(_), Ok(knobs)) => {
                let inside = Group::column().shrinkable().gap(0.0);
                ui.group(inside, |ui| self.knobs_view(ui, snap, INPUT, knobs));
                return;
            }
        };
        ui.push(Label::new("input:wait", title).faint());
        if !why.is_empty() {
            let why = Label::new("input:why", why).style(TextStyle::LABEL);
            ui.push(why.faint().shrink());
        }
    }

    /// Всё, что выбрано в «Клавишах и мыши», — как в конфиге.
    pub(super) fn forget_input(&mut self) {
        self.knob_last = None;
        self.forget_in(Store::Alchemist, INPUT);
    }

    /// Строки ручек плагина под его выключателем.
    pub(super) fn knobs_view(&self, ui: &mut Ui, snap: &Snapshot, owner: &str, knobs: &[KnobInfo]) {
        let mut group = "";
        let mut hidden = false;
        // Найденное видно сразу.
        let searching = !self.query.trim().is_empty();
        for knob in knobs {
            let id = format!("{PREFIX}{owner}:{}", knob.key);
            let (store, path) = place(owner, &knob.key);
            let salt = match store {
                Store::System => snap.system.as_ref(),
                _ => snap.windows.as_ref(),
            };
            if knob.group != group {
                group = &knob.group;
                hidden = knob.fold && !searching && !self.unfolded.contains(group);
                if knob.fold && !searching {
                    let all: Vec<_> = knobs.iter().filter(|k| k.group == group).collect();
                    let on = (all.iter())
                        .filter(|k| k.salted(salt, owner).or(k.base()) == Some(&Value::Bool(true)))
                        .count();
                    let sign = if hidden { "▸" } else { "▾" };
                    let state = if needed(knobs, knob, salt, owner) {
                        format!("{on} из {}", all.len())
                    } else {
                        "выключено".into()
                    };
                    let text = format!("{sign} {group} · {state}");
                    let above = Group::column().shrinkable().inset(0.0, 6.0);
                    ui.group(above, |ui| {
                        ui.push(Button::new(&format!("{FOLD}{group}"), &text).label_style());
                    });
                    if hidden {
                        continue;
                    }
                } else {
                    let title = Label::new(&format!("{id}:group"), group);
                    let above = Group::column().shrinkable().inset(0.0, 10.0);
                    ui.group(above, |ui| {
                        ui.push(title.style(TextStyle::LABEL).faint());
                    });
                }
            }
            if hidden {
                continue;
            }
            let salted = knob.salted(salt, owner);
            let now = salted.or(knob.base());
            // Пока ждёт, важно это, а не пояснение: вместе не помещаются.
            let mut help = if knob.waits(now) {
                "ждёт rebuild".to_owned()
            } else {
                knob.help.clone()
            };
            if salted.is_some() {
                let was = format!("в конфиге {}", knob.show(knob.base()));
                help = if help.is_empty() {
                    was
                } else {
                    format!("{help} · {was}")
                };
            }
            if let Some((_, why)) = self.knob_error.as_ref().filter(|(of, _)| *of == id) {
                help.clone_from(why);
            }
            let lock = self.lock_of(store, &path);
            let line = Line {
                id: &id,
                name: &knob.name,
                help: &help,
                salted: salted.is_some(),
                lock: lock.as_deref(),
            };
            let control = |ui: &mut Ui, locked| {
                if locked {
                    let text = knob.show(now);
                    ui.push(Locked::new(&format!("{id}:locked"), &text, None));
                } else {
                    knob_control(ui, &id, knob, now, salted.is_some());
                }
            };
            line_view_with(ui, self.narrow, line, control, |ui| {
                if lock.is_none() {
                    flag_rows(ui, &id, knob, now);
                }
            });
        }
    }

    /// Ответ виджета ручки. `true` — перестроить сразу; записанное в Соль
    /// окно покажет само, когда её файл поменяется.
    pub(super) fn knob_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        response: Response,
    ) -> bool {
        let Some((plugin, key)) = target(id) else {
            return false;
        };
        let knobs = match (&self.plugins, plugin) {
            (_, SYSTEM) => self.system_knobs.as_deref(),
            (_, INPUT) => self.input_knobs.as_deref().ok(),
            (Plugins::Ready(list), _) => {
                (list.iter().find(|p| p.name == plugin)).map(|p| p.knobs.as_slice())
            }
            _ => None,
        };
        let knob = knobs.and_then(|knobs| knobs.iter().find(|k| k.key == key));
        let Some(knob) = knob.cloned() else {
            return false;
        };
        let (store, path) = place(plugin, key);
        let flags = matches!(knob.kind, Kind::Flags(_));
        let value = match (&knob.kind, response) {
            (_, Response::Clicked) if id.ends_with(":forget") => None,
            // Выбор с «само» впереди: см. [`knob_control`].
            (Kind::Toggle | Kind::Choice(_), Response::Selected(0)) if knob.base().is_none() => {
                None
            }
            (Kind::Toggle, Response::Selected(i)) => Some(json!(i == 1)),
            (Kind::Choice(options), Response::Selected(i)) if knob.base().is_none() => {
                match options.get(i - 1) {
                    Some((_, value)) => Some(json!(value)),
                    None => return false,
                }
            }
            (Kind::Toggle, Response::Toggled(on)) => Some(json!(on)),
            (Kind::Choice(options), Response::Selected(i)) => match options.get(i) {
                Some((_, value)) => Some(json!(value)),
                None => return false,
            },
            (Kind::Flags(_), Response::Toggled(on)) => {
                let Some(at) = flag_at(id) else {
                    return false;
                };
                let values = match store {
                    Store::System => &self.system,
                    _ => &self.alchemist,
                };
                let salt = values.as_ref().and_then(|v| v.unlocked().ok());
                let now = knob.salted(salt.as_ref(), plugin).or(knob.base());
                match knob.flipped(now, at, on) {
                    Ok(value) => Some(value),
                    Err(why) => {
                        self.knob_error = Some((format!("{PREFIX}{plugin}:{key}"), why));
                        return true;
                    }
                }
            }
            (
                Kind::Number {
                    min,
                    max,
                    step,
                    unit,
                },
                Response::Changed(at),
            ) => {
                let n = snap(at, *min, *max, *step);
                if let Some(label) = (shell.ui(surface))
                    .and_then(|ui| ui.get_mut::<Label>(&format!("{PREFIX}{plugin}:{key}:value")))
                {
                    label.set_text(with_unit(n, unit));
                }
                Some(knob.number(n))
            }
            (Kind::Color | Kind::Text, Response::Submitted(text)) => match knob.typed(&text) {
                Ok(value) => value,
                Err(why) => {
                    self.knob_error = Some((format!("{PREFIX}{plugin}:{key}"), why));
                    return true;
                }
            },
            _ => return false,
        };
        // Ползунок отвечает на каждое движение: одно и то же — не писать.
        let last = (path, value);
        // Список считается от того, что в Соли сейчас: его пишут всегда.
        if !flags && last.1.is_some() && self.knob_last.as_ref() == Some(&last) {
            return false;
        }
        match &last.1 {
            Some(value) => self.put_to(store, &last.0, value.clone()),
            None => self.forget_in(store, &last.0),
        }
        self.knob_last = Some(last);
        // Не сохранилось — причина внизу окна; прежняя ошибка поля — стереть.
        self.knob_error.take().is_some() || !self.status.is_empty()
    }
}

/// Номер варианта из `knob:frames:sides:flag:2`.
fn flag_at(id: &str) -> Option<usize> {
    id.rsplit_once(":flag:")?.1.parse().ok()
}

/// Под строкой «несколько из списка» — по выключателю на вариант.
fn flag_rows(ui: &mut Ui, id: &str, knob: &KnobInfo, now: Option<&Value>) {
    let Kind::Flags(options) = &knob.kind else {
        return;
    };
    let chosen = strings(now);
    for (i, (label, value)) in options.iter().enumerate() {
        let id = format!("{id}:flag:{i}");
        let on = chosen.contains(&value.as_str());
        ui.group(Group::row().shrinkable().inset(0.0, 4.0).gap(12.0), |ui| {
            // Места знака Соли и «↺» — как у обычной строки, но пустые.
            let mark = Label::new(&format!("{id}:mark"), "");
            ui.push(mark.style(TextStyle::SYMBOL.scale(0.6)).reserve("◆"));
            let mut name = Label::new(&format!("{id}:name"), label).shrink();
            name.set_strong(on);
            ui.push(name).spacer();
            ui.push_kept(Toggle::new(&id, label, on));
            ui.push(GlyphButton::new(&format!("{id}:none"), "↺", "", false));
        });
        super::animations::set_toggle(ui, &id, on);
    }
}

/// Выбор справа. Значение могло прийти и не из этого окна, поэтому
/// переживший пересборку виджет получает его заново.
fn knob_control(ui: &mut Ui, id: &str, knob: &KnobInfo, now: Option<&Value>, salted: bool) {
    // Значения нет ни в конфиге, ни по умолчанию: решает тот, кто применяет
    // (libinput). «Выключено» или первый вариант были бы неправдой.
    let unset = knob.base().is_none();
    match &knob.kind {
        Kind::Toggle | Kind::Choice(_) if unset => {
            let (labels, at): (Vec<&str>, usize) = match &knob.kind {
                Kind::Choice(options) => {
                    let at = options
                        .iter()
                        .position(|(_, v)| now.is_some_and(|n| n == v.as_str()));
                    let labels = options.iter().map(|(label, _)| label.as_str());
                    (
                        std::iter::once("само").chain(labels).collect(),
                        at.map_or(0, |i| i + 1),
                    )
                }
                _ => {
                    let at = now.and_then(Value::as_bool);
                    (
                        vec!["само", "вкл", "выкл"],
                        at.map_or(0, |on| if on { 1 } else { 2 }),
                    )
                }
            };
            // Своё имя: у выбора без «само» другое число вариантов.
            let id = format!("{id}:auto");
            ui.push_kept(Choice::new(&id, &knob.name, &labels, at).quiet());
            super::animations::set_choice(ui, &id, at);
        }
        // Выключатели — под строкой: [`flag_rows`].
        Kind::Flags(_) => {}
        Kind::Toggle => {
            let on = now.and_then(Value::as_bool).unwrap_or(false);
            ui.push_kept(Toggle::new(id, &knob.name, on));
            super::animations::set_toggle(ui, id, on);
        }
        Kind::Choice(options) => {
            let labels: Vec<&str> = options.iter().map(|(label, _)| label.as_str()).collect();
            let at = (options.iter())
                .position(|(_, v)| now.is_some_and(|now| now == v.as_str()))
                .unwrap_or(0);
            ui.push_kept(Choice::new(id, &knob.name, &labels, at).quiet());
            super::animations::set_choice(ui, id, at);
        }
        Kind::Number { min, max, unit, .. } => {
            let at = |n: f64| ((n - min) / (max - min)).clamp(0.0, 1.0);
            let number = |v: Option<&Value>| v.and_then(Value::as_f64);
            // Ползунок без значения стоит посередине и подписан «само».
            let value = number(now).unwrap_or((min + max) / 2.0);
            let label = match now {
                Some(_) => with_unit(value, unit),
                None => "само".into(),
            };
            ui.row(|ui| {
                let width = CONTROL_W - 110.0;
                ui.push_kept(Slider::new(id, &knob.name, at(value)).width(width));
                if let Some(slider) = ui.get_mut::<Slider>(id) {
                    slider.set_value(at(value));
                    slider.set_mark(salted.then(|| number(knob.base())).flatten().map(at));
                }
                ui.push(
                    Label::new(&format!("{id}:value"), &label)
                        .style(TextStyle::MONO)
                        .strong()
                        .reserve(if unit == "с" {
                            "0 ч 00 мин"
                        } else {
                            "0000 мс"
                        }),
                );
            });
        }
        Kind::Color | Kind::Text => {
            let text = now.and_then(Value::as_str).unwrap_or("");
            let hint = match knob.kind {
                Kind::Color => "#rrggbb",
                _ => "по умолчанию",
            };
            // Значение — в имени: поменялось — поле новое, нет — остаётся с
            // тем, что в нём успели набрать.
            let field = format!("{id}={text}");
            ui.push_kept(TextInput::new(&field, hint).style(TextStyle::MONO));
            if let Some(input) = ui.get_mut::<TextInput>(&field)
                && input.text().is_empty()
            {
                input.set_text(text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn knob(kind: Value, default: Value) -> KnobInfo {
        let value = json!({"key": "a.b", "name": "Ручка", "kind": kind, "default": default});
        parse(vec![value]).remove(0)
    }

    #[test]
    fn unknown_and_broken_knobs_are_skipped() {
        let list = parse(vec![
            json!({"key": "a", "name": "А", "kind": "toggle"}),
            json!({"key": "b", "name": "Б", "kind": "curve"}),
            json!({"key": "c", "name": "В", "kind": {"number": {"min": 1.0, "max": 1.0, "step": 1.0}}}),
            json!({"key": "d", "name": "Г", "kind": {"choice": [["нет", "none"]]}}),
        ]);
        let keys: Vec<&str> = list.iter().map(|k| k.key.as_str()).collect();
        assert_eq!(keys, ["a", "d"]);
    }

    #[test]
    fn value_goes_salt_config_plugin() {
        let mut k = knob(json!("toggle"), json!(false));
        assert_eq!(k.base(), Some(&json!(false)));
        k.config = Some(json!(true));
        assert_eq!(k.base(), Some(&json!(true)));
        let salt = json!({"mercury": {"a": {"b": false}}});
        assert_eq!(k.salted(Some(&salt), "mercury"), Some(&json!(false)));
        assert_eq!(k.salted(Some(&salt), "frames"), None);
        assert_eq!(k.show(k.base()), "включено");
    }

    #[test]
    fn system_knobs_are_options_and_wait_for_rebuild() {
        let mut k = knob(json!({"choice": [["а", "a"], ["б", "b"]]}), json!("a"));
        let salt = json!({"a": {"b": "b"}});
        assert_eq!(k.salted(Some(&salt), SYSTEM), Some(&json!("b")));
        assert_eq!(place(SYSTEM, "a.b"), (Store::System, "a.b".into()));
        assert_eq!(place("gap", "a.b"), (Store::Alchemist, "gap.a.b".into()));
        assert!(!k.waits(Some(&json!("b"))), "у плагинов всё сразу");
        k.active = Some(json!("a"));
        assert!(k.waits(Some(&json!("b"))) && !k.waits(Some(&json!("a"))));
        assert_eq!(target("knob:@system:a.b"), Some((SYSTEM, "a.b")));
    }

    #[test]
    fn long_times_are_told_in_hours_and_minutes() {
        assert_eq!(with_unit(30.0, "с"), "30 с");
        assert_eq!(with_unit(600.0, "с"), "10 мин");
        assert_eq!(with_unit(90.0, "с"), "1 мин 30 с");
        assert_eq!(with_unit(5400.0, "с"), "1 ч 30 мин");
        assert_eq!(with_unit(600.0, "мс"), "600 мс");
    }

    #[test]
    fn numbers_keep_their_type() {
        let kind = json!({"number": {"min": 0.0, "max": 10.0, "step": 1.0, "unit": "px"}});
        let whole = knob(kind.clone(), json!(8));
        assert_eq!(whole.number(3.0), json!(3));
        assert_eq!(whole.show(Some(&json!(3))), "3 px");
        let real = knob(kind, json!(0.5));
        assert_eq!(real.number(3.0), json!(3.0));
    }

    #[test]
    fn group_knows_whether_its_category_is_on() {
        let list = parse(vec![
            json!({"key": "a.enable", "name": "А", "kind": "toggle", "default": false}),
            json!({"key": "a.b", "name": "Б", "kind": "toggle", "needs": "a.enable"}),
            json!({"key": "c.d", "name": "В", "kind": "toggle",
                "needs": "c.enable", "needs-active": false}),
        ]);
        assert!(needed(&list, &list[0], None, SYSTEM));
        assert!(!needed(&list, &list[1], None, SYSTEM));
        assert!(!needed(&list, &list[2], None, SYSTEM));
        // Включили только что, rebuild ещё не было.
        let salt = json!({"a": {"enable": true}});
        assert!(needed(&list, &list[1], Some(&salt), SYSTEM));
    }

    #[test]
    fn flags_are_parsed() {
        let kind = json!({"flags": [["а", "a"], ["б", "b"]]});
        let list = parse(vec![
            json!({"key": "a", "name": "А", "kind": kind, "min": 1}),
            json!({"key": "b", "name": "Б", "kind": kind, "min": 3}),
            json!({"key": "c", "name": "В", "kind": {"flags": []}}),
        ]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].min, 1);
        assert_eq!(list[0].show(Some(&json!(["a", "b"]))), "а, б");
        assert_eq!(list[0].show(Some(&json!([]))), "ничего");
        assert_eq!(target("knob:frames:a:flag:1"), Some(("frames", "a")));
        assert_eq!(flag_at("knob:frames:a:flag:1"), Some(1));
    }

    #[test]
    fn flags_keep_the_order_the_last_one_and_unknown_values() {
        let options = json!({"flags": [["а", "a"], ["б", "b"], ["в", "c"]]});
        let mut k = knob(options, json!(["a"]));
        let now = json!(["новое", "c"]);
        assert_eq!(
            k.flipped(Some(&now), 0, true),
            Ok(json!(["a", "c", "новое"]))
        );
        assert_eq!(k.flipped(Some(&now), 2, false), Ok(json!(["новое"])));
        k.min = 1;
        // Незнакомое значение за включённый вариант не считается.
        assert!(k.flipped(Some(&now), 2, false).is_err());
        assert_eq!(k.flipped(None, 1, true), Ok(json!(["b"])));
    }

    #[test]
    fn search_looks_at_names_help_groups_and_options() {
        let list = parse(vec![json!({
            "key": "a", "group": "Размеры", "name": "Зазор", "help": "Между окнами",
            "kind": {"flags": [["Сверху", "top"]]},
        })]);
        for query in ["ЗАЗОР", "между", "размер", " сверху "] {
            assert_eq!(matching(&list, query).len(), 1, "{query}");
        }
        assert!(matching(&list, "top").is_empty(), "значения не ищутся");
    }

    #[test]
    fn typed_text_is_checked() {
        let color = knob(json!("color"), Value::Null);
        assert_eq!(color.typed(" #102030 "), Ok(Some(json!("#102030"))));
        assert_eq!(color.typed(""), Ok(None));
        assert!(color.typed("#12").is_err() && color.typed("красный").is_err());
        assert_eq!(
            knob(json!("text"), json!("foot")).typed("mercurius lock"),
            Ok(Some(json!("mercurius lock")))
        );
    }

    #[test]
    fn ids_name_the_plugin_and_the_key() {
        assert_eq!(target("knob:frames:gap"), Some(("frames", "gap")));
        assert_eq!(target("knob:frames:gap:forget"), Some(("frames", "gap")));
        assert_eq!(
            target("knob:mercury:drops.on=#102030"),
            Some(("mercury", "drops.on"))
        );
        assert_eq!(target("plugin:frames"), None);
    }
}
