//! Ручки ядра для `[input]`: тот же тип [`Knob`], что у плагинов. Их рисует
//! раздел «Клавиши и мышь» в настройках, выбор ложится в Соль под `input.…`.

use alchemist_api::{Knob, Settings};

use crate::config::{InputConfig, PointerConfig};

const KEYBOARD: &str = "клавиатура";
const FOCUS: &str = "фокус";
#[cfg(feature = "cursor-hide")]
const CURSOR: &str = "курсор";
const MOUSE: &str = "мышь";
const TOUCHPAD: &str = "тачпад";

const MODIFIERS: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("Super", "super"),
    ("Alt", "alt"),
    ("Ctrl", "ctrl"),
];
const PROFILES: &[(&str, &str)] = &[("ускорение", "adaptive"), ("ровно", "flat")];

const SPEED: &str = "От -1 (медленно) до 1 (быстро)";
const NATURAL: &str = "Как на телефоне";
const LEFT: &str = "Левая и правая кнопки меняются";
const MIDDLE: &str = "Обе кнопки разом — средняя";

/// Ручки таблицы `[input]`; ключ — от неё.
pub const KNOBS: &[Knob] = &[
    Knob::text("xkb-layout", "Раскладки", "Через запятую: us,ru").group(KEYBOARD),
    Knob::text("xkb-options", "Опции xkb", "Например grp:caps_toggle").group(KEYBOARD),
    Knob::number(
        "repeat-delay",
        "Задержка повтора",
        "Сколько держать клавишу до повтора",
        (100.0, 1000.0, 10.0),
        "мс",
    )
    .group(KEYBOARD),
    Knob::number(
        "repeat-rate",
        "Частота повтора",
        "Повторов в секунду; 0 — без повтора",
        (0.0, 100.0, 1.0),
        "",
    )
    .group(KEYBOARD),
    Knob::choice(
        "modifier",
        "Клавиша Mod",
        "auto — Super, во вложенном окне Alt",
        MODIFIERS,
    )
    .group(KEYBOARD),
    Knob::toggle(
        "focus-follows-mouse",
        "Фокус за курсором",
        "Окно под курсором в фокусе без клика",
    )
    .group(FOCUS),
    #[cfg(feature = "cursor-hide")]
    Knob::toggle(
        "hide-cursor-typing",
        "Прятать при печати",
        "Шевельнёте мышь — виден снова",
    )
    .group(CURSOR),
    #[cfg(feature = "cursor-hide")]
    Knob::number(
        "hide-cursor-after",
        "Прятать без дела",
        "Когда мышь стоит; 0 — не прятать",
        (0.0, 60.0, 1.0),
        "с",
    )
    .group(CURSOR),
    Knob::choice(
        "mouse.accel-profile",
        "Ускорение",
        "ровно — для игр",
        PROFILES,
    )
    .group(MOUSE),
    Knob::number(
        "mouse.accel-speed",
        "Скорость",
        SPEED,
        (-1.0, 1.0, 0.05),
        "",
    )
    .group(MOUSE),
    Knob::toggle("mouse.natural-scroll", "Обратная прокрутка", NATURAL).group(MOUSE),
    Knob::toggle("mouse.left-handed", "Для левши", LEFT).group(MOUSE),
    Knob::toggle("mouse.middle-emulation", "Средняя кнопка", MIDDLE).group(MOUSE),
    Knob::choice(
        "touchpad.accel-profile",
        "Ускорение",
        "ровно — без ускорения",
        PROFILES,
    )
    .group(TOUCHPAD),
    Knob::number(
        "touchpad.accel-speed",
        "Скорость",
        SPEED,
        (-1.0, 1.0, 0.05),
        "",
    )
    .group(TOUCHPAD),
    Knob::toggle("touchpad.natural-scroll", "Обратная прокрутка", NATURAL).group(TOUCHPAD),
    Knob::toggle("touchpad.left-handed", "Для левши", LEFT).group(TOUCHPAD),
    Knob::toggle("touchpad.middle-emulation", "Средняя кнопка", MIDDLE).group(TOUCHPAD),
    Knob::toggle("touchpad.tap", "Касание — щелчок", "Тап вместо нажатия").group(TOUCHPAD),
    Knob::toggle(
        "touchpad.disable-while-typing",
        "Молчит при печати",
        "Тачпад выключен, пока печатаешь",
    )
    .group(TOUCHPAD),
];

/// Значения по умолчанию. У мыши и тачпада их нет: чего не задано, решает
/// libinput.
pub fn defaults() -> Settings {
    Settings::of(&InputConfig {
        mouse: PointerConfig::default(),
        touchpad: PointerConfig::default(),
        ..InputConfig::default()
    })
}

#[cfg(test)]
mod tests {
    use alchemist_api::Kind;
    use toml::Value;

    use super::*;
    use crate::config;

    #[test]
    fn knobs_match_the_input_table() {
        let defaults = defaults();
        let built_in = Settings::of(&config::merge(None).unwrap().input);
        let mut seen = Vec::new();
        for knob in KNOBS {
            assert!(!seen.contains(&knob.key), "{} дважды", knob.key);
            seen.push(knob.key);
            assert!(knob.help.chars().count() <= 60, "{}", knob.key);
            if let Kind::Number { min, max, step, .. } = knob.kind {
                assert!(min < max && step > 0.0, "{}", knob.key);
            }
            for table in [&defaults, &built_in] {
                if let Some(value) = knob.read(table) {
                    knob.check(value).unwrap();
                }
            }
            // Заданного по умолчанию может не быть, но ключ настоящий:
            // конфиг с ним разбирается.
            let value = match knob.kind {
                Kind::Toggle => Value::Boolean(true),
                Kind::Number { max, .. } if knob.key.ends_with("speed") => Value::Float(max),
                Kind::Number { max, .. } => Value::Integer(max as i64),
                Kind::Choice(options) => options[0].1.into(),
                _ => "us".into(),
            };
            knob.check(&value).unwrap();
            let table = format!("[input]\n{} = {value}\n", knob.key);
            let parsed = config::merge(Some(&table)).expect(&table);
            assert_eq!(knob.read(&Settings::of(&parsed.input)), Some(&value));
        }
    }
}
