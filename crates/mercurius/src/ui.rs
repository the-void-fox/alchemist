//! `Ui` держит виджеты вместе: раскладка (Taffy), мышь, клавиатура и фокус,
//! анимации, дерево доступности, перетаскивание.
//!
//! Модель простая: программа держит `Ui`, виджеты сообщают о нажатиях и
//! изменениях по своему имени (`id`), программа меняет их через
//! `Ui::get_mut`.
//!
//! Клавиатура: Tab и Shift+Tab ведут фокус по виджетам, которые его берут
//! (`Widget::focusable`); рамка фокуса видна, пока работают с клавиатуры, и
//! появляется анимацией `вид.focus`.
//!
//! Прокрутка: группа с [`Group::scroll`] показывает окно в своё
//! содержимое. Колесо и тачпад над ней, PageUp/PageDown/Home/End и фокус,
//! ушедший за край, крутят её; виджет, уехавший за край, мышь не ловит.
//!
//! Поверх всего окна рисует раскрытое виджетом ([`Widget::overlay`]):
//! выпадающий список. Пока оно есть, мышь — только ему.

mod marker;
#[cfg(feature = "pages")]
mod page;

use std::time::Duration;

use accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate,
};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{Point, Rect};

#[cfg(feature = "construct")]
use crate::construct::{Plan, Timing};
#[cfg(feature = "pages")]
pub use page::Page;

use crate::{
    dnd::Drag,
    icons::Icons,
    layout::{self, Group, Item, Placed},
    paint::{Painter, Pass},
    scroll::Scroller,
    text::Fonts,
    theme::{Look, Theme, ThemeSource},
    widget::{
        Clipboard, Cx, DropTarget, Input, Key, KeyName, PasteTarget, Response, Scroll, Wheel,
        Widget,
    },
};

/// Колесо: за щелчок — столько кеглей текста темы (при 14 — 56 точек, как
/// в центре уведомлений).
const WHEEL_LINES: f64 = 4.0;
/// PageUp и PageDown: на окно без стольких кеглей — чтобы не терять, где
/// читал.
const PAGE_KEEP_LINES: f64 = 3.0;

pub struct Ui {
    pub theme: Theme,
    fonts: Fonts,
    icons: Icons,
    widgets: Vec<Box<dyn Widget>>,
    /// Где виджеты сейчас на экране: с учётом прокрутки.
    rects: Vec<Rect>,
    /// В каком окне прокрутки виджет виден (вне его — обрезан); `None` —
    /// не в прокручиваемой группе.
    clips: Vec<Option<Rect>>,
    /// Ширина виджетов, которые меняют её плавно ([`Widget::smooth_size`]):
    /// едет к той, что они просят. `None` — ещё не мерили.
    widths: Vec<Option<Tween>>,
    /// Чья ширина ещё едет, по виджетам; хоть одна — раскладывать заново
    /// каждый кадр.
    resizing: Vec<bool>,
    sizing: bool,
    /// Ширины доехали или прокрутка встала: у виджетов новые места —
    /// дереву диктора тоже.
    moved: bool,
    /// Группы: `groups[0]` — корень, размером с окно.
    groups: Vec<Group>,
    group_rects: Vec<Rect>,
    group_clips: Vec<Option<Rect>>,
    separators: Vec<Rect>,
    separator_clips: Vec<Option<Rect>>,
    /// Где что разложено, пока ничего не прокручено.
    laid: Placed,
    /// Прокручиваемые группы ([`Group::scroll`]) по именам: смещение
    /// переживает пересборку. Не удаляются — пропавшая группа просто не
    /// `alive`.
    scrolls: Vec<Scroller>,
    /// В какой прокрутке (ближайшей) лежит виджет, группа (не считая её
    /// самой) и разделитель: номер в `scrolls`.
    widget_scroll: Vec<Option<usize>>,
    group_scroll: Vec<Option<usize>>,
    separator_scroll: Vec<Option<usize>>,
    /// Окно каждой прокрутки, как оно видно сейчас (с обрезкой внешними),
    /// и на сколько поднято её содержимое вместе с внешними.
    scroll_views: Vec<(Rect, f64)>,
    /// Где курсор: колесо крутит группу под ним.
    pointer_at: Option<Point>,
    /// Тянут полосу прокрутки `scrolls[i]`, взявшись на стольких точках
    /// от верха бегунка.
    bar_drag: Option<(usize, f64)>,
    /// После раскладки — прокрутить к виджету с этим именем.
    /// От какого виджета и до какого.
    scroll_to: Option<(String, String)>,
    /// Масштаб монитора с последнего кадра: смещение — целыми пикселями,
    /// чтобы текст не расплывался.
    scale: f64,
    /// Куда идут новые виджеты: группы, которые сейчас строятся.
    open: Vec<usize>,
    size: (f64, f64),
    hover: Option<usize>,
    /// Последнее событие мыши что-то поменяло на вид.
    pointer_changed: bool,
    pressed: Option<usize>,
    /// Раскладка устарела: виджет поменяли или размер другой.
    stale: bool,
    pub title: String,
    /// Виджет попросил начать перетаскивание.
    drag: Option<Drag>,
    /// Над каким виджетом держат перетаскиваемое.
    drop_over: Option<usize>,
    /// Чей фокус клавиатуры — когда окно его получит.
    focus: Option<usize>,
    /// Фокус есть у окна (композитор отдал клавиатуру).
    has_keyboard: bool,
    /// Кому сказали, что фокус у него.
    focused: Option<usize>,
    /// Рамку фокуса видно: с окном работают с клавиатуры.
    focus_visible: bool,
    /// Рамки фокуса: видна (1) или нет (0), у каждого виджета.
    rings: Vec<Tween>,
    clipboard: Clipboard,
    paste_target: Option<usize>,
    /// Откуда тема, чтобы менять её на ходу; забирает shell.
    source: Option<ThemeSource>,
    /// Насколько поверхность видна: 0 — нет, 1 — целиком. Пока меньше 1,
    /// она ещё и чуть ниже своего места — так появляются всплывающие.
    reveal: Tween,
    /// Появление ждёт первого кадра: куда и с какой анимацией. Пока
    /// поверхность не нарисована, время не идёт — иначе оно уходит на
    /// настройку поверхности композитором и на первую вёрстку, и на экране
    /// остаётся только хвост анимации.
    reveal_waits: Option<(f64, Motion)>,
    /// Появляется «построением».
    #[cfg(feature = "construct")]
    building: Option<Building>,
    /// Кадр уже отдан композитору хоть раз.
    committed: bool,
    /// На сколько точек ниже, когда совсем не видна.
    rise: f64,
    /// Линия по краю поверхности.
    frame: Frame,
    /// Без заливки фона: то, что не нарисовали виджеты, прозрачно.
    transparent: bool,
    /// Залить цветом `card`: окно-лист ([`Ui::sheet`]).
    sheet: bool,
    /// Рисуется под плашками и виджетами.
    backdrop: Option<Box<dyn Backdrop>>,
    /// Ловить мышь только плашками ([`Ui::input_on_plates`]) и какие
    /// последними отданы композитору.
    plates_only: bool,
    input_sent: Option<Vec<Rect>>,
    /// Имя поверхности для `[appear]` и плашки, о которых она сказала
    /// композитору.
    name: Option<String>,
    plates_sent: Vec<Rect>,
    /// Затемнение всей поверхности цветом `scrim`: плашка посреди неё.
    scrim: bool,
    /// Виджеты, что пережили [`Ui::rebuild`], — ждут своего
    /// [`Ui::push_kept`]; с прежними номерами.
    kept: Vec<(usize, Box<dyn Widget>)>,
    /// Подсветки выбранного ([`Ui::mark`]).
    markers: Vec<marker::Marker>,
    /// Страница сменяется другой ([`Ui::rebuild_page`]).
    #[cfg(feature = "pages")]
    turn: Option<page::Turn>,
    /// Нажатием мимо закрыли раскрытое: отпускание никому не слать.
    swallow: bool,
}

/// Что рисовать: всё или, пока сменяется страница, стоящее и приходящее
/// порознь.
#[cfg_attr(not(feature = "pages"), allow(dead_code))]
enum Part<'a> {
    All,
    /// Всё, кроме приходящего в прокрутку `scroll`.
    Old {
        scroll: usize,
        fresh: &'a [bool],
        whole: bool,
    },
    New {
        scroll: usize,
        fresh: &'a [bool],
        whole: bool,
    },
}

impl Part<'_> {
    fn takes_widget(&self, i: usize) -> bool {
        match self {
            Self::All => true,
            Self::Old { fresh, .. } => !fresh[i],
            Self::New { fresh, .. } => fresh[i],
        }
    }

    /// Плашка или черта в прокрутке `at`: имён у них нет, поэтому с новой
    /// страницей приходят все, а с новыми строками — стоят.
    fn takes_box(&self, ui: &Ui, at: Option<usize>) -> bool {
        match *self {
            Self::All => true,
            Self::Old { scroll, whole, .. } => !(whole && ui.scroll_inside(at, scroll)),
            Self::New { scroll, whole, .. } => whole && ui.scroll_inside(at, scroll),
        }
    }
}

/// Идущее «построение» ([`Ui::construct`]).
#[cfg(feature = "construct")]
struct Building {
    timing: Timing,
    /// Виджет-знак: от него линии, он поворачивается. Нет — линии от угла
    /// первой плашки.
    sign: Option<String>,
    /// Всплывающее: затемнение и плашка тоже проявляются.
    popup: bool,
    /// Когда началось; до первого кадра — `None`.
    start: Option<Duration>,
}

/// Построение в одном кадре.
#[cfg(feature = "construct")]
struct Stage {
    timing: Timing,
    plan: Plan,
    origin: Point,
    sign: Option<usize>,
    popup: bool,
    at: Duration,
}

#[cfg(feature = "construct")]
impl Stage {
    /// Насколько видна подложка: всплывающего — вместе со знаком, окна —
    /// вся сразу.
    fn ground(&self) -> f64 {
        if self.popup {
            self.timing.sign(self.at)
        } else {
            1.0
        }
    }

    fn is_sign(&self, i: usize) -> bool {
        self.sign == Some(i)
    }

    /// Знак: проявляется быстрее, чем доворачивается.
    fn paint_sign(&self, painter: &mut Painter, pivot: Point, draw: impl FnOnce(&mut Painter)) {
        let shown = (self.timing.sign(self.at) * 2.0).min(1.0);
        painter.faded(shown, |p| p.turned(pivot, self.timing.turn(self.at), draw));
    }

    /// Плашка. Та, на которой знак, — вместе с ним.
    fn plate(&self, painter: &mut Painter, rect: Rect, draw: impl FnOnce(&mut Painter)) {
        if rect.contains(self.origin) {
            painter.faded(self.timing.sign(self.at), draw);
        } else {
            self.part(painter, rect, draw);
        }
    }

    fn paint_lines(&self, painter: &mut Painter) {
        self.timing.paint_lines(painter, &self.plan, self.at);
    }

    /// Нарисовать часть настолько, насколько до неё дошли линии.
    fn part(&self, painter: &mut Painter, rect: Rect, draw: impl FnOnce(&mut Painter)) {
        let shown = self.timing.item(self.at, self.plan.arrival(rect));
        if shown <= 0.0 {
            return;
        }
        let travel = self.timing.travel(self.at);
        if travel >= 1.0 {
            return painter.faded(shown, draw);
        }
        let passed = self.plan.passed(rect, travel);
        painter.clipped(passed, |p| p.faded(shown, draw));
    }
}

/// Без фичи построения не бывает.
#[cfg(not(feature = "construct"))]
struct Stage(std::convert::Infallible);

#[cfg(not(feature = "construct"))]
impl Stage {
    fn ground(&self) -> f64 {
        match self.0 {}
    }
    fn is_sign(&self, _: usize) -> bool {
        match self.0 {}
    }
    fn paint_sign(&self, _: &mut Painter, _: Point, _: impl FnOnce(&mut Painter)) {
        match self.0 {}
    }
    fn plate(&self, _: &mut Painter, _: Rect, _: impl FnOnce(&mut Painter)) {
        match self.0 {}
    }
    fn part(&self, _: &mut Painter, _: Rect, _: impl FnOnce(&mut Painter)) {
        match self.0 {}
    }
    fn paint_lines(&self, _: &mut Painter) {
        match self.0 {}
    }
}

/// Подложка во всю поверхность: под плашками и виджетами, мышь не ловит
/// (линия, которая тянется за плашками панели).
pub trait Backdrop {
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, area: Rect);
    /// Ещё движется — нужен следующий кадр.
    fn animating(&mut self, _now: Duration) -> bool {
        false
    }
}

/// Где у поверхности линия-край.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Frame {
    #[default]
    None,
    /// Вокруг: всплывающие.
    All,
    /// Снизу: панель вверху экрана.
    Bottom,
    /// Сверху: панель внизу.
    Top,
}

impl Ui {
    pub fn new(theme: Theme, title: &str) -> Self {
        let icons = Icons::new(&theme.icons.theme);
        Self {
            theme,
            fonts: Fonts::new(),
            icons,
            widgets: Vec::new(),
            rects: Vec::new(),
            clips: Vec::new(),
            widths: Vec::new(),
            resizing: Vec::new(),
            sizing: false,
            moved: false,
            groups: vec![Group::row()],
            group_rects: Vec::new(),
            group_clips: Vec::new(),
            separators: Vec::new(),
            separator_clips: Vec::new(),
            laid: Placed::default(),
            scrolls: Vec::new(),
            widget_scroll: Vec::new(),
            group_scroll: Vec::new(),
            separator_scroll: Vec::new(),
            scroll_views: Vec::new(),
            pointer_at: None,
            bar_drag: None,
            scroll_to: None,
            scale: 1.0,
            open: vec![0],
            size: (0.0, 0.0),
            hover: None,
            pointer_changed: false,
            pressed: None,
            stale: true,
            title: title.into(),
            drag: None,
            drop_over: None,
            focus: None,
            has_keyboard: false,
            focused: None,
            focus_visible: false,
            rings: Vec::new(),
            clipboard: Clipboard::default(),
            paste_target: None,
            source: None,
            reveal: Tween::new(1.0),
            reveal_waits: None,
            #[cfg(feature = "construct")]
            building: None,
            committed: false,
            rise: 0.0,
            frame: Frame::None,
            transparent: false,
            sheet: false,
            backdrop: None,
            plates_only: false,
            input_sent: None,
            name: None,
            plates_sent: Vec::new(),
            scrim: false,
            kept: Vec::new(),
            markers: Vec::new(),
            #[cfg(feature = "pages")]
            turn: None,
            swallow: false,
        }
    }

    /// Рисовать `backdrop` под плашками и виджетами.
    pub fn backdrop(mut self, backdrop: impl Backdrop + 'static) -> Self {
        self.backdrop = Some(Box::new(backdrop));
        self
    }

    /// Ловить мышь только плашками ([`Group::plate`]): щелчок между ними
    /// уходит тому, что под поверхностью.
    pub fn input_on_plates(mut self) -> Self {
        self.plates_only = true;
        self
    }

    /// Где поверхность ловит мышь, если это поменялось с прошлого вопроса.
    /// `None` — всё как было (или ловит вся). Спрашивает `shell` с каждым
    /// кадром.
    pub(crate) fn take_input_region(&mut self) -> Option<Vec<Rect>> {
        if !self.plates_only {
            return None;
        }
        let plates: Vec<Rect> = (self.groups.iter().zip(&self.group_rects))
            .filter(|(group, rect)| group.plate_shown(**rect) > 0.0)
            .map(|(_, rect)| *rect)
            .collect();
        if self.input_sent.as_ref() == Some(&plates) {
            return None;
        }
        self.input_sent = Some(plates.clone());
        Some(plates)
    }

    /// Имя поверхности для `[appear]`, если у неё нет своего появления.
    pub fn named(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    /// Появляется и уходит «ртутью».
    fn mercury(&self) -> bool {
        (self.name.as_deref()).is_some_and(|n| self.theme.appear.look(n) == Look::Mercury)
    }

    /// Непрозрачные плашки для композитора, если они поменялись: из них
    /// «ртуть» и растёт. Только у поверхности с таким появлением — у
    /// остальных композитор своего добавлять не должен. Спрашивает `shell`
    /// с каждым кадром, после отрисовки.
    pub(crate) fn take_plates(&mut self, now: Duration) -> Option<Vec<Rect>> {
        let mercury = self.mercury();
        let solid = self.theme.colors.card.0[3] == 255;
        let mut plates: Vec<Rect> = Vec::new();
        if mercury && solid && self.reveal.value(now) >= 1.0 {
            plates.extend(
                (self.groups.iter().zip(&self.group_rects))
                    .filter(|(g, r)| g.card || g.plate_shown(**r) >= 1.0)
                    .map(|(_, r)| *r),
            );
            let own = self.widgets.iter().zip(&self.rects);
            plates.extend(own.filter_map(|(w, r)| w.plate(*r)));
            if !self.transparent {
                plates = vec![Rect::new(0.0, 0.0, self.size.0, self.size.1)];
            }
        }
        if plates == self.plates_sent {
            return None;
        }
        self.plates_sent.clone_from(&plates);
        Some(plates)
    }

    /// Линия по краю (цвет `line`): у всплывающих поверх окон.
    /// Фон не заливать: поверхность прозрачна там, где нет виджетов
    /// (меню поверх экрана: щелчок мимо карточки — закрыть).
    pub fn transparent(mut self) -> Self {
        self.transparent = true;
        self
    }

    /// Окно программы — лист поверх обоев: залить цветом `card`, а не
    /// `background`, иначе окно сливается с обоями (настройки).
    pub fn sheet(mut self) -> Self {
        self.sheet = true;
        self
    }

    /// Затемнить всю поверхность цветом `scrim` (под лаунчером): при
    /// появлении проявляется вместе со всем, но не сдвигается. Щелчок мимо
    /// плашек (групп `.card()`) приходит как `("scrim", Activated(0))`.
    pub fn scrim(mut self) -> Self {
        self.scrim = true;
        self.transparent = true;
        self
    }

    pub fn frame(self) -> Self {
        self.frame_edge(Frame::All)
    }

    /// Линия по одному краю (цвет `separator`): у панелей.
    pub fn frame_edge(mut self, frame: Frame) -> Self {
        self.frame = frame;
        self
    }

    /// Появиться (`to` = 1) или исчезнуть (0) анимацией `motion`; пока не
    /// видна целиком, поверхность на `rise` точек ниже своего места.
    ///
    /// У новой поверхности анимация начинается, когда её первый кадр
    /// отдан композитору ([`Ui::committed`]), а не сейчас: первый кадр
    /// рисуется с тем, что было до неё (обычно 0 — не видна).
    ///
    /// «Ртуть» уводит композитор, и последняя картинка ему ещё нужна: такая
    /// поверхность не гаснет, а остаётся как есть, пока её не закроют.
    pub fn reveal(&mut self, to: f64, rise: f64, motion: &Motion, now: Duration) {
        if to <= 0.0 && self.mercury() {
            return;
        }
        self.rise = rise;
        if self.committed || motion.length().is_zero() {
            self.reveal_waits = None;
            self.reveal.go(to, motion, now);
        } else {
            self.reveal_waits = Some((to, *motion));
        }
    }

    /// Появиться впервые так, как велит `[appear]` темы для `name`: обычно —
    /// [`Ui::reveal`] с нуля или «построением» от виджета `sign`.
    /// Выключенная `motion` — сразу, каким бы вид ни был.
    pub fn appear(
        &mut self,
        name: &str,
        sign: Option<&str>,
        rise: f64,
        motion: &Motion,
        now: Duration,
    ) {
        self.name = Some(name.to_owned());
        if !motion.length().is_zero() && self.start_construct(name, sign, true, now) {
            self.rise = rise;
            self.set_revealed(1.0);
            return;
        }
        self.set_revealed(0.0);
        self.reveal(1.0, rise, motion, now);
    }

    /// Содержимое окна появляется «построением» от виджета `sign`, если
    /// так в `[appear]` темы для `name`; иначе — сразу всё.
    pub fn construct(&mut self, name: &str, sign: &str, now: Duration) {
        self.start_construct(name, Some(sign), false, now);
    }

    #[cfg(feature = "construct")]
    fn start_construct(
        &mut self,
        name: &str,
        sign: Option<&str>,
        popup: bool,
        now: Duration,
    ) -> bool {
        self.building = Timing::new(&self.theme, name).map(|timing| Building {
            timing,
            sign: sign.map(str::to_owned),
            popup,
            start: self.committed.then_some(now),
        });
        self.building.is_some()
    }

    #[cfg(not(feature = "construct"))]
    fn start_construct(&mut self, _: &str, _: Option<&str>, _: bool, _: Duration) -> bool {
        false
    }

    /// Построение ещё идёт; кончилось — забыть.
    fn constructing(&mut self, now: Duration) -> bool {
        #[cfg(feature = "construct")]
        {
            let over = |b: &Building| {
                b.start
                    .is_some_and(|start| now.saturating_sub(start) >= b.timing.length())
            };
            if self.building.as_ref().is_some_and(over) {
                self.building = None;
            }
            self.building.is_some()
        }
        #[cfg(not(feature = "construct"))]
        {
            let _ = now;
            false
        }
    }

    /// За работу взялись, не дожидаясь: части — сразу все, линии стираются.
    fn hurry(&mut self, now: Duration) {
        #[cfg(feature = "construct")]
        if let Some(b) = &mut self.building
            && let Some(start) = &mut b.start
        {
            *start = (*start).min(now.saturating_sub(b.timing.settled()));
        }
        #[cfg(feature = "pages")]
        if let Some(turn) = &mut self.turn {
            turn.hurry(now);
        }
        #[cfg(not(feature = "construct"))]
        let _ = now;
    }

    /// Что от построения видно в этом кадре.
    #[cfg(feature = "construct")]
    fn stage(&self, now: Duration) -> Option<Stage> {
        let b = self.building.as_ref()?;
        let sign =
            (b.sign.as_deref()).and_then(|id| self.widgets.iter().position(|w| w.id() == id));
        let mut supports: Vec<Rect> = (self.groups.iter().zip(&self.group_rects))
            .filter(|(g, r)| g.card || g.plate_shown(**r) > 0.0)
            .map(|(_, r)| *r)
            .collect();
        supports.extend(&self.separators);
        for (widget, rect) in self.widgets.iter().zip(&self.rects) {
            supports.extend(widget.supports(*rect));
        }
        let (w, h) = self.size;
        let whole = Rect::new(0.0, 0.0, w, h);
        let origin = match sign {
            Some(i) => self.widgets[i].pivot(self.rects[i]),
            None => supports.first().unwrap_or(&whole).origin(),
        };
        // Всплывающее строится на своей плашке, а не по всему экрану.
        let area = match supports.first() {
            Some(plate) if b.popup => *plate,
            _ => whole,
        };
        Some(Stage {
            timing: b.timing.clone(),
            plan: Plan::new(origin, area, &supports),
            origin,
            sign,
            popup: b.popup,
            at: b.start.map_or(Duration::ZERO, |s| now.saturating_sub(s)),
        })
    }

    /// Сразу видна или нет, без анимации.
    pub fn set_revealed(&mut self, to: f64) {
        self.reveal = Tween::new(to);
        self.reveal_waits = None;
    }

    /// Кадр отдан композитору: появление, которое ждало первого кадра,
    /// начинается с этого мгновения. Зовёт `shell` после каждого коммита.
    pub(crate) fn committed(&mut self, now: Duration) {
        self.committed = true;
        if let Some((to, motion)) = self.reveal_waits.take() {
            self.reveal.go(to, &motion, now);
        }
        #[cfg(feature = "construct")]
        if let Some(b) = &mut self.building {
            b.start.get_or_insert(now);
        }
        #[cfg(feature = "pages")]
        if let Some(turn) = &mut self.turn {
            turn.start.get_or_insert(now);
        }
    }

    /// Поверхность ещё появляется или уходит ([`Ui::reveal`]).
    pub(crate) fn revealing(&mut self, now: Duration) -> bool {
        self.reveal.moving(now) || self.reveal_waits.is_some() || self.constructing(now)
    }

    /// Кадр уже отдан композитору хоть раз: поверхность была на экране.
    pub(crate) fn was_committed(&self) -> bool {
        self.committed
    }

    /// Насколько видна сейчас.
    pub fn revealed(&self, now: Duration) -> f64 {
        self.reveal.value(now)
    }

    /// Менять тему на ходу: когда меняется любой её слой (файл темы,
    /// выбор в Соли, система после `rebuild switch`), программа
    /// перерисовывается с новой и получает [`Response::ThemeChanged`].
    pub fn follow(mut self, source: ThemeSource) -> Self {
        self.source = Some(source);
        self
    }

    pub(crate) fn take_source(&mut self) -> Option<ThemeSource> {
        self.source.take()
    }

    /// Новая тема: виджеты верстаются по ней заново. `false` — она та же.
    pub fn set_theme(&mut self, theme: Theme) -> bool {
        if theme == self.theme {
            return false;
        }
        if theme.icons.theme != self.theme.icons.theme {
            self.icons = Icons::new(&theme.icons.theme);
        }
        self.theme = theme;
        for widget in &mut self.widgets {
            widget.theme_changed();
        }
        // Новый шрифт — новые ширины сразу, без анимации.
        self.widths.fill(None);
        self.resizing.fill(false);
        self.sizing = false;
        self.stale = true;
        true
    }

    /// Корень — ряд (панель) по умолчанию; для окна — обычно колонка.
    pub fn root(mut self, group: Group) -> Self {
        let items = std::mem::take(&mut self.groups[0].items);
        self.groups[0] = group.settings();
        self.groups[0].items = items;
        self.stale = true;
        self
    }

    /// Собрать содержимое заново: окно с разделами и поиском меняет целые
    /// страницы. Корень и тема остаются. Виджеты с именами из `keep`
    /// переживают пересборку (поле поиска не теряет текст и фокус, ползунок
    /// не теряет захват мыши) — их возвращает [`Ui::push_kept`]. Что под
    /// мышью, нажато и в фокусе, находится по имени.
    pub fn rebuild(&mut self, keep: &[&str], now: Duration, build: impl FnOnce(&mut Self)) {
        self.rebuild_with(keep, now, build);
    }

    /// То же; отдаёт виджеты, что не пережили, с их прежними номерами.
    fn rebuild_with(
        &mut self,
        keep: &[&str],
        now: Duration,
        build: impl FnOnce(&mut Self),
    ) -> Vec<(usize, Box<dyn Widget>)> {
        let id_of = |ui: &Self, at: Option<usize>| {
            at.and_then(|i| ui.widgets.get(i))
                .map(|w| w.id().to_owned())
        };
        let (hover, pressed) = (id_of(self, self.hover), id_of(self, self.pressed));
        let (focus, focused) = (id_of(self, self.focus), id_of(self, self.focused));
        let drop_over = id_of(self, self.drop_over);
        let (kept, mut dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut self.widgets)
            .into_iter()
            .enumerate()
            .partition(|(_, w)| keep.contains(&w.id()));
        self.kept = kept;
        self.rects.clear();
        self.clips.clear();
        self.widths.clear();
        self.resizing.clear();
        self.rings.clear();
        self.sizing = false;
        self.groups.truncate(1);
        self.groups[0].items.clear();
        self.group_rects.clear();
        self.group_clips.clear();
        self.separators.clear();
        self.separator_clips.clear();
        // Смещения прокруток остаются: они по именам групп.
        self.open = vec![0];
        self.hover = None;
        self.pressed = None;
        self.focus = None;
        self.focused = None;
        self.drop_over = None;
        self.paste_target = None;
        self.input_sent = None;
        self.plates_sent.clear();
        self.stale = true;
        build(self);
        // Не взятые обратно — не нужны.
        dropped.append(&mut self.kept);
        let find = |ui: &Self, id: Option<String>| {
            let id = id?;
            ui.widgets.iter().position(|w| w.id() == id)
        };
        self.hover = find(self, hover);
        self.pressed = find(self, pressed);
        self.drop_over = find(self, drop_over);
        self.focus = find(self, focus.clone());
        // Тот, кто и был в фокусе, остался тем же виджетом — ему не надо
        // говорить об этом заново.
        if let Some(id) = &focused
            && keep.contains(&id.as_str())
            && Some(id) == focus.as_ref()
        {
            self.focused = self.focus;
        }
        self.refocus(now);
        dropped
    }

    /// После [`Ui::rebuild`]: поставить в текущую группу уцелевший виджет
    /// `widget.id()`, а если такого не было — новый `widget`.
    pub fn push_kept(&mut self, widget: impl Widget) -> &mut Self {
        match self.kept.iter().position(|(_, w)| w.id() == widget.id()) {
            Some(i) => {
                let (_, old) = self.kept.remove(i);
                self.add(Item::Widget(self.widgets.len()));
                self.widgets.push(old);
                self.rings.push(Tween::new(0.0));
                self.widths.push(None);
                self.resizing.push(false);
                self
            }
            None => self.push(widget),
        }
    }

    /// Имена виджетов, по порядку.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.widgets.iter().map(|w| w.id())
    }

    /// Имя виджета, у которого фокус клавиатуры.
    pub fn focused_id(&self) -> Option<&str> {
        Some(self.widgets.get(self.focus?)?.id())
    }

    fn add(&mut self, item: Item) {
        let current = *self.open.last().expect("корень открыт всегда");
        self.groups[current].items.push(item);
        self.stale = true;
    }

    /// Виджет — в группу, которая сейчас строится (сначала это корень).
    pub fn push(&mut self, widget: impl Widget) -> &mut Self {
        self.add(Item::Widget(self.widgets.len()));
        self.widgets.push(Box::new(widget));
        self.rings.push(Tween::new(0.0));
        self.widths.push(None);
        self.resizing.push(false);
        self
    }

    /// Группа: всё, что `build` добавит, окажется в ней.
    pub fn group(&mut self, group: Group, build: impl FnOnce(&mut Self)) -> &mut Self {
        let g = self.groups.len();
        self.add(Item::Group(g));
        self.groups.push(group.settings());
        self.open.push(g);
        build(self);
        self.open.pop();
        self
    }

    pub fn row(&mut self, build: impl FnOnce(&mut Self)) -> &mut Self {
        self.group(Group::row(), build)
    }

    pub fn column(&mut self, build: impl FnOnce(&mut Self)) -> &mut Self {
        self.group(Group::column(), build)
    }

    /// Распорка: забирает свободное место, всё после неё — к дальнему краю.
    pub fn spacer(&mut self) -> &mut Self {
        self.add(Item::Spacer);
        self
    }

    /// Распорка с весом: свободное место делится между такими по весам
    /// (в сумме — не меньше 1).
    pub fn spacer_share(&mut self, weight: f64) -> &mut Self {
        self.add(Item::Share(weight as f32));
        self
    }

    /// Тонкая линия поперёк группы.
    pub fn separator(&mut self) -> &mut Self {
        self.add(Item::Separator);
        self
    }

    /// Сколько места хочет виджет `id` (его `measure`): открыть
    /// всплывающее ровно по содержимому, пока его ещё нет на экране.
    pub fn measure(&mut self, id: &str, now: Duration) -> Option<(f64, f64)> {
        let (mut cx, widgets) = self.cx(now);
        let widget = widgets.iter_mut().find(|w| w.id() == id)?;
        Some(widget.measure(&mut cx))
    }

    /// Сколько места хотят все виджеты вместе, с отступами групп: открыть
    /// всплывающее из многих виджетов ровно по содержимому.
    pub fn natural_size(&mut self, now: Duration) -> (f64, f64) {
        let shape = self.theme.shape.clone();
        let (mut cx, widgets) = self.cx(now);
        let sizes: Vec<_> = widgets.iter_mut().map(|w| w.measure(&mut cx)).collect();
        let grows: Vec<_> = widgets.iter().map(|w| w.grow()).collect();
        layout::natural(&self.groups, &sizes, &grows, &shape)
    }

    /// Виджет по имени, чтобы поменять: текст, значение.
    pub fn get_mut<W: Widget>(&mut self, id: &str) -> Option<&mut W> {
        self.stale = true;
        self.widgets
            .iter_mut()
            .find(|w| w.id() == id)
            .and_then(|w| w.as_any_mut().downcast_mut())
    }

    fn cx(&mut self, now: Duration) -> (Cx<'_>, &mut Vec<Box<dyn Widget>>) {
        (
            Cx {
                theme: &self.theme,
                fonts: &mut self.fonts,
                icons: &mut self.icons,
                now,
                drag: &mut self.drag,
                clipboard: &mut self.clipboard,
                resizing: false,
                turn: 0.0,
            },
            &mut self.widgets,
        )
    }

    pub fn resize(&mut self, width: f64, height: f64) {
        if self.size != (width, height) {
            self.size = (width, height);
            self.stale = true;
        }
    }

    /// Разложить по группам (см. `layout`), если что-то поменялось или
    /// чья-то ширина ещё едет, и сдвинуть то, что в прокручиваемых
    /// группах, на их смещение к `now`.
    fn layout(&mut self, now: Duration) {
        let relaid = self.stale || self.sizing;
        if relaid {
            self.relayout(now);
            self.link_scrolls(now);
        }
        // Без прокручиваемых групп места меняет только раскладка.
        if relaid || self.scrolls.iter().any(|s| s.alive) {
            self.place_scrolled(now);
        }
        if let Some((from, to)) = self.scroll_to.take()
            && let Some(i) = self.widgets.iter().position(|w| w.id() == from)
        {
            let last = self.widgets.iter().position(|w| w.id() == to);
            self.scroll_into(i, last.unwrap_or(i), now);
            self.place_scrolled(now);
        }
    }

    fn relayout(&mut self, now: Duration) {
        self.stale = false;
        let shape = self.theme.shape.clone();
        let size = self.size;
        let (mut cx, widgets) = self.cx(now);
        let mut sizes: Vec<(f64, f64)> = widgets.iter_mut().map(|w| w.measure(&mut cx)).collect();
        let grows: Vec<_> = widgets.iter().map(|w| w.grow()).collect();
        let was = std::mem::take(&mut self.sizing);
        let smooth = (self.widgets.iter())
            .zip(&mut self.widths)
            .zip(&mut self.resizing);
        for (((widget, width), resizing), (w, _)) in smooth.zip(&mut sizes) {
            *resizing = false;
            if !widget.smooth_size() {
                *width = None;
                continue;
            }
            // Первый раз — сразу своя ширина: едет только перемена.
            let tween = width.get_or_insert_with(|| Tween::new(*w));
            if tween.target() != *w {
                let motion = self.theme.motion(widget.kind(), "size", widget.id());
                tween.go(*w, &motion, now);
            }
            // Сначала `moving`: доехавшая отдаёт ровно цель.
            *resizing = tween.moving(now);
            self.sizing |= *resizing;
            *w = tween.value(now);
        }
        self.moved |= was && !self.sizing;
        self.laid = layout::compute(&self.groups, &sizes, &grows, &shape, size);
    }

    /// После раскладки: кто в какой прокрутке, окна и высоты содержимого.
    fn link_scrolls(&mut self, now: Duration) {
        let n = self.groups.len();
        let mut parent = vec![None; n];
        let mut widget_group = vec![0; self.widgets.len()];
        for (g, group) in self.groups.iter().enumerate() {
            for item in &group.items {
                match *item {
                    Item::Widget(i) => widget_group[i] = g,
                    Item::Group(c) => parent[c] = Some(g),
                    _ => {}
                }
            }
        }
        for scroll in &mut self.scrolls {
            scroll.alive = false;
        }
        // Своя прокрутка группы, если она прокручивается.
        let mut own = vec![None; n];
        for (g, group) in self.groups.iter().enumerate() {
            let Some(id) = &group.scroll else { continue };
            let s = match self.scrolls.iter().position(|s| &s.id == id) {
                Some(s) => s,
                None => {
                    self.scrolls.push(Scroller::new(id));
                    self.scrolls.len() - 1
                }
            };
            let scroll = &mut self.scrolls[s];
            scroll.alive = true;
            scroll.group = g;
            scroll.view = self.laid.groups.get(g).copied().unwrap_or_default();
            scroll.content = self.laid.content.get(g).copied().unwrap_or_default();
            scroll.clamp(now);
            own[g] = Some(s);
        }
        // Ближайшая прокрутка над группой `g`, считая её саму.
        let inner = |mut g: Option<usize>| {
            while let Some(at) = g {
                if own[at].is_some() {
                    return own[at];
                }
                g = parent[at];
            }
            None
        };
        self.widget_scroll = widget_group.iter().map(|&g| inner(Some(g))).collect();
        self.group_scroll = (0..n).map(|g| inner(parent[g])).collect();
        self.separator_scroll = (self.laid.separator_groups.iter())
            .map(|&g| inner(Some(g)))
            .collect();
        for scroll in self.scrolls.iter_mut().filter(|s| s.alive) {
            scroll.parent = inner(parent[scroll.group]);
        }
    }

    /// Смещение к `now` — целыми пикселями монитора.
    fn snap(&self, offset: f64) -> f64 {
        (offset * self.scale).round() / self.scale
    }

    /// Где всё видно сейчас: разложенное, поднятое на смещения прокруток,
    /// и в каком окне оно обрезано.
    fn place_scrolled(&mut self, now: Duration) {
        let n = self.scrolls.len();
        self.scroll_views.clear();
        self.scroll_views.resize(n, (Rect::ZERO, 0.0));
        // Снаружи внутрь: группы нумеруются в порядке постройки, внешняя —
        // раньше вложенной.
        let mut order: Vec<usize> = (0..n).filter(|&s| self.scrolls[s].alive).collect();
        order.sort_by_key(|&s| self.scrolls[s].group);
        for s in order {
            let scroll = &self.scrolls[s];
            let (outer, base) = match scroll.parent {
                Some(p) => (Some(self.scroll_views[p].0), self.scroll_views[p].1),
                None => (None, 0.0),
            };
            let view = up(scroll.view, base);
            let view = outer.map_or(view, |o| o.intersect(view));
            let dy = base + self.snap(scroll.at(now));
            self.scroll_views[s] = (view, dy);
        }
        let views = &self.scroll_views;
        let shown = |r: Rect, s: Option<usize>| match s {
            Some(s) => (up(r, views[s].1), Some(views[s].0)),
            None => (r, None),
        };
        let at = |list: &[Option<usize>], i: usize| list.get(i).copied().flatten();
        (self.rects, self.clips) = (self.laid.widgets.iter().enumerate())
            .map(|(i, r)| shown(*r, at(&self.widget_scroll, i)))
            .unzip();
        (self.group_rects, self.group_clips) = (self.laid.groups.iter().enumerate())
            .map(|(g, r)| shown(*r, at(&self.group_scroll, g)))
            .unzip();
        (self.separators, self.separator_clips) = (self.laid.separators.iter().enumerate())
            .map(|(i, r)| shown(*r, at(&self.separator_scroll, i)))
            .unzip();
    }

    pub fn paint(&mut self, painter: &mut Painter, now: Duration) {
        self.scale = painter.scale().max(0.01);
        self.tick_scrolls(now);
        self.layout(now);
        let shown = self.reveal.value(now).clamp(0.0, 1.0);
        let rise = (1.0 - shown) * self.rise;
        self.constructing(now);
        #[cfg(feature = "construct")]
        let stage = self.stage(now);
        #[cfg(not(feature = "construct"))]
        let stage: Option<Stage> = None;
        let ground = stage.as_ref().map_or(1.0, Stage::ground);
        painter.faded(shown, |painter| {
            if self.scrim {
                let (w, h) = self.size;
                let scrim = self.theme.colors.scrim.fade(ground);
                painter.fill(Rect::new(0.0, 0.0, w, h), 0.0, scrim);
            }
            painter.shifted(0.0, rise, |painter| {
                self.paint_all(painter, now, stage.as_ref())
            });
        });
    }

    /// Места движущегося ([`Widget::moving`]) у всех виджетов; пусто —
    /// отдельно его не нарисовать.
    pub fn moving(&self) -> Vec<Rect> {
        let places = self.widgets.iter().filter_map(|w| w.moving());
        places.flatten().copied().collect()
    }

    /// Только движущееся — поверх кадра, нарисованного без него
    /// ([`Pass::Still`]). Места виджетов — от прошлого кадра.
    pub fn paint_moving(&mut self, painter: &mut Painter, now: Duration) {
        painter.only(Pass::Moving);
        let rects = self.rects.clone();
        let (mut cx, widgets) = self.cx(now);
        for (widget, rect) in widgets.iter_mut().zip(&rects) {
            if widget.moving().is_some() {
                widget.paint(&mut cx, painter, *rect);
            }
        }
    }

    fn paint_all(&mut self, painter: &mut Painter, now: Duration, stage: Option<&Stage>) {
        let ground = stage.map_or(1.0, Stage::ground);
        let (w, h) = self.size;
        if !self.transparent {
            let c = &self.theme.colors;
            let fill = if self.sheet { c.card } else { c.background };
            painter.fill(Rect::new(0.0, 0.0, w, h), 0.0, fill.fade(ground));
        }
        if let Some(mut backdrop) = self.backdrop.take() {
            let (mut cx, _) = self.cx(now);
            painter.faded(ground, |p| {
                backdrop.paint(&mut cx, p, Rect::new(0.0, 0.0, w, h));
            });
            self.backdrop = Some(backdrop);
        }
        #[cfg(feature = "pages")]
        if self.turn.as_ref().is_some_and(|turn| turn.over(now)) {
            self.turn = None;
        }
        #[cfg(feature = "pages")]
        if let Some(mut turn) = self.turn.take_if(|_| stage.is_none()) {
            self.paint_turn(painter, now, &mut turn);
            self.turn = Some(turn);
        } else {
            self.paint_parts(painter, now, stage, &Part::All, None);
        }
        #[cfg(not(feature = "pages"))]
        self.paint_parts(painter, now, stage, &Part::All, None);
        self.paint_bars(painter, now);
        if let Some(s) = stage {
            s.paint_lines(painter);
        }
        let soft = self.theme.colors.separator;
        match self.frame {
            Frame::None => {}
            Frame::All => {
                let line = self.theme.colors.line;
                let edge = Rect::new(0.5, 0.5, w - 0.5, h - 0.5);
                painter.stroke(edge, self.theme.shape.radius, 1.0, line.fade(ground));
            }
            Frame::Bottom => painter.fill(Rect::new(0.0, h - 1.0, w, h), 0.0, soft),
            Frame::Top => painter.fill(Rect::new(0.0, 0.0, w, 1.0), 0.0, soft),
        }
        let rects = self.rects.clone();
        let (mut cx, widgets) = self.cx(now);
        for (widget, rect) in widgets.iter_mut().zip(rects) {
            widget.paint_overlay(&mut cx, painter, rect, Rect::new(0.0, 0.0, w, h));
        }
    }

    /// Плашки, черты, подсветки, виджеты и рамки фокуса — то, что в `part`.
    /// `sign` — чей знак поворачивается и на сколько ещё.
    fn paint_parts(
        &mut self,
        painter: &mut Painter,
        now: Duration,
        stage: Option<&Stage>,
        part: &Part,
        sign: Option<(usize, f64)>,
    ) {
        let h = self.size.1;
        let c = &self.theme.colors;
        let radius = self.theme.shape.radius;
        let groups = self
            .groups
            .iter()
            .zip(&self.group_rects)
            .zip(&self.group_clips);
        for (g, ((group, rect), clip)) in groups.enumerate() {
            if !group.card && group.plate_shown(*rect) <= 0.0 {
                continue;
            }
            if !part.takes_box(self, self.group_scroll[g]) {
                continue;
            }
            let draw = |painter: &mut Painter| {
                if group.card {
                    plate(painter, &self.theme, *rect, group.outline);
                }
                let shown = group.plate_shown(*rect);
                if shown > 0.0 {
                    painter.fill(*rect, radius, c.card.fade(shown));
                    let edge = rect.inset(-0.5);
                    painter.stroke(edge, (radius - 0.5).max(0.0), 1.0, c.line.fade(shown));
                }
            };
            within(painter, *clip, *rect, |p| match stage {
                Some(s) => s.plate(p, *rect, draw),
                None => draw(p),
            });
        }
        for (i, (line, clip)) in (self.separators.iter())
            .zip(&self.separator_clips)
            .enumerate()
        {
            if !part.takes_box(self, self.separator_scroll[i]) {
                continue;
            }
            let draw = |p: &mut Painter| p.fill(*line, 0.0, c.separator);
            within(painter, *clip, *line, |p| match stage {
                Some(s) => s.part(p, *line, draw),
                None => draw(p),
            });
        }
        let mut markers = std::mem::take(&mut self.markers);
        self.paint_markers(
            &mut markers,
            painter,
            now,
            |i| part.takes_widget(i),
            |p, rect, draw| match stage {
                Some(s) => s.part(p, rect, |p| draw(p)),
                None => draw(p),
            },
        );
        self.markers = markers;
        let rects = self.rects.clone();
        let clips = self.clips.clone();
        // Чья ширина едет — рисуется только в своей ячейке (по высоте — во
        // всю поверхность): к соседям не залезет. И сам знает, что едет.
        let resizing = self.resizing.clone();
        let (mut cx, widgets) = self.cx(now);
        let all = widgets.iter_mut().zip(&rects).zip(&clips).zip(resizing);
        for (i, (((widget, rect), clip), sizing)) in all.enumerate() {
            if !part.takes_widget(i) {
                continue;
            }
            cx.turn = sign.filter(|(s, _)| *s == i).map_or(0.0, |(_, turn)| turn);
            cx.resizing = sizing;
            if sizing {
                let cell = Rect::new(rect.x0, 0.0, rect.x1, h);
                let cell = clip.map_or(cell, |c| c.intersect(cell));
                painter.clipped(cell, |p| widget.paint(&mut cx, p, *rect));
            } else {
                within(painter, *clip, *rect, |p| match stage {
                    Some(s) if s.is_sign(i) => {
                        let pivot = widget.pivot(*rect);
                        s.paint_sign(p, pivot, |p| widget.paint(&mut cx, p, *rect));
                    }
                    Some(s) => s.part(p, *rect, |p| widget.paint(&mut cx, p, *rect)),
                    None => widget.paint(&mut cx, p, *rect),
                });
            }
        }
        let focus = self.theme.colors.focus;
        let rings = self.rings.iter().zip(&rects).zip(&clips).zip(&self.widgets);
        for (i, (((ring, rect), clip), widget)) in rings.enumerate() {
            let shown = ring.value(now);
            if shown > 0.0 && widget.focus_ring() && part.takes_widget(i) {
                let mut color = focus;
                color.0[3] = (f64::from(color.0[3]) * shown).round() as u8;
                let edge = rect.inflate(2.5, 2.5);
                within(painter, *clip, edge, |p| {
                    p.stroke(edge, radius + 2.5, 2.0, color);
                });
            }
        }
    }

    /// Прокрутка `at` — это `s` или лежит в ней.
    fn scroll_inside(&self, mut at: Option<usize>, s: usize) -> bool {
        while let Some(x) = at {
            if x == s {
                return true;
            }
            at = self.scrolls[x].parent;
        }
        false
    }

    /// Раскрытое виджетом поверх окна: чьё и где.
    fn popup(&self) -> Option<(usize, Rect)> {
        let area = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        (self.widgets.iter().zip(&self.rects).enumerate())
            .find_map(|(i, (w, rect))| Some((i, w.overlay(*rect, area)?)))
    }

    /// Раскрыт ли список: Escape сейчас закроет его, а не окно.
    pub fn has_popup(&self) -> bool {
        self.popup().is_some()
    }

    /// Мышь, пока раскрыт список виджета `i`.
    fn popup_pointer(
        &mut self,
        (i, place): (usize, Rect),
        input: Input,
        now: Duration,
    ) -> Vec<(String, Response)> {
        let mut out = Vec::new();
        self.pointer_changed = true;
        if let Input::Press(p) = input
            && !place.contains(p)
            && !self.rects[i].contains(p)
        {
            let (mut cx, widgets) = self.cx(now);
            widgets[i].dismiss(&mut cx);
            self.swallow = true;
            return out;
        }
        if self.hover != Some(i)
            && !matches!(input, Input::Leave)
            && let Some(old) = self.hover.replace(i)
        {
            self.send(old, Input::Leave, now, &mut out);
        }
        self.send(i, input, now, &mut out);
        match input {
            Input::Press(_) => self.pressed = Some(i),
            Input::Release(p) => {
                self.pressed = None;
                // Выбрали — список закрылся, под курсором уже другое.
                if self.popup().is_none() && self.at(p) != Some(i) {
                    self.hover = None;
                    self.send(i, Input::Leave, now, &mut out);
                }
            }
            Input::Leave => {
                self.hover = None;
                self.pressed = None;
            }
            _ => {}
        }
        out
    }

    /// Полосы прокрутки: тонкая черта `line` у правого края группы, пока
    /// крутят; под мышью — `line-strong`.
    fn paint_bars(&self, painter: &mut Painter, now: Duration) {
        let c = &self.theme.colors;
        for (s, scroll) in self.scrolls.iter().enumerate() {
            let shown = scroll.bar.value(now).clamp(0.0, 1.0);
            if !scroll.alive || shown <= 0.0 {
                continue;
            }
            let (view, _) = self.scroll_views[s];
            let Some(thumb) = scroll.thumb(view, now) else {
                continue;
            };
            let color = if scroll.hover { c.line_strong } else { c.line };
            painter.clipped(view, |p| {
                p.fill(thumb, Scroller::bar_radius(), color.fade(shown));
            });
        }
    }

    /// Анимация ширины кончилась или прокрутка встала с прошлого вопроса:
    /// виджеты стоят на новых местах — дерево диктора пора обновить.
    /// Спрашивает `shell` после кадра.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// Полосы прокрутки, что отстояли своё, начинают таять.
    fn tick_scrolls(&mut self, now: Duration) {
        for scroll in &mut self.scrolls {
            if scroll.hold.is_some() {
                let motion = self.theme.motion("scroll", "bar", &scroll.id);
                scroll.tick(&motion, now);
            }
        }
    }

    /// Когда поверхности понадобится кадр, хотя сейчас ничего не движется:
    /// полоса прокрутки отстояла и начинает таять. `shell` заводит на это
    /// мгновение таймер — до него кадров нет.
    pub(crate) fn wake_at(&self) -> Option<Duration> {
        (self.scrolls.iter())
            .filter(|s| s.alive)
            .filter_map(|s| s.hold)
            .min()
    }

    pub fn animating(&mut self, now: Duration) -> bool {
        self.tick_scrolls(now);
        let mut any = false;
        for scroll in &mut self.scrolls {
            let moving = scroll.moving(now);
            if !moving && !scroll.settled {
                scroll.settled = true;
                self.moved = true;
            }
            any |= moving | scroll.bar.moving(now);
        }
        for widget in &mut self.widgets {
            any |= widget.animating(now);
        }
        for ring in &mut self.rings {
            any |= ring.moving(now);
        }
        if let Some(backdrop) = &mut self.backdrop {
            any |= backdrop.animating(now);
        }
        for marker in &mut self.markers {
            any |= marker.moving(now);
        }
        #[cfg(feature = "pages")]
        if let Some(turn) = &self.turn {
            // Последний кадр — уже без неё.
            any = true;
            if turn.over(now) {
                self.turn = None;
            }
        }
        any |= self.constructing(now);
        any | self.sizing | self.reveal.moving(now) | self.reveal_waits.is_some()
    }

    /// Точка над плашкой (группой `.card()`).
    fn in_card(&self, pos: Point) -> bool {
        (self.groups.iter().zip(&self.group_rects)).any(|(g, r)| g.card && r.contains(pos))
    }

    /// Виджет под точкой: только его видимая часть — уехавший за край
    /// прокрутки мышь не ловит.
    fn at(&self, pos: Point) -> Option<usize> {
        (self.rects.iter().zip(&self.clips))
            .position(|(r, clip)| r.contains(pos) && clip.is_none_or(|c| c.contains(pos)))
    }

    /// Самая вложенная прокручиваемая группа, окно которой под точкой.
    fn scroll_under(&self, pos: Point) -> Option<usize> {
        (0..self.scrolls.len())
            .filter(|&s| self.scrolls[s].alive && self.scroll_views[s].0.contains(pos))
            .max_by_key(|&s| self.scrolls[s].group)
    }

    /// От прокрутки `s` наружу — первая, которой есть куда крутить.
    fn scrollable(&self, mut s: Option<usize>) -> Option<usize> {
        while let Some(at) = s {
            if self.scrolls[at].max() > 0.0 {
                return Some(at);
            }
            s = self.scrolls[at].parent;
        }
        None
    }

    /// Виджет `i` лежит в прокрутке `s` (или во вложенной в неё).
    fn inside(&self, i: usize, s: usize) -> bool {
        self.scroll_inside(self.widget_scroll.get(i).copied().flatten(), s)
    }

    /// Полоса прокрутки под точкой — за неё берётся мышь.
    fn grip_at(&self, pos: Point) -> Option<usize> {
        (0..self.scrolls.len())
            .filter(|&s| self.scrolls[s].alive)
            .filter(|&s| {
                let (view, _) = self.scroll_views[s];
                (self.scrolls[s].grip(view)).is_some_and(|g| g.contains(pos))
            })
            .max_by_key(|&s| self.scrolls[s].group)
    }

    /// Прокрутить `s` к `to`: колесом и клавишами — анимацией
    /// `scroll.move`, тачпадом и полосой — сразу. Полоса показывается.
    fn scroll_go(&mut self, s: usize, to: f64, smooth: bool, now: Duration) -> bool {
        let id = &self.scrolls[s].id;
        let motion = self.theme.motion("scroll", "move", id);
        let bar = self.theme.motion("scroll", "bar", id);
        let scroll = &mut self.scrolls[s];
        let moved = scroll.go(to, smooth.then_some(&motion), now);
        let until = if smooth && moved {
            now + motion.length()
        } else {
            now
        };
        if scroll.max() > 0.0 {
            scroll.poke(until, &bar, now);
        }
        self.place_scrolled(now);
        moved
    }

    /// Колесо или тачпад над прокручиваемой группой: крутят её, если
    /// виджет под курсором не берёт колесо себе ([`Widget::wheel`]).
    /// `true` — колесо ушло группе.
    fn wheel(&mut self, scroll: Scroll, now: Duration, out: &mut Vec<(String, Response)>) -> bool {
        let Some(p) = self.pointer_at else {
            return false;
        };
        let Some(under) = self.scroll_under(p) else {
            return false;
        };
        if let Some(i) = self.pressed.or_else(|| self.at(p))
            && self.inside(i, under)
        {
            let takes = match self.widgets[i].wheel() {
                Wheel::Pass => false,
                Wheel::Value => self.focused == Some(i),
                Wheel::Own => true,
            };
            if takes {
                return false;
            }
        }
        let Some(s) = self.scrollable(Some(under)) else {
            // Крутить нечего, а ползунку без фокуса колесо не отдаём:
            // поведение не зависит от того, влезло ли содержимое.
            self.pointer_changed = false;
            return true;
        };
        let step = f64::from(self.theme.font.size) * WHEEL_LINES;
        let (to, smooth) = match scroll.pixels {
            Some(px) => (self.scrolls[s].target() + px, false),
            None => (self.scrolls[s].target() + scroll.steps * step, true),
        };
        let moved = self.scroll_go(s, to, smooth, now);
        // Содержимое уехало из-под курсора: подсветку — тому, кто под ним
        // теперь. Пока страница едет колесом, подсветки нет, до движения
        // мыши.
        if moved && self.pressed.is_none() {
            let now_under = if smooth { None } else { self.at(p) };
            if self.hover != now_under {
                if let Some(old) = self.hover.take() {
                    self.send(old, Input::Leave, now, out);
                }
                if let Some(new) = now_under {
                    self.hover = Some(new);
                    self.send(new, Input::Enter(p), now, out);
                }
            }
        }
        true
    }

    /// Мышь у полосы прокрутки: подсветить её, тянуть. `true` — событие
    /// досталось полосе, виджетам его не слать.
    fn bar_pointer(&mut self, input: Input, now: Duration) -> bool {
        if let Some((s, grab)) = self.bar_drag {
            let motion = self.theme.motion("scroll", "bar", &self.scrolls[s].id);
            match input {
                Input::Enter(p) | Input::Move(p) => {
                    let (view, _) = self.scroll_views[s];
                    if self.scrolls[s].drag_to(view, p.y - grab, now) {
                        self.place_scrolled(now);
                    }
                    self.pointer_changed = true;
                    return true;
                }
                Input::Release(p) => {
                    self.bar_drag = None;
                    let over = self.grip_at(p) == Some(s);
                    self.scrolls[s].set_hover(over, &motion, now);
                    self.pointer_changed = true;
                    return true;
                }
                Input::Leave => {
                    self.bar_drag = None;
                    self.scrolls[s].set_hover(false, &motion, now);
                    self.pointer_changed = true;
                    return false;
                }
                Input::Press(_) => return true,
                Input::Scroll(_) => return false,
            }
        }
        let over = match input {
            Input::Enter(p) | Input::Move(p) | Input::Press(p) => self.grip_at(p),
            Input::Leave => None,
            Input::Release(_) | Input::Scroll(_) => return false,
        };
        for s in 0..self.scrolls.len() {
            let hover = over == Some(s);
            if self.scrolls[s].hover != hover {
                let motion = self.theme.motion("scroll", "bar", &self.scrolls[s].id);
                self.scrolls[s].set_hover(hover, &motion, now);
                self.pointer_changed = true;
            }
        }
        if let (Input::Press(p), Some(s)) = (input, over) {
            let (view, _) = self.scroll_views[s];
            let Some(thumb) = self.scrolls[s].thumb(view, now) else {
                return false;
            };
            // Щелчок мимо бегунка — бегунок серединой под курсор.
            let grab = if (thumb.y0..thumb.y1).contains(&p.y) {
                p.y - thumb.y0
            } else {
                thumb.height() / 2.0
            };
            if self.scrolls[s].drag_to(view, p.y - grab, now) {
                self.place_scrolled(now);
            }
            self.bar_drag = Some((s, grab));
            self.pointer_changed = true;
            return true;
        }
        false
    }

    /// Мышь: кому что досталось. Нажатый виджет получает движение и отпускание,
    /// даже когда курсор ушёл с него (тянуть ползунок).
    pub fn pointer(&mut self, input: Input, now: Duration) -> Vec<(String, Response)> {
        self.layout(now);
        let mut out = Vec::new();
        // Нажатие, отпускание и колесо — всегда новый кадр; вход, выход и
        // движение — только если виджету под курсором это важно.
        self.pointer_changed = matches!(
            input,
            Input::Press(_) | Input::Release(_) | Input::Scroll(_)
        );
        if matches!(input, Input::Press(_) | Input::Scroll(_)) {
            self.hurry(now);
        }
        match input {
            Input::Enter(p) | Input::Move(p) | Input::Press(p) | Input::Release(p) => {
                self.pointer_at = Some(p);
            }
            Input::Leave => self.pointer_at = None,
            Input::Scroll(_) => {}
        }
        if let Some(popup) = self.popup() {
            return self.popup_pointer(popup, input, now);
        }
        if self.swallow && matches!(input, Input::Release(_) | Input::Leave) {
            self.swallow = false;
            return out;
        }
        if self.bar_pointer(input, now) {
            return out;
        }
        if let Input::Scroll(scroll) = input
            && self.wheel(scroll, now, &mut out)
        {
            return out;
        }
        // Курсор ушёл с окна. Пока кнопка нажата, так бывает, только если
        // мышь забрал композитор (началось перетаскивание): нажатие кончилось.
        if input == Input::Leave {
            let hover = self.hover.take();
            let pressed = self.pressed.take();
            self.pointer_changed =
                pressed.is_some() || hover.is_some_and(|i| self.widgets[i].tracks_hover());
            if let Some(i) = hover {
                self.send(i, Input::Leave, now, &mut out);
            }
            if let Some(i) = pressed.filter(|&i| Some(i) != hover) {
                self.send(i, Input::Leave, now, &mut out);
            }
            return out;
        }
        let target = match input {
            Input::Enter(p) | Input::Move(p) | Input::Press(p) | Input::Release(p) => {
                self.pressed.or_else(|| self.at(p))
            }
            Input::Leave => None,
            Input::Scroll(_) => (self.hover).or_else(|| self.pointer_at.and_then(|p| self.at(p))),
        };
        // Сменился виджет под курсором: старому — Leave, новому — Enter.
        if !matches!(input, Input::Scroll(_)) && self.pressed.is_none() && target != self.hover {
            self.pointer_changed |= [self.hover, target]
                .into_iter()
                .flatten()
                .any(|i| self.widgets[i].tracks_hover());
            if let Some(old) = self.hover.take() {
                self.send(old, Input::Leave, now, &mut out);
            }
            if let (Some(new), Input::Enter(p) | Input::Move(p) | Input::Press(p)) = (target, input)
            {
                self.hover = Some(new);
                self.send(new, Input::Enter(p), now, &mut out);
            }
        }
        // Нажатие мышью переводит фокус: на виджет, если он его берёт, иначе
        // фокус ни у кого. Рамку при этом не видно — работают мышью.
        if let (Input::Press(p), true) = (input, self.scrim)
            && !self.in_card(p)
        {
            out.push(("scrim".to_owned(), Response::Activated(0)));
        }
        if let Input::Press(p) = input {
            let focus = self.at(p).filter(|&i| self.widgets[i].focusable());
            self.focus_visible = false;
            self.set_focus(focus, now);
        }
        if let Some(i) = target {
            if !matches!(input, Input::Enter(_) | Input::Leave) {
                self.send(i, input, now, &mut out);
            }
            if matches!(input, Input::Move(_)) && self.widgets[i].tracks_motion() {
                self.pointer_changed = true;
            }
            match input {
                Input::Press(_) => self.pressed = Some(i),
                Input::Release(p) => {
                    self.pressed = None;
                    if self.at(p) != Some(i) {
                        self.hover = None;
                        self.send(i, Input::Leave, now, &mut out);
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Последнее событие мыши поменяло вид: перерисовать. Движение над
    /// виджетом, которому оно безразлично ([`Widget::tracks_motion`]), — нет.
    pub fn pointer_changed(&self) -> bool {
        self.pointer_changed
    }

    fn send(&mut self, i: usize, input: Input, now: Duration, out: &mut Vec<(String, Response)>) {
        let rect = self.rects.get(i).copied().unwrap_or_default();
        let (mut cx, widgets) = self.cx(now);
        let widget = &mut widgets[i];
        if let Some(response) = widget.input(&mut cx, rect, input) {
            out.push((widget.id().to_owned(), response));
        }
    }

    /// Дерево для экранного диктора и управления без мыши.
    pub fn access_tree(&mut self, now: Duration) -> TreeUpdate {
        self.layout(now);
        // Раскрытый список узнаёт своё место: строки — его части.
        self.popup();
        let mut root = Node::new(Role::Window);
        root.set_label(self.title.clone());
        let mut nodes = Vec::with_capacity(self.widgets.len() + 1);
        let mut children = Vec::with_capacity(self.widgets.len());
        // Виджеты прокручиваемой группы — дети её узла, а он — там, где
        // её первый виджет.
        let mut scroll_children = vec![Vec::new(); self.scrolls.len()];
        let mut listed = vec![false; self.scrolls.len()];
        for (i, (widget, rect)) in self.widgets.iter().zip(&self.rects).enumerate() {
            let id = widget_node(i);
            let scroll = self.widget_scroll.get(i).copied().flatten();
            match scroll {
                None => children.push(id),
                Some(s) => {
                    scroll_children[s].push(id);
                    let mut at = s;
                    while !listed[at] {
                        listed[at] = true;
                        match self.scrolls[at].parent {
                            Some(p) => {
                                scroll_children[p].push(scroll_node(at));
                                at = p;
                            }
                            None => children.push(scroll_node(at)),
                        }
                    }
                }
            }
            let mut node = widget.access(*rect);
            if widget.focusable() {
                node.add_action(Action::Focus);
            }
            if scroll.is_some() {
                node.add_action(Action::ScrollIntoView);
            }
            let parts = widget.access_children(*rect);
            if !parts.is_empty() {
                node.set_children(
                    (0..parts.len())
                        .map(|j| part_node(i, j))
                        .collect::<Vec<_>>(),
                );
                if let Some(j) = widget.access_active() {
                    node.set_active_descendant(part_node(i, j));
                }
            }
            nodes.push((id, node));
            nodes.extend(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(j, n)| (part_node(i, j), n)),
            );
        }
        for (s, kids) in scroll_children.into_iter().enumerate() {
            if !listed[s] {
                continue;
            }
            let scroll = &self.scrolls[s];
            let mut node = Node::new(Role::ScrollView);
            node.set_bounds(crate::widget::bounds(self.scroll_views[s].0));
            node.set_clips_children();
            node.set_scroll_y(scroll.at(now));
            node.set_scroll_y_min(0.0);
            node.set_scroll_y_max(scroll.max());
            if scroll.max() > 0.0 {
                node.add_action(Action::ScrollUp);
                node.add_action(Action::ScrollDown);
                node.add_action(Action::SetScrollOffset);
            }
            node.set_children(kids);
            nodes.push((scroll_node(s), node));
        }
        root.set_children(children);
        nodes.push((NodeId(0), root));
        let mut tree = TreeInfo::new(NodeId(0));
        tree.toolkit_name = Some("Mercurius".into());
        tree.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate {
            nodes,
            tree: Some(tree),
            tree_id: TreeId::ROOT,
            focus: self.focused.map_or(NodeId(0), widget_node),
        }
    }

    /// Просьба от диктора или клавиатурной навигации: нажать, сдвинуть.
    pub fn access_action(
        &mut self,
        request: &ActionRequest,
        now: Duration,
    ) -> Option<(String, Response)> {
        if let Some(s) = scroll_target(request.target_node) {
            self.scroll_action(s, request, now);
            return None;
        }
        let (i, part) = node_target(request.target_node)?;
        if request.action == Action::ScrollIntoView && part.is_none() {
            self.layout(now);
            self.scroll_into(i, i, now);
            return None;
        }
        if let Some(j) = part {
            let (mut cx, widgets) = self.cx(now);
            let widget = widgets.get_mut(i)?;
            let response = widget.child_action(&mut cx, j, request)?;
            self.stale = true;
            return Some((self.widgets[i].id().to_owned(), response));
        }
        if request.action == Action::Focus {
            if self.widgets.get(i)?.focusable() {
                self.focus_visible = true;
                self.set_focus(Some(i), now);
                self.layout(now);
                self.scroll_into(i, i, now);
            }
            return None;
        }
        let (mut cx, widgets) = self.cx(now);
        let widget = widgets.get_mut(i)?;
        let response = widget.action(&mut cx, request)?;
        Some((widget.id().to_owned(), response))
    }

    /// Просьба диктора к прокручиваемой группе: на страницу, на место.
    fn scroll_action(&mut self, s: usize, request: &ActionRequest, now: Duration) {
        self.layout(now);
        let Some(scroll) = self.scrolls.get(s).filter(|s| s.alive) else {
            return;
        };
        let page = scroll.view.height() * 0.9;
        let to = match (request.action, &request.data) {
            (Action::ScrollDown, _) => scroll.target() + page,
            (Action::ScrollUp, _) => scroll.target() - page,
            (Action::SetScrollOffset, Some(ActionData::SetScrollOffset(p))) => p.y,
            _ => return,
        };
        self.scroll_go(s, to, true, now);
    }

    /// Фокус клавиатуры — виджету с именем `id`, когда у поверхности будет
    /// клавиатура (поле поиска лаунчера). Рамки фокуса не видно, пока не
    /// нажмут Tab.
    pub fn focus_widget(&mut self, id: &str, now: Duration) {
        let found = self.widgets.iter().position(|w| w.id() == id);
        if found.is_some() {
            self.set_focus(found, now);
            self.scroll_into_view(id);
        }
    }

    /// Прокрутить так, чтобы виджет `id` был виден (после ближайшей
    /// раскладки: его может ещё не быть — окно пересобирается).
    pub fn scroll_into_view(&mut self, id: &str) {
        self.scroll_range_into_view(id, id);
    }

    /// То же для куска страницы от виджета `from` до `to` (строка и то, что
    /// под ней раскрылось). Не влезает целиком — видно его начало.
    pub fn scroll_range_into_view(&mut self, from: &str, to: &str) {
        self.scroll_to = Some((from.into(), to.into()));
    }

    /// Размер поверхности, точек.
    pub fn size(&self) -> (f64, f64) {
        self.size
    }

    /// Прокручиваемую группу `group` — сразу в начало: сменилась страница.
    pub fn scroll_reset(&mut self, group: &str) {
        if let Some(scroll) = self.scrolls.iter_mut().find(|s| s.id == group) {
            scroll.reset();
        }
    }

    /// На сколько точек прокручена группа `group` (куда едет, если ещё
    /// едет).
    pub fn scrolled(&self, group: &str) -> f64 {
        (self.scrolls.iter())
            .find(|s| s.id == group)
            .map_or(0.0, Scroller::target)
    }

    /// Прокрутить так, чтобы виджеты от `i` до `last` были видны с запасом;
    /// во вложенных прокрутках — каждую, изнутри наружу.
    fn scroll_into(&mut self, i: usize, last: usize, now: Duration) {
        let (Some(mut s), Some(&rect)) = (
            self.widget_scroll.get(i).copied().flatten(),
            self.laid.widgets.get(i),
        ) else {
            return;
        };
        let margin = self.theme.shape.padding * 2.0;
        let mut want = match self.laid.widgets.get(last) {
            Some(&last) => rect.union(last),
            None => rect,
        };
        loop {
            let scroll = &self.scrolls[s];
            let (view, at) = (scroll.view, scroll.target());
            let mut to = at;
            if want.y1 + margin > view.y1 + at {
                to = want.y1 + margin - view.y1;
            }
            // Выше окна — верх главнее низа.
            if want.y0 - margin < view.y0 + to {
                to = want.y0 - margin - view.y0;
            }
            if to.clamp(0.0, scroll.max()) != at {
                self.scroll_go(s, to, true, now);
            }
            let scroll = &self.scrolls[s];
            want = up(want, scroll.target()).intersect(view);
            match scroll.parent {
                Some(p) => s = p,
                None => break,
            }
        }
    }

    /// PageUp, PageDown, Home и End листают прокручиваемую группу, если
    /// виджет в фокусе не берёт их себе ([`Widget::takes_key`]). Какую:
    /// где фокус, иначе под курсором, иначе первую, которой есть куда.
    fn page_key(&mut self, key: &Key, now: Duration) -> bool {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return false;
        }
        if !matches!(
            key.name,
            KeyName::PageUp | KeyName::PageDown | KeyName::Home | KeyName::End
        ) {
            return false;
        }
        if self.focused.is_some_and(|i| self.widgets[i].takes_key(key)) {
            return false;
        }
        let by_focus = self
            .focused
            .and_then(|i| self.widget_scroll.get(i).copied().flatten());
        let by_pointer = self.pointer_at.and_then(|p| self.scroll_under(p));
        let first = (0..self.scrolls.len())
            .filter(|&s| self.scrolls[s].alive && self.scrolls[s].max() > 0.0)
            .min_by_key(|&s| self.scrolls[s].group);
        let Some(s) = (self.scrollable(by_focus))
            .or_else(|| self.scrollable(by_pointer))
            .or(first)
        else {
            return false;
        };
        let scroll = &self.scrolls[s];
        let height = scroll.view.height();
        let keep = f64::from(self.theme.font.size) * PAGE_KEEP_LINES;
        let page = (height - keep).max(height / 2.0);
        let to = match key.name {
            KeyName::PageDown => scroll.target() + page,
            KeyName::PageUp => scroll.target() - page,
            KeyName::Home => 0.0,
            _ => scroll.max(),
        };
        self.scroll_go(s, to, true, now);
        true
    }

    /// Фокус клавиатуры — виджету `focus` (или никому).
    fn set_focus(&mut self, focus: Option<usize>, now: Duration) {
        self.focus = focus;
        self.refocus(now);
    }

    /// Сказать виджетам, у кого теперь фокус, и показать или спрятать рамки.
    fn refocus(&mut self, now: Duration) {
        let focused = self.focus.filter(|_| self.has_keyboard);
        if focused != self.focused {
            let old = std::mem::replace(&mut self.focused, focused);
            let (mut cx, widgets) = self.cx(now);
            if let Some(i) = old {
                widgets[i].focus(&mut cx, false);
            }
            if let Some(i) = focused {
                widgets[i].focus(&mut cx, true);
            }
        }
        for (i, widget) in self.widgets.iter().enumerate() {
            let shown = if Some(i) == focused && self.focus_visible {
                1.0
            } else {
                0.0
            };
            if self.rings[i].target() != shown {
                let motion = self.theme.motion(widget.kind(), "focus", widget.id());
                self.rings[i].go(shown, &motion, now);
            }
        }
    }

    /// Композитор отдал окну клавиатуру или забрал её.
    pub fn keyboard_focus(&mut self, has: bool, now: Duration) {
        self.has_keyboard = has;
        self.refocus(now);
    }

    /// Следующий (или предыдущий) виджет, который берёт фокус; по кругу.
    fn move_focus(&mut self, back: bool, now: Duration) {
        let order: Vec<usize> = (0..self.widgets.len())
            .filter(|&i| self.widgets[i].focusable())
            .collect();
        if order.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| order.iter().position(|&i| i == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(at), false) => (at + 1) % order.len(),
            (Some(at), true) => (at + order.len() - 1) % order.len(),
        };
        self.set_focus(Some(order[next]), now);
        self.scroll_into(order[next], order[next], now);
    }

    /// Клавиша: Tab и Shift+Tab ведут фокус, остальное — виджету в фокусе.
    pub fn key(&mut self, key: &Key, now: Duration) -> Vec<(String, Response)> {
        self.layout(now);
        self.hurry(now);
        self.focus_visible = true;
        if key.name == KeyName::Tab && !key.mods.ctrl && !key.mods.alt && !key.mods.logo {
            self.move_focus(key.mods.shift, now);
            return Vec::new();
        }
        self.refocus(now);
        if self.page_key(key, now) {
            return Vec::new();
        }
        let Some(i) = self.focused else {
            return Vec::new();
        };
        let rect = self.rects.get(i).copied().unwrap_or_default();
        let (mut cx, widgets) = self.cx(now);
        let widget = &mut widgets[i];
        let response = widget.key(&mut cx, rect, key);
        let id = widget.id().to_owned();
        if std::mem::take(&mut self.clipboard.paste) {
            self.paste_target = Some(i);
        }
        self.stale = true;
        response.map(|r| (id, r)).into_iter().collect()
    }

    /// Виджет попросил положить текст в буфер обмена.
    pub fn take_copy(&mut self) -> Option<String> {
        self.clipboard.copy.take()
    }

    /// Виджет попросил текст из буфера обмена.
    pub fn take_paste(&mut self) -> Option<PasteTarget> {
        self.paste_target.take().map(PasteTarget)
    }

    /// Текст из буфера обмена дошёл — тому, кто просил.
    pub fn paste(
        &mut self,
        target: PasteTarget,
        text: &str,
        now: Duration,
    ) -> Option<(String, Response)> {
        let (mut cx, widgets) = self.cx(now);
        let widget = widgets.get_mut(target.0)?;
        let response = widget.paste(&mut cx, text)?;
        let id = widget.id().to_owned();
        self.stale = true;
        Some((id, response))
    }

    /// Виджет попросил начать перетаскивание — забрать просьбу.
    pub fn take_drag(&mut self) -> Option<Drag> {
        self.drag.take()
    }

    /// Над окном держат что-то с типами `mimes`: какой тип возьмёт виджет
    /// под точкой. `None` — здесь не примут.
    pub fn drag_motion(&mut self, pos: Point, mimes: &[String], now: Duration) -> Option<String> {
        self.layout(now);
        let target = self
            .at(pos)
            .filter(|&i| self.widgets[i].accepts(mimes).is_some());
        if target != self.drop_over {
            let old = std::mem::replace(&mut self.drop_over, target);
            let (mut cx, widgets) = self.cx(now);
            if let Some(i) = old {
                widgets[i].drag_over(&mut cx, false);
            }
            if let Some(i) = target {
                widgets[i].drag_over(&mut cx, true);
            }
        }
        target.and_then(|i| self.widgets[i].accepts(mimes))
    }

    /// Перетаскиваемое увели с окна.
    pub fn drag_leave(&mut self, now: Duration) {
        if let Some(i) = self.drop_over.take() {
            let (mut cx, widgets) = self.cx(now);
            widgets[i].drag_over(&mut cx, false);
        }
    }

    /// Отпустили над окном: кому достанутся данные.
    pub fn drop_target(&mut self, now: Duration) -> Option<DropTarget> {
        let target = self.drop_over.map(DropTarget);
        self.drag_leave(now);
        target
    }

    /// Данные дошли — виджету, на который их бросили.
    pub fn drop_data(
        &mut self,
        target: DropTarget,
        mime: &str,
        data: &[u8],
        now: Duration,
    ) -> Option<(String, Response)> {
        let (mut cx, widgets) = self.cx(now);
        let widget = widgets.get_mut(target.0)?;
        let response = widget.drop_data(&mut cx, mime, data)?;
        let id = widget.id().to_owned();
        self.stale = true;
        Some((id, response))
    }

    /// Размер значка перетаскивания, в логических точках.
    pub fn drag_icon_size(&mut self, drag: &Drag, now: Duration) -> (f64, f64) {
        let (mut cx, _) = self.cx(now);
        crate::dnd::icon_size(&mut cx, drag)
    }

    /// Нарисовать значок перетаскивания (начатый `Painter::begin` нужного
    /// размера).
    pub fn paint_drag_icon(&mut self, painter: &mut Painter, drag: &Drag, now: Duration) {
        let (mut cx, _) = self.cx(now);
        crate::dnd::paint_icon(&mut cx, painter, drag);
    }
}

/// `rect`, поднятый на `dy` точек.
fn up(rect: Rect, dy: f64) -> Rect {
    Rect::new(rect.x0, rect.y0 - dy, rect.x1, rect.y1 - dy)
}

/// Плашка группы ([`Group::card`]).
fn plate(painter: &mut Painter, theme: &Theme, rect: Rect, outline: bool) {
    let (c, radius) = (&theme.colors, theme.shape.radius);
    painter.fill(rect, radius, c.card);
    if outline {
        // Рамка — внутри плашки, точно по пикселям.
        let edge = rect.inset(-0.5);
        painter.stroke(edge, (radius - 0.5).max(0.0), 1.0, c.line_strong);
    }
}

/// Нарисовать `draw` с обрезкой по `clip`: не видно вовсе — не рисовать,
/// видно целиком — без обрезки (она недёшева). `bounds` — где рисует
/// `draw`; чуть за ним — тень и рамка фокуса.
fn within(
    painter: &mut Painter,
    clip: Option<Rect>,
    bounds: Rect,
    draw: impl FnOnce(&mut Painter),
) {
    let Some(clip) = clip else {
        return draw(painter);
    };
    let reach = bounds.inflate(4.0, 4.0);
    let apart =
        reach.x1 <= clip.x0 || reach.x0 >= clip.x1 || reach.y1 <= clip.y0 || reach.y0 >= clip.y1;
    let inside =
        reach.x0 >= clip.x0 && reach.x1 <= clip.x1 && reach.y0 >= clip.y0 && reach.y1 <= clip.y1;
    if apart {
        return;
    }
    if inside {
        draw(painter);
    } else {
        painter.clipped(clip, draw);
    }
}

/// Узлы диктора: 0 — окно, виджет `i` — `i + 1`, часть `j` виджета `i` —
/// `(i + 1) << 32 | (j + 1)`, прокручиваемая группа `s` — [`SCROLL_NODE`]
/// и `s + 1`.
fn widget_node(i: usize) -> NodeId {
    NodeId(i as u64 + 1)
}

/// Старший бит — узел прокручиваемой группы.
const SCROLL_NODE: u64 = 1 << 63;

fn scroll_node(s: usize) -> NodeId {
    NodeId(SCROLL_NODE | (s as u64 + 1))
}

fn scroll_target(node: NodeId) -> Option<usize> {
    if node.0 & SCROLL_NODE == 0 {
        return None;
    }
    usize::try_from((node.0 & !SCROLL_NODE).checked_sub(1)?).ok()
}

fn part_node(i: usize, j: usize) -> NodeId {
    NodeId(((i as u64 + 1) << 32) | (j as u64 + 1))
}

/// Чей узел: виджет и, если это его часть, её номер.
fn node_target(node: NodeId) -> Option<(usize, Option<usize>)> {
    if scroll_target(node).is_some() {
        return None;
    }
    let high = node.0 >> 32;
    let low = node.0 & 0xffff_ffff;
    if high == 0 {
        Some((usize::try_from(low.checked_sub(1)?).ok()?, None))
    } else {
        let i = usize::try_from(high - 1).ok()?;
        Some((i, Some(usize::try_from(low.checked_sub(1)?).ok()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scroll::BAR_HOLD;
    use crate::widget::Mods;
    use crate::widgets::{Button, Label, Slider};
    use accesskit::{Action, ActionRequest, NodeId, Role, TreeId};

    const MS: Duration = Duration::from_millis(1);

    fn key(name: KeyName) -> Key {
        Key::new(name)
    }

    #[test]
    fn tab_walks_focus_and_keys_go_to_the_focused_one() {
        let mut ui = demo(Theme::default());
        ui.push(Label::new("l", "не берёт фокус"));
        // Пока композитор не дал клавиатуру, фокуса нет ни у кого.
        assert!(ui.key(&key(KeyName::Enter), Duration::ZERO).is_empty());
        ui.keyboard_focus(true, Duration::ZERO);
        ui.key(&key(KeyName::Tab), Duration::ZERO);
        assert!(ui.animating(MS), "рамка фокуса появляется");
        let out = ui.key(&key(KeyName::Enter), MS);
        assert_eq!(out, vec![("ok".to_string(), Response::Clicked)]);
        ui.key(&key(KeyName::Tab), MS);
        let out = ui.key(&key(KeyName::Right), MS);
        assert_eq!(out, vec![("volume".to_string(), Response::Changed(0.55))]);
        let out = ui.key(&key(KeyName::End), MS);
        assert_eq!(out, vec![("volume".to_string(), Response::Changed(1.0))]);
        for _ in 0..20 {
            ui.key(&key(KeyName::Down), MS);
        }
        assert_eq!(ui.get_mut::<Slider>("volume").unwrap().value(), 0.0);
        // Label пропускается, по кругу — снова кнопка.
        ui.key(&key(KeyName::Tab), MS);
        assert_eq!(ui.access_tree(MS).focus, NodeId(1));
        ui.key(&Key::new(KeyName::Tab).with(Mods::SHIFT), MS);
        assert_eq!(ui.access_tree(MS).focus, NodeId(2));
        // Окно потеряло клавиатуру — фокус помнится, но клавиши не идут.
        ui.keyboard_focus(false, 2 * MS);
        assert_eq!(ui.access_tree(MS).focus, NodeId(0));
        ui.keyboard_focus(true, 3 * MS);
        assert_eq!(ui.access_tree(MS).focus, NodeId(2));
    }

    #[test]
    fn mouse_moves_focus_without_the_ring() {
        let mut ui = demo(Theme::default());
        ui.keyboard_focus(true, Duration::ZERO);
        let p = center(&mut ui, 1);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        ui.pointer(Input::Press(p), Duration::ZERO);
        ui.pointer(Input::Release(p), Duration::ZERO);
        let later = Duration::from_secs(1);
        assert!(!ui.animating(later));
        assert_eq!(ui.rings[1].target(), 0.0, "мышью — без рамки");
        assert_eq!(ui.access_tree(later).focus, NodeId(2));
        let out = ui.key(&key(KeyName::Home), later);
        assert_eq!(out, vec![("volume".to_string(), Response::Changed(0.0))]);
        assert_eq!(ui.rings[1].target(), 1.0, "взялись за клавиатуру — рамка");
    }

    #[test]
    fn focus_ring_animation_can_be_off_per_kind() {
        let theme = Theme::parse(Some("[motion.\"button.focus\"]\nenabled = false\n")).unwrap();
        let mut ui = demo(theme);
        ui.keyboard_focus(true, Duration::ZERO);
        ui.key(&key(KeyName::Tab), Duration::ZERO);
        assert!(!ui.animating(MS), "у кнопок рамка — сразу");
        ui.key(&key(KeyName::Tab), MS);
        assert!(
            ui.animating(2 * MS),
            "у ползунка — плавно, а кнопкина гаснет сразу"
        );
    }

    #[test]
    fn hover_redraws_only_where_it_shows() {
        // Надпись: вход и уход курсора ничего не меняют на вид — кадра нет;
        // нажатие — есть. Кнопка подсвечивается — кадр на вход.
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Label::new("l", "надпись"));
        ui.resize(400.0, 40.0);
        let p = center(&mut ui, 0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        assert!(!ui.pointer_changed());
        ui.pointer(Input::Move(Point::new(p.x + 1.0, p.y)), MS);
        assert!(!ui.pointer_changed());
        ui.pointer(Input::Leave, MS);
        assert!(!ui.pointer_changed());
        ui.pointer(Input::Press(p), MS);
        assert!(ui.pointer_changed());

        let mut ui = demo(Theme::default());
        let p = center(&mut ui, 0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        assert!(ui.pointer_changed());
        ui.pointer(Input::Leave, MS);
        assert!(ui.pointer_changed());
    }

    fn demo(theme: Theme) -> Ui {
        let mut ui = Ui::new(theme, "test");
        ui.push(Button::new("ok", "OK"))
            .push(Slider::new("volume", "Громкость", 0.5));
        ui.resize(400.0, 40.0);
        ui
    }

    fn center(ui: &mut Ui, i: usize) -> Point {
        ui.layout(Duration::ZERO);
        ui.rects[i].center()
    }

    #[test]
    fn new_theme_relays_text() {
        let mut ui = demo(Theme::default());
        ui.layout(Duration::ZERO);
        let small = ui.rects[0];
        assert!(
            !ui.set_theme(Theme::default()),
            "та же тема — ничего не делать"
        );
        let big = Theme::parse(Some("[font]\nsize = 26.0\n")).unwrap();
        assert!(ui.set_theme(big));
        ui.layout(Duration::ZERO);
        let large = ui.rects[0];
        // Текст «OK» вдвое крупнее; поля кнопки те же, высоту держит панель.
        assert!(
            large.width() > small.width() + 10.0,
            "{small:?} → {large:?}"
        );
    }

    #[test]
    fn row_layout_gives_slider_the_rest() {
        let mut ui = demo(Theme::default());
        ui.layout(Duration::ZERO);
        let (button, slider) = (ui.rects[0], ui.rects[1]);
        let shape = &ui.theme.shape;
        assert_eq!(button.x0, shape.padding);
        assert_eq!(slider.x0, button.x1 + shape.spacing);
        assert_eq!(slider.x1, 400.0 - shape.padding);
        assert!((button.center().y - 20.0).abs() < 0.5, "{button:?}");
        assert!((slider.center().y - 20.0).abs() < 0.5, "{slider:?}");
    }

    #[test]
    fn click_only_when_released_on_the_button() {
        let mut ui = demo(Theme::default());
        let p = center(&mut ui, 0);
        assert!(ui.pointer(Input::Enter(p), Duration::ZERO).is_empty());
        assert!(ui.pointer(Input::Press(p), MS).is_empty());
        let out = ui.pointer(Input::Release(p), 2 * MS);
        assert_eq!(out, vec![("ok".to_string(), Response::Clicked)]);

        ui.pointer(Input::Press(p), 3 * MS);
        ui.pointer(Input::Move(Point::new(p.x, 100.0)), 4 * MS);
        let out = ui.pointer(Input::Release(Point::new(p.x, 100.0)), 5 * MS);
        assert!(out.is_empty(), "ушли с кнопки — не нажатие");
    }

    #[test]
    fn slider_drags_past_its_edges_and_scrolls() {
        let mut ui = demo(Theme::default());
        let p = center(&mut ui, 1);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        let out = ui.pointer(Input::Press(p), MS);
        assert!(out.is_empty() || matches!(out[0].1, Response::Changed(_)));
        // Тянем далеко вправо, за край окна: ползунок держит мышь.
        let out = ui.pointer(Input::Move(Point::new(1000.0, 300.0)), 2 * MS);
        assert_eq!(out, vec![("volume".to_string(), Response::Changed(1.0))]);
        ui.pointer(Input::Release(Point::new(1000.0, 300.0)), 3 * MS);
        // Колесо вниз — тише.
        let p = center(&mut ui, 1);
        ui.pointer(Input::Enter(p), 4 * MS);
        let out = ui.pointer(Input::Scroll(Scroll::wheel(2.0)), 5 * MS);
        let Some((_, Response::Changed(v))) = out.first() else {
            panic!("колесо ничего не поменяло: {out:?}");
        };
        assert!((v - 0.9).abs() < 1e-9);
    }

    #[test]
    fn hover_animates_unless_turned_off_for_this_one() {
        let mut ui = demo(Theme::default());
        let p = center(&mut ui, 0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        assert!(ui.animating(MS), "по умолчанию наведение плавное");

        let theme = Theme::parse(Some("[motion.\"#ok.hover\"]\nenabled = false\n")).unwrap();
        let mut ui = demo(theme);
        let p = center(&mut ui, 0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        assert!(!ui.animating(MS), "у этой кнопки — сразу");
    }

    #[test]
    fn access_tree_names_every_widget() {
        let mut ui = demo(Theme::default());
        let update = ui.access_tree(Duration::ZERO);
        let roles: Vec<_> = update.nodes.iter().map(|(_, n)| n.role()).collect();
        assert_eq!(roles, vec![Role::Button, Role::Slider, Role::Window]);
        let request = ActionRequest {
            action: Action::Increment,
            target_tree: TreeId::ROOT,
            target_node: NodeId(2),
            data: None,
        };
        let out = ui.access_action(&request, Duration::ZERO);
        assert_eq!(out, Some(("volume".to_string(), Response::Changed(0.55))));
    }

    #[test]
    fn reserved_label_keeps_its_width() {
        let mut ui = demo(Theme::default());
        ui.push(Label::new("value", "50%").reserve("100%"));
        ui.layout(Duration::ZERO);
        let (slider, label) = (ui.rects[1], ui.rects[2]);
        ui.get_mut::<Label>("value").unwrap().set_text("5%");
        ui.layout(Duration::ZERO);
        assert_eq!((ui.rects[1], ui.rects[2]), (slider, label));
    }

    #[test]
    fn paints_something() {
        let mut ui = demo(Theme::default());
        ui.push(Label::new("l", "Привет"));
        let mut painter = Painter::new();
        painter.begin(400, 40, 1.0);
        ui.paint(&mut painter, Duration::ZERO);
        let mut buffer = vec![0; 400 * 40 * 4];
        painter.finish(&mut buffer);
        let bg = ui.theme.colors.background.0;
        let distinct = buffer
            .chunks_exact(4)
            .filter(|px| px[3] != 0 && px[..3] != bg[..3])
            .count();
        assert!(distinct > 1000, "нарисовано {distinct} пикселей не фона");
    }

    /// Прозрачных пикселей в кадре `now`.
    fn clear_pixels(ui: &mut Ui, now: Duration) -> usize {
        let mut painter = Painter::new();
        painter.begin(400, 40, 1.0);
        ui.paint(&mut painter, now);
        let mut buffer = vec![0; 400 * 40 * 4];
        painter.finish(&mut buffer);
        buffer.chunks_exact(4).filter(|px| px[3] == 0).count()
    }

    #[test]
    fn reveal_starts_with_first_frame() {
        let mut ui = demo(Theme::default());
        let motion = ui.theme.motion("launcher", "open", "launcher");
        let length = motion.length();
        ui.set_revealed(0.0);
        ui.reveal(1.0, 10.0, &motion, Duration::ZERO);
        // Поверхность настраивалась и версталась дольше всей анимации —
        // она всё равно не прошла: время пойдёт с первого кадра.
        let first = length * 3;
        assert_eq!(ui.revealed(first), 0.0);
        assert!(ui.animating(first), "ждёт первого кадра");
        assert_eq!(
            clear_pixels(&mut ui, first),
            400 * 40,
            "первый кадр не виден"
        );
        ui.committed(first);
        let middle = ui.revealed(first + length / 2);
        assert!(middle > 0.0 && middle < 1.0, "на середине — {middle}");
        assert!(ui.animating(first + length / 2));
        assert_eq!(ui.revealed(first + length), 1.0);
        assert_eq!(clear_pixels(&mut ui, first + length), 0, "видна целиком");
        assert!(!ui.animating(first + length));

        // Показанная прячется сразу, без ожидания.
        let hide = first + length * 2;
        ui.reveal(0.0, 10.0, &motion, hide);
        let middle = ui.revealed(hide + length / 2);
        assert!(middle > 0.0 && middle < 1.0, "на середине — {middle}");
        assert_eq!(ui.revealed(hide + length), 0.0);
    }

    /// Виджет, ширина которого едет: как модуль панели.
    struct Wide(f64);

    impl Widget for Wide {
        fn kind(&self) -> &'static str {
            "wide"
        }
        fn id(&self) -> &str {
            "wide"
        }
        fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
            (self.0, 20.0)
        }
        fn smooth_size(&self) -> bool {
            true
        }
        fn paint(&mut self, _: &mut Cx, _: &mut Painter, _: Rect) {}
        fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
            None
        }
        fn animating(&mut self, _: Duration) -> bool {
            false
        }
        fn access(&self, _: Rect) -> Node {
            Node::new(Role::Label)
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    #[test]
    fn smooth_width_moves_neighbours_and_stops() {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Wide(0.0)).push(Label::new("l", "сосед"));
        ui.resize(400.0, 40.0);
        ui.layout(Duration::ZERO);
        let first = ui.rects[1];
        assert!(!ui.animating(Duration::ZERO), "первая ширина — сразу");

        ui.get_mut::<Wide>("wide").unwrap().0 = 100.0;
        let start = Duration::from_secs(1);
        let length = ui.theme.motion("wide", "size", "wide").length();
        ui.layout(start);
        assert_eq!(ui.rects[0].width(), 0.0, "едет с прежней");
        assert!(ui.animating(start));
        ui.layout(start + length / 2);
        assert!(!ui.take_moved(), "ещё едет");
        let (wide, label) = (ui.rects[0], ui.rects[1]);
        assert!(wide.width() > 0.0 && wide.width() < 100.0, "{wide:?}");
        assert_eq!(label.x0, first.x0 + wide.width(), "сосед едет следом");
        ui.layout(start + length);
        assert_eq!(ui.rects[0].width(), 100.0, "доехала ровно");
        assert_eq!(ui.rects[1].x0, first.x0 + 100.0);
        assert!(!ui.animating(start + length), "и кадров больше не просит");
        assert!(ui.take_moved(), "доехала — диктору новые места");
        assert!(!ui.take_moved(), "один раз");

        // Новая тема — новые ширины сразу.
        let big = Theme::parse(Some("[font]\nsize = 20.0\n")).unwrap();
        ui.set_theme(big);
        ui.get_mut::<Wide>("wide").unwrap().0 = 30.0;
        ui.layout(start * 2);
        assert_eq!(ui.rects[0].width(), 30.0);
        assert!(!ui.animating(start * 2));
    }

    #[test]
    fn plates_follow_widths_and_take_the_mouse() {
        let plate = || Group::row().inset(6.0, 0.0).gap(0.0).plate();
        let mut ui = Ui::new(Theme::default(), "test")
            .transparent()
            .input_on_plates()
            .root(Group::row().padding(0.0).gap(0.0));
        ui.group(plate(), |ui| {
            ui.push(Wide(0.0));
        });
        ui.resize(400.0, 40.0);
        let inked = |ui: &mut Ui, now| 400 * 40 - clear_pixels(ui, now);
        // Пусто: ни плашки, ни щелчков.
        assert_eq!(inked(&mut ui, Duration::ZERO), 0);
        assert_eq!(ui.take_input_region(), Some(Vec::new()));

        ui.get_mut::<Wide>("wide").unwrap().0 = 100.0;
        let start = Duration::from_secs(1);
        let length = ui.theme.motion("wide", "size", "wide").length();
        let mut widths = Vec::new();
        for at in [start, start + length / 2, start + length] {
            inked(&mut ui, at);
            let region = ui.take_input_region();
            widths.push(region.map_or(0.0, |r| r.first().map_or(0.0, |r| r.width())));
        }
        assert_eq!((widths[0], widths[2]), (0.0, 112.0));
        assert!(widths[1] > 12.0 && widths[1] < 112.0, "едет: {widths:?}");
        assert_eq!(inked(&mut ui, start * 2), 112 * 20, "залита целиком");
        assert_eq!(ui.take_input_region(), None, "не поменялось — не слать");
    }

    #[test]
    fn smooth_width_off_jumps() {
        let theme = Theme::parse(Some("[motion.\"wide.size\"]\nenabled = false\n")).unwrap();
        let mut ui = Ui::new(theme, "test");
        ui.push(Wide(10.0));
        ui.resize(400.0, 40.0);
        ui.layout(Duration::ZERO);
        ui.get_mut::<Wide>("wide").unwrap().0 = 60.0;
        ui.layout(MS);
        assert_eq!(ui.rects[0].width(), 60.0);
        assert!(!ui.animating(MS));
    }

    /// Окно со знаком и чертой, которое появляется «построением».
    #[cfg(feature = "construct")]
    fn building(theme: &str) -> Ui {
        let theme = Theme::parse(Some(theme)).unwrap();
        let mut ui = Ui::new(theme, "test").root(Group::column());
        ui.push(Label::new("sign", "◆")).separator();
        ui.push(Label::new("far", "дальняя часть"));
        ui.resize(600.0, 400.0);
        ui.construct("settings", "sign", Duration::ZERO);
        ui
    }

    /// Сколько пикселей не цвета фона.
    #[cfg(feature = "construct")]
    fn inked(ui: &mut Ui, now: Duration) -> usize {
        let mut painter = Painter::new();
        painter.begin(600, 400, 1.0);
        ui.paint(&mut painter, now);
        let mut buffer = vec![0; 600 * 400 * 4];
        painter.finish(&mut buffer);
        let ground = buffer[buffer.len() - 4..].to_vec();
        buffer.chunks_exact(4).filter(|px| *px != ground).count()
    }

    #[cfg(feature = "construct")]
    #[test]
    fn construct_waits_for_the_first_frame_builds_and_ends() {
        let ms = Duration::from_millis;
        let mut ui = building("");
        assert_eq!(inked(&mut ui, ms(5000)), 0, "до первого кадра время стоит");
        ui.committed(ms(5000));
        assert!(ui.animating(ms(5000)));
        let middle = inked(&mut ui, ms(5500));
        assert!(ui.animating(ms(6000)) || middle > 0);
        let end = inked(&mut ui, ms(7000));
        assert!(!ui.animating(ms(7000)));
        assert!(middle > end, "посередине видно и линии: {middle}, {end}");
        assert!(end > 0);
    }

    /// За работу взялись раньше: все части видны сразу.
    #[cfg(feature = "construct")]
    #[test]
    fn key_or_click_hurries_construct() {
        let ms = Duration::from_millis;
        let mut ui = building("");
        ui.committed(ms(1000));
        ui.layout(ms(1000));
        assert!(ui.stage(ms(1010)).unwrap().timing.travel(ms(10)) < 1.0);
        ui.pointer(Input::Press(Point::new(5.0, 5.0)), ms(1010));
        let stage = ui.stage(ms(1010)).unwrap();
        assert_eq!(stage.timing.item(stage.at, 1.0), 1.0);
    }

    #[cfg(feature = "construct")]
    #[test]
    fn appear_follows_the_theme() {
        let fade = Theme::default();
        let build = Theme::parse(Some("[appear]\nlauncher = \"construct\"")).unwrap();
        let motion = Motion::default();
        for (theme, built) in [(fade, false), (build, true)] {
            let mut ui = Ui::new(theme, "test");
            ui.appear("launcher", None, 10.0, &motion, Duration::ZERO);
            assert_eq!(ui.building.is_some(), built);
            assert_eq!(ui.revealed(Duration::ZERO), if built { 1.0 } else { 0.0 });
        }
        let off = Motion {
            enabled: false,
            ..motion
        };
        let mut ui = Ui::new(
            Theme::parse(Some("[appear]\nstyle = \"construct\"")).unwrap(),
            "t",
        );
        ui.appear("launcher", None, 10.0, &off, Duration::ZERO);
        assert!(ui.building.is_none(), "выключено — сразу на месте");
        assert_eq!(ui.revealed(Duration::ZERO), 1.0);
    }

    /// Цена кадра: cargo test --release construct_cost -- --ignored --nocapture
    #[cfg(feature = "construct")]
    #[test]
    #[ignore]
    fn construct_cost() {
        let (w, h) = (2560u16, 1440u16);
        let mut ui = building("");
        for i in 0..14 {
            ui.separator();
            ui.push(Label::new(&format!("r{i}"), "Строка настроек с пояснением"));
        }
        ui.resize(w.into(), h.into());
        ui.committed(Duration::ZERO);
        let mut painter = Painter::new();
        let mut buffer = vec![0; usize::from(w) * usize::from(h) * 4];
        for ms in [0, 200, 350, 500, 700, 2000] {
            let start = std::time::Instant::now();
            for _ in 0..20 {
                painter.begin(w, h, 1.0);
                ui.paint(&mut painter, Duration::from_millis(ms));
                painter.finish(&mut buffer);
            }
            println!("{ms} мс: {:?} на кадр", start.elapsed() / 20);
        }
    }

    #[test]
    fn reveal_off_shows_at_once() {
        let theme = Theme::parse(Some("[motion.launcher]\nenabled = false\n")).unwrap();
        let motion = theme.motion("launcher", "open", "launcher");
        let mut ui = demo(theme);
        ui.set_revealed(0.0);
        ui.reveal(1.0, 10.0, &motion, Duration::ZERO);
        assert_eq!(ui.revealed(Duration::ZERO), 1.0);
        assert!(!ui.animating(Duration::ZERO));
        assert_eq!(
            clear_pixels(&mut ui, Duration::ZERO),
            0,
            "первый кадр — целиком"
        );
    }

    /// Кнопки `b0`…`b19` и ползунок `s` после `b10` — в прокручиваемой
    /// колонке под заголовком.
    fn fill_page(ui: &mut Ui) {
        ui.push(Label::new("head", "Заголовок"));
        ui.group(Group::column().grow().scroll("page"), |ui| {
            for i in 0..20 {
                ui.push(Button::new(&format!("b{i}"), "Кнопка"));
                if i == 10 {
                    ui.push(Slider::new("s", "Громкость", 0.5));
                }
            }
        });
    }

    /// Окно 300×200 с [`fill_page`].
    fn page() -> Ui {
        let mut ui = Ui::new(Theme::default(), "test").root(Group::column());
        fill_page(&mut ui);
        ui.resize(300.0, 200.0);
        ui.layout(Duration::ZERO);
        ui
    }

    fn index(ui: &Ui, id: &str) -> usize {
        ui.widgets.iter().position(|w| w.id() == id).unwrap()
    }

    /// Окно прокручиваемой группы на экране.
    fn view(ui: &Ui) -> Rect {
        ui.scroll_views[0].0
    }

    fn wheel(steps: f64) -> Input {
        Input::Scroll(Scroll::wheel(steps))
    }

    fn inside(outer: Rect, inner: Rect) -> bool {
        inner.x0 >= outer.x0 && inner.x1 <= outer.x1 && inner.y0 >= outer.y0 && inner.y1 <= outer.y1
    }

    #[test]
    fn scroll_group_clips_and_the_wheel_stops_at_the_edge() {
        let mut ui = page();
        let view = view(&ui);
        let max = ui.scrolls[0].max();
        assert!(max > 100.0, "содержимое выше окна: {max}");
        // Нижние кнопки — за краем окна и обрезаны им; заголовок не крутится.
        let last = index(&ui, "b19");
        assert!(ui.rects[last].y0 > view.y1, "{:?}", ui.rects[last]);
        assert_eq!(ui.clips[last], Some(view));
        assert_eq!(ui.clips[index(&ui, "head")], None);
        let first = ui.rects[index(&ui, "b0")];

        let p = view.center();
        ui.pointer(Input::Enter(p), Duration::ZERO);
        let out = ui.pointer(wheel(1.0), MS);
        assert!(out.iter().all(|(id, _)| id != "s"), "{out:?}");
        let step = f64::from(ui.theme.font.size) * WHEEL_LINES;
        assert_eq!(ui.scrolled("page"), step);
        // Едет плавно и доезжает ровно.
        let length = ui.theme.motion("scroll", "move", "page").length();
        assert!(ui.animating(MS + length / 2));
        ui.layout(MS + length / 2);
        let mid = first.y0 - ui.rects[index(&ui, "b0")].y0;
        assert!(mid > 0.0 && mid < step, "на середине — {mid}");
        let t = MS + length;
        ui.layout(t);
        assert_eq!(ui.rects[index(&ui, "b0")].y0, first.y0 - step);
        assert_eq!(ui.rects[index(&ui, "head")].y0, ui.laid.widgets[0].y0);

        // Крутим дальше края — до края и ни точкой дальше.
        for i in 0..100 {
            ui.pointer(wheel(3.0), t + i * MS);
        }
        assert_eq!(ui.scrolled("page"), max);
        let end = t + Duration::from_secs(1);
        ui.layout(end);
        assert_eq!(ui.rects[last].y1, view.y1, "последняя — у нижнего края");
        ui.pointer(wheel(-1000.0), end);
        assert_eq!(ui.scrolled("page"), 0.0);
    }

    #[test]
    fn touchpad_scrolls_at_once() {
        let mut ui = page();
        ui.pointer(Input::Enter(view(&ui).center()), Duration::ZERO);
        let first = ui.rects[index(&ui, "b0")];
        ui.pointer(Input::Scroll(Scroll::touch(30.0)), MS);
        assert_eq!(ui.scrolled("page"), 30.0);
        assert!(!ui.scrolls[0].moving(MS), "без анимации");
        assert_eq!(ui.rects[index(&ui, "b0")].y0, first.y0 - 30.0);
    }

    #[test]
    fn scrolled_away_widget_does_not_take_the_mouse() {
        let mut ui = page();
        let view = view(&ui);
        let b0 = index(&ui, "b0");
        ui.pointer(Input::Enter(view.center()), Duration::ZERO);
        let lift = ui.rects[b0].height() + 10.0;
        ui.pointer(Input::Scroll(Scroll::touch(lift)), Duration::ZERO);
        // Кнопка уехала за верхний край: там её не нажать.
        let gone = ui.rects[b0].center();
        assert!(gone.y < view.y0);
        ui.pointer(Input::Move(gone), MS);
        ui.pointer(Input::Press(gone), MS);
        let out = ui.pointer(Input::Release(gone), 2 * MS);
        assert!(out.iter().all(|(id, _)| id != "b0"), "{out:?}");
        // А видимая нажимается там, где её видно сейчас.
        let b3 = index(&ui, "b3");
        let p = ui.rects[b3].center();
        assert!(view.contains(p));
        ui.pointer(Input::Move(p), 3 * MS);
        ui.pointer(Input::Press(p), 3 * MS);
        let out = ui.pointer(Input::Release(p), 4 * MS);
        assert_eq!(out, vec![("b3".to_string(), Response::Clicked)]);
    }

    #[test]
    fn tab_scrolls_to_the_hidden_widget() {
        let mut ui = page();
        ui.keyboard_focus(true, Duration::ZERO);
        // Shift+Tab с самого начала — на последнюю кнопку, она за краем.
        ui.key(&Key::new(KeyName::Tab).with(Mods::SHIFT), MS);
        assert_eq!(ui.focused_id(), Some("b19"));
        assert_eq!(ui.scrolled("page"), ui.scrolls[0].max());
        let later = Duration::from_secs(1);
        ui.layout(later);
        assert!(inside(view(&ui), ui.rects[index(&ui, "b19")]));
        // Дальше по кругу — на первую: обратно наверх.
        ui.key(&key(KeyName::Tab), later);
        assert_eq!(ui.focused_id(), Some("b0"));
        assert_eq!(ui.scrolled("page"), 0.0);
        // Видимая и так — прокрутка стоит.
        ui.key(&key(KeyName::Tab), later);
        assert_eq!(ui.focused_id(), Some("b1"));
        assert_eq!(ui.scrolled("page"), 0.0);
    }

    #[test]
    fn slider_without_focus_lets_the_page_scroll() {
        let mut ui = page();
        let s = index(&ui, "s");
        ui.scroll_into_view("s");
        ui.layout(Duration::ZERO);
        let t = Duration::from_secs(1);
        ui.layout(t);
        let p = ui.rects[s].center();
        assert!(view(&ui).contains(p), "ползунок в виду");
        ui.pointer(Input::Enter(p), t);
        let before = ui.scrolled("page");
        let out = ui.pointer(wheel(1.0), t);
        assert!(out.iter().all(|(id, _)| id != "s"), "{out:?}");
        assert_ne!(ui.scrolled("page"), before, "страница поехала");
        assert_eq!(ui.get_mut::<Slider>("s").unwrap().value(), 0.5);

        // В фокусе — колесо ему, страница стоит.
        ui.keyboard_focus(true, t);
        ui.focus_widget("s", t);
        let t = t + Duration::from_secs(1);
        ui.layout(t);
        let p = ui.rects[s].center();
        ui.pointer(Input::Move(p), t);
        let before = ui.scrolled("page");
        let out = ui.pointer(wheel(1.0), t);
        assert_eq!(out, vec![("s".to_string(), Response::Changed(0.45))]);
        assert_eq!(ui.scrolled("page"), before);
    }

    #[test]
    fn page_keys_scroll_unless_the_focused_one_takes_them() {
        let mut ui = page();
        ui.keyboard_focus(true, Duration::ZERO);
        let (height, max) = (ui.scrolls[0].view.height(), ui.scrolls[0].max());
        ui.key(&key(KeyName::PageDown), Duration::ZERO);
        let page = ui.scrolled("page");
        assert!(page >= height / 2.0 && page < height, "{page} при {height}");
        ui.key(&key(KeyName::End), MS);
        assert_eq!(ui.scrolled("page"), max);
        ui.key(&key(KeyName::PageUp), MS);
        assert_eq!(ui.scrolled("page"), max - page);
        ui.key(&key(KeyName::Home), MS);
        assert_eq!(ui.scrolled("page"), 0.0);

        // Ползунок в фокусе: End — ему.
        ui.focus_widget("s", MS);
        let t = Duration::from_secs(1);
        ui.layout(t);
        let before = ui.scrolled("page");
        let out = ui.key(&key(KeyName::End), t);
        assert_eq!(out, vec![("s".to_string(), Response::Changed(1.0))]);
        assert_eq!(ui.scrolled("page"), before);
        // А кнопка их не берёт.
        ui.focus_widget("b12", t);
        ui.layout(t);
        ui.key(&key(KeyName::Home), t);
        assert_eq!(ui.scrolled("page"), 0.0);
    }

    #[test]
    fn rebuild_keeps_the_offset_and_reset_drops_it() {
        let mut ui = page();
        ui.pointer(Input::Enter(view(&ui).center()), Duration::ZERO);
        ui.pointer(Input::Scroll(Scroll::touch(50.0)), Duration::ZERO);
        let b5 = ui.rects[index(&ui, "b5")];
        ui.rebuild(&[], MS, fill_page);
        ui.layout(MS);
        assert_eq!(ui.scrolled("page"), 50.0);
        assert_eq!(ui.rects[index(&ui, "b5")], b5);
        ui.scroll_reset("page");
        ui.layout(MS);
        assert_eq!(ui.scrolled("page"), 0.0);
        assert_eq!(ui.rects[index(&ui, "b5")].y0, b5.y0 + 50.0);
    }

    /// Цвет пикселя `at` в кадре `now`.
    fn pixel(ui: &mut Ui, at: Point, now: Duration) -> [u8; 4] {
        let mut painter = Painter::new();
        painter.begin(300, 200, 1.0);
        ui.paint(&mut painter, now);
        let mut buffer = vec![0; 300 * 200 * 4];
        painter.finish(&mut buffer);
        let i = (at.y as usize * 300 + at.x as usize) * 4;
        buffer[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn bar_shows_while_scrolling_then_fades_without_idle_frames() {
        let mut ui = page();
        let bg = pixel(&mut ui, Point::new(289.0, 100.0), Duration::ZERO);
        ui.pointer(Input::Enter(view(&ui).center()), Duration::ZERO);
        ui.pointer(wheel(1.0), Duration::ZERO);
        let length = ui.theme.motion("scroll", "move", "page").length();
        let fade = ui.theme.motion("scroll", "bar", "page").length();
        let shown = length.max(fade);
        let thumb = ui.scrolls[0].thumb(view(&ui), shown).unwrap();
        assert_ne!(pixel(&mut ui, thumb.center(), shown), bg, "полоса видна");
        // Доехала — полоса стоит, кадров нет; таять её разбудит таймер.
        let hold = shown + BAR_HOLD / 2;
        assert!(!ui.animating(hold));
        let wake = length + BAR_HOLD;
        assert_eq!(ui.wake_at(), Some(wake));
        assert!(ui.animating(wake + MS), "тает");
        let gone = wake + fade;
        assert!(!ui.animating(gone));
        assert_eq!(ui.wake_at(), None);
        assert_eq!(pixel(&mut ui, thumb.center(), gone), bg, "полосы нет");
    }

    #[test]
    fn bar_follows_the_mouse() {
        let mut ui = page();
        let view = view(&ui);
        let grip = ui.scrolls[0].grip(view).unwrap();
        // Мышь у края: полоса проявилась и ярче, но не тает, пока мышь там.
        let p = Point::new(grip.x1 - 2.0, view.y1 - 2.0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        assert!(ui.scrolls[0].hover);
        assert_eq!(ui.wake_at(), None);
        // Щелчок внизу дорожки — бегунок туда, страница — в конец.
        let out = ui.pointer(Input::Press(p), MS);
        assert!(out.is_empty());
        assert_eq!(ui.scrolled("page"), ui.scrolls[0].max());
        // Тянем вверх за край — в начало; отпустили — кнопкам ничего.
        ui.pointer(Input::Move(Point::new(p.x, -100.0)), 2 * MS);
        assert_eq!(ui.scrolled("page"), 0.0);
        let out = ui.pointer(Input::Release(Point::new(10.0, view.center().y)), 3 * MS);
        assert!(out.is_empty(), "{out:?}");
        assert!(!ui.scrolls[0].hover);
        assert_eq!(ui.wake_at(), Some(3 * MS + BAR_HOLD), "ушла — полоса тает");
    }

    #[test]
    fn access_tree_has_the_scroll_view() {
        let mut ui = page();
        ui.pointer(Input::Enter(view(&ui).center()), Duration::ZERO);
        ui.pointer(Input::Scroll(Scroll::touch(30.0)), Duration::ZERO);
        let tree = ui.access_tree(Duration::ZERO);
        let (id, node) = (tree.nodes.iter())
            .find(|(_, n)| n.role() == Role::ScrollView)
            .unwrap();
        assert_eq!(node.scroll_y(), Some(30.0));
        assert_eq!(node.scroll_y_max(), Some(ui.scrolls[0].max()));
        assert_eq!(node.children().len(), 21);
        let root = &tree.nodes.iter().find(|(n, _)| *n == NodeId(0)).unwrap().1;
        assert_eq!(root.children(), &[NodeId(1), *id]);
        let request = ActionRequest {
            action: Action::SetScrollOffset,
            target_tree: TreeId::ROOT,
            target_node: *id,
            data: Some(ActionData::SetScrollOffset(accesskit::Point::new(
                0.0, 90.0,
            ))),
        };
        assert_eq!(ui.access_action(&request, Duration::ZERO), None);
        assert_eq!(ui.scrolled("page"), 90.0);
        let request = ActionRequest {
            action: Action::ScrollIntoView,
            target_tree: TreeId::ROOT,
            target_node: widget_node(index(&ui, "b0")),
            data: None,
        };
        ui.access_action(&request, Duration::ZERO);
        assert_eq!(ui.scrolled("page"), 0.0);
    }

    /// «Ртуть» рисует композитор: поверхность сразу целая, говорит, где её
    /// плашки, и не гаснет сама — ему нужна последняя картинка.
    #[test]
    fn mercury_is_left_to_the_compositor() {
        let mut theme = Theme::default();
        theme.appear.style = crate::theme::Look::Mercury;
        let open = theme.motion("menu", "open", "menu");
        assert!(open.length().is_zero());
        assert!(!theme.motion("menu", "hover", "menu").length().is_zero());

        let mut ui = Ui::new(theme, "проверка");
        ui.resize(200.0, 100.0);
        assert_eq!(ui.take_plates(Duration::ZERO), None, "имени ещё нет");
        ui.appear("menu", None, 10.0, &open, Duration::ZERO);
        let plates = ui.take_plates(Duration::ZERO);
        assert_eq!(plates, Some(vec![Rect::new(0.0, 0.0, 200.0, 100.0)]));
        assert_eq!(ui.take_plates(Duration::ZERO), None, "уже сказано");
        ui.reveal(0.0, 10.0, &open, Duration::ZERO);
        assert_eq!(ui.revealed(Duration::from_secs(1)), 1.0);
    }
}
