//! Ручки плагинов Alchemist: строки раздела «Плагины», которые описал сам
//! плагин (`alchemist_api::Knob`). Приложение не знает ни одного плагина:
//! ключ, имя, пояснение и вид выбора приходят в `alchemist msg plugins`, а
//! выбор ложится в Соль Alchemist — `<плагин>.<ключ>`.

use mercurius::{
    layout::Group,
    shell::{Shell, SurfaceId},
    text::TextStyle,
    ui::Ui,
    widget::Response,
    widgets::{Choice, Label, Slider, TextInput, Toggle},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Plugins, Settings, Snapshot,
    animations::{Line, line_view},
    lists::PluginInfo,
    motion::Owner,
    rows::{decimal, snap},
    widgets::{CONTROL_W, Locked},
};

/// Начало имён всех виджетов ручек: `knob:frames:ring-width`.
pub const PREFIX: &str = "knob:";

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
    /// Значение в самом плагине; нет — плагин решает сам (цвет из темы).
    #[serde(default)]
    pub default: Option<Value>,
    /// Что задано в файлах конфига.
    #[serde(default)]
    pub config: Option<Value>,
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
            _ => true,
        })
        .collect()
}

impl KnobInfo {
    /// Что без Соли: конфиг, а нет в нём — сам плагин.
    fn base(&self) -> Option<&Value> {
        self.config.as_ref().or(self.default.as_ref())
    }

    fn salted<'a>(&self, salt: Option<&'a Value>, plugin: &str) -> Option<&'a Value> {
        let table = salt?.get(plugin)?;
        self.key.split('.').try_fold(table, |v, part| v.get(part))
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
            Kind::Color | Kind::Text => value.as_str().unwrap_or("—").into(),
        }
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

/// Цвет, как его понимает Alchemist: короткая запись `#rgb` не годится.
fn is_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

fn with_unit(n: f64, unit: &str) -> String {
    match unit {
        "" => decimal(n),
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
    /// Строки ручек плагина под его выключателем.
    pub(super) fn knobs_view(&self, ui: &mut Ui, snap: &Snapshot, plugin: &PluginInfo) {
        let mut group = "";
        for knob in &plugin.knobs {
            let id = format!("{PREFIX}{}:{}", plugin.name, knob.key);
            if knob.group != group {
                group = &knob.group;
                let title = Label::new(&format!("{id}:group"), group);
                let above = Group::column().shrinkable().inset(0.0, 10.0);
                ui.group(above, |ui| {
                    ui.push(title.style(TextStyle::LABEL).faint());
                });
            }
            let salted = knob.salted(snap.windows.as_ref(), &plugin.name);
            let now = salted.or(knob.base());
            let mut help = knob.help.clone();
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
            let lock = self.lock_of(Owner::Alchemist, &format!("{}.{}", plugin.name, knob.key));
            let line = Line {
                id: &id,
                name: &knob.name,
                help: &help,
                salted: salted.is_some(),
                lock: lock.as_deref(),
            };
            line_view(ui, self.narrow, line, |ui, locked| {
                if locked {
                    let text = knob.show(now);
                    ui.push(Locked::new(&format!("{id}:locked"), &text, None));
                } else {
                    knob_control(ui, &id, knob, now, salted.is_some());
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
        let Plugins::Ready(list) = &self.plugins else {
            return false;
        };
        let knob = (list.iter().find(|p| p.name == plugin))
            .and_then(|p| p.knobs.iter().find(|k| k.key == key));
        let Some(knob) = knob.cloned() else {
            return false;
        };
        let path = format!("{plugin}.{key}");
        let value = match (&knob.kind, response) {
            (_, Response::Clicked) if id.ends_with(":forget") => None,
            (Kind::Toggle, Response::Toggled(on)) => Some(json!(on)),
            (Kind::Choice(options), Response::Selected(i)) => match options.get(i) {
                Some((_, value)) => Some(json!(value)),
                None => return false,
            },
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
        if last.1.is_some() && self.knob_last.as_ref() == Some(&last) {
            return false;
        }
        match &last.1 {
            Some(value) => self.put_to(Owner::Alchemist, &last.0, value.clone()),
            None => self.forget_in(Owner::Alchemist, &last.0),
        }
        self.knob_last = Some(last);
        // Не сохранилось — причина внизу окна; прежняя ошибка поля — стереть.
        self.knob_error.take().is_some() || !self.status.is_empty()
    }
}

/// Выбор справа. Значение могло прийти и не из этого окна, поэтому
/// переживший пересборку виджет получает его заново.
fn knob_control(ui: &mut Ui, id: &str, knob: &KnobInfo, now: Option<&Value>, salted: bool) {
    match &knob.kind {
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
            let value = number(now).unwrap_or(*min);
            ui.row(|ui| {
                let width = CONTROL_W - 110.0;
                ui.push_kept(Slider::new(id, &knob.name, at(value)).width(width));
                if let Some(slider) = ui.get_mut::<Slider>(id) {
                    slider.set_value(at(value));
                    slider.set_mark(salted.then(|| number(knob.base())).flatten().map(at));
                }
                ui.push(
                    Label::new(&format!("{id}:value"), &with_unit(value, unit))
                        .style(TextStyle::MONO)
                        .strong()
                        .reserve("0000 мс"),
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
    fn numbers_keep_their_type() {
        let kind = json!({"number": {"min": 0.0, "max": 10.0, "step": 1.0, "unit": "px"}});
        let whole = knob(kind.clone(), json!(8));
        assert_eq!(whole.number(3.0), json!(3));
        assert_eq!(whole.show(Some(&json!(3))), "3 px");
        let real = knob(kind, json!(0.5));
        assert_eq!(real.number(3.0), json!(3.0));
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
