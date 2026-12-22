//! Описания строк настроек. Новый раздел — это список таких описаний
//! (ключи Соли, имя, пояснение, вид выбора), а не ручная вёрстка.

use mercurius::theme::Theme;

use super::model::{Section, first_family, number, segment_of};

/// Какой шрифт выбирает строка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontKind {
    Text,
    Mono,
    Display,
}

/// Пункт сегментов: подпись и какие ключи (целые числа) он пишет в Соль.
#[derive(Debug)]
pub struct Segment {
    pub label: &'static str,
    pub set: &'static [(&'static str, i64)],
}

/// Каким выбором строка отвечает.
#[derive(Debug)]
pub enum Control {
    /// Четыре карточки стадий.
    Stage,
    /// Список шрифтов.
    Font(FontKind),
    /// Ползунок по целым числам.
    Slider { min: i64, max: i64 },
    /// Кнопки-сегменты.
    Segments(&'static [Segment]),
}

#[derive(Debug)]
pub struct Row {
    /// Имя виджета выбора и ключ строки: уникально.
    pub id: &'static str,
    /// Подзаголовок группы строк (ПРОПИСНЫМИ при показе).
    pub group: &'static str,
    pub name: &'static str,
    pub help: &'static str,
    /// Ключи Соли, которые строка пишет.
    pub keys: &'static [&'static str],
    pub control: Control,
}

const fn seg(label: &'static str, set: &'static [(&'static str, i64)]) -> Segment {
    Segment { label, set }
}

pub const RADIUS: Control = Control::Segments(&[
    seg("0", &[("shape.radius", 0)]),
    seg("2", &[("shape.radius", 2)]),
    seg("4", &[("shape.radius", 4)]),
    seg("8", &[("shape.radius", 8)]),
]);

pub const AIR: Control = Control::Segments(&[
    seg("плотно", &[("shape.padding", 6), ("shape.spacing", 8)]),
    seg("обычно", &[("shape.padding", 8), ("shape.spacing", 12)]),
    seg("просторно", &[("shape.padding", 12), ("shape.spacing", 18)]),
]);

static LOOK: [Row; 7] = [
    Row {
        id: "stage",
        group: "стадия",
        name: "Стадия",
        help: "Палитра одной из четырёх стадий Великого делания. Меняется на ходу у панели, лаунчера, обоев и уведомлений.",
        keys: &["stage"],
        control: Control::Stage,
    },
    Row {
        id: "font.family",
        group: "шрифты",
        name: "Текст",
        help: "Подписи, меню, уведомления",
        keys: &["font.family"],
        control: Control::Font(FontKind::Text),
    },
    Row {
        id: "font.mono",
        group: "шрифты",
        name: "Моно",
        help: "Метки, цифры, код",
        keys: &["font.mono"],
        control: Control::Font(FontKind::Mono),
    },
    Row {
        id: "font.display",
        group: "шрифты",
        name: "Заголовки",
        help: "Часы, имена веществ, крупные надписи",
        keys: &["font.display"],
        control: Control::Font(FontKind::Display),
    },
    Row {
        id: "font.size",
        group: "шрифты",
        name: "Размер текста",
        help: "Остальное растёт вместе с ним",
        keys: &["font.size"],
        control: Control::Slider { min: 10, max: 20 },
    },
    Row {
        id: "shape.radius",
        group: "форма",
        name: "Скругление",
        help: "Углы плашек, окон и кнопок, в точках",
        keys: &["shape.radius"],
        control: RADIUS,
    },
    Row {
        id: "air",
        group: "форма",
        name: "Воздух",
        help: "Отступы между частями",
        keys: &["shape.padding", "shape.spacing"],
        control: AIR,
    },
];

/// Строки раздела. Остальные разделы — следующей волной.
pub fn rows(section: Section) -> &'static [Row] {
    match section {
        Section::Look => &LOOK,
        _ => &[],
    }
}

/// Строки всех разделов: по ним ищет поле поиска.
pub fn all_rows() -> impl Iterator<Item = &'static Row> {
    Section::ALL.into_iter().flat_map(|s| rows(s).iter())
}

pub fn find(id: &str) -> Option<&'static Row> {
    all_rows().find(|row| row.id == id)
}

/// Число из темы по ключу Соли.
pub fn theme_number(theme: &Theme, key: &str) -> Option<f64> {
    Some(match key {
        "shape.radius" => theme.shape.radius,
        "shape.padding" => theme.shape.padding,
        "shape.spacing" => theme.shape.spacing,
        "font.size" => f64::from(theme.font.size),
        _ => return None,
    })
}

/// Семейство из темы по виду шрифта.
pub fn theme_family(theme: &Theme, kind: FontKind) -> &str {
    match kind {
        FontKind::Text => &theme.font.family,
        FontKind::Mono => &theme.font.mono,
        FontKind::Display => &theme.font.display,
    }
}

/// «в конфиге 13» — что стоит в слоях без Соли (`config`).
pub fn config_note(row: &Row, config: &Theme) -> Option<String> {
    Some(match &row.control {
        Control::Stage => return None,
        Control::Font(kind) => format!("«{}»", first_family(theme_family(config, *kind))),
        Control::Slider { .. } => number(theme_number(config, row.keys[0])?),
        Control::Segments(segments) => {
            let at = segment_of(&row.control, |key| theme_number(config, key))?;
            format!("«{}»", segments[at].label)
        }
    })
}
