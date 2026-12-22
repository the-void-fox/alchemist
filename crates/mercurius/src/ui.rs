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

use std::time::Duration;

use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    dnd::Drag,
    icons::Icons,
    layout::{self, Group, Item},
    paint::Painter,
    text::Fonts,
    theme::{Theme, ThemeSource},
    widget::{Clipboard, Cx, DropTarget, Input, Key, KeyName, PasteTarget, Response, Widget},
};

pub struct Ui {
    pub theme: Theme,
    fonts: Fonts,
    icons: Icons,
    widgets: Vec<Box<dyn Widget>>,
    rects: Vec<Rect>,
    /// Ширина виджетов, которые меняют её плавно ([`Widget::smooth_size`]):
    /// едет к той, что они просят. `None` — ещё не мерили.
    widths: Vec<Option<Tween>>,
    /// Чья ширина ещё едет, по виджетам; хоть одна — раскладывать заново
    /// каждый кадр.
    resizing: Vec<bool>,
    sizing: bool,
    /// Ширины доехали: у соседей новые места — дереву диктора тоже.
    moved: bool,
    /// Группы: `groups[0]` — корень, размером с окно.
    groups: Vec<Group>,
    group_rects: Vec<Rect>,
    separators: Vec<Rect>,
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
    /// Затемнение всей поверхности цветом `scrim`: плашка посреди неё.
    scrim: bool,
    /// Виджеты, что пережили [`Ui::rebuild`], — ждут своего
    /// [`Ui::push_kept`].
    kept: Vec<Box<dyn Widget>>,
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
            widths: Vec::new(),
            resizing: Vec::new(),
            sizing: false,
            moved: false,
            groups: vec![Group::row()],
            group_rects: Vec::new(),
            separators: Vec::new(),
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
            committed: false,
            rise: 0.0,
            frame: Frame::None,
            transparent: false,
            sheet: false,
            backdrop: None,
            plates_only: false,
            input_sent: None,
            scrim: false,
            kept: Vec::new(),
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
    pub fn reveal(&mut self, to: f64, rise: f64, motion: &Motion, now: Duration) {
        self.rise = rise;
        if self.committed || motion.length().is_zero() {
            self.reveal_waits = None;
            self.reveal.go(to, motion, now);
        } else {
            self.reveal_waits = Some((to, *motion));
        }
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
    }

    /// Поверхность ещё появляется или уходит ([`Ui::reveal`]).
    pub(crate) fn revealing(&mut self, now: Duration) -> bool {
        self.reveal.moving(now) || self.reveal_waits.is_some()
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
        let id_of = |ui: &Self, at: Option<usize>| {
            at.and_then(|i| ui.widgets.get(i))
                .map(|w| w.id().to_owned())
        };
        let (hover, pressed) = (id_of(self, self.hover), id_of(self, self.pressed));
        let (focus, focused) = (id_of(self, self.focus), id_of(self, self.focused));
        let drop_over = id_of(self, self.drop_over);
        let (kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut self.widgets)
            .into_iter()
            .partition(|w| keep.contains(&w.id()));
        drop(dropped);
        self.kept = kept;
        self.rects.clear();
        self.widths.clear();
        self.resizing.clear();
        self.rings.clear();
        self.sizing = false;
        self.groups.truncate(1);
        self.groups[0].items.clear();
        self.group_rects.clear();
        self.separators.clear();
        self.open = vec![0];
        self.hover = None;
        self.pressed = None;
        self.focus = None;
        self.focused = None;
        self.drop_over = None;
        self.paste_target = None;
        self.input_sent = None;
        self.stale = true;
        build(self);
        // Не взятые обратно — не нужны.
        self.kept.clear();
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
    }

    /// После [`Ui::rebuild`]: поставить в текущую группу уцелевший виджет
    /// `widget.id()`, а если такого не было — новый `widget`.
    pub fn push_kept(&mut self, widget: impl Widget) -> &mut Self {
        match self.kept.iter().position(|w| w.id() == widget.id()) {
            Some(i) => {
                let old = self.kept.remove(i);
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
    /// чья-то ширина ещё едет.
    fn layout(&mut self, now: Duration) {
        if !self.stale && !self.sizing {
            return;
        }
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
        let placed = layout::compute(&self.groups, &sizes, &grows, &shape, size);
        self.rects = placed.widgets;
        self.group_rects = placed.groups;
        self.separators = placed.separators;
    }

    pub fn paint(&mut self, painter: &mut Painter, now: Duration) {
        self.layout(now);
        let shown = self.reveal.value(now).clamp(0.0, 1.0);
        let rise = (1.0 - shown) * self.rise;
        painter.faded(shown, |painter| {
            if self.scrim {
                let (w, h) = self.size;
                painter.fill(Rect::new(0.0, 0.0, w, h), 0.0, self.theme.colors.scrim);
            }
            painter.shifted(0.0, rise, |painter| self.paint_all(painter, now));
        });
    }

    fn paint_all(&mut self, painter: &mut Painter, now: Duration) {
        let (w, h) = self.size;
        if !self.transparent {
            let c = &self.theme.colors;
            let fill = if self.sheet { c.card } else { c.background };
            painter.fill(Rect::new(0.0, 0.0, w, h), 0.0, fill);
        }
        if let Some(mut backdrop) = self.backdrop.take() {
            let (mut cx, _) = self.cx(now);
            backdrop.paint(&mut cx, painter, Rect::new(0.0, 0.0, w, h));
            self.backdrop = Some(backdrop);
        }
        let c = &self.theme.colors;
        let radius = self.theme.shape.radius;
        for (group, rect) in self.groups.iter().zip(&self.group_rects) {
            if group.card {
                painter.fill(*rect, radius, c.card);
                if group.outline {
                    // Рамка — внутри плашки, точно по пикселям.
                    let edge = rect.inset(-0.5);
                    painter.stroke(edge, (radius - 0.5).max(0.0), 1.0, c.line_strong);
                }
            }
            let shown = group.plate_shown(*rect);
            if shown > 0.0 {
                painter.fill(*rect, radius, c.card.fade(shown));
                let edge = rect.inset(-0.5);
                painter.stroke(edge, (radius - 0.5).max(0.0), 1.0, c.line.fade(shown));
            }
        }
        for line in &self.separators {
            painter.fill(*line, 0.0, c.separator);
        }
        let rects = self.rects.clone();
        // Чья ширина едет — рисуется только в своей ячейке (по высоте — во
        // всю поверхность): к соседям не залезет. И сам знает, что едет.
        let resizing = self.resizing.clone();
        let (mut cx, widgets) = self.cx(now);
        for ((widget, rect), clip) in widgets.iter_mut().zip(&rects).zip(resizing) {
            cx.resizing = clip;
            if clip {
                let cell = Rect::new(rect.x0, 0.0, rect.x1, h);
                painter.clipped(cell, |p| widget.paint(&mut cx, p, *rect));
            } else {
                widget.paint(&mut cx, painter, *rect);
            }
        }
        let focus = self.theme.colors.focus;
        for ((ring, rect), widget) in self.rings.iter().zip(&rects).zip(&self.widgets) {
            let shown = ring.value(now);
            if shown > 0.0 && widget.focus_ring() {
                let mut color = focus;
                color.0[3] = (f64::from(color.0[3]) * shown).round() as u8;
                painter.stroke(rect.inflate(2.5, 2.5), radius + 2.5, 2.0, color);
            }
        }
        let soft = self.theme.colors.separator;
        match self.frame {
            Frame::None => {}
            Frame::All => {
                let line = self.theme.colors.line;
                painter.stroke(Rect::new(0.5, 0.5, w - 0.5, h - 0.5), radius, 1.0, line);
            }
            Frame::Bottom => painter.fill(Rect::new(0.0, h - 1.0, w, h), 0.0, soft),
            Frame::Top => painter.fill(Rect::new(0.0, 0.0, w, 1.0), 0.0, soft),
        }
    }

    /// Анимация ширины кончилась с прошлого вопроса: виджеты стоят на
    /// новых местах — дерево диктора пора обновить. Спрашивает `shell`
    /// после кадра.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    pub fn animating(&mut self, now: Duration) -> bool {
        let mut any = false;
        for widget in &mut self.widgets {
            any |= widget.animating(now);
        }
        for ring in &mut self.rings {
            any |= ring.moving(now);
        }
        if let Some(backdrop) = &mut self.backdrop {
            any |= backdrop.animating(now);
        }
        any | self.sizing | self.reveal.moving(now) | self.reveal_waits.is_some()
    }

    /// Точка над плашкой (группой `.card()`).
    fn in_card(&self, pos: Point) -> bool {
        (self.groups.iter().zip(&self.group_rects)).any(|(g, r)| g.card && r.contains(pos))
    }

    fn at(&self, pos: Point) -> Option<usize> {
        self.rects.iter().position(|r| r.contains(pos))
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
            Input::Scroll(_) => self.hover,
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
        let mut root = Node::new(Role::Window);
        root.set_label(self.title.clone());
        let mut nodes = Vec::with_capacity(self.widgets.len() + 1);
        let mut children = Vec::with_capacity(self.widgets.len());
        for (i, (widget, rect)) in self.widgets.iter().zip(&self.rects).enumerate() {
            let id = widget_node(i);
            children.push(id);
            let mut node = widget.access(*rect);
            if widget.focusable() {
                node.add_action(Action::Focus);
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
        let (i, part) = node_target(request.target_node)?;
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
            }
            return None;
        }
        let (mut cx, widgets) = self.cx(now);
        let widget = widgets.get_mut(i)?;
        let response = widget.action(&mut cx, request)?;
        Some((widget.id().to_owned(), response))
    }

    /// Фокус клавиатуры — виджету с именем `id`, когда у поверхности будет
    /// клавиатура (поле поиска лаунчера). Рамки фокуса не видно, пока не
    /// нажмут Tab.
    pub fn focus_widget(&mut self, id: &str, now: Duration) {
        let found = self.widgets.iter().position(|w| w.id() == id);
        if found.is_some() {
            self.set_focus(found, now);
        }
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
    }

    /// Клавиша: Tab и Shift+Tab ведут фокус, остальное — виджету в фокусе.
    pub fn key(&mut self, key: &Key, now: Duration) -> Vec<(String, Response)> {
        self.layout(now);
        self.focus_visible = true;
        if key.name == KeyName::Tab && !key.mods.ctrl && !key.mods.alt && !key.mods.logo {
            self.move_focus(key.mods.shift, now);
            return Vec::new();
        }
        self.refocus(now);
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

/// Узлы диктора: 0 — окно, виджет `i` — `i + 1`, часть `j` виджета `i` —
/// `(i + 1) << 32 | (j + 1)`.
fn widget_node(i: usize) -> NodeId {
    NodeId(i as u64 + 1)
}

fn part_node(i: usize, j: usize) -> NodeId {
    NodeId(((i as u64 + 1) << 32) | (j as u64 + 1))
}

/// Чей узел: виджет и, если это его часть, её номер.
fn node_target(node: NodeId) -> Option<(usize, Option<usize>)> {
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
        let out = ui.pointer(Input::Scroll(2.0), 5 * MS);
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
}
