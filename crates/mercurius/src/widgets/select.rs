//! Выпадающий список: поле с выбранным и стрелкой, по щелчку под ним (нет
//! места — над ним) раскрываются варианты — поверх страницы, ничего на ней
//! не сдвигая. Для выбора из многого: частота монитора, шрифт, устройство;
//! из двух-четырёх коротких — [`crate::widgets::Choice`].
//!
//! Мышь: щелчок и щелчок или нажать, довести и отпустить. Клавиши: Enter,
//! пробел и стрелки раскрывают, дальше стрелки, PageUp/PageDown, Home, End
//! или первые буквы, Enter — выбрать, Escape — передумать.
//!
//! Как раскрывается — `[appear] list` темы: проявляется со сдвигом,
//! строится по линиям или вытекает из поля. Анимации — `select.unfold`,
//! `select.fold`, `select.move`, `select.scroll`, `select.hover`.

use std::{any::Any, cell::Cell, f64::consts::PI, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect, RoundedRect, Shape};

#[cfg(feature = "construct")]
use crate::construct::{Plan, Timing};
use crate::{
    paint::Painter,
    text::TextStyle,
    theme::{Look, Rgba, Theme},
    widget::{Cx, Input, Key, KeyName, Response, Scroll, Wheel, Widget, bounds},
};

/// Сколько строк видно сразу; остальные — прокруткой.
const ROWS: usize = 10;
/// От поля до списка и от списка до края окна.
const GAP: f64 = 4.0;
const MARGIN: f64 = 8.0;
/// Список бывает шире поля, но не больше чем во столько раз.
const WIDEST: f64 = 2.0;
/// На сколько точек сдвигается, пока проявляется.
const RISE: f64 = 6.0;
/// Через сколько набранные буквы — уже новое слово.
const TYPING: Duration = Duration::from_millis(900);

/// Вариант: подпись и шрифт, которым она написана (не задан — из темы).
#[derive(Clone, Debug, PartialEq)]
pub struct SelectOption {
    pub text: String,
    pub family: Option<String>,
}

impl SelectOption {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            family: None,
        }
    }

    pub fn family(mut self, family: &str) -> Self {
        self.family = Some(family.into());
        self
    }
}

/// Подпись обычная и выбранная.
type Text = (Layout<Rgba>, Layout<Rgba>);

pub struct Select {
    id: String,
    label: String,
    options: Vec<SelectOption>,
    selected: Option<usize>,
    width: f64,
    layouts: Vec<Option<Text>>,
    hover: Tween,
    open: bool,
    /// Насколько раскрыт.
    shown: Tween,
    /// Строится по линиям: с какого мгновения.
    #[cfg(feature = "construct")]
    building: Option<(Timing, Duration)>,
    /// Строка под курсором и где подсветка: едет от `came` к ней.
    cursor: usize,
    came: f64,
    at: Tween,
    scroll: Tween,
    /// Нажали на поле закрытого: отпустить над строкой — выбрать её.
    dragging: bool,
    pressed: Option<usize>,
    typed: String,
    typed_at: Duration,
    /// Высота строки и ширина списка с последней вёрстки.
    row: f64,
    list_width: f64,
    /// Где список, как его видел `Ui` в последний раз.
    place: Cell<Rect>,
}

impl Select {
    pub fn new(
        id: &str,
        label: &str,
        options: impl IntoIterator<Item = SelectOption>,
        selected: Option<usize>,
    ) -> Self {
        let options: Vec<_> = options.into_iter().collect();
        Self {
            id: id.into(),
            label: label.into(),
            layouts: options.iter().map(|_| None).collect(),
            selected: selected.filter(|i| *i < options.len()),
            options,
            width: 280.0,
            hover: Tween::new(0.0),
            open: false,
            shown: Tween::new(0.0),
            #[cfg(feature = "construct")]
            building: None,
            cursor: 0,
            came: 0.0,
            at: Tween::new(0.0),
            scroll: Tween::new(0.0),
            dragging: false,
            pressed: None,
            typed: String::new(),
            typed_at: Duration::ZERO,
            row: 0.0,
            list_width: 0.0,
            place: Cell::new(Rect::ZERO),
        }
    }

    /// Ширина поля.
    pub fn width(mut self, width: f64) -> Self {
        self.width = width;
        self
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Варианты и выбранное — из программы (без ответа `Selected`).
    /// Раскрытый список с теми же вариантами остаётся раскрытым.
    pub fn set(
        &mut self,
        options: impl IntoIterator<Item = SelectOption>,
        selected: Option<usize>,
    ) {
        let options: Vec<_> = options.into_iter().collect();
        if options != self.options {
            self.layouts = options.iter().map(|_| None).collect();
            self.options = options;
            self.cursor = self.cursor.min(self.options.len().saturating_sub(1));
            self.came = self.cursor as f64;
            self.at = Tween::new(self.came);
            self.pressed = None;
        }
        self.selected = selected.filter(|i| *i < self.options.len());
    }

    fn unfold(&mut self, cx: &mut Cx) {
        if self.open || self.options.is_empty() {
            return;
        }
        self.open = true;
        self.cursor = self.selected.unwrap_or(0);
        self.came = self.cursor as f64;
        self.at = Tween::new(self.came);
        self.scroll = Tween::new(0.0);
        self.typed.clear();
        self.place.set(Rect::ZERO);
        self.ensure(cx);
        self.reveal(cx, false);
        #[cfg(feature = "construct")]
        {
            self.building = Timing::new(cx.theme, "list").map(|timing| (timing, cx.now));
            if self.building.is_some() {
                self.shown = Tween::new(1.0);
                return;
            }
        }
        #[cfg(feature = "liquid")]
        let what = match cx.theme.appear.look("list") {
            Look::Mercury => "pour",
            _ => "unfold",
        };
        #[cfg(not(feature = "liquid"))]
        let what = "unfold";
        let motion = cx.motion("select", what, &self.id);
        self.shown.go(1.0, &motion, cx.now);
    }

    fn fold(&mut self, cx: &mut Cx) {
        if !self.open {
            return;
        }
        self.open = false;
        self.dragging = false;
        self.pressed = None;
        #[cfg(feature = "construct")]
        {
            self.building = None;
        }
        let motion = cx.motion("select", "fold", &self.id);
        self.shown.go(0.0, &motion, cx.now);
    }

    fn choose(&mut self, cx: &mut Cx, i: usize) -> Option<Response> {
        self.fold(cx);
        if i >= self.options.len() || self.selected == Some(i) {
            return None;
        }
        self.selected = Some(i);
        Some(Response::Selected(i))
    }

    fn point_at(&mut self, cx: &mut Cx, i: usize) {
        if i == self.cursor || i >= self.options.len() {
            return;
        }
        self.came = self.at.value(cx.now);
        self.cursor = i;
        let motion = cx.motion("select", "move", &self.id);
        self.at.go(i as f64, &motion, cx.now);
    }

    /// Сколько строк видно в списке такой высоты.
    fn visible(&self) -> f64 {
        let place = self.place.get();
        if place.height() > 0.0 && self.row > 0.0 {
            ((place.height() - 2.0 * GAP) / self.row).max(1.0)
        } else {
            self.options.len().min(ROWS) as f64
        }
    }

    fn scroll_to(&mut self, cx: &mut Cx, to: f64, smooth: bool) {
        let to = to.clamp(0.0, (self.options.len() as f64 - self.visible()).max(0.0));
        if smooth {
            let motion = cx.motion("select", "scroll", &self.id);
            self.scroll.go(to, &motion, cx.now);
        } else {
            self.scroll = Tween::new(to);
        }
    }

    /// Прокрутить к строке под курсором.
    fn reveal(&mut self, cx: &mut Cx, smooth: bool) {
        let (at, visible) = (self.cursor as f64, self.visible());
        let from = self.scroll.target();
        let to = from.clamp((at + 1.0 - visible).max(0.0), at);
        if to != from {
            self.scroll_to(cx, to, smooth);
        }
    }

    /// Текст строки `i`, свёрстанный один раз.
    fn text(&mut self, cx: &mut Cx, i: usize) -> &Text {
        let option = &self.options[i];
        self.layouts[i].get_or_insert_with(|| {
            let c = &cx.theme.colors;
            let family = option.family.as_ref().unwrap_or(&cx.theme.font.family);
            let size = cx.theme.font.size;
            let fonts = &mut *cx.fonts;
            [c.text, c.text_strong]
                .map(|color| fonts.layout(&option.text, family, size, color, None))
                .into()
        })
    }

    /// Сверстать всё: ширина списка — по самому длинному.
    fn ensure(&mut self, cx: &mut Cx) {
        let pad = cx.theme.shape.padding;
        let mark = f64::from(cx.theme.font.size) * 1.6;
        let widest = (0..self.options.len())
            .map(|i| f64::from(self.text(cx, i).0.width().ceil()))
            .fold(0.0, f64::max);
        self.list_width = (widest + mark + pad * 4.0).clamp(self.width, self.width * WIDEST);
    }

    /// Место списка при поле `rect` в окне `area`.
    fn frame(&self, rect: Rect, area: Rect) -> Rect {
        let full = self.options.len().min(ROWS) as f64 * self.row + 2.0 * GAP;
        let below = area.y1 - MARGIN - rect.y1 - GAP;
        let above = rect.y0 - GAP - area.y0 - MARGIN;
        // Правый край — по полю: выбор в строках прижат вправо.
        let x1 = rect.x1.min(area.x1 - MARGIN);
        let x0 = (x1 - self.list_width.max(rect.width())).max(area.x0 + MARGIN);
        let least = self.row + 2.0 * GAP;
        if full <= below || below >= above {
            let y = rect.y1 + GAP;
            Rect::new(x0, y, x1, y + full.min(below).max(least))
        } else {
            let y = rect.y0 - GAP;
            Rect::new(x0, y - full.min(above).max(least), x1, y)
        }
    }

    fn row_rect(&self, place: Rect, at: f64, scroll: f64) -> Rect {
        let y = place.y0 + GAP + (at - scroll) * self.row;
        Rect::new(place.x0 + GAP, y, place.x1 - GAP, y + self.row)
    }

    /// Строка под точкой.
    fn row_at(&self, p: Point, now: Duration) -> Option<usize> {
        let place = self.place.get();
        if !self.open || self.row <= 0.0 || !place.contains(p) {
            return None;
        }
        let at = (p.y - place.y0 - GAP) / self.row + self.scroll.value(now);
        (at >= 0.0 && at < self.options.len() as f64).then_some(at as usize)
    }

    /// Первая строка, что начинается с набранного; та же буква ещё раз —
    /// следующая такая.
    fn find_typed(&mut self, typed: &str, now: Duration) -> Option<usize> {
        if now.saturating_sub(self.typed_at) > TYPING {
            self.typed.clear();
        }
        self.typed_at = now;
        let typed = typed.to_lowercase();
        let again = self.typed == typed;
        if !again {
            self.typed += &typed;
        }
        let n = self.options.len();
        let from = self.cursor + usize::from(self.typed.chars().count() == 1);
        (0..n)
            .map(|i| (from + i) % n)
            .find(|&i| self.options[i].text.to_lowercase().starts_with(&self.typed))
    }

    fn paint_rows(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        place: Rect,
        shown: impl Fn(Rect) -> f64,
    ) {
        let c = cx.theme.colors.clone();
        let pad = cx.theme.shape.padding;
        let radius = (cx.theme.shape.radius - 1.0).max(0.0);
        let scroll = self.scroll.value(cx.now);
        let at = self.at.value(cx.now);
        let to = self.cursor as f64;
        let (a, b) = (
            self.row_rect(place, self.came, scroll),
            self.row_rect(place, to, scroll),
        );
        let path = to - self.came;
        let t = if path.abs() < 1e-9 {
            1.0
        } else {
            (at - self.came) / path
        };
        let pill = glide(cx.theme, a, b, t);
        painter.fill(pill, radius, c.surface_hover.fade(shown(pill)));
        let first = scroll.floor().max(0.0) as usize;
        let last = ((scroll + place.height() / self.row).ceil() as usize).min(self.options.len());
        for i in first..last {
            let rect = self.row_rect(place, i as f64, scroll);
            let chosen = self.selected == Some(i);
            let strong = chosen || self.cursor == i;
            let mark = chosen.then(|| cx.styled("◆", TextStyle::SYMBOL.scale(0.6), c.text_strong));
            let seen = shown(rect);
            let (normal, on) = self.text(cx, i);
            let layout = if strong { on } else { normal };
            // Текст — ровно под текстом поля.
            let mut room = rect.inset((GAP - pad * 2.0, 0.0));
            if let Some(mark) = &mark {
                let x = room.x1 - f64::from(mark.width());
                painter.text_faded(mark, x, middle(rect, mark), seen);
                room.x1 = x - pad;
            }
            let y = middle(rect, layout);
            if f64::from(layout.width()) <= room.width() {
                painter.text_faded(layout, room.x0, y, seen);
            } else {
                painter.clipped(room, |p| p.text_faded(layout, room.x0, y, seen));
            }
        }
        // Есть что крутить — тонкая черта справа.
        let (n, visible) = (self.options.len() as f64, self.visible());
        if n > visible + 0.01 {
            let track = place.height() - 2.0 * GAP;
            let y = place.y0 + GAP + track * scroll / n;
            let bar = Rect::new(place.x1 - 3.0, y, place.x1 - 1.0, y + track * visible / n);
            painter.fill(bar, 1.0, c.line_strong.fade(shown(bar)));
        }
    }

    /// Плашка с тонкой чертой: насколько видны фон и черта.
    fn plate(cx: &Cx, painter: &mut Painter, place: Rect, shown: f64, line: f64) {
        let c = &cx.theme.colors;
        let radius = cx.theme.shape.radius;
        painter.fill(place, radius, c.card.fade(shown));
        let edge = place.inset(-0.5);
        painter.stroke(edge, (radius - 0.5).max(0.0), 1.0, c.line_strong.fade(line));
    }
}

/// Подсветка на пути из `a` в `b`: «ртутью» — вытягивается, иначе едет.
pub(crate) fn glide(theme: &Theme, a: Rect, b: Rect, t: f64) -> Rect {
    #[cfg(feature = "liquid")]
    if theme.appear.look("widgets") == Look::Mercury {
        return crate::liquid::stretch(a, b, t);
    }
    #[cfg(not(feature = "liquid"))]
    let _ = (theme, Look::Mercury);
    let mix = |a: f64, b: f64| a + (b - a) * t;
    Rect::new(
        mix(a.x0, b.x0),
        mix(a.y0, b.y0),
        mix(a.x1, b.x1),
        mix(a.y1, b.y1),
    )
}

fn middle(rect: Rect, layout: &Layout<Rgba>) -> f64 {
    rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0
}

impl Widget for Select {
    fn kind(&self) -> &'static str {
        "select"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts.iter_mut().for_each(|layout| *layout = None);
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        // Высота — по шрифту темы, чьим бы шрифтом ни был вариант: поле не
        // прыгает от выбора.
        let line = cx.text("Ag", Rgba::default());
        let line = f64::from(line.height().ceil());
        self.row = line + pad * 2.0;
        if self.open {
            self.ensure(cx);
        }
        (self.width, line + pad * 3.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let pad = cx.theme.shape.padding;
        let open = self.shown.value(cx.now).clamp(0.0, 1.0);
        #[cfg(feature = "construct")]
        let open = match &self.building {
            Some((timing, start)) => timing.sign(cx.now.saturating_sub(*start)),
            None => open,
        };
        let hover = self.hover.value(cx.now).max(open);
        painter.fill(rect, radius, c.surface.mix(c.surface_hover, hover));
        if open > 0.0 {
            painter.stroke(rect.inset(-0.5), radius, 1.0, c.line_strong.fade(open));
        }
        let arrow = cx.styled("▾", TextStyle::TAG, c.text_muted.mix(c.text_strong, open));
        let x = rect.x1 - pad * 2.0 - f64::from(arrow.width());
        let center = Point::new(x + f64::from(arrow.width()) / 2.0, rect.center().y);
        painter.turned(center, PI * open, |p| {
            p.text(&arrow, x, middle(rect, &arrow))
        });
        let room = Rect::new(rect.x0 + pad * 2.0, rect.y0, x - pad, rect.y1);
        let dash = cx.text("—", c.text_muted);
        let layout = match self.selected {
            Some(i) => &self.text(cx, i).1,
            None => &dash,
        };
        let y = middle(rect, layout);
        if f64::from(layout.width()) <= room.width() {
            painter.text(layout, room.x0, y);
        } else {
            painter.clipped(room, |p| p.text(layout, room.x0, y));
        }
    }
    fn overlay(&self, rect: Rect, area: Rect) -> Option<Rect> {
        self.open.then(|| {
            let place = self.frame(rect, area);
            self.place.set(place);
            place
        })
    }
    fn paint_overlay(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect, area: Rect) {
        let shown = self.shown.value(cx.now);
        if shown <= 0.0 && !self.open {
            return;
        }
        let place = self.frame(rect, area);
        self.place.set(place);
        let radius = cx.theme.shape.radius;
        #[cfg(feature = "construct")]
        if let Some((timing, start)) = self.building.clone() {
            let t = cx.now.saturating_sub(start);
            if t < timing.length() {
                let near = if place.y0 > rect.y0 { rect.y1 } else { rect.y0 };
                // Линии — от стрелки поля.
                let origin = Point::new(rect.x1 - cx.theme.shape.padding * 2.0, near);
                let plan = Plan::new(
                    origin,
                    place.union(Rect::from_points(origin, origin)),
                    &[place],
                );
                // Фон — до строк: иначе сквозь них видна страница. Черта —
                // вслед за линиями.
                let ground = (timing.sign(t) * 2.0).min(1.0);
                Self::plate(cx, painter, place, ground, timing.travel(t).powi(2));
                painter.clipped(place, |p| {
                    self.paint_rows(cx, p, place, |r| timing.item(t, plan.arrival(r)));
                });
                timing.paint_lines(painter, &plan, t);
                return;
            }
        }
        #[cfg(feature = "liquid")]
        if cx.theme.appear.look("list") == Look::Mercury && shown != 1.0 {
            let c = cx.theme.colors.clone();
            let shape = crate::liquid::pour(rect, place, radius, shown);
            shape.paint(painter, c.card, c.line_strong);
            // Текст — когда форма почти встала.
            let text = ((shown - 0.55) / 0.45).clamp(0.0, 1.0);
            if text > 0.0 {
                painter.clipped_path(&shape.body, |p| {
                    self.paint_rows(cx, p, place, |_| text);
                });
            }
            return;
        }
        let shown = shown.clamp(0.0, 1.0);
        let from = if place.y0 > rect.y0 { -RISE } else { RISE };
        painter.faded(shown, |painter| {
            painter.shifted(0.0, from * (1.0 - shown), |painter| {
                Self::plate(cx, painter, place, 1.0, 1.0);
                let inside = RoundedRect::from_rect(place, radius).to_path(0.1);
                painter.clipped_path(&inside, |p| self.paint_rows(cx, p, place, |_| 1.0));
            });
        });
    }
    fn dismiss(&mut self, cx: &mut Cx) {
        self.fold(cx);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("select", "hover", &self.id);
        match input {
            Input::Enter(p) | Input::Move(p) => {
                let over = if rect.contains(p) { 1.0 } else { 0.0 };
                self.hover.go(over, &hover, cx.now);
                if let Some(i) = self.row_at(p, cx.now) {
                    self.point_at(cx, i);
                }
            }
            Input::Leave => self.hover.go(0.0, &hover, cx.now),
            Input::Press(p) => {
                self.pressed = self.row_at(p, cx.now);
                if self.open {
                    if self.pressed.is_none() && rect.contains(p) {
                        self.fold(cx);
                    }
                } else {
                    self.unfold(cx);
                    self.dragging = self.open;
                }
            }
            Input::Release(p) => {
                let pressed = self.pressed.take();
                let dragged = std::mem::take(&mut self.dragging);
                let at = self.row_at(p, cx.now)?;
                if dragged || pressed == Some(at) {
                    return self.choose(cx, at);
                }
            }
            Input::Scroll(scroll) if self.open => {
                let Scroll { steps, pixels } = scroll;
                let by = pixels.map_or(steps * 3.0, |px| px / self.row.max(1.0));
                self.scroll_to(cx, self.scroll.target() + by, pixels.is_none());
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        #[cfg(feature = "construct")]
        let building = {
            let over = |(timing, start): &(Timing, Duration)| {
                now.saturating_sub(*start) >= timing.length()
            };
            if self.building.as_ref().is_some_and(over) {
                self.building = None;
            }
            self.building.is_some()
        };
        #[cfg(not(feature = "construct"))]
        let building = false;
        building
            | self.shown.moving(now)
            | self.hover.moving(now)
            | self.at.moving(now)
            | self.scroll.moving(now)
    }
    fn supports(&self, rect: Rect) -> Vec<Rect> {
        vec![rect]
    }
    fn wheel(&self) -> Wheel {
        if self.open { Wheel::Own } else { Wheel::Pass }
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::ComboBox);
        node.set_label(self.label.clone());
        if let Some(i) = self.selected {
            node.set_value(self.options[i].text.clone());
        }
        node.set_expanded(self.open);
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        if request.action == Action::Click {
            if self.open {
                self.fold(cx);
            } else {
                self.unfold(cx);
            }
        }
        None
    }
    fn access_children(&self, _: Rect) -> Vec<Node> {
        if !self.open {
            return Vec::new();
        }
        let place = self.place.get();
        (self.options.iter().enumerate())
            .map(|(i, option)| {
                let mut node = Node::new(Role::ListBoxOption);
                node.set_label(option.text.clone());
                node.set_selected(self.selected == Some(i));
                node.add_action(Action::Click);
                let row = self.row_rect(place, i as f64, self.scroll.target());
                node.set_bounds(bounds(row));
                node
            })
            .collect()
    }
    fn access_active(&self) -> Option<usize> {
        self.open.then_some(self.cursor)
    }
    fn child_action(
        &mut self,
        cx: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        (request.action == Action::Click)
            .then(|| self.choose(cx, child))
            .flatten()
    }
    fn focusable(&self) -> bool {
        true
    }
    fn focus(&mut self, cx: &mut Cx, focused: bool) {
        if !focused {
            self.fold(cx);
        }
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        if !self.open {
            if matches!(
                key.name,
                KeyName::Enter | KeyName::Space | KeyName::Up | KeyName::Down
            ) {
                self.unfold(cx);
            }
            return None;
        }
        let last = self.options.len().saturating_sub(1);
        let page = (self.visible() as usize).max(1);
        let to = match key.name {
            KeyName::Enter | KeyName::Space => return self.choose(cx, self.cursor),
            KeyName::Escape => {
                self.fold(cx);
                return None;
            }
            KeyName::Up => self.cursor.saturating_sub(1),
            KeyName::Down => self.cursor + 1,
            KeyName::PageUp => self.cursor.saturating_sub(page),
            KeyName::PageDown => self.cursor + page,
            KeyName::Home => 0,
            KeyName::End => last,
            _ => self.find_typed(key.typed()?, cx.now)?,
        };
        self.point_at(cx, to.min(last));
        self.reveal(cx, true);
        None
    }
    fn takes_key(&self, key: &Key) -> bool {
        self.open
            && matches!(
                key.name,
                KeyName::PageUp | KeyName::PageDown | KeyName::Home | KeyName::End
            )
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        layout::Group,
        ui::Ui,
        widgets::{Button, Label},
    };

    const T: Duration = Duration::ZERO;
    const LATER: Duration = Duration::from_secs(3);

    fn options(n: usize) -> Vec<SelectOption> {
        (0..n)
            .map(|i| SelectOption::new(&format!("{} Гц", 60 + i)))
            .collect()
    }

    /// Поле, под ним кнопка (список её закрывает), в самом низу — другая.
    fn ui(look: &str, n: usize, height: f64) -> Ui {
        let theme = Theme::parse(Some(&format!("[appear]\nstyle = \"{look}\""))).unwrap();
        let mut ui = Ui::new(theme, "test").root(Group::column());
        ui.push(Select::new("rate", "Частота", options(n), Some(1)));
        ui.push(Button::new("under", "Под списком"));
        ui.spacer();
        ui.push(Button::new("far", "Далеко"));
        ui.resize(400.0, height);
        ui.keyboard_focus(true, T);
        ui
    }

    fn paint(ui: &mut Ui, now: Duration) {
        let mut painter = Painter::new();
        painter.begin(400, 600, 1.0);
        ui.paint(&mut painter, now);
    }

    fn click(ui: &mut Ui, p: Point, now: Duration) -> Vec<(String, Response)> {
        ui.pointer(Input::Enter(p), now);
        ui.pointer(Input::Press(p), now);
        ui.pointer(Input::Release(p), now)
    }

    fn center(ui: &mut Ui, label: &str, now: Duration) -> Point {
        let tree = ui.access_tree(now);
        let (_, node) = (tree.nodes.iter())
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("нет «{label}»"));
        let b = node.bounds().unwrap();
        Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
    }

    #[test]
    fn mouse_opens_chooses_and_covers_what_is_under() {
        for look in ["fade", "construct", "mercury"] {
            let mut ui = ui(look, 4, 600.0);
            let field = center(&mut ui, "Частота", T);
            assert!(click(&mut ui, field, T).is_empty());
            assert!(ui.get_mut::<Select>("rate").unwrap().is_open(), "{look}");
            for ms in [0, 40, 120, 400, 3000] {
                paint(&mut ui, Duration::from_millis(ms));
            }
            // Строка лежит на кнопке — щелчок достаётся строке.
            let row = center(&mut ui, "62 Гц", LATER);
            let out = click(&mut ui, row, LATER);
            assert_eq!(out, vec![("rate".into(), Response::Selected(2))], "{look}");
            assert!(!ui.get_mut::<Select>("rate").unwrap().is_open());
            paint(&mut ui, LATER + Duration::from_millis(30));
        }
    }

    #[test]
    fn press_outside_only_closes() {
        let mut ui = ui("fade", 4, 600.0);
        let field = center(&mut ui, "Частота", T);
        let under = center(&mut ui, "Под списком", T);
        click(&mut ui, field, T);
        // Нажатие мимо закрывает список и до кнопки не доходит.
        let far = center(&mut ui, "Далеко", LATER);
        assert!(click(&mut ui, far, LATER).is_empty());
        assert!(!ui.get_mut::<Select>("rate").unwrap().is_open());
        assert_eq!(
            click(&mut ui, under, LATER),
            vec![("under".into(), Response::Clicked)],
            "закрытый не мешает"
        );
    }

    #[test]
    fn drag_from_the_field_to_a_row_chooses() {
        let mut ui = ui("fade", 4, 600.0);
        let field = center(&mut ui, "Частота", T);
        ui.pointer(Input::Enter(field), T);
        ui.pointer(Input::Press(field), T);
        let row = center(&mut ui, "63 Гц", LATER);
        ui.pointer(Input::Move(row), LATER);
        let out = ui.pointer(Input::Release(row), LATER);
        assert_eq!(out, vec![("rate".into(), Response::Selected(3))]);
    }

    #[test]
    fn keys_walk_type_and_give_up() {
        let mut ui = ui("fade", 30, 600.0);
        ui.focus_widget("rate", T);
        let mut press = |key: Key| ui.key(&key, T);
        assert!(press(Key::new(KeyName::Down)).is_empty(), "только раскрыть");
        press(Key::new(KeyName::End));
        assert_eq!(
            press(Key::new(KeyName::Enter)),
            vec![("rate".into(), Response::Selected(29))]
        );
        press(Key::new(KeyName::Enter));
        for c in ["7", "5"] {
            assert!(press(Key::text(c)).is_empty());
        }
        assert_eq!(
            press(Key::new(KeyName::Enter)),
            vec![("rate".into(), Response::Selected(15))]
        );
        press(Key::new(KeyName::Enter));
        press(Key::new(KeyName::Up));
        assert!(press(Key::new(KeyName::Escape)).is_empty());
        let select = ui.get_mut::<Select>("rate").unwrap();
        assert_eq!((select.is_open(), select.selected()), (false, Some(15)));
    }

    #[test]
    fn tab_away_closes() {
        let mut ui = ui("fade", 4, 600.0);
        ui.focus_widget("rate", T);
        ui.key(&Key::new(KeyName::Enter), T);
        ui.key(&Key::new(KeyName::Tab), T);
        assert!(!ui.get_mut::<Select>("rate").unwrap().is_open());
    }

    #[test]
    fn list_stays_inside_the_window() {
        let theme = Theme::default();
        let mut ui = Ui::new(theme, "test").root(Group::column());
        ui.push(Label::new("head", "Сверху"));
        ui.spacer();
        ui.push(Select::new("rate", "Частота", options(30), None));
        ui.resize(400.0, 300.0);
        let field = center(&mut ui, "Частота", T);
        click(&mut ui, field, T);
        paint(&mut ui, LATER);
        let area = Rect::new(0.0, 0.0, 400.0, 300.0);
        let place = ui.get_mut::<Select>("rate").unwrap().place.get();
        assert!(place.y0 >= MARGIN && place.y1 < field.y, "{place:?}");
        assert!(area.union(place) == area);
        // Колесо крутит список, а не страницу.
        ui.pointer(Input::Move(place.center()), LATER);
        ui.pointer(Input::Scroll(Scroll::wheel(100.0)), LATER);
        let end = LATER + LATER;
        let select = ui.get_mut::<Select>("rate").unwrap();
        let bottom = Point::new(place.center().x, place.y1 - GAP - 1.0);
        assert_eq!(select.row_at(bottom, end), Some(29));
    }

    #[test]
    fn open_list_survives_new_values() {
        let mut ui = ui("fade", 4, 600.0);
        ui.focus_widget("rate", T);
        ui.key(&Key::new(KeyName::Enter), T);
        let select = ui.get_mut::<Select>("rate").unwrap();
        select.set(options(4), Some(2));
        assert!(select.is_open());
        select.set(options(1), Some(2));
        assert_eq!((select.cursor, select.selected()), (0, None));
    }
}
