//! Описания строк настроек. Новый раздел — это список таких описаний
//! (ключи Соли, имя, пояснение, вид выбора), а не ручная вёрстка.

use std::collections::BTreeMap;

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
    /// Ползунок по дробным числам с шагом.
    Range { min: f64, max: f64, step: f64 },
    /// Кнопки-сегменты со строкой в Соль (`ключ = "значение"`).
    Options(&'static [Opt]),
    /// Переключатель: `true` или `false`.
    Toggle,
    /// Своя строка; применяется по Enter. Пустая — как задумано.
    Text,
}

/// Пункт строкового выбора: подпись и что пишется в Соль.
#[derive(Debug)]
pub struct Opt {
    pub label: &'static str,
    pub value: &'static str,
}

const fn opt(label: &'static str, value: &'static str) -> Opt {
    Opt { label, value }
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

macro_rules! row {
    ($key:literal, $group:literal, $name:literal, $help:literal, $control:expr) => {
        Row {
            id: $key,
            group: $group,
            name: $name,
            help: $help,
            keys: &[$key],
            control: $control,
        }
    };
}

const fn slider(min: i64, max: i64) -> Control {
    Control::Slider { min, max }
}

const fn range(min: f64, max: f64, step: f64) -> Control {
    Control::Range { min, max, step }
}

const fn options(list: &'static [Opt]) -> Control {
    Control::Options(list)
}

const APPEAR: Control = options(&[
    opt("проявиться", "fade"),
    opt("построением", "construct"),
    opt("ртутью", "mercury"),
]);
/// Экран блокировки не течёт: «ртуть» рисует Alchemist, а его он не трогает.
const APPEAR_LOCK: Control = options(&[opt("проявиться", "fade"), opt("построением", "construct")]);
/// У панели своего появления нет.
const APPEAR_BAR: Control = options(&[opt("сразу", "fade"), opt("ртутью", "mercury")]);

static LOOK: &[Row] = &[
    Row {
        id: "stage",
        group: "стадия",
        name: "Стадия",
        help: "Палитра одной из четырёх стадий Великого делания. Меняется сразу у всей оболочки.",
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
    row!(
        "appear.style",
        "появление",
        "Как появляются",
        "У всех, кому ниже не выбрано своё. Всё разом, с окнами, — «Анимации» → «Движение»",
        APPEAR
    ),
    row!(
        "appear.settings",
        "появление",
        "Окно настроек",
        "Содержимое; «ртутью» окно целиком льёт Alchemist, если она включена у окон",
        APPEAR
    ),
    row!(
        "appear.lock",
        "появление",
        "Экран блокировки",
        "Знак дня, от него круг, часы и поле",
        APPEAR_LOCK
    ),
    row!(
        "appear.launcher",
        "появление",
        "Лаунчер",
        "Быстрее, чем у окон",
        APPEAR
    ),
    row!(
        "appear.menu",
        "появление",
        "Меню и карточки панели",
        "Быстрее, чем у окон",
        APPEAR
    ),
    row!(
        "appear.notification",
        "появление",
        "Уведомления",
        "Карточка в углу",
        APPEAR
    ),
    row!(
        "appear.center",
        "появление",
        "Центр уведомлений",
        "Открывается знаком ☽",
        APPEAR
    ),
    row!(
        "appear.osd",
        "появление",
        "Громкость и яркость",
        "Полоса при нажатии клавиш",
        APPEAR
    ),
    row!(
        "appear.bar",
        "появление",
        "Сама панель",
        "Когда запускается; «ртутью» — вытекает из края экрана",
        APPEAR_BAR
    ),
    row!(
        "appear.page",
        "появление",
        "Страницы настроек",
        "Когда раздел сменяется другим",
        APPEAR
    ),
    row!(
        "appear.list",
        "появление",
        "Выпадающие списки",
        "Вытекает из своего поля, строится от стрелки или проявляется",
        APPEAR
    ),
    row!(
        "appear.widgets",
        "появление",
        "Подсветка и бегунки",
        "Разделы, кнопки выбора, выключатели: едут или перетекают",
        options(&[opt("едут", "fade"), opt("перетекают", "mercury")])
    ),
    row!(
        "construct.opacity",
        "линии построения",
        "Насколько видны",
        "0 — линий не видно, части всё равно идут друг за другом",
        range(0.0, 1.0, 0.05)
    ),
    row!(
        "construct.dash",
        "линии построения",
        "Штрих",
        "В точках; 0 — сплошная линия",
        slider(0, 24)
    ),
    row!(
        "construct.gap",
        "линии построения",
        "Пробел между штрихами",
        "В точках; 0 — сплошная линия",
        slider(0, 24)
    ),
    row!(
        "construct.turn",
        "линии построения",
        "Поворот знака",
        "На сколько градусов; 0 — только проявляется",
        slider(0, 360)
    ),
];

const CORNERS: Control = options(&[
    opt("↖", "top-left"),
    opt("↗", "top-right"),
    opt("↙", "bottom-left"),
    opt("↘", "bottom-right"),
]);

static WALLPAPER: &[Row] = &[
    row!(
        "wallpaper.kind",
        "что на обоях",
        "Что на обоях",
        "Рисунок линиями, картинка PNG или только цвет бумаги. Путь к картинке — в wallpaper.toml",
        options(&[
            opt("рисунок", "art"),
            opt("картинка", "image"),
            opt("цвет", "plain")
        ])
    ),
    row!(
        "wallpaper.art.style",
        "рисунок",
        "Вид рисунка",
        "Большой знак в круге, круг трансмутации, планеты на орбитах или «квадратура круга»",
        options(&[
            opt("знак", "sign"),
            opt("авто", "auto"),
            opt("круг", "circle"),
            opt("планеты", "orrery"),
            opt("эмблема", "emblem"),
        ])
    ),
    row!(
        "wallpaper.art.sign",
        "рисунок",
        "Знак",
        "Для вида «знак»: сера, ртуть, соль или новый каждый день",
        options(&[
            opt("сера", "sulfur"),
            opt("ртуть", "mercury"),
            opt("соль", "salt"),
            opt("авто", "auto"),
        ])
    ),
    row!(
        "wallpaper.art.seed",
        "рисунок",
        "Зерно рисунка",
        "Число, из которого растёт рисунок; 0 — новый рисунок каждый день",
        slider(0, 99)
    ),
    row!(
        "wallpaper.art.same-on-all",
        "рисунок",
        "Один на всех мониторах",
        "Выключено — на каждом мониторе свой рисунок",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.position",
        "положение",
        "Центр круга",
        "По ширине экрана: 0 — левый край, 1 — правый",
        range(0.0, 1.0, 0.01)
    ),
    row!(
        "wallpaper.art.size",
        "положение",
        "Размер круга",
        "Доля меньшей стороны экрана",
        range(0.3, 1.0, 0.05)
    ),
    row!(
        "wallpaper.art.caption",
        "детали",
        "Подпись",
        "Имя вещества внизу слева, у других видов — дата и девиз",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.motto",
        "детали",
        "Девиз дугой",
        "Надпись по поясу сверху",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.construction",
        "детали",
        "Построение",
        "Окружности, оси и продолжения сторон",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.grain",
        "детали",
        "Зерно бумаги",
        "Мелкая россыпь по листу",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.margin-note",
        "детали",
        "Метка стадии",
        "На полях внизу справа",
        Control::Toggle
    ),
    row!(
        "wallpaper.parts.sign.x",
        "знак",
        "Знак вправо",
        "В долях радиуса круга; круг остаётся на месте",
        range(-0.7, 0.7, 0.01)
    ),
    row!(
        "wallpaper.parts.sign.y",
        "знак",
        "Знак вниз",
        "В долях радиуса круга",
        range(-0.7, 0.7, 0.01)
    ),
    row!(
        "wallpaper.parts.sign.scale",
        "знак",
        "Размер знака",
        "1 — как в макете; построение — вместе с ним",
        range(0.2, 1.6, 0.05)
    ),
    row!(
        "wallpaper.parts.motto.text",
        "тексты",
        "Девиз",
        "Дугой по поясу; применить — Enter",
        Control::Text
    ),
    row!(
        "wallpaper.parts.caption.title",
        "тексты",
        "Подпись",
        "Крупно; пусто — имя вещества",
        Control::Text
    ),
    row!(
        "wallpaper.parts.caption.subtitle",
        "тексты",
        "Подпись, вторая строка",
        "Пусто — что вещество значит",
        Control::Text
    ),
    row!(
        "wallpaper.parts.caption.note",
        "тексты",
        "Подпись, мелкая строка",
        "Пусто — номер круга",
        Control::Text
    ),
    row!(
        "wallpaper.parts.margin-note.title",
        "тексты",
        "Метка",
        "Пусто — стадия темы",
        Control::Text
    ),
    row!(
        "wallpaper.parts.margin-note.subtitle",
        "тексты",
        "Метка, вторая строка",
        "Пусто — номер стадии",
        Control::Text
    ),
    row!(
        "wallpaper.parts.caption.corner",
        "места надписей",
        "Угол подписи",
        "Слева или справа, вверху или внизу",
        CORNERS
    ),
    row!(
        "wallpaper.parts.caption.margin-x",
        "места надписей",
        "Подпись от бокового края",
        "Точек макета 2560×1440",
        range(0.0, 1200.0, 4.0)
    ),
    row!(
        "wallpaper.parts.caption.margin-y",
        "места надписей",
        "Подпись от верха или низа",
        "Точек макета 2560×1440",
        range(0.0, 1200.0, 2.0)
    ),
    row!(
        "wallpaper.parts.margin-note.corner",
        "места надписей",
        "Угол метки",
        "Слева или справа, вверху или внизу",
        CORNERS
    ),
    row!(
        "wallpaper.parts.margin-note.margin-x",
        "места надписей",
        "Метка от бокового края",
        "Точек макета 2560×1440",
        range(0.0, 1200.0, 4.0)
    ),
    row!(
        "wallpaper.parts.margin-note.margin-y",
        "места надписей",
        "Метка от верха или низа",
        "Точек макета 2560×1440",
        range(0.0, 1200.0, 2.0)
    ),
    row!(
        "wallpaper.parts.grain.kind",
        "зерно",
        "Из чего зерно",
        "Точки как попало, точки равномерно или волокна бумаги",
        options(&[
            opt("белый шум", "white"),
            opt("синий", "blue"),
            opt("волокна", "fiber"),
        ])
    ),
    row!(
        "wallpaper.parts.grain.density",
        "зерно",
        "Плотность зерна",
        "Какая доля точек закрашена",
        range(0.0, 0.8, 0.02)
    ),
    row!(
        "wallpaper.parts.grain.strength",
        "зерно",
        "Сила зерна",
        "1 — как в макете: едва заметно",
        range(0.0, 8.0, 0.1)
    ),
    row!(
        "wallpaper.parts.grain.seed",
        "зерно",
        "Россыпь",
        "Другое число — другая россыпь",
        slider(0, 99)
    ),
    row!(
        "wallpaper.art.animate",
        "движение",
        "Движение",
        "Кольца, звёзды и планеты медленно движутся; процессору — несколько кадров в секунду",
        Control::Toggle
    ),
    row!(
        "wallpaper.art.fps",
        "движение",
        "Свои кадры в секунду",
        "0 — столько, чтобы ничто не сдвигалось больше чем на треть точки",
        slider(0, 60)
    ),
    row!(
        "wallpaper.art.max-fps",
        "движение",
        "Потолок кадров",
        "Больше стольких кадров в секунду не рисовать",
        slider(5, 60)
    ),
    row!(
        "wallpaper.image.fit",
        "картинка",
        "Как лечь на экран",
        "Заполнить с обрезкой, уместить целиком с полями или растянуть",
        options(&[
            opt("заполнить", "cover"),
            opt("целиком", "contain"),
            opt("растянуть", "stretch"),
        ])
    ),
    row!(
        "wallpaper.image.gray",
        "картинка",
        "Серая",
        "Монохром к теме",
        Control::Toggle
    ),
    row!(
        "wallpaper.image.dim",
        "картинка",
        "Притемнить",
        "0 — как есть, 1 — чёрная",
        range(0.0, 1.0, 0.05)
    ),
];

static BAR: &[Row] = &[
    row!(
        "bar.style",
        "вид",
        "Вид панели",
        "Три плашки, между которыми видны обои, или сплошная полоса",
        options(&[opt("плашки", "islands"), opt("полоса", "solid")])
    ),
    row!(
        "bar.position",
        "вид",
        "Край экрана",
        "Сверху или снизу",
        options(&[opt("сверху", "top"), opt("снизу", "bottom")])
    ),
    row!(
        "bar.height",
        "вид",
        "Высота панели",
        "Столько панель забирает у окон, в точках",
        slider(24, 64)
    ),
    row!(
        "bar.padding",
        "вид",
        "Отступ от края плашки",
        "До крайнего модуля, в точках",
        slider(0, 30)
    ),
    row!(
        "bar.islands.height",
        "плашки",
        "Высота плашки",
        "Плашка стоит посередине высоты панели",
        slider(20, 48)
    ),
    row!(
        "bar.islands.margin",
        "плашки",
        "Отступ плашек от края экрана",
        "В точках",
        slider(0, 30)
    ),
    row!(
        "bar.line.enabled",
        "плашки",
        "Линия за плашками",
        "Тонкая черта через весь экран",
        Control::Toggle
    ),
    row!(
        "bar.line.wave",
        "плашки",
        "Волна от звука",
        "Линия оживает, пока что-то играет; слушается выход, не микрофон",
        Control::Toggle
    ),
    row!(
        "bar.line.wave-form",
        "плашки",
        "Вид волны",
        "Повторять сам звук или плавно качаться по громкости",
        options(&[opt("звук", "sound"), opt("плавная", "calm")])
    ),
    row!(
        "bar.line.wave-span",
        "плашки",
        "Звука на линии",
        "Миллисекунд от края до края; меньше — волны крупнее",
        slider(10, 120)
    ),
    row!(
        "bar.line.wave-height",
        "плашки",
        "Высота волны",
        "При полной громкости, в точках",
        slider(1, 14)
    ),
    row!(
        "bar.labels",
        "модули",
        "Подписи модулей",
        "СЕТЬ, ЦП, ОЗУ, ЗВУК перед значением",
        Control::Toggle
    ),
    row!(
        "bar.interval",
        "модули",
        "Опрос системы",
        "Как часто смотреть процессор, сеть и звук, в секундах",
        slider(1, 10)
    ),
];

static NOTIFY: &[Row] = &[
    row!(
        "notify.position",
        "карточки",
        "Угол экрана",
        "↖ ↑ ↗ сверху, ↙ ↓ ↘ снизу: слева, посередине, справа",
        options(&[
            opt("↖", "top-left"),
            opt("↑", "top"),
            opt("↗", "top-right"),
            opt("↙", "bottom-left"),
            opt("↓", "bottom"),
            opt("↘", "bottom-right"),
        ])
    ),
    row!(
        "notify.width",
        "карточки",
        "Ширина карточки",
        "В точках",
        slider(280, 640)
    ),
    row!(
        "notify.gap",
        "карточки",
        "Промежуток между карточками",
        "В точках",
        slider(0, 24)
    ),
    row!(
        "notify.max",
        "карточки",
        "Карточек на экране",
        "Лишние, самые старые, уходят",
        slider(1, 10)
    ),
    row!(
        "notify.icons",
        "карточки",
        "Значки программ",
        "Серые, слева в карточке",
        Control::Toggle
    ),
    row!(
        "notify.timeout",
        "время",
        "Сколько показывать",
        "Секунд, если программа не сказала; 0 — пока не закроют",
        slider(0, 30)
    ),
    row!(
        "notify.critical-timeout",
        "время",
        "Сколько показывать важное",
        "Батарея, ошибки; 0 — пока не закроют",
        slider(0, 60)
    ),
    row!(
        "notify.do-not-disturb",
        "тишина",
        "Не беспокоить",
        "Карточки не показываются, кроме критических",
        Control::Toggle
    ),
    row!(
        "notify.quiet.enable",
        "тишина",
        "Тишина по расписанию",
        "С 23:00 до 08:00 по умолчанию; часы и дни — в notify.toml",
        Control::Toggle
    ),
    row!(
        "notify.history.enable",
        "история",
        "Хранить историю",
        "Без неё нет и центра уведомлений",
        Control::Toggle
    ),
    row!(
        "notify.history.limit",
        "история",
        "Записей в истории",
        "Самые старые забываются",
        slider(20, 500)
    ),
    row!(
        "notify.history.persist",
        "история",
        "История на диске",
        "Переживёт перезапуск; по умолчанию только в памяти — в уведомлениях бывают коды",
        Control::Toggle
    ),
    row!(
        "notify.center.enable",
        "история",
        "Центр уведомлений",
        "Открывается щелчком по ☽ на панели",
        Control::Toggle
    ),
    row!(
        "notify.center.badge",
        "история",
        "Число пропущенного",
        "Показывать у ☽ на панели",
        Control::Toggle
    ),
];

static LAUNCHER: &[Row] = &[
    row!(
        "launcher.width",
        "плашка",
        "Ширина плашки",
        "В точках",
        slider(400, 1000)
    ),
    row!(
        "launcher.height",
        "плашка",
        "Высота плашки",
        "В точках",
        slider(300, 800)
    ),
    row!(
        "launcher.position",
        "плашка",
        "Высота на экране",
        "0 — у верха, 1 — у низа",
        range(0.0, 1.0, 0.01)
    ),
    row!(
        "launcher.scrim",
        "плашка",
        "Затемнить монитор",
        "Щелчок мимо плашки закрывает лаунчер",
        Control::Toggle
    ),
    row!(
        "launcher.icons",
        "плашка",
        "Что слева в строках",
        "Алхимические знаки по категории или значки программ",
        options(&[opt("знаки", "signs"), opt("значки", "apps")])
    ),
    row!(
        "launcher.limit",
        "плашка",
        "Строк в списке",
        "Дальше — прокруткой",
        slider(10, 200)
    ),
    row!(
        "launcher.history",
        "плашка",
        "Помнить, что открывали",
        "Частое и недавнее выше",
        Control::Toggle
    ),
    row!(
        "launcher.apps.enable",
        "источники",
        "Источник: программы",
        "Программы из .desktop",
        Control::Toggle
    ),
    row!(
        "launcher.apps.actions",
        "источники",
        "Действия программ",
        "«Новое приватное окно» и подобное",
        Control::Toggle
    ),
    row!(
        "launcher.calc.enable",
        "источники",
        "Источник: калькулятор",
        "Выражение — ответом первой строкой",
        Control::Toggle
    ),
    row!(
        "launcher.run.enable",
        "источники",
        "Источник: команды",
        "Команды оболочки, префикс «>»",
        Control::Toggle
    ),
    row!(
        "launcher.windows.enable",
        "источники",
        "Источник: окна",
        "Перейти к окну Alchemist, префикс «@»",
        Control::Toggle
    ),
    row!(
        "launcher.power.enable",
        "источники",
        "Источник: питание",
        "Заблокировать, сон, перезагрузка, выключение",
        Control::Toggle
    ),
    row!(
        "launcher.files.enable",
        "источники",
        "Источник: недавние файлы",
        "Из recently-used.xbel, диск не обходится; префикс «/»",
        Control::Toggle
    ),
    row!(
        "launcher.symbols.enable",
        "источники",
        "Источник: знаки",
        "Алхимия, стрелки, типографика; Enter копирует; префикс «:»",
        Control::Toggle
    ),
    row!(
        "launcher.symbols.emoji",
        "источники",
        "Эмодзи среди знаков",
        "Несколько сотен ходовых; таблица в программе, ничего не скачивается",
        Control::Toggle
    ),
    row!(
        "launcher.clipboard.enable",
        "буфер обмена",
        "История буфера обмена",
        "Только текст; то, что менеджер паролей пометил секретом, не хранится",
        Control::Toggle
    ),
    row!(
        "launcher.clipboard.limit",
        "буфер обмена",
        "Записей в буфере",
        "Старые забываются",
        slider(10, 200)
    ),
    row!(
        "launcher.clipboard.persist",
        "буфер обмена",
        "Буфер на диске",
        "Выключено — только в памяти демона; файл читает один владелец",
        Control::Toggle
    ),
];

/// Клавиши громкости и яркости и их указатель (`mercurius osd`).
static SOUND: &[Row] = &[
    row!(
        "osd.volume-max",
        "клавиши и указатель",
        "Предел громкости",
        "Процентов; выше 100 звук может хрипеть",
        slider(50, 150)
    ),
    row!(
        "osd.volume-step",
        "клавиши и указатель",
        "Шаг громкости",
        "На сколько процентов меняет одно нажатие",
        slider(1, 20)
    ),
    row!(
        "osd.brightness-step",
        "клавиши и указатель",
        "Шаг яркости",
        "На сколько процентов меняет одно нажатие",
        slider(1, 20)
    ),
    row!(
        "osd.position",
        "клавиши и указатель",
        "Где указатель",
        "Плашка с громкостью и яркостью, пока их меняют",
        options(&[
            opt("снизу", "bottom"),
            opt("в центре", "center"),
            opt("сверху", "top"),
        ])
    ),
    row!(
        "osd.timeout",
        "клавиши и указатель",
        "Сколько висит",
        "Секунд после последнего нажатия",
        range(0.4, 5.0, 0.2)
    ),
    row!(
        "osd.width",
        "клавиши и указатель",
        "Ширина указателя",
        "В точках",
        slider(160, 600)
    ),
];

/// Остальное в разделе — ручки плагина `idle` и режим питания.
static POWER: &[Row] = &[row!(
    "lock.before-sleep",
    "сон",
    "Запирать перед сном",
    "Любым: и крышкой, и из лаунчера",
    Control::Toggle
)];

/// Строки раздела. «Анимации» и «Плагины» — не списком строк (первые ещё в
/// работе, вторые приходят от Alchemist), у «Панели» к строкам добавлен
/// порядок модулей.
pub fn rows(section: Section) -> &'static [Row] {
    match section {
        Section::Look => LOOK,
        Section::Wallpaper => WALLPAPER,
        Section::Bar => BAR,
        Section::Notify => NOTIFY,
        Section::Launcher => LAUNCHER,
        Section::Sound => SOUND,
        Section::Power => POWER,
        Section::Animations
        | Section::Plugins
        | Section::Input
        | Section::Monitors
        | Section::System => &[],
    }
}

/// Строки всех разделов: по ним ищет поле поиска.
pub fn all_rows() -> impl Iterator<Item = &'static Row> {
    Section::ALL.into_iter().flat_map(|s| rows(s).iter())
}

pub fn find(id: &str) -> Option<&'static Row> {
    all_rows().find(|row| row.id == id)
}

/// Виджет, по которому строку видно в окне: её имя, у стадии — пояснение.
pub fn anchor(row: &Row) -> String {
    match row.control {
        Control::Stage => "stage:help".into(),
        _ => format!("{}:name", row.id),
    }
}

/// Число из темы по ключу Соли.
pub fn theme_number(theme: &Theme, key: &str) -> Option<f64> {
    Some(match key {
        "shape.radius" => theme.shape.radius,
        "shape.padding" => theme.shape.padding,
        "shape.spacing" => theme.shape.spacing,
        "font.size" => f64::from(theme.font.size),
        "construct.turn" => theme.construct.turn,
        "construct.dash" => theme.construct.dash,
        "construct.gap" => theme.construct.gap,
        "construct.opacity" => theme.construct.opacity,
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

/// Откуда читать значения: тема и разделы ролей (панель, обои…). Ключ
/// Соли `wallpaper.art.style` — это `art.style` в разделе `wallpaper`.
pub struct Reader<'a> {
    pub theme: &'a Theme,
    pub roles: &'a Roles,
}

impl Reader<'_> {
    pub fn number(&self, key: &str) -> Option<f64> {
        match self.roles.get(key) {
            Some(toml::Value::Integer(n)) => Some(*n as f64),
            Some(toml::Value::Float(f)) => Some(*f),
            Some(_) => None,
            None => theme_number(self.theme, key),
        }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match key.strip_prefix("appear.") {
            // `style` — не поверхность: общий вид.
            Some(name) => Some(self.theme.appear.look(name).name()),
            None => self.roles.get(key)?.as_str(),
        }
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.roles.get(key)?.as_bool()
    }
}

/// Разделы ролей из слоёв настроек: `bar`, `launcher`, `wallpaper`,
/// `notify` — каждый таблицей, как их читает программа.
#[derive(Clone, Debug, Default)]
pub struct Roles(BTreeMap<String, toml::Table>);

/// Встроенные настройки ролей, у которых есть раздел в настройках.
pub const BUILTIN: [(&str, &str); 6] = [
    ("wallpaper", include_str!("../../wallpaper.toml")),
    ("bar", include_str!("../../bar.toml")),
    ("notify", include_str!("../../notify.toml")),
    ("launcher", include_str!("../../launcher.toml")),
    ("osd", include_str!("../../osd.toml")),
    ("lock", include_str!("../../lock.toml")),
];

impl Roles {
    pub fn new(tables: impl IntoIterator<Item = (String, toml::Table)>) -> Self {
        Self(tables.into_iter().collect())
    }

    /// Только встроенные: для проверок.
    #[cfg(test)]
    pub fn builtin() -> Self {
        Self::new(BUILTIN.map(|(role, text)| {
            (
                role.to_owned(),
                toml::from_str(text).expect("встроенные настройки разбираются"),
            )
        }))
    }

    /// Значение по ключу Соли (`bar.islands.height`).
    pub fn get(&self, key: &str) -> Option<&toml::Value> {
        let mut parts = key.split('.');
        let mut value = self.0.get(parts.next()?)?.get(parts.next()?)?;
        for part in parts {
            value = value.get(part)?;
        }
        Some(value)
    }

    /// Список строк (порядок модулей панели).
    pub fn strings(&self, key: &str) -> Option<Vec<String>> {
        self.get(key)?
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect()
    }
}

/// Какой пункт строкового выбора совпал со значением.
pub fn option_of(options: &[Opt], value: &str) -> Option<usize> {
    options.iter().position(|o| o.value == value)
}

/// Число ползунка с шагом: из доли 0…1 в значение, кратное шагу.
pub fn snap(unit: f64, min: f64, max: f64, step: f64) -> f64 {
    let raw = min + unit.clamp(0.0, 1.0) * (max - min);
    let n = ((raw - min) / step).round();
    // Лишние знаки от умножения (0.30000000000000004) ни к чему.
    ((min + n * step) * 1e6).round() / 1e6
}

/// «0.62», «0.8», «0»: до двух знаков, без хвоста нулей.
pub fn decimal(v: f64) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// «в конфиге 13» — что стоит в слоях без Соли (`config`).
pub fn config_note(row: &Row, config: &Reader) -> Option<String> {
    Some(match &row.control {
        Control::Stage => return None,
        Control::Font(kind) => format!("«{}»", first_family(theme_family(config.theme, *kind))),
        Control::Slider { .. } => number(config.number(row.keys[0])?),
        Control::Range { .. } => decimal(config.number(row.keys[0])?),
        Control::Segments(segments) => {
            let at = segment_of(&row.control, |key| config.number(key))?;
            format!("«{}»", segments[at].label)
        }
        Control::Options(options) => {
            let at = option_of(options, config.text(row.keys[0])?)?;
            format!("«{}»", options[at].label)
        }
        Control::Toggle => if config.flag(row.keys[0])? {
            "«включено»"
        } else {
            "«выключено»"
        }
        .to_owned(),
        Control::Text => match config.text(row.keys[0])? {
            "" => "«как задумано»".to_owned(),
            text => format!("«{text}»"),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_row_exists_in_the_built_in_file_with_the_right_kind() {
        let roles = Roles::builtin();
        for section in [
            Section::Wallpaper,
            Section::Bar,
            Section::Notify,
            Section::Launcher,
            Section::Sound,
            Section::Power,
        ] {
            for row in rows(section) {
                let key = row.keys[0];
                assert!(sal::parse_key(key).is_ok(), "{key}: не ключ Соли");
                assert!(
                    section.roots().contains(&key.split('.').next().unwrap()),
                    "{key}: чужой корень"
                );
                let value = roles
                    .get(key)
                    .unwrap_or_else(|| panic!("{key}: нет в файле"));
                match &row.control {
                    Control::Toggle => assert!(value.is_bool(), "{key}"),
                    Control::Slider { min, max } => {
                        let n = value
                            .as_integer()
                            .unwrap_or_else(|| panic!("{key}: не целое"));
                        assert!((*min..=*max).contains(&n), "{key}: {n} вне ползунка");
                    }
                    Control::Range { min, max, .. } => {
                        let n = value
                            .as_float()
                            .unwrap_or_else(|| panic!("{key}: не дробное"));
                        assert!((*min..=*max).contains(&n), "{key}: {n} вне ползунка");
                    }
                    Control::Options(options) => {
                        let text = value.as_str().unwrap_or_else(|| panic!("{key}: не строка"));
                        assert!(option_of(options, text).is_some(), "{key}: «{text}»");
                    }
                    Control::Text => assert!(value.is_str(), "{key}: не строка"),
                    _ => panic!("{key}: такого выбора у ролей нет"),
                }
            }
        }
    }

    #[test]
    fn role_values_are_read_by_salt_keys_and_fall_back_to_the_theme() {
        let roles = Roles::builtin();
        let theme = Theme::default();
        let reader = Reader {
            theme: &theme,
            roles: &roles,
        };
        assert_eq!(reader.text("wallpaper.art.style"), Some("sign"));
        assert_eq!(reader.flag("bar.line.enabled"), Some(true));
        assert_eq!(reader.number("bar.islands.height"), Some(28.0));
        assert_eq!(reader.number("shape.radius"), Some(theme.shape.radius));
        assert_eq!(reader.number("bar.нет.такого"), None);
        assert_eq!(roles.strings("bar.center"), Some(vec!["clock".to_owned()]));
    }

    #[test]
    fn range_snaps_to_its_step_and_prints_short() {
        assert_eq!(snap(0.0, 0.3, 1.0, 0.05), 0.3);
        assert_eq!(snap(1.0, 0.3, 1.0, 0.05), 1.0);
        assert_eq!(snap(0.5, 0.0, 1.0, 0.01), 0.5);
        assert_eq!(snap(0.6213, 0.0, 1.0, 0.01), 0.62);
        assert_eq!(snap(7.0, 0.0, 1.0, 0.01), 1.0, "за краем — на краю");
        assert_eq!(decimal(0.62), "0.62");
        assert_eq!(decimal(0.8), "0.8");
        assert_eq!(decimal(0.0), "0");
        assert_eq!(decimal(1.0), "1");
    }

    #[test]
    fn config_note_tells_what_the_config_has() {
        let roles = Roles::builtin();
        let theme = Theme::default();
        let conf = Reader {
            theme: &theme,
            roles: &roles,
        };
        let note = |id| config_note(find(id).unwrap(), &conf);
        assert_eq!(note("wallpaper.art.style").as_deref(), Some("«знак»"));
        assert_eq!(note("bar.line.enabled").as_deref(), Some("«включено»"));
        assert_eq!(note("launcher.width").as_deref(), Some("680"));
        assert_eq!(note("wallpaper.art.size").as_deref(), Some("0.8"));
    }
}
