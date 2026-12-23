//! Карточка уведомления: сверху программа и время мелкими прописными,
//! заголовок, текст (переносится, длинный обрезан), внизу — действия.
//! Критическое — с чертой единственного цвета темы слева. Щелчок —
//! действие по умолчанию и закрыть, щелчок по действию — оно.

use std::{any::Any, time::Duration};

use accesskit::{Action, Node, Role};
use mercurius::{
    paint::Painter,
    text::{Fonts, TextStyle},
    theme::{Rgba, Theme},
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Уведомление, как его прислали (уже без разметки).
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    /// Имя значка или путь к картинке; пусто — без значка.
    pub icon: String,
    pub summary: String,
    pub body: String,
    /// Действия, кроме «default»: ключ и подпись.
    pub actions: Vec<(String, String)>,
    /// Есть действие по умолчанию (щелчок по карточке).
    pub default_action: bool,
    pub critical: bool,
    /// Сколько показывать; `None` — пока не закроют.
    pub timeout: Option<Duration>,
    /// Во сколько пришло: «03:41».
    pub time: String,
    /// Подсказка `transient`: в историю не попадает.
    pub transient: bool,
    /// Кто прислал (имя на шине).
    pub sender: Option<String>,
}

/// Отступ по бокам и сверху: 20 и 18 по макету плюс рамка в точку.
const SIDE: f64 = 21.0;
pub(super) const TOP: f64 = 19.0;
const ICON: f64 = 16.0;
/// Между шапкой, заголовком, текстом и действиями.
const GAP: f64 = 10.0;
/// Отступ внутри кнопки действия, по бокам и по высоте, и между кнопками.
const BTN_X: f64 = 12.0;
const BTN_Y: f64 = 7.0;
const BTN_GAP: f64 = 8.0;
/// Текст длиннее — обрезан: карточка не на весь экран.
const BODY_LIMIT: usize = 360;

/// Метка из макета: моноширинный, прописными, разрядка 0,22.
fn label() -> TextStyle {
    TextStyle {
        spacing: 0.22,
        ..TextStyle::LABEL
    }
}

pub(super) struct Laid {
    sign: Layout<Rgba>,
    app: Layout<Rgba>,
    time: Layout<Rgba>,
    summary: Layout<Rgba>,
    body: Option<Layout<Rgba>>,
    actions: Vec<Layout<Rgba>>,
    pub(super) height: f64,
}

impl Laid {
    /// Высота шапки: что выше — знак или имя.
    pub(super) fn head(&self) -> f64 {
        f64::from(self.app.height())
            .max(f64::from(self.sign.height()))
            .max(ICON)
    }

    /// Размер кнопки действия: подпись и отступы, рамка в точку снаружи.
    fn button(label: &Layout<Rgba>) -> (f64, f64) {
        (
            f64::from(label.width()) + 2.0 * BTN_X + 2.0,
            f64::from(label.height()) + 2.0 * BTN_Y + 2.0,
        )
    }
}

pub(super) fn lay(fonts: &mut Fonts, theme: &Theme, note: &Note, width: f64) -> Laid {
    let c = &theme.colors;
    let f = &theme.font;
    let text_w = (width - 2.0 * SIDE).max(40.0) as f32;
    let sign = fonts.styled("☿", f, TextStyle::SYMBOL.scale(1.077), c.text_muted, None);
    let app = fonts.styled(&note.app, f, label(), c.text_faint, None);
    let time = fonts.styled(
        &note.time,
        f,
        TextStyle {
            spacing: 0.11,
            ..TextStyle::TAG
        },
        c.text_faint,
        None,
    );
    let summary = fonts.styled(
        &note.summary,
        f,
        TextStyle::BODY.scale(1.23).weight(500.0),
        c.text_strong,
        Some(text_w),
    );
    let body = (!note.body.is_empty()).then(|| {
        let mut text: String = note.body.chars().take(BODY_LIMIT).collect();
        if note.body.chars().count() > BODY_LIMIT {
            text.push('…');
        }
        fonts.styled(
            &text,
            f,
            TextStyle::BODY.scale(1.077),
            c.text_muted,
            Some(text_w),
        )
    });
    let actions: Vec<_> = note
        .actions
        .iter()
        .enumerate()
        .map(|(i, (_, text))| {
            let ink = if i == 0 { c.text } else { c.text_muted };
            fonts.styled(text, f, label(), ink, None)
        })
        .collect();
    let mut laid = Laid {
        sign,
        app,
        time,
        summary,
        body,
        actions,
        height: 0.0,
    };
    let mut height = TOP + laid.head() + GAP + f64::from(laid.summary.height());
    if let Some(b) = &laid.body {
        height += GAP + f64::from(b.height());
    }
    if let Some(a) = laid.actions.first() {
        height += GAP + 6.0 + Laid::button(a).1;
    }
    height += TOP;
    laid.height = height.ceil();
    laid
}

/// Высота карточки этой ширины: открыть поверхность ровно по ней.
pub fn height(fonts: &mut Fonts, theme: &Theme, note: &Note, width: f64) -> f64 {
    lay(fonts, theme, note, width).height
}

/// Содержимое карточки внутри уже нарисованной плашки: знак или значок,
/// программа, время, заголовок, текст и действия. Возвращает места
/// действий — по ним ловят щелчок.
pub(super) fn paint_note(
    cx: &mut Cx,
    painter: &mut Painter,
    rect: Rect,
    l: &Laid,
    note: &Note,
    over_action: Option<usize>,
) -> Vec<Rect> {
    let c = cx.theme.colors.clone();
    let radius = cx.theme.shape.radius;
    let icon = (!note.icon.is_empty())
        .then(|| cx.icons.app(&note.icon))
        .flatten();
    let x = rect.x0 + SIDE;
    let mut y = rect.y0 + TOP;
    let head = l.head();
    let mut name_x = x;
    if let Some(icon) = icon {
        let r = Rect::new(
            x,
            y + (head - ICON) / 2.0,
            x + ICON,
            y + (head + ICON) / 2.0,
        );
        icon.paint(painter, r, false, 0.9);
        name_x += ICON + 10.0;
    } else {
        let (sw, sh) = (f64::from(l.sign.width()), f64::from(l.sign.height()));
        painter.text(&l.sign, x, y + (head - sh) / 2.0);
        name_x += sw + 10.0;
    }
    painter.text(&l.app, name_x, y + (head - f64::from(l.app.height())) / 2.0);
    let tw = f64::from(l.time.width());
    painter.text(
        &l.time,
        rect.x1 - SIDE - tw,
        y + (head - f64::from(l.time.height())) / 2.0,
    );
    y += head + GAP;
    painter.text(&l.summary, x, y);
    y += f64::from(l.summary.height());
    if let Some(b) = &l.body {
        y += GAP;
        painter.text(b, x, y);
        y += f64::from(b.height());
    }
    let mut action_rects = Vec::new();
    if !l.actions.is_empty() {
        y += GAP + 6.0;
        let mut ax = x;
        for (i, a) in l.actions.iter().enumerate() {
            let (w, h) = Laid::button(a);
            let r = Rect::new(ax, y, ax + w, y + h);
            if over_action == Some(i) {
                painter.fill(r, radius, c.surface_hover);
            }
            // Первое действие — в рамке, остальные — просто метками.
            if i == 0 {
                let edge = Rect::new(r.x0 + 0.5, r.y0 + 0.5, r.x1 - 0.5, r.y1 - 0.5);
                painter.stroke(edge, radius, 1.0, c.line);
            }
            painter.text(a, ax + 1.0 + BTN_X, y + 1.0 + BTN_Y);
            action_rects.push(r);
            ax += w + BTN_GAP;
        }
    }
    action_rects
}

pub struct Card {
    id: String,
    note: Note,
    laid: Option<(f64, Laid)>,
    hover: Tween,
    inside: bool,
    over_action: Option<usize>,
    pressed: Option<Option<usize>>,
    action_rects: Vec<Rect>,
}

impl Card {
    pub fn new(id: &str, note: Note) -> Self {
        Self {
            id: id.into(),
            note,
            laid: None,
            hover: Tween::new(0.0),
            inside: false,
            over_action: None,
            pressed: None,
            action_rects: Vec::new(),
        }
    }

    pub fn note(&self) -> &Note {
        &self.note
    }

    pub fn set_note(&mut self, note: Note) {
        if note != self.note {
            self.note = note;
            self.laid = None;
        }
    }

    /// Мышь над карточкой: пока так, она не исчезает.
    pub fn hovered(&self) -> bool {
        self.inside
    }

    fn action_at(&self, p: Point) -> Option<usize> {
        self.action_rects.iter().position(|r| r.contains(p))
    }
}

impl Widget for Card {
    fn kind(&self) -> &'static str {
        "notification"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.laid = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (200.0, 60.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        if self.laid.as_ref().is_none_or(|(w, _)| *w != rect.width()) {
            let laid = lay(cx.fonts, cx.theme, &self.note, rect.width());
            self.laid = Some((rect.width(), laid));
        }
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let hover = self.hover.value(cx.now);
        // Плашка и рамка рисуются здесь: критичное — рамкой цвета signal.
        painter.fill(rect, radius, c.card);
        if hover > 0.0 {
            painter.fill(rect, radius, c.surface.fade(hover));
        }
        let edge = if self.note.critical { c.signal } else { c.line };
        let frame = Rect::new(rect.x0 + 0.5, rect.y0 + 0.5, rect.x1 - 0.5, rect.y1 - 0.5);
        painter.stroke(frame, radius, 1.0, edge);
        let Some((_, l)) = &self.laid else { return };
        self.action_rects = paint_note(cx, painter, rect, l, &self.note, self.over_action);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let motion = cx.motion("notification", "hover", &self.id);
        match input {
            Input::Enter(p) | Input::Move(p) => {
                if !self.inside {
                    self.inside = true;
                    self.hover.go(1.0, &motion, cx.now);
                }
                self.over_action = self.action_at(p);
            }
            Input::Leave => {
                self.inside = false;
                self.over_action = None;
                self.pressed = None;
                self.hover.go(0.0, &motion, cx.now);
            }
            Input::Press(p) => self.pressed = Some(self.action_at(p)),
            Input::Release(p) => {
                let pressed = self.pressed.take()?;
                if !rect.contains(p) || pressed != self.action_at(p) {
                    return None;
                }
                return Some(match pressed {
                    Some(i) => Response::Selected(i),
                    None => Response::Clicked,
                });
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn plate(&self, rect: Rect) -> Option<Rect> {
        Some(rect)
    }
    fn supports(&self, rect: Rect) -> Vec<Rect> {
        vec![rect]
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Alert);
        node.set_label(format!("{}: {}", self.note.app, self.note.summary));
        if !self.note.body.is_empty() {
            node.set_description(self.note.body.clone());
        }
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &accesskit::ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Разметку (b, i, u, a, img) — прочь, сущности — в буквы: программы шлют
/// её, даже если сервер её не обещал.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut tag = false;
    for ch in text.chars() {
        match ch {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_stripped() {
        assert_eq!(plain("<b>Hi</b> &amp; <a href=\"x\">bye</a>"), "Hi & bye");
        assert_eq!(plain("2 &lt; 3"), "2 < 3");
        assert_eq!(plain("  plain  "), "plain");
    }

    #[test]
    fn taller_with_body_and_actions() {
        let theme = Theme::default();
        let mut fonts = Fonts::new();
        let mut note = Note {
            id: 1,
            app: "test".into(),
            icon: String::new(),
            summary: "Заголовок".into(),
            body: String::new(),
            actions: Vec::new(),
            default_action: false,
            critical: false,
            timeout: None,
            time: "03:41".into(),
            transient: false,
            sender: None,
        };
        let bare = height(&mut fonts, &theme, &note, 380.0);
        note.body = "Текст уведомления, длинный, чтобы перенестись на вторую строку и \
                     ещё дальше, а потом ещё немного."
            .into();
        let with_body = height(&mut fonts, &theme, &note, 380.0);
        note.actions = vec![("reply".into(), "Ответить".into())];
        let with_actions = height(&mut fonts, &theme, &note, 380.0);
        assert!(bare > 40.0 && with_body > bare && with_actions > with_body);
    }
}
