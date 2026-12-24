//! Виджет — трейт `Widget` — и то, что ему приходит и что он отвечает:
//! контекст `Cx`, мышь `Input`, клавиши `Key`, ответы `Response`. Держит
//! виджеты вместе `ui::Ui`, сами виджеты — в `widgets`.
//!
//! Каждая анимация виджета называется `вид.что` и настраивается в теме
//! вплоть до одного виджета (см. `theme.toml`). Буфер обмена — `Cx::copy` и
//! `Cx::paste`; перетаскивание виджет начинает через `Cx::start_drag`, а
//! принимает — через `Widget::accepts` и `Widget::drop_data`.

use std::{any::Any, time::Duration};

use accesskit::{ActionRequest, Node};
use parley::Layout;
use transmutatio::Motion;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    dnd::Drag,
    icons::Icons,
    paint::Painter,
    text::{Fonts, TextStyle},
    theme::{Rgba, Theme},
};

/// Куда виджет растягивается, если в группе есть место: `x` — в ширину,
/// `y` — в высоту. `shrink` — лишнего не берёт, но вдоль ряда сжимается,
/// когда тесно (заголовок окна на панели).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grow {
    pub x: bool,
    pub y: bool,
    pub shrink: bool,
}

impl Grow {
    pub const NONE: Self = Self {
        x: false,
        y: false,
        shrink: false,
    };
    pub const X: Self = Self {
        x: true,
        ..Self::NONE
    };
    pub const Y: Self = Self {
        y: true,
        ..Self::NONE
    };
    pub const BOTH: Self = Self {
        x: true,
        y: true,
        shrink: false,
    };
}

/// Что виджету нужно, чтобы считать и рисовать.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub fonts: &'a mut Fonts,
    pub now: Duration,
    pub icons: &'a mut Icons,
    pub(crate) drag: &'a mut Option<Drag>,
    pub(crate) clipboard: &'a mut Clipboard,
    /// Ширина виджета ещё едет ([`Widget::smooth_size`]): ставит `Ui`
    /// перед `paint`.
    pub(crate) resizing: bool,
    /// На сколько ещё не довёрнут знак виджета, в радианах: от него
    /// строится новая страница. Ставит `Ui` перед `paint`.
    pub(crate) turn: f64,
}

/// Просьбы к буферу обмена: исполняет их `shell`.
#[derive(Default)]
pub(crate) struct Clipboard {
    pub(crate) copy: Option<String>,
    pub(crate) paste: bool,
}

impl Cx<'_> {
    /// Начать перетаскивание: кнопка мыши нажата на этом виджете и курсор
    /// сдвинулся.
    pub fn start_drag(&mut self, drag: Drag) {
        *self.drag = Some(drag);
    }

    /// Положить текст в буфер обмена.
    pub fn copy(&mut self, text: impl Into<String>) {
        self.clipboard.copy = Some(text.into());
    }

    /// Попросить текст из буфера обмена: придёт в `Widget::paste`.
    pub fn paste(&mut self) {
        self.clipboard.paste = true;
    }

    /// В `paint`: ширина виджета ещё едет к той, что он попросил, — его
    /// `rect` пока не тот. Доехала или не едет вовсе — `false`.
    pub fn resizing(&self) -> bool {
        self.resizing
    }

    /// В `paint`: на сколько радиан повернуть свой знак (обычно 0).
    pub fn turn(&self) -> f64 {
        self.turn
    }

    pub fn motion(&self, kind: &str, what: &str, id: &str) -> Motion {
        self.theme.motion(kind, what, id)
    }

    pub fn text(&mut self, text: &str, color: Rgba) -> Layout<Rgba> {
        let font = &self.theme.font;
        self.fonts
            .layout(text, &font.family, font.size, color, None)
    }

    /// Текст в стиле: метка, моноширинный, заголовок, знак.
    pub fn styled(&mut self, text: &str, style: TextStyle, color: Rgba) -> Layout<Rgba> {
        self.fonts
            .styled(text, &self.theme.font, style, color, None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Enter(Point),
    Move(Point),
    Leave,
    Press(Point),
    Release(Point),
    /// Колесо или тачпад: вниз — положительные.
    Scroll(Scroll),
}

/// На сколько крутят колесо или ведут по тачпаду.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    /// Шаги колеса (щелчки, бывают и дробные). У тачпада — его путь в
    /// точках, делённый на 15: так шагам радуются и те, кому нужны
    /// только они (громкость, столы).
    pub steps: f64,
    /// Путь в точках, если его дал тачпад: прокрутка идёт за пальцами
    /// сразу, без анимации. У колеса — `None`.
    pub pixels: Option<f64>,
}

impl Scroll {
    /// Колесо: `steps` щелчков.
    pub fn wheel(steps: f64) -> Self {
        Self {
            steps,
            pixels: None,
        }
    }

    /// Тачпад: `pixels` точек пути.
    pub fn touch(pixels: f64) -> Self {
        Self {
            steps: pixels / 15.0,
            pixels: Some(pixels),
        }
    }
}

/// Что делает колесо над виджетом, когда он лежит в прокручиваемой группе
/// ([`crate::layout::Group::scroll`]). Вне таких групп колесо достаётся
/// виджету под курсором всегда.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wheel {
    /// Колесо виджету не нужно: крутится группа.
    #[default]
    Pass,
    /// Меняет значение (ползунок): виджету — только когда у него фокус
    /// клавиатуры, иначе крутится группа и страница не застревает на
    /// каждом ползунке.
    Value,
    /// Крутит своё содержимое (список): всегда виджету.
    Own,
}

/// Клавиша, уже переведённая из кодов Wayland.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub name: KeyName,
    /// Что клавиша печатает в текущей раскладке, с учётом Shift.
    pub text: Option<String>,
    pub mods: Mods,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyName {
    Tab,
    Enter,
    Space,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Буква для сочетаний — латинская и в русской раскладке: Ctrl+C
    /// работает и там.
    Letter(char),
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Key {
    pub fn new(name: KeyName) -> Self {
        Self {
            name,
            text: None,
            mods: Mods::default(),
        }
    }

    /// Клавиша, которая печатает `text`.
    pub fn text(text: &str) -> Self {
        let mut chars = text.chars();
        let name = match (chars.next(), chars.next()) {
            (Some(' '), None) => KeyName::Space,
            (Some(c), None) if c.is_ascii_alphabetic() => KeyName::Letter(c.to_ascii_lowercase()),
            _ => KeyName::Other,
        };
        Self {
            name,
            text: Some(text.into()),
            mods: Mods::default(),
        }
    }

    pub fn with(mut self, mods: Mods) -> Self {
        self.mods = mods;
        self
    }

    /// Ctrl+буква (Shift можно): Ctrl+C, Ctrl+Shift+Z.
    pub fn ctrl(&self, letter: char) -> bool {
        self.mods.ctrl && !self.mods.alt && !self.mods.logo && self.name == KeyName::Letter(letter)
    }

    /// Что вставить в текст: печатное и без Ctrl, Alt и Super.
    pub fn typed(&self) -> Option<&str> {
        if self.mods.ctrl || self.mods.alt || self.mods.logo {
            return None;
        }
        self.text
            .as_deref()
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
    }
}

impl Mods {
    pub const CTRL: Self = Self {
        ctrl: true,
        shift: false,
        alt: false,
        logo: false,
    };
    pub const SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: false,
        logo: false,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    Clicked,
    Changed(f64),
    /// Текст в поле поменяли.
    Edited(String),
    /// В поле нажали Enter.
    Submitted(String),
    /// На виджет бросили текст (или список файлов, `text/uri-list`).
    Dropped(String),
    /// Переключатель или флажок: включён ли теперь.
    Toggled(bool),
    /// Выбран пункт: в выборе, в списке.
    Selected(usize),
    /// Пункт списка открыли: Enter или двойной щелчок.
    Activated(usize),
    /// Курсор перешёл на пункт: меню открывает по наведению подменю.
    Hovered(usize),
    /// Тема поменялась на ходу (файл темы, Соль, новая система). Приходит
    /// программе с пустым именем: перечитать то, что от темы зависит.
    ThemeChanged,
}

pub trait Widget: Any {
    /// Вид — первая часть имени анимаций: `button`, `slider`.
    fn kind(&self) -> &'static str;
    fn id(&self) -> &str;
    /// Желаемый размер в логических точках.
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64);
    /// Тема поменялась: забыть то, что свёрстано по старой (текст).
    fn theme_changed(&mut self) {}
    /// Куда растягивается, если рядом есть место.
    fn grow(&self) -> Grow {
        Grow::NONE
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect);
    /// Где у виджета движущееся, если он умеет рисовать его отдельно
    /// ([`Painter::pass`]): за этими местами оно не бывает. `None` — не
    /// умеет или ещё не рисовался.
    fn moving(&self) -> Option<&[Rect]> {
        None
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response>;
    /// Опоры внутри виджета: к их краям идут линии «построения». Плашка,
    /// которую виджет рисует сам, черта между его строками.
    fn supports(&self, _rect: Rect) -> Vec<Rect> {
        Vec::new()
    }
    /// Непрозрачная плашка, которую виджет рисует сам.
    fn plate(&self, _rect: Rect) -> Option<Rect> {
        None
    }
    /// Вокруг чего поворачивается знак.
    fn pivot(&self, rect: Rect) -> Point {
        rect.center()
    }
    /// Раскрытое поверх всего окна (выпадающий список): где оно сейчас,
    /// если `area` — окно. Пока раскрыто, мышь и колесо — только ему,
    /// нажатие мимо закрывает его ([`Widget::dismiss`]).
    fn overlay(&self, _rect: Rect, _area: Rect) -> Option<Rect> {
        None
    }
    /// Нарисовать раскрытое. Зовётся всегда, после всех виджетов: закрытое
    /// ещё может уходить анимацией.
    fn paint_overlay(&mut self, _cx: &mut Cx, _painter: &mut Painter, _rect: Rect, _area: Rect) {}
    /// Закрыть раскрытое, ничего не выбирая.
    fn dismiss(&mut self, _cx: &mut Cx) {}
    /// Ещё что-то едет — нужен следующий кадр.
    fn animating(&mut self, now: Duration) -> bool;
    fn access(&self, rect: Rect) -> Node;
    fn action(&mut self, _cx: &mut Cx, _request: &ActionRequest) -> Option<Response> {
        None
    }
    /// Берёт фокус клавиатуры (Tab до него доходит).
    fn focusable(&self) -> bool {
        false
    }
    /// Рамка фокуса вокруг, когда до него дошли клавиатурой. Поле без
    /// рамки (строка лаунчера) — без неё: фокус там и так один.
    fn focus_ring(&self) -> bool {
        true
    }
    /// Меняется ли вид от движения мыши над виджетом (подсветка строки под
    /// курсором и т. п.). Нет — поверхность не перерисовывается на каждое
    /// движение, только на вход, выход и нажатия: обоям и надписям ни к
    /// чему кадр на каждый пиксель пути мыши.
    fn tracks_motion(&self) -> bool {
        true
    }
    /// Меняется ли вид, когда курсор входит на виджет или уходит с него
    /// (подсветка кнопки). Нет — вход курсора на поверхность её не
    /// перерисовывает: обои не рисуются заново всякий раз, как мышь уходит
    /// с окна на стол.
    fn tracks_hover(&self) -> bool {
        true
    }
    /// Ширина меняется плавно, анимацией `вид.size`: соседи в ряду
    /// сдвигаются, а не прыгают (модули панели появляются и пропадают).
    /// Пока ширина едет, виджет рисуется только в своей ячейке.
    fn smooth_size(&self) -> bool {
        false
    }
    /// Фокус клавиатуры пришёл или ушёл.
    fn focus(&mut self, _cx: &mut Cx, _focused: bool) {}
    /// Клавиша, пока у виджета фокус.
    fn key(&mut self, _cx: &mut Cx, _rect: Rect, _key: &Key) -> Option<Response> {
        None
    }
    /// Что делает колесо над виджетом в прокручиваемой группе.
    fn wheel(&self) -> Wheel {
        Wheel::Pass
    }
    /// Клавишу листания (PageUp, PageDown, Home, End) виджет в фокусе
    /// берёт себе: поле ввода — Home и End, ползунок — все. Чего не
    /// берёт, тем листается прокручиваемая группа вокруг.
    fn takes_key(&self, _key: &Key) -> bool {
        false
    }
    /// Текст из буфера обмена, который виджет попросил (`Cx::paste`).
    fn paste(&mut self, _cx: &mut Cx, _text: &str) -> Option<Response> {
        None
    }
    /// Тащат что-то с этими типами: какой из них виджет возьмёт.
    fn accepts(&self, _mimes: &[String]) -> Option<String> {
        None
    }
    /// Над виджетом держат то, что он примет (или увели).
    fn drag_over(&mut self, _cx: &mut Cx, _over: bool) {}
    fn drop_data(&mut self, _cx: &mut Cx, _mime: &str, _data: &[u8]) -> Option<Response> {
        None
    }
    /// Части виджета для диктора: пункты выбора, строки списка.
    fn access_children(&self, _rect: Rect) -> Vec<Node> {
        Vec::new()
    }
    /// Какая часть сейчас активна (выбранная строка) — на неё диктор и
    /// смотрит, пока фокус у виджета.
    fn access_active(&self) -> Option<usize> {
        None
    }
    /// Просьба диктора к части виджета.
    fn child_action(
        &mut self,
        _cx: &mut Cx,
        _child: usize,
        _request: &ActionRequest,
    ) -> Option<Response> {
        None
    }
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Виджет, на который бросили: данные придут позже, по трубе.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropTarget(pub(crate) usize);

/// Виджет, который ждёт текст из буфера обмена.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PasteTarget(pub(crate) usize);

pub fn bounds(rect: Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.x0,
        y0: rect.y0,
        x1: rect.x1,
        y1: rect.y1,
    }
}
