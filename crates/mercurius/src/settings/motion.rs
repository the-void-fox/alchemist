//! Раздел «Анимации», чистая логика: какие есть слои у Alchemist
//! (`[animations.*]`) и у Mercurius (`[motion.*]`), что у слоя своё, что
//! пришло от общего, и какой кривой отвечает кнопка.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use transmutatio::{Curve, Motion, MotionConfig, Named, Spring};

/// Чьи анимации.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Alchemist,
    Mercurius,
}

impl Owner {
    pub fn id(self) -> &'static str {
        match self {
            Self::Alchemist => "alchemist",
            Self::Mercurius => "mercurius",
        }
    }

    /// Таблица в конфиге и ключ в Соли.
    pub fn root(self) -> &'static str {
        match self {
            Self::Alchemist => "animations",
            Self::Mercurius => "motion",
        }
    }
}

/// Что движется на раскадровке.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    /// Появляется из чуть меньшего.
    Appear,
    /// Тает, становясь чуть меньше.
    Vanish,
    /// Едет вбок.
    Move,
    /// Растёт до нового размера.
    Resize,
    /// Один стол сменяет другой.
    Slide,
    /// Проявляется на месте.
    Fade,
    /// Вздрагивает и встаёт на место.
    Shake,
}

/// Слой, который можно выбрать в списке.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub owner: Owner,
    /// Имя в конфиге: `open`, `slider.move`.
    pub name: String,
    pub title: String,
    pub figure: Figure,
}

/// Имя «общего» слоя у обеих программ.
pub const DEFAULT: &str = "default";

const ALCHEMIST: [(&str, &str, Figure); 7] = [
    (DEFAULT, "Общее", Figure::Move),
    ("open", "Появление", Figure::Appear),
    ("close", "Закрытие", Figure::Vanish),
    ("move", "Перемещение", Figure::Move),
    ("resize", "Размер", Figure::Resize),
    ("workspace", "Смена стола", Figure::Slide),
    ("overlay", "Спецстол", Figure::Fade),
];

const MERCURIUS: [(&str, &str, Figure); 40] = [
    (DEFAULT, "Общее", Figure::Move),
    ("button", "Кнопка", Figure::Fade),
    ("slider.move", "Ползунок", Figure::Move),
    ("choice.move", "Выбор из кнопок", Figure::Move),
    ("select.unfold", "Список · раскрытие", Figure::Appear),
    ("select.pour", "Список · ртуть", Figure::Appear),
    ("select.fold", "Список · закрытие", Figure::Vanish),
    ("marker.move", "Подсветка раздела", Figure::Move),
    ("page.enter", "Страница · новая", Figure::Appear),
    ("page.leave", "Страница · прежняя", Figure::Vanish),
    ("page.flow", "Страница · ртуть", Figure::Move),
    ("input", "Поле ввода", Figure::Fade),
    ("scroll.move", "Прокрутка", Figure::Move),
    ("scroll.bar", "Полоса прокрутки", Figure::Fade),
    ("cell.text", "Текст на панели", Figure::Fade),
    ("bar.wave", "Волна панели", Figure::Fade),
    ("construct.sign", "Построение · знак", Figure::Appear),
    ("construct.lines", "Построение · линии", Figure::Move),
    ("construct.items", "Построение · части", Figure::Fade),
    ("construct.erase", "Построение · стирание", Figure::Vanish),
    ("calendar.move", "Календарь", Figure::Move),
    ("frames.dodge", "Имя окна на рамке", Figure::Move),
    ("launcher.open", "Лаунчер · появление", Figure::Appear),
    ("launcher.close", "Лаунчер · закрытие", Figure::Vanish),
    ("results.move", "Лаунчер · строка", Figure::Move),
    ("notification.open", "Уведомление", Figure::Appear),
    ("notification.move", "Уведомление · сдвиг", Figure::Move),
    (
        "notification.close",
        "Уведомление · закрытие",
        Figure::Vanish,
    ),
    ("center.open", "Центр уведомлений", Figure::Appear),
    ("center.close", "Центр · закрытие", Figure::Vanish),
    ("osd.open", "Громкость и яркость", Figure::Appear),
    ("askpass.open", "Окно пароля", Figure::Appear),
    ("permission.open", "Вопрос о доступе", Figure::Appear),
    ("meter.move", "Громкость · шкала", Figure::Move),
    ("lock.enter", "Блокировка · появление", Figure::Fade),
    ("lock.leave", "Блокировка · уход", Figure::Vanish),
    ("lock.dot", "Блокировка · ромб", Figure::Appear),
    ("lock.check", "Блокировка · проверка", Figure::Move),
    ("lock.turn", "Блокировка · поворот", Figure::Move),
    ("lock.shake", "Блокировка · вздрог", Figure::Shake),
];

/// Слои по имени, как в конфиге.
pub type Layers = BTreeMap<String, MotionConfig>;

/// Ответ `alchemist msg animations`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub struct Windows {
    /// Куда уезжает стол, если в Соли об этом ничего.
    config_slide: String,
    layers: Vec<WindowLayer>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct WindowLayer {
    name: String,
    about: String,
    base: MotionConfig,
    config: MotionConfig,
}

pub fn parse_windows(reply: &Value) -> Result<Windows, String> {
    serde_json::from_value(reply.clone()).map_err(|e| format!("ответ Alchemist не разобрать: {e}"))
}

/// Слои одной программы: что в коде, что в конфиге и что вместе с Солью.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stack {
    /// Своё начало у вида (у Mercurius — одно на всех, пусто).
    base: BTreeMap<String, Motion>,
    pub config: Layers,
    pub full: Layers,
}

impl Stack {
    pub fn mercurius(full: &Layers, config: &Layers) -> Self {
        Self {
            base: BTreeMap::new(),
            config: config.clone(),
            full: full.clone(),
        }
    }

    /// `salt` — таблица `animations` из Соли Alchemist. Своё Alchemist
    /// применит сам; здесь она накладывается ещё раз, чтобы ползунок не ждал
    /// ответа.
    pub fn alchemist(windows: &Windows, salt: Option<&Value>) -> Self {
        let mut out = Self::default();
        for layer in &windows.layers {
            let base = Motion::default().apply(&layer.base);
            out.base.insert(layer.name.clone(), base);
            out.config.insert(layer.name.clone(), layer.config.clone());
        }
        out.full = out.config.clone();
        for (name, value) in salt.and_then(Value::as_object).into_iter().flatten() {
            // `workspace-slide` — не слой; слой с ошибкой Alchemist пропустил.
            if let Ok(layer) = serde_json::from_value::<MotionConfig>(value.clone()) {
                out.full.entry(name.clone()).or_default().merge(&layer);
            }
        }
        out
    }

    /// Собрать анимацию `name`: общее → вид → вид.что.
    pub fn motion(&self, name: &str) -> Motion {
        self.resolve(&self.full, name)
    }

    /// То же без Соли.
    pub fn config_motion(&self, name: &str) -> Motion {
        self.resolve(&self.config, name)
    }

    fn resolve(&self, layers: &Layers, name: &str) -> Motion {
        let base = self.base.get(name).copied().unwrap_or_default();
        base.with(chain(name).iter().filter_map(|n| layers.get(*n)))
    }

    /// Свой слой, без унаследованного.
    pub fn own(&self, name: &str) -> MotionConfig {
        self.full.get(name).cloned().unwrap_or_default()
    }

    /// Откуда берётся то, чего у `name` нет своего: ближайший слой выше,
    /// где оно задано. `None` — ниоткуда, оно из кода.
    pub fn source<'a>(
        &self,
        name: &'a str,
        set: impl Fn(&MotionConfig) -> bool,
    ) -> Option<&'a str> {
        let mut chain = chain(name);
        chain.pop();
        chain
            .into_iter()
            .rev()
            .find(|n| self.full.get(*n).is_some_and(&set))
    }
}

/// Слои над `name` и он сам, от общего к частному, как `Theme::motion`.
fn chain(name: &str) -> Vec<&str> {
    let mut out = vec![DEFAULT];
    if let Some((kind, _)) = name.rsplit_once('.') {
        out.push(kind);
    }
    if name != DEFAULT {
        out.push(name);
    }
    out
}

fn named(
    owner: Owner,
    known: &[(&str, &str, Figure)],
    extra: impl Iterator<Item = String>,
) -> Vec<Layer> {
    let mut out: Vec<Layer> = known
        .iter()
        .map(|(name, title, figure)| Layer {
            owner,
            name: (*name).into(),
            title: (*title).into(),
            figure: *figure,
        })
        .collect();
    // Чего в списке нет, но оно задано (одно имя, новый вид): под своим именем.
    for name in extra {
        if !out.iter().any(|layer| layer.name == name) {
            out.push(Layer {
                owner,
                title: name.clone(),
                name,
                figure: Figure::Move,
            });
        }
    }
    out
}

/// Слои оболочки: известные и те, что заданы в теме сверх них.
pub fn mercurius_layers(stack: &Stack) -> Vec<Layer> {
    named(Owner::Mercurius, &MERCURIUS, stack.full.keys().cloned())
}

/// Слои окон — те, о которых сказал Alchemist.
pub fn alchemist_layers(windows: &Windows) -> Vec<Layer> {
    let has = |name: &str| windows.layers.iter().any(|l| l.name == name);
    let known: Vec<_> = ALCHEMIST
        .into_iter()
        .filter(|(name, ..)| has(name))
        .collect();
    let extra = windows.layers.iter().map(|l| l.name.clone());
    named(Owner::Alchemist, &known, extra)
}

impl Windows {
    pub fn about(&self, name: &str) -> &str {
        (self.layers.iter().find(|l| l.name == name)).map_or("", |l| &l.about)
    }

    /// Куда уезжает стол: из Соли, иначе из конфига.
    pub fn slide<'a>(&'a self, salt: Option<&'a Value>) -> &'a str {
        salt.and_then(|s| s.get(SLIDE))
            .and_then(Value::as_str)
            .unwrap_or(&self.config_slide)
    }

    pub fn config_slide(&self) -> &str {
        &self.config_slide
    }
}

pub const SLIDE: &str = "workspace-slide";
/// Направления смены стола: подпись и значение.
pub const SLIDES: [(&str, &str); 2] = [("вниз", "vertical"), ("вбок", "horizontal")];

/// Ключ Соли: `animations.open.duration`, `motion."cell.text".curve`.
pub fn key(owner: Owner, name: &str, field: &str) -> String {
    sal::key(&[owner.root(), name, field])
}

/// Кнопки кривых. «Пружина» проскакивает цель и возвращается.
pub const CURVES: [(&str, Curve); 4] = [
    ("линейно", Curve::Named(Named::Linear)),
    ("к концу", Curve::Named(Named::EaseOutCubic)),
    ("в оба", Curve::Named(Named::EaseInOutCubic)),
    ("пружина", Curve::Spring(Spring { spring: 0.6 })),
];
/// Чем «пружина» была, пока настоящих пружин не было: лежит в Соли у тех,
/// кто её выбрал.
const OLD_SPRING: Curve = Curve::Bezier([0.34, 1.56, 0.64, 1.0]);

/// Какой кнопке отвечает кривая; `None` — своя, из конфига.
pub fn curve_button(curve: Curve) -> Option<usize> {
    match curve {
        // Те же «к концу», только круче.
        Curve::Named(Named::EaseOutQuint | Named::EaseOutExpo) => Some(1),
        Curve::Spring(_) | OLD_SPRING => Some(3),
        _ => CURVES.iter().position(|(_, c)| *c == curve),
    }
}

/// Имя кривой, как в конфиге.
pub fn curve_name(curve: Curve) -> String {
    match curve {
        Curve::Bezier([a, b, c, d]) => format!("[{a}, {b}, {c}, {d}]"),
        Curve::Spring(Spring { spring }) => format!("spring {spring}"),
        named => serde_json::to_value(named)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
    }
}

/// Ползунок длительности: 0…1000 мс по десять.
pub const MAX_MS: f64 = 1000.0;

pub fn slide_ms(at: f64) -> u64 {
    ((at * MAX_MS / 10.0).round() * 10.0) as u64
}

/// Ползунок замедления: от ×0,25 до ×5 по четверти.
pub const SLOW: (f64, f64) = (0.25, 5.0);

pub fn slide_slow(at: f64) -> f64 {
    ((SLOW.0 + at * (SLOW.1 - SLOW.0)) * 4.0).round() / 4.0
}

pub fn slow_at(slowdown: f64) -> f64 {
    ((slowdown - SLOW.0) / (SLOW.1 - SLOW.0)).clamp(0.0, 1.0)
}

/// Ползунок упругости: 0 % — без проскока, 80 % — мягче пружин не бывает.
/// В конфиге — наоборот, затухание: 1 и 0.2.
pub fn slide_spring(at: f64) -> Spring {
    let percent = (at.clamp(0.0, 1.0) * (1.0 - Spring::SOFTEST) * 100.0).round();
    Spring {
        spring: (100.0 - percent) / 100.0,
    }
}

pub fn spring_at(spring: Spring) -> f64 {
    ((1.0 - spring.spring) / (1.0 - Spring::SOFTEST)).clamp(0.0, 1.0)
}

pub fn spring_text(spring: Spring) -> String {
    format!("{:.0} %", (1.0 - spring.spring) * 100.0)
}

/// «×1», «×0,25».
pub fn slow_text(slowdown: f64) -> String {
    let text = format!("{slowdown:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("×{}", text.replace('.', ","))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn windows() -> Windows {
        parse_windows(&json!({
            "workspace-slide": "vertical",
            "config-slide": "vertical",
            "layers": [
                {"name": "default", "about": "общее", "base": {"duration": 260},
                 "config": {"curve": "ease-out-cubic"}, "now": {}},
                {"name": "open", "about": "окно появляется", "base": {"duration": 280},
                 "config": {"duration": 280}, "now": {}},
                {"name": "wobble", "about": "новое", "base": {"duration": 90},
                 "config": {}, "now": {}},
            ],
        }))
        .unwrap()
    }

    fn layers(text: &str) -> Layers {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn salt_lies_over_the_config_and_config_stays_known() {
        let salt = json!({"workspace-slide": "horizontal", "open": {"duration": 340},
                          "close": "ерунда"});
        let windows = windows();
        let stack = Stack::alchemist(&windows, Some(&salt));
        assert_eq!(stack.motion("open").duration.as_millis(), 340);
        assert_eq!(stack.config_motion("open").duration.as_millis(), 280);
        assert_eq!(stack.own("open").curve, None);
        assert_eq!(
            stack.source("open", |l| l.curve.is_some()),
            Some(DEFAULT),
            "кривая — из общего"
        );
        assert_eq!(stack.motion("wobble").duration.as_millis(), 90, "из кода");
        assert_eq!(stack.source("wobble", |l| l.duration.is_some()), None);
        assert_eq!(windows.slide(Some(&salt)), "horizontal");
        assert_eq!(windows.slide(None), "vertical");
        assert!(parse_windows(&json!([])).is_err());
    }

    #[test]
    fn shell_layers_go_from_common_to_the_part() {
        let full = layers(
            "[default]\nduration = 170\n[launcher]\nduration = 120\n\
             [\"launcher.close\"]\nduration = 90\n[\"#volume.move\"]\nenabled = false\n",
        );
        let stack = Stack::mercurius(&full, &full);
        let ms = |name: &str| stack.motion(name).duration.as_millis();
        assert_eq!(ms("launcher.close"), 90);
        assert_eq!(ms("launcher.open"), 120);
        assert_eq!(ms("button"), 170);
        let set = |l: &MotionConfig| l.duration.is_some();
        assert_eq!(stack.source("launcher.open", set), Some("launcher"));
        assert_eq!(stack.source("button", set), Some(DEFAULT));
        assert_eq!(stack.source(DEFAULT, set), None);
        let all = mercurius_layers(&stack);
        let extra: Vec<_> = all[MERCURIUS.len()..].iter().map(|l| &l.name).collect();
        assert_eq!(extra, ["#volume.move", "launcher"], "заданное сверх списка");
    }

    /// Та же сборка, что у самой темы: иначе настройки показали бы не то.
    #[test]
    fn shell_layers_resolve_as_the_theme_does() {
        let theme = mercurius::theme::Theme::default();
        let stack = Stack::mercurius(&theme.motion, &theme.motion);
        for (name, ..) in MERCURIUS {
            let (kind, what) = name.split_once('.').unwrap_or((name, "hover"));
            assert_eq!(stack.motion(name), theme.motion(kind, what, ""), "{name}");
        }
    }

    #[test]
    fn window_layers_are_those_alchemist_has() {
        let names: Vec<_> = alchemist_layers(&windows())
            .into_iter()
            .map(|l| l.title)
            .collect();
        assert_eq!(names, ["Общее", "Появление", "wobble"]);
    }

    #[test]
    fn keys_quote_names_with_a_dot() {
        assert_eq!(
            key(Owner::Alchemist, "open", "duration"),
            "animations.open.duration"
        );
        let key = key(Owner::Mercurius, "cell.text", "curve");
        assert_eq!(
            sal::parse_key(&key).unwrap(),
            ["motion", "cell.text", "curve"]
        );
    }

    #[test]
    fn curves_have_buttons_and_the_rest_is_own() {
        for (i, (_, curve)) in CURVES.into_iter().enumerate() {
            assert_eq!(curve_button(curve), Some(i));
            curve.check().unwrap();
        }
        assert_eq!(curve_button(Curve::Named(Named::EaseOutExpo)), Some(1));
        let own = Curve::Bezier([0.05, 0.9, 0.1, 1.05]);
        assert_eq!(curve_button(own), None);
        assert_eq!(curve_name(own), "[0.05, 0.9, 0.1, 1.05]");
        assert_eq!(curve_name(CURVES[2].1), "ease-in-out-cubic");
        // Любая пружина, и прежняя тоже, — под своей кнопкой.
        assert_eq!(
            curve_button(Curve::Spring(Spring { spring: 0.35 })),
            Some(3)
        );
        assert_eq!(curve_button(OLD_SPRING), Some(3));
    }

    #[test]
    fn sliders_step_and_print() {
        assert_eq!(slide_ms(0.3444), 340);
        assert_eq!(slide_ms(1.0), 1000);
        assert_eq!(slide_slow(slow_at(1.0)), 1.0);
        assert_eq!(slide_slow(0.0), 0.25);
        for percent in 0..=80 {
            let spring = slide_spring(f64::from(percent) / 80.0);
            assert_eq!(spring_text(spring), format!("{percent} %"));
            assert_eq!(slide_spring(spring_at(spring)), spring);
            Curve::Spring(spring).check().unwrap();
        }
        assert_eq!(slow_text(1.0), "×1");
        assert_eq!(slow_text(0.25), "×0,25");
        assert_eq!(slow_text(10.0), "×10");
    }
}
