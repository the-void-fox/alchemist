//! Раздел «Анимации»: общий выключатель, дерево слоёв двух программ и
//! выбранный слой — график, раскадровка, длительность, кривая.

use std::time::Duration;

use mercurius::{
    layout::{Align, Group},
    shell::{Shell, SurfaceId},
    text::TextStyle,
    ui::Ui,
    widget::{Key, KeyName, Mods, Response},
    widgets::{Button, Choice, Label, Slider, Toggle},
};
use serde_json::{Value, json};
use transmutatio::{Curve, MotionConfig};

use super::{
    Settings, Snapshot,
    model::Section,
    motion::{
        self, CURVES, DEFAULT, Layer, MAX_MS, Owner, SLIDE, SLIDES, Stack, Windows, curve_button,
        curve_name, key,
    },
    motion_view::{LayerRow, MotionView},
    named,
    widgets::{CONTROL_W, GlyphButton, Locked},
};

/// Виджеты раздела, которые переживают пересборку: захват ползунка,
/// движение подсветки, точка на графике.
pub const KEPT: [&str; 9] = [
    VIEW,
    ALL,
    SLOW,
    ENABLED,
    DURATION,
    CURVE,
    SPRING,
    DIRECTION,
    super::looks::ID,
];
const VIEW: &str = "motion:view";
const ALL: &str = "motion:all";
const SLOW: &str = "motion:slowdown";
const ENABLED: &str = "motion:enabled";
const DURATION: &str = "motion:duration";
const CURVE: &str = "motion:curve";
const SPRING: &str = "motion:spring";
const DIRECTION: &str = "motion:slide";
/// Кнопка слоя: `layer:alchemist:open`.
pub const LAYER: &str = "layer:";

/// Что известно о слоях Alchemist.
#[derive(Default)]
pub enum Known {
    /// Раздел ещё не открывали.
    #[default]
    Idle,
    Loading,
    Ready(Windows),
    /// Alchemist не ответил: причина.
    Down(String),
}

/// Состояние раздела.
pub struct State {
    pub windows: Known,
    /// Выбранный слой.
    owner: Owner,
    name: String,
    /// В узком окне выбранный слой свёрнут повторным щелчком.
    folded: bool,
}

#[cfg(test)]
impl State {
    pub fn fold(&mut self, folded: bool) {
        self.folded = folded;
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            windows: Known::Idle,
            owner: Owner::Alchemist,
            name: "open".into(),
            folded: false,
        }
    }
}

/// Ответ потока, который спрашивал Alchemist.
pub struct Reply(pub Result<Windows, String>);

fn ask() -> Result<Windows, String> {
    if crate::alchemist::socket().is_none() {
        return Err("нет сокета".into());
    }
    let reply = crate::alchemist::request(&json!("animations")).map_err(|e| format!("{e:#}"))?;
    motion::parse_windows(&reply)
}

/// Собранное на одну пересборку.
struct Scene<'a> {
    windows: Option<&'a Windows>,
    /// `animations` из Соли Alchemist.
    salt: Option<Value>,
    alchemist: Stack,
    mercurius: Stack,
    layer: Layer,
}

impl Scene<'_> {
    fn stack(&self, owner: Owner) -> &Stack {
        match owner {
            Owner::Alchemist => &self.alchemist,
            Owner::Mercurius => &self.mercurius,
        }
    }
}

/// `animations` из Соли Alchemist, без закреплённого в Nix.
pub fn salt_of(values: Option<&sal::Values>) -> Option<Value> {
    let all = values?.unlocked().ok()?;
    all.get(Owner::Alchemist.root()).cloned()
}

/// Сколько в разделе выборов у Alchemist.
pub fn count(salt: Option<&Value>) -> usize {
    match salt {
        Some(Value::Object(map)) => map.values().map(|v| count(Some(v))).sum(),
        Some(Value::Null) | None => 0,
        Some(_) => 1,
    }
}

/// Чья Соль.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    Mercurius,
    Alchemist,
    /// Опции NixOS.
    System,
}

impl From<Owner> for Store {
    fn from(owner: Owner) -> Self {
        match owner {
            Owner::Mercurius => Self::Mercurius,
            Owner::Alchemist => Self::Alchemist,
        }
    }
}

impl Settings {
    fn values_of(&self, owner: impl Into<Store>) -> Option<&sal::Values> {
        match owner.into() {
            Store::Alchemist => self.alchemist.as_ref(),
            Store::Mercurius => self.values.as_ref(),
            Store::System => self.system.as_ref(),
        }
    }

    pub(super) fn put_to(&mut self, owner: impl Into<Store>, key: &str, value: Value) {
        let result = match self.values_of(owner) {
            Some(values) => values.set(key, &value).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сохранить: {e}"),
        };
    }

    pub(super) fn forget_in(&mut self, owner: impl Into<Store>, key: &str) {
        let result = match self.values_of(owner) {
            Some(values) => values.forget(key).map(|_| ()).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.slid.clear();
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сбросить: {e}"),
        };
    }

    pub(super) fn lock_of(&self, owner: impl Into<Store>, key: &str) -> Option<String> {
        self.values_of(owner)?.locked(key).ok().flatten()
    }

    /// Спросить слои у Alchemist, в своём потоке. Прежний ответ остаётся на
    /// экране, пока нет нового.
    pub(super) fn fetch_animations(&mut self, shell: &mut Shell) {
        if !matches!(self.animations.windows, Known::Ready(_)) {
            self.animations.windows = Known::Loading;
        }
        let sender = shell.sender();
        let spawned = std::thread::Builder::new()
            .name("settings-animations".into())
            .spawn(move || {
                let _ = sender.send(Box::new(Reply(ask())));
            });
        if let Err(e) = spawned {
            self.animations.windows = Known::Down(e.to_string());
        }
    }

    pub(super) fn animations_reply(&mut self, reply: Result<Windows, String>) {
        self.animations.windows = match reply {
            Ok(windows) => Known::Ready(windows),
            Err(why) => Known::Down(why),
        };
    }

    fn scene(&self, ui: &Ui, snap: &Snapshot) -> Scene<'_> {
        let windows = match &self.animations.windows {
            Known::Ready(windows) => Some(windows),
            _ => None,
        };
        let salt = salt_of(self.alchemist.as_ref());
        let alchemist = windows
            .map(|w| Stack::alchemist(w, salt.as_ref()))
            .unwrap_or_default();
        let mercurius = Stack::mercurius(&ui.theme.motion, &snap.config.motion);
        // Окна неизвестны, а выбрано окно — показать общее оболочки.
        let shell = motion::mercurius_layers(&mercurius);
        let chosen = windows
            .map(motion::alchemist_layers)
            .unwrap_or_default()
            .into_iter()
            .chain(shell.iter().cloned())
            .find(|l| l.owner == self.animations.owner && l.name == self.animations.name);
        let layer = chosen.unwrap_or_else(|| shell[0].clone());
        Scene {
            windows,
            salt,
            alchemist,
            mercurius,
            layer,
        }
    }

    pub(super) fn animations_view(&self, ui: &mut Ui, snap: &Snapshot) {
        let scene = self.scene(ui, snap);
        self.common_view(ui, snap, &scene);
        self.looks_view(ui, snap);
        // Двум колонкам тесно: слой раскрывается под своей строкой.
        if self.narrow {
            ui.group(Group::column().shrinkable().gap(24.0), |ui| {
                self.tree_view(ui, snap, &scene);
            });
            return;
        }
        ui.group(
            Group::row().shrinkable().gap(40.0).align(Align::Start),
            |ui| {
                ui.group(Group::column().shrinkable().grow().gap(24.0), |ui| {
                    self.tree_view(ui, snap, &scene);
                });
                ui.group(Group::column().shrinkable().grow().gap(16.0), |ui| {
                    self.layer_view(ui, snap, &scene);
                });
            },
        );
    }

    /// Карточка сверху: включены ли анимации у всех и замедление.
    fn common_view(&self, ui: &mut Ui, snap: &Snapshot, scene: &Scene) {
        let motion = scene.mercurius.motion(DEFAULT);
        let salted = |field: &str| {
            snap.salt.has(&key(Owner::Mercurius, DEFAULT, field))
                || pointer(scene.salt.as_ref(), DEFAULT, field)
        };
        let lock = |field: &str| {
            [Owner::Mercurius, Owner::Alchemist]
                .into_iter()
                .find_map(|owner| self.lock_of(owner, &key(owner, DEFAULT, field)))
        };
        let locked = lock("enabled").is_some();
        let slow_locked = lock("slowdown").is_some();
        let switch = |ui: &mut Ui| {
            if locked {
                ui.push(Label::new("motion:all:lock", "⊣").muted());
            } else {
                ui.push_kept(Toggle::new(ALL, "Анимации", motion.enabled));
                set_toggle(ui, ALL, motion.enabled);
            }
            ui.group(Group::column().shrinkable().grow().gap(2.0), |ui| {
                let text = if motion.enabled {
                    "Анимации включены"
                } else {
                    "Анимации выключены"
                };
                ui.push(Label::new("motion:all:name", text).strong().shrink());
                ui.push(
                    Label::new("motion:all:help", "Выключить — у всех программ всё сразу")
                        .muted()
                        .shrink(),
                );
            });
        };
        let slow = |ui: &mut Ui| {
            ui.push(
                Label::new("motion:slow:name", "замедление")
                    .style(TextStyle::LABEL)
                    .faint(),
            );
            if !slow_locked {
                let at = motion::slow_at(motion.slowdown);
                ui.push_kept(Slider::new(SLOW, "Замедление", at).width(160.0));
                if let Some(slider) = ui.get_mut::<Slider>(SLOW) {
                    slider.set_value(at);
                }
            }
            ui.push(
                Label::new("motion:slow:value", &motion::slow_text(motion.slowdown))
                    .style(TextStyle::MONO)
                    .strong()
                    .reserve("×0,25"),
            );
        };
        let forget = |ui: &mut Ui| {
            ui.push(GlyphButton::new(
                "motion:all:forget",
                "↺",
                "Вернуть как в конфиге",
                salted("enabled") || salted("slowdown"),
            ));
        };
        // В узком окне замедление — вторым рядом.
        let card = if self.narrow {
            Group::column()
        } else {
            Group::row()
        };
        let card = card.card().outline().shrinkable().padding(20.0).gap(16.0);
        ui.group(card, |ui| {
            if self.narrow {
                ui.group(Group::row().shrinkable().gap(16.0), |ui| {
                    switch(ui);
                    forget(ui);
                });
                ui.group(Group::row().shrinkable().gap(16.0), |ui| slow(ui));
            } else {
                switch(ui);
                slow(ui);
                forget(ui);
            }
        });
    }

    fn tree_view(&self, ui: &mut Ui, snap: &Snapshot, scene: &Scene) {
        let heading = |ui: &mut Ui, id: &str, text: &str| {
            ui.push(
                Label::new(id, text)
                    .style(TextStyle::LABEL)
                    .muted()
                    .shrink(),
            );
        };
        ui.group(Group::column().shrinkable().gap(2.0), |ui| {
            heading(ui, "layers:windows", "окна · alchemist");
            match &self.animations.windows {
                Known::Ready(windows) => {
                    for layer in motion::alchemist_layers(windows) {
                        self.layer_row(ui, snap, scene, &layer);
                    }
                }
                Known::Down(why) => {
                    ui.push(Label::new("layers:down", "Alchemist не отвечает").faint());
                    ui.push(
                        Label::new("layers:why", why)
                            .style(TextStyle::LABEL)
                            .faint()
                            .shrink(),
                    );
                    ui.row(|ui| {
                        ui.push(Button::new("motion:refresh", "Спросить ещё раз").label_style())
                            .spacer();
                    });
                }
                Known::Idle | Known::Loading => {
                    ui.push(Label::new("layers:wait", "Спрашиваю Alchemist…").faint());
                }
            }
        });
        ui.group(Group::column().shrinkable().gap(2.0), |ui| {
            heading(ui, "layers:shell", "оболочка · mercurius");
            for layer in motion::mercurius_layers(&scene.mercurius) {
                self.layer_row(ui, snap, scene, &layer);
            }
        });
        ui.group(Group::column().shrinkable().gap(2.0), |ui| {
            for (i, line) in [
                "↑ — своего нет, берётся из слоя выше.",
                "Для одного окна — [[rules]] у Alchemist,",
                "для одного виджета — [motion.\"#имя\"].",
            ]
            .into_iter()
            .enumerate()
            {
                ui.push(
                    Label::new(&format!("layers:help:{i}"), line)
                        .muted()
                        .shrink(),
                );
            }
        });
    }

    fn layer_row(&self, ui: &mut Ui, snap: &Snapshot, scene: &Scene, layer: &Layer) {
        let stack = scene.stack(layer.owner);
        let motion = stack.motion(&layer.name);
        let root = layer.name == DEFAULT;
        // У видов окон своя длительность есть всегда, хоть и в коде: общее
        // её меняет, только если задано.
        let has = |l: &MotionConfig| l.duration.is_some();
        let own = has(&stack.own(&layer.name));
        let inherited = !root && !own && stack.source(&layer.name, has).is_some();
        let value = if !motion.enabled {
            "выкл".into()
        } else if root && layer.owner == Owner::Alchemist && !own {
            curve_name(motion.curve)
        } else {
            format!("{} мс", motion.duration.as_millis())
        };
        let salted = match layer.owner {
            Owner::Alchemist => {
                let salt = scene.salt.as_ref();
                salt.is_some_and(|s| s.get(&layer.name).is_some())
            }
            Owner::Mercurius => {
                let path = [Owner::Mercurius.root(), layer.name.as_str()];
                snap.salt.has(&sal::key(&path))
            }
        };
        let selected = scene.layer.owner == layer.owner && scene.layer.name == layer.name;
        ui.push(
            LayerRow::new(
                &format!("{LAYER}{}:{}", layer.owner.id(), layer.name),
                &layer.title,
                &value,
            )
            .root(root)
            .salted(salted)
            .inherited(inherited)
            .selected(selected),
        );
        if self.narrow && selected && !self.animations.folded {
            let open = Group::column().shrinkable().inset(12.0, 12.0).gap(16.0);
            ui.group(open, |ui| self.layer_view(ui, snap, scene));
        }
    }

    /// Выбранный слой.
    fn layer_view(&self, ui: &mut Ui, snap: &Snapshot, scene: &Scene) {
        let layer = &scene.layer;
        let stack = scene.stack(layer.owner);
        let now = stack.motion(&layer.name);
        let config = stack.config_motion(&layer.name);
        let own = stack.own(&layer.name);
        let root = layer.name == DEFAULT;
        ui.group(Group::column().shrinkable().gap(4.0), |ui| {
            // В узком окне имя — в строке прямо над этим.
            if !self.narrow {
                ui.push(
                    Label::new("layer-title", &layer.title)
                        .style(TextStyle::DISPLAY.scale(2.6))
                        .strong()
                        .shrink(),
                );
            }
            let mut parts = vec![
                layer.owner.id().to_owned(),
                sal::key(&[layer.owner.root(), &layer.name]),
            ];
            let about = scene.windows.map_or("", |w| w.about(&layer.name));
            if layer.owner == Owner::Alchemist && !about.is_empty() {
                parts.push(about.into());
            }
            ui.push(
                Label::new("layer-sub", &parts.join(" · "))
                    .style(TextStyle::LABEL)
                    .faint()
                    .shrink(),
            );
        });
        ui.push_kept(MotionView::new(VIEW));
        if let Some(view) = ui.get_mut::<MotionView>(VIEW) {
            let id = format!("{}:{}", layer.owner.id(), layer.name);
            view.show(&id, now, layer.figure);
            view.set_low(self.narrow);
        }
        ui.group(Group::column().shrinkable().gap(0.0), |ui| {
            ui.separator();
            // Общий выключатель — в карточке сверху.
            if !root {
                let source =
                    self.help(stack, layer, own.enabled.is_some(), |l| l.enabled.is_some());
                let field = Field::new("enabled", ENABLED, "Включена", source);
                self.field_view(ui, snap, scene, field, |ui, lock| {
                    if lock {
                        let text = if now.enabled { "да" } else { "нет" };
                        ui.push(Locked::new("motion:enabled:locked", text, None));
                    } else {
                        ui.push_kept(Toggle::new(ENABLED, "Включена", now.enabled));
                        set_toggle(ui, ENABLED, now.enabled);
                    }
                });
            }
            // У «общего» Alchemist длительности нет: она у каждого вида своя.
            if !(root && layer.owner == Owner::Alchemist && own.duration.is_none()) {
                let mut help = self.help(stack, layer, own.duration.is_some(), |l| {
                    l.duration.is_some()
                });
                if now.duration != config.duration {
                    help = format!("В конфиге {} мс", config.duration.as_millis());
                }
                let field = Field::new("duration", DURATION, "Длительность", help);
                self.field_view(ui, snap, scene, field, |ui, lock| {
                    let ms = now.duration.as_millis() as f64;
                    let text = format!("{ms} мс");
                    if lock {
                        ui.push(Locked::new("motion:duration:locked", &text, None));
                        return;
                    }
                    ui.row(|ui| {
                        let width = CONTROL_W - 110.0;
                        ui.push_kept(
                            Slider::new(DURATION, "Длительность", ms / MAX_MS).width(width),
                        );
                        if let Some(slider) = ui.get_mut::<Slider>(DURATION) {
                            slider.set_value((ms / MAX_MS).min(1.0));
                            let was = config.duration.as_millis() as f64;
                            let mark = (was != ms).then_some((was / MAX_MS).min(1.0));
                            slider.set_mark(mark);
                        }
                        ui.push(
                            Label::new("motion:duration:value", &text)
                                .style(TextStyle::MONO)
                                .strong()
                                .reserve("0000 мс"),
                        );
                    });
                });
            }
            let mut help = self.help(stack, layer, own.curve.is_some(), |l| l.curve.is_some());
            let name = curve_name(now.curve);
            if now.curve != config.curve {
                help = format!("В конфиге {}", curve_name(config.curve));
            } else if curve_button(now.curve).is_none_or(|i| CURVES[i].1 != now.curve) {
                help = format!("{name} · {help}");
            }
            let field = Field::new("curve", CURVE, "Кривая", help);
            self.field_view(ui, snap, scene, field, |ui, lock| {
                if lock {
                    ui.push(Locked::new("motion:curve:locked", &name, None));
                    return;
                }
                let mut labels: Vec<&str> = CURVES.iter().map(|(label, _)| *label).collect();
                match curve_button(now.curve) {
                    Some(at) => {
                        ui.push_kept(Choice::new(CURVE, "Кривая", &labels, at).quiet());
                        set_choice(ui, CURVE, at);
                    }
                    // Своя Безье из конфига — пятой кнопкой, без сохранения
                    // виджета: у него другой набор кнопок.
                    None => {
                        labels.push("своя");
                        ui.push(Choice::new("motion:curve:own", "Кривая", &labels, 4).quiet());
                    }
                }
            });
            if let Curve::Spring(spring) = now.curve {
                let help = "0 % — встаёт без проскока".to_owned();
                let field = Field::new("curve", SPRING, "Упругость", help);
                self.field_view(ui, snap, scene, field, |ui, lock| {
                    let text = motion::spring_text(spring);
                    if lock {
                        ui.push(Locked::new("motion:spring:locked", &text, None));
                        return;
                    }
                    ui.row(|ui| {
                        let (width, at) = (CONTROL_W - 110.0, motion::spring_at(spring));
                        ui.push_kept(Slider::new(SPRING, "Упругость", at).width(width));
                        if let Some(slider) = ui.get_mut::<Slider>(SPRING) {
                            slider.set_value(at);
                            let was = match config.curve {
                                Curve::Spring(was) if was != spring => Some(was),
                                _ => None,
                            };
                            slider.set_mark(was.map(motion::spring_at));
                        }
                        ui.push(
                            Label::new("motion:spring:value", &text)
                                .style(TextStyle::MONO)
                                .strong()
                                .reserve("0000 мс"),
                        );
                    });
                });
            }
            if layer.owner == Owner::Alchemist
                && layer.name == "workspace"
                && let Some(windows) = scene.windows
            {
                self.slide_view(ui, scene, windows);
            }
        });
    }

    /// Куда уезжает стол: ключ рядом со слоями, а не в слое.
    fn slide_view(&self, ui: &mut Ui, scene: &Scene, windows: &Windows) {
        let now = windows.slide(scene.salt.as_ref());
        let config = windows.config_slide();
        let label = |value: &str| {
            (SLIDES.iter().find(|(_, v)| *v == value)).map_or("—", |(label, _)| label)
        };
        let key = sal::key(&[Owner::Alchemist.root(), SLIDE]);
        let lock = self.lock_of(Owner::Alchemist, &key);
        let salted = pointer_top(scene.salt.as_ref(), SLIDE);
        let help = if now != config {
            format!("В конфиге — {}", label(config))
        } else {
            "Куда уезжает прежний стол".into()
        };
        let row = Line {
            id: DIRECTION,
            name: "Направление",
            help: &help,
            salted,
            lock: lock.as_deref(),
        };
        line_view(ui, self.narrow, row, |ui, locked| {
            if locked {
                ui.push(Locked::new("motion:slide:locked", label(now), None));
                return;
            }
            let at = SLIDES.iter().position(|(_, v)| *v == now).unwrap_or(0);
            let labels = SLIDES.map(|(label, _)| label);
            ui.push_kept(Choice::new(DIRECTION, "Направление", &labels, at).quiet());
            set_choice(ui, DIRECTION, at);
        });
    }

    /// Пояснение: своё или откуда взято.
    fn help(
        &self,
        stack: &Stack,
        layer: &Layer,
        own: bool,
        set: impl Fn(&MotionConfig) -> bool,
    ) -> String {
        if own {
            return "Своё".into();
        }
        match stack.source(&layer.name, set) {
            Some(DEFAULT) => "↑ общее".into(),
            Some(name) => format!("↑ {name}"),
            None => "Как встроено".into(),
        }
    }

    fn field_view(
        &self,
        ui: &mut Ui,
        snap: &Snapshot,
        scene: &Scene,
        field: Field,
        control: impl FnOnce(&mut Ui, bool),
    ) {
        let layer = &scene.layer;
        let key = key(layer.owner, &layer.name, field.key);
        let salted = match layer.owner {
            Owner::Alchemist => pointer(scene.salt.as_ref(), &layer.name, field.key),
            Owner::Mercurius => snap.salt.has(&key),
        };
        let lock = self.lock_of(layer.owner, &key);
        let row = Line {
            id: field.id,
            name: field.name,
            help: &field.help,
            salted,
            lock: lock.as_deref(),
        };
        line_view(ui, self.narrow, row, control);
    }

    // Что делают ответы

    /// `Some(true)` — окно надо перестроить сразу, `None` — не из этого
    /// раздела. Записанное в Соль окно покажет само, когда её файл поменяется:
    /// до того тема прежняя, и выключатель прыгнул бы назад.
    pub(super) fn animations_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        response: &Response,
    ) -> Option<bool> {
        if let Some(rest) = id.strip_prefix(LAYER) {
            let (owner, name) = rest.split_once(':')?;
            let owner = match owner {
                "alchemist" => Owner::Alchemist,
                _ => Owner::Mercurius,
            };
            let state = &mut self.animations;
            let same = state.owner == owner && state.name == name;
            state.folded = self.narrow && same && !state.folded;
            state.owner = owner;
            state.name = name.into();
            self.slid.clear();
            // Раскрытое выше схлопнулось, это — выросло: показать целиком.
            if self.narrow
                && let Some(ui) = shell.ui(surface)
            {
                ui.scroll_range_into_view(id, &format!("{CURVE}:forget"));
            }
            return Some(true);
        }
        if id.starts_with(super::looks::ID) {
            return Some(self.looks_response(shell, response));
        }
        if !id.starts_with("motion:") {
            return None;
        }
        let shown = shell.ui(surface).map(|ui| ui.theme.clone())?;
        let mut text = |id: &str, text: String| {
            if let Some(label) = shell.ui(surface).and_then(|ui| ui.get_mut::<Label>(id)) {
                label.set_text(text);
            }
        };
        // Что показано, то и меняется: без Alchemist это слой оболочки.
        let known = matches!(self.animations.windows, Known::Ready(_));
        let (owner, name) = match self.animations.owner {
            Owner::Alchemist if !known => (Owner::Mercurius, DEFAULT.to_owned()),
            owner => (owner, self.animations.name.clone()),
        };
        let slide = sal::key(&[Owner::Alchemist.root(), SLIDE]);
        match (id, response) {
            (ALL, Response::Toggled(on)) => self.put_both("enabled", json!(on)),
            (SLOW, Response::Changed(at)) => {
                let slow = motion::slide_slow(*at);
                text("motion:slow:value", motion::slow_text(slow));
                let same = shown.motion.get(DEFAULT).and_then(|l| l.slowdown) == Some(slow);
                if self.slid.insert(SLOW, slow) != Some(slow) && !same {
                    self.put_both("slowdown", json!(slow));
                }
            }
            ("motion:all:forget", Response::Clicked) => {
                for owner in [Owner::Alchemist, Owner::Mercurius] {
                    for field in ["enabled", "slowdown"] {
                        self.forget_in(owner, &key(owner, DEFAULT, field));
                    }
                }
            }
            ("motion:refresh", Response::Clicked) => {
                self.fetch_animations(shell);
                return Some(true);
            }
            (ENABLED, Response::Toggled(on)) => {
                self.put_to(owner, &key(owner, &name, "enabled"), json!(on));
            }
            (DURATION, Response::Changed(at)) => {
                let ms = motion::slide_ms(*at);
                text("motion:duration:value", format!("{ms} мс"));
                if self.slid.insert(DURATION, ms as f64) != Some(ms as f64) {
                    self.put_to(owner, &key(owner, &name, "duration"), json!(ms));
                }
            }
            (CURVE | "motion:curve:own", Response::Selected(i)) => {
                if let Some((_, curve)) = CURVES.get(*i) {
                    self.put_to(owner, &key(owner, &name, "curve"), json!(curve));
                }
            }
            (SPRING, Response::Changed(at)) => {
                let spring = motion::slide_spring(*at);
                text("motion:spring:value", motion::spring_text(spring));
                if self.slid.insert(SPRING, spring.spring) != Some(spring.spring) {
                    let curve = json!(Curve::Spring(spring));
                    self.put_to(owner, &key(owner, &name, "curve"), curve);
                }
            }
            (DIRECTION, Response::Selected(i)) => {
                if let Some((_, value)) = SLIDES.get(*i) {
                    self.put_to(Owner::Alchemist, &slide, json!(value));
                }
            }
            ("motion:slide:forget", Response::Clicked) => {
                self.forget_in(Owner::Alchemist, &slide);
            }
            (id, Response::Clicked) => {
                let field = id
                    .strip_prefix("motion:")
                    .and_then(|id| id.strip_suffix(":forget"))?;
                // Упругость — часть кривой, своего ключа у неё нет.
                let field = if field == "spring" { "curve" } else { field };
                self.forget_in(owner, &key(owner, &name, field));
            }
            _ => {}
        }
        Some(false)
    }

    /// Общее для всех программ. Нет Alchemist — остаётся оболочка.
    fn put_both(&mut self, field: &str, value: Value) {
        let owner = Owner::Alchemist;
        self.put_to(owner, &key(owner, DEFAULT, field), value.clone());
        let failed = std::mem::take(&mut self.status);
        let owner = Owner::Mercurius;
        self.put_to(owner, &key(owner, DEFAULT, field), value);
        if self.status.is_empty() {
            self.status = failed;
        }
    }

    /// Пробел — проиграть, если им не печатают и не нажимают другое.
    pub(super) fn animations_key(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        key: &Key,
        now: Duration,
    ) -> bool {
        if key.name != KeyName::Space
            || key.mods != Mods::default()
            || self.section != Section::Animations
        {
            return false;
        }
        let Some(ui) = shell.ui(surface) else {
            return false;
        };
        if (ui.focused_id()).is_some_and(|id| !id.starts_with(LAYER) && id != "nav:animations") {
            return false;
        }
        let Some(view) = ui.get_mut::<MotionView>(VIEW) else {
            return false;
        };
        view.play(now);
        true
    }
}

/// Поле слоя: ключ, имя виджета, подпись и пояснение.
struct Field {
    key: &'static str,
    id: &'static str,
    name: &'static str,
    help: String,
}

impl Field {
    fn new(key: &'static str, id: &'static str, name: &'static str, help: String) -> Self {
        Self {
            key,
            id,
            name,
            help,
        }
    }
}

pub(super) struct Line<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub help: &'a str,
    pub salted: bool,
    pub lock: Option<&'a str>,
}

/// Строка справа от списка: ◆, подпись, выбор, ↺.
pub(super) fn line_view(
    ui: &mut Ui,
    narrow: bool,
    line: Line,
    control: impl FnOnce(&mut Ui, bool),
) {
    line_view_with(ui, narrow, line, control, |_| {});
}

/// То же, с тем, что стоит под строкой, до черты.
pub(super) fn line_view_with(
    ui: &mut Ui,
    narrow: bool,
    line: Line,
    control: impl FnOnce(&mut Ui, bool),
    below: impl FnOnce(&mut Ui),
) {
    let id = line.id;
    ui.group(Group::row().shrinkable().inset(0.0, 12.0).gap(12.0), |ui| {
        ui.push(
            Label::new(&format!("{id}:mark"), if line.salted { "◆" } else { "" })
                .style(TextStyle::SYMBOL.scale(0.6))
                .reserve("◆"),
        );
        let mut name = Label::new(&format!("{id}:name"), line.name).shrink();
        name.set_strong(line.salted);
        let help = match line.lock {
            Some(at) => format!("Закреплено в {at}"),
            None => line.help.to_owned(),
        };
        let help = Label::new(&format!("{id}:help"), &help).muted().shrink();
        named(ui, narrow, (name, help), |ui| {
            control(ui, line.lock.is_some());
        });
        ui.push(GlyphButton::new(
            &format!("{id}:forget"),
            "↺",
            "Вернуть как в конфиге",
            line.salted && line.lock.is_none(),
        ));
    });
    below(ui);
    ui.separator();
}

/// Есть ли в Соли Alchemist поле слоя.
fn pointer(salt: Option<&Value>, layer: &str, field: &str) -> bool {
    salt.and_then(|s| s.get(layer)?.get(field)).is_some()
}

fn pointer_top(salt: Option<&Value>, key: &str) -> bool {
    salt.and_then(|s| s.get(key)).is_some()
}

pub(super) fn set_toggle(ui: &mut Ui, id: &str, on: bool) {
    if let Some(toggle) = ui.get_mut::<Toggle>(id)
        && toggle.is_on() != on
    {
        toggle.set(on);
    }
}

pub(super) fn set_choice(ui: &mut Ui, id: &str, at: usize) {
    if let Some(choice) = ui.get_mut::<Choice>(id)
        && choice.selected() != at
    {
        choice.set_selected(at);
    }
}
