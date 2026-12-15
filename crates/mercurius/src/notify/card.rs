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
}

const PAD: f64 = 16.0;
const ICON: f64 = 16.0;
/// Текст длиннее — обрезан: карточка не на весь экран.
const BODY_LIMIT: usize = 360;

struct Laid {
    app: Layout<Rgba>,
    time: Layout<Rgba>,
    summary: Layout<Rgba>,
    body: Option<Layout<Rgba>>,
    actions: Vec<Layout<Rgba>>,
    height: f64,
}

fn lay(fonts: &mut Fonts, theme: &Theme, note: &Note, width: f64) -> Laid {
    let c = &theme.colors;
    let f = &theme.font;
    let text_w = (width - 2.0 * PAD).max(40.0) as f32;
    let app = fonts.styled(&note.app, f, TextStyle::LABEL, c.text_faint, None);
    let time = fonts.styled(&note.time, f, TextStyle::TAG, c.text_faint, None);
    let summary = fonts.styled(
        &note.summary,
        f,
        TextStyle::BODY.scale(1.05).weight(500.0),
        c.text,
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
            TextStyle::BODY.scale(0.92),
            c.text_muted,
            Some(text_w),
        )
    });
    let actions: Vec<_> = note
        .actions
        .iter()
        .map(|(_, label)| fonts.styled(label, f, TextStyle::LABEL, c.text, None))
        .collect();
    let top = f64::from(app.height()).max(ICON);
    let mut height = PAD + top + 10.0 + f64::from(summary.height());
    if let Some(b) = &body {
        height += 4.0 + f64::from(b.height());
    }
    if let Some(a) = actions.first() {
        height += 14.0 + f64::from(a.height()) + 6.0;
    }
    height += PAD;
    Laid {
        app,
        time,
        summary,
        body,
        actions,
        height: height.ceil(),
    }
}

/// Высота карточки этой ширины: открыть поверхность ровно по ней.
pub fn height(fonts: &mut Fonts, theme: &Theme, note: &Note, width: f64) -> f64 {
    lay(fonts, theme, note, width).height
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
        let hover = self.hover.value(cx.now);
        if hover > 0.0 {
            painter.fill(rect, 0.0, c.surface.fade(hover));
        }
        if self.note.critical {
            painter.fill(
                Rect::new(rect.x0, rect.y0, rect.x0 + 2.0, rect.y1),
                0.0,
                c.signal,
            );
        }
        let icon = (!self.note.icon.is_empty())
            .then(|| cx.icons.app(&self.note.icon))
            .flatten();
        let Some((_, l)) = &self.laid else { return };
        let mut x = rect.x0 + PAD;
        let mut y = rect.y0 + PAD;
        let top = f64::from(l.app.height()).max(ICON);
        if let Some(icon) = icon {
            let r = Rect::new(x, y + (top - ICON) / 2.0, x + ICON, y + (top + ICON) / 2.0);
            icon.paint(painter, r, false, 0.9);
            x += ICON + 8.0;
        }
        painter.text(&l.app, x, y + (top - f64::from(l.app.height())) / 2.0);
        let tw = f64::from(l.time.width());
        painter.text(
            &l.time,
            rect.x1 - PAD - tw,
            y + (top - f64::from(l.time.height())) / 2.0,
        );
        y += top + 10.0;
        let x = rect.x0 + PAD;
        painter.text(&l.summary, x, y);
        y += f64::from(l.summary.height());
        if let Some(b) = &l.body {
            y += 4.0;
            painter.text(b, x, y);
            y += f64::from(b.height());
        }
        self.action_rects.clear();
        if !l.actions.is_empty() {
            y += 14.0;
            let mut ax = x;
            for (i, a) in l.actions.iter().enumerate() {
                let (w, h) = (f64::from(a.width()), f64::from(a.height()));
                let r = Rect::new(ax - 6.0, y - 4.0, ax + w + 6.0, y + h + 6.0);
                if self.over_action == Some(i) {
                    painter.fill(r, cx.theme.shape.radius, c.surface_hover);
                }
                painter.text(a, ax, y);
                painter.fill(Rect::new(ax, y + h + 2.0, ax + w, y + h + 3.0), 0.0, c.line);
                self.action_rects.push(r);
                ax += w + 24.0;
            }
        }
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
