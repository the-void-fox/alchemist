//! Перетаскивание: что тащим, его значок и два виджета — «фишка», которую
//! можно утащить хоть в другую программу, и место, куда бросать.
//!
//! Без мыши то же делает буфер обмена: у фишки в фокусе Ctrl+C, у места —
//! Ctrl+V. Тот же текст, те же ответы, что и при перетаскивании.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Input, Key, Response, Widget},
};

/// Типы текста, от самого точного. `UTF8_STRING` — для программ из X11.
pub const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// Файлы из файлового менеджера: адреса `file://…` по строке.
pub const URI_LIST: &str = "text/uri-list";

/// Насколько сдвинуть нажатую мышь, чтобы началось перетаскивание, — чтобы
/// дрожь руки при щелчке им не была.
const THRESHOLD: f64 = 4.0;

/// Что тащим: одни данные в нескольких типах на выбор принимающему.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub mimes: Vec<String>,
    pub data: Vec<u8>,
    /// Подпись на значке у курсора.
    pub label: String,
}

impl Drag {
    pub fn text(text: &str) -> Self {
        Self {
            mimes: TEXT_MIMES.iter().map(|m| m.to_string()).collect(),
            data: text.as_bytes().to_vec(),
            label: text.into(),
        }
    }

    /// Данные в типе `mime`, если такой предлагали.
    pub fn data_as(&self, mime: &str) -> Option<&[u8]> {
        self.mimes
            .iter()
            .any(|m| m == mime)
            .then_some(&self.data[..])
    }
}

fn icon_layout(cx: &mut Cx, drag: &Drag) -> Layout<Rgba> {
    let color = cx.theme.colors.accent_text;
    cx.text(&drag.label, color)
}

pub(crate) fn icon_size(cx: &mut Cx, drag: &Drag) -> (f64, f64) {
    let pad = cx.theme.shape.padding;
    let layout = icon_layout(cx, drag);
    (
        f64::from(layout.width().ceil()) + pad * 4.0,
        f64::from(layout.height().ceil()) + pad * 2.0,
    )
}

/// Значок: подпись в «таблетке» цвета акцента.
pub(crate) fn paint_icon(cx: &mut Cx, painter: &mut Painter, drag: &Drag) {
    let (w, h) = icon_size(cx, drag);
    let pad = cx.theme.shape.padding;
    painter.fill(Rect::new(0.0, 0.0, w, h), h / 2.0, cx.theme.colors.accent);
    let layout = icon_layout(cx, drag);
    painter.text(&layout, pad * 2.0, pad);
}

// ── Фишка: её можно утащить ─────────────────────────────────────────────

pub struct Chip {
    id: String,
    text: String,
    layout: Option<Layout<Rgba>>,
    hover: Tween,
    press: Tween,
    /// Где нажали: отсюда отсчитывается сдвиг до начала перетаскивания.
    pressed_at: Option<Point>,
}

impl Chip {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            layout: None,
            hover: Tween::new(0.0),
            press: Tween::new(0.0),
            pressed_at: None,
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = cx.theme.colors.text;
        self.layout
            .get_or_insert_with(|| cx.text(&self.text, color))
    }
}

impl Widget for Chip {
    fn kind(&self) -> &'static str {
        "chip"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let layout = self.ensure(cx);
        (
            f64::from(layout.width().ceil()) + pad * 4.0,
            f64::from(layout.height().ceil()) + pad * 2.0,
        )
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let border = c.accent.mix(c.text, self.hover.value(cx.now) * 0.5);
        let fill = c.surface.mix(c.surface_pressed, self.press.value(cx.now));
        let r = rect.height() / 2.0;
        painter.fill(rect, r, border);
        painter.fill(rect.inset(-1.5), r - 1.5, fill);
        let layout = self.ensure(cx);
        let x = rect.x0 + (rect.width() - f64::from(layout.width())) / 2.0;
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, x, y);
    }
    fn input(&mut self, cx: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("chip", "hover", &self.id);
        let press = cx.motion("chip", "press", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.pressed_at = None;
                self.hover.go(0.0, &hover, cx.now);
                self.press.go(0.0, &press, cx.now);
            }
            Input::Press(p) => {
                self.pressed_at = Some(p);
                self.press.go(1.0, &press, cx.now);
            }
            Input::Move(p) => {
                if let Some(from) = self.pressed_at
                    && from.distance(p) >= THRESHOLD
                {
                    self.pressed_at = None;
                    self.press.go(0.0, &press, cx.now);
                    cx.start_drag(Drag::text(&self.text));
                }
            }
            Input::Release(_) => {
                self.pressed_at = None;
                self.press.go(0.0, &press, cx.now);
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now) | self.press.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Label);
        node.set_value(self.text.clone());
        node.set_description("можно перетащить или скопировать: Ctrl+C");
        node.set_bounds(crate::widget::bounds(rect));
        node
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.ctrl('c') {
            cx.copy(self.text.clone());
        }
        None
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

// ── Место, куда бросать ─────────────────────────────────────────────────

pub struct DropZone {
    id: String,
    placeholder: String,
    /// Что бросили последним.
    text: Option<String>,
    layout: Option<Layout<Rgba>>,
    width: f64,
    over: Tween,
}

impl DropZone {
    pub fn new(id: &str, placeholder: &str) -> Self {
        Self {
            id: id.into(),
            placeholder: placeholder.into(),
            text: None,
            layout: None,
            width: 200.0,
            over: Tween::new(0.0),
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let (text, color) = match &self.text {
            Some(text) => (shorten(text, 28), cx.theme.colors.text),
            None => (self.placeholder.clone(), cx.theme.colors.text_muted),
        };
        self.layout.get_or_insert_with(|| cx.text(&text, color))
    }
}

/// Длинный текст — первые `max` знаков первой строки и «…».
fn shorten(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max || text.lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

impl Widget for DropZone {
    fn kind(&self) -> &'static str {
        "drop"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let height = f64::from(self.ensure(cx).height().ceil());
        (self.width, height + pad * 2.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let over = self.over.value(cx.now);
        let radius = cx.theme.shape.radius;
        painter.fill(rect, radius, c.surface_hover.mix(c.accent, over));
        painter.fill(
            rect.inset(-1.5),
            radius - 1.5,
            c.surface.mix(c.surface_hover, over),
        );
        let pad = cx.theme.shape.padding;
        let layout = self.ensure(cx);
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, rect.x0 + pad * 2.0, y);
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.over.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Group);
        node.set_label(self.placeholder.clone());
        if let Some(text) = &self.text {
            node.set_value(text.clone());
        }
        node.set_description("сюда можно бросить или вставить: Ctrl+V");
        node.set_bounds(crate::widget::bounds(rect));
        node
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.ctrl('v') {
            cx.paste();
        }
        None
    }
    fn paste(&mut self, cx: &mut Cx, text: &str) -> Option<Response> {
        self.drop_data(cx, TEXT_MIMES[0], text.as_bytes())
    }
    fn accepts(&self, mimes: &[String]) -> Option<String> {
        TEXT_MIMES
            .iter()
            .chain([&URI_LIST])
            .find(|want| mimes.iter().any(|m| m == *want))
            .map(|m| m.to_string())
    }
    fn drag_over(&mut self, cx: &mut Cx, over: bool) {
        let motion = cx.motion("drop", "hover", &self.id);
        self.over.go(if over { 1.0 } else { 0.0 }, &motion, cx.now);
    }
    fn drop_data(&mut self, _: &mut Cx, _: &str, data: &[u8]) -> Option<Response> {
        let text = String::from_utf8_lossy(data).trim_end().to_string();
        self.text = Some(text.clone());
        self.layout = None;
        Some(Response::Dropped(text))
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{theme::Theme, widget::Ui};

    const MS: Duration = Duration::from_millis(1);

    fn ui() -> Ui {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Chip::new("chip", "привет"))
            .push(DropZone::new("drop", "сюда"));
        ui.resize(500.0, 40.0);
        ui
    }

    fn center(ui: &mut Ui, i: usize) -> Point {
        // Раскладка считается при первом же вводе; середины — по ширинам.
        ui.pointer(Input::Move(Point::new(-10.0, -10.0)), Duration::ZERO);
        ui.access_tree(Duration::ZERO).nodes[i]
            .1
            .bounds()
            .map(|b| Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
            .unwrap()
    }

    #[test]
    fn chip_starts_drag_only_after_a_real_move() {
        let mut ui = ui();
        let p = center(&mut ui, 0);
        ui.pointer(Input::Enter(p), Duration::ZERO);
        ui.pointer(Input::Press(p), MS);
        ui.pointer(Input::Move(p + (1.0, 1.0)), 2 * MS);
        assert_eq!(ui.take_drag(), None, "дрожь руки — не перетаскивание");
        ui.pointer(Input::Move(p + (6.0, 0.0)), 3 * MS);
        assert_eq!(ui.take_drag(), Some(Drag::text("привет")));
        // Мышь забрал композитор: окно получает Leave, нажатие кончилось.
        ui.pointer(Input::Leave, 4 * MS);
        let drop = center(&mut ui, 1);
        assert!(ui.pointer(Input::Release(drop), 5 * MS).is_empty());
        assert_eq!(ui.take_drag(), None);
    }

    #[test]
    fn drop_zone_takes_text_and_files_but_not_images() {
        let mut ui = ui();
        let p = center(&mut ui, 1);
        let chip = center(&mut ui, 0);
        let png = vec!["image/png".to_string()];
        assert_eq!(ui.drag_motion(p, &png, Duration::ZERO), None);
        let mimes = Drag::text("x").mimes;
        assert_eq!(ui.drag_motion(chip, &mimes, MS), None, "фишка не принимает");
        assert_eq!(
            ui.drag_motion(p, &mimes, 2 * MS).as_deref(),
            Some("text/plain;charset=utf-8")
        );
        assert!(ui.animating(3 * MS), "зона подсвечивается");
        let files = vec![URI_LIST.to_string()];
        assert_eq!(ui.drag_motion(p, &files, 4 * MS).as_deref(), Some(URI_LIST));

        let target = ui.drop_target(5 * MS).unwrap();
        // Пока данные идут, перетаскивание уже ушло с окна — они всё равно
        // достаются тому, на кого бросили.
        ui.drag_leave(6 * MS);
        let out = ui.drop_data(target, URI_LIST, b"file:///tmp/a\r\n", 7 * MS);
        assert_eq!(
            out,
            Some(("drop".into(), Response::Dropped("file:///tmp/a".into())))
        );
    }

    #[test]
    fn keyboard_copies_from_the_chip_and_pastes_into_the_zone() {
        let mut ui = ui();
        ui.keyboard_focus(true, Duration::ZERO);
        let ctrl = |c: &str| Key::text(c).with(crate::widget::Mods::CTRL);
        ui.key(&crate::widget::Key::new(crate::widget::KeyName::Tab), MS);
        ui.key(&ctrl("c"), MS);
        assert_eq!(ui.take_copy().as_deref(), Some("привет"));
        ui.key(&crate::widget::Key::new(crate::widget::KeyName::Tab), MS);
        ui.key(&ctrl("v"), MS);
        let target = ui.take_paste().expect("место попросило вставку");
        assert_eq!(
            ui.paste(target, "привет\n", 2 * MS),
            Some(("drop".into(), Response::Dropped("привет".into())))
        );
    }

    #[test]
    fn drag_offers_its_data_only_in_its_types() {
        let drag = Drag::text("привет");
        assert_eq!(drag.data_as("text/plain"), Some("привет".as_bytes()));
        assert_eq!(drag.data_as("image/png"), None);
    }

    #[test]
    fn long_drops_are_shortened() {
        assert_eq!(shorten("коротко", 28), "коротко");
        assert_eq!(shorten("раз\nдва", 28), "раз…");
        assert_eq!(shorten(&"я".repeat(30), 28), format!("{}…", "я".repeat(28)));
    }
}
