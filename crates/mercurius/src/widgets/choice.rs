//! Выбор одного из нескольких: сегменты в ряд, выбранный подсвечен, и
//! подсветка переезжает к новому (анимация `choice.move`). Стрелки выбирают
//! соседний; диктор видит каждый пункт.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role, Toggled};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::Painter,
    text::TextStyle,
    theme::{Look, Rgba},
    widget::{Cx, Input, Key, KeyName, Response, Widget, bounds},
    widgets::select::glide,
};

pub struct Choice {
    id: String,
    label: String,
    options: Vec<String>,
    /// Подписи: обычная и на подсветке.
    layouts: Vec<Option<(Layout<Rgba>, Layout<Rgba>)>>,
    widths: Vec<f64>,
    selected: usize,
    /// Где подсветка: номер пункта, дробный, пока едет.
    shown: Tween,
    /// Откуда она едет, тоже номером.
    came: f64,
    hover: Option<usize>,
    hover_shown: Tween,
    pressed: Option<usize>,
    /// Тихий вид: подписи-метки (моно, прописные), рамка `line` вместо
    /// подложки, выбранный — заливка `selection`.
    quiet: bool,
}

impl Choice {
    pub fn new(id: &str, label: &str, options: &[&str], selected: usize) -> Self {
        let selected = selected.min(options.len().saturating_sub(1));
        Self {
            id: id.into(),
            label: label.into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            layouts: options.iter().map(|_| None).collect(),
            widths: Vec::new(),
            selected,
            shown: Tween::new(selected as f64),
            came: selected as f64,
            hover: None,
            hover_shown: Tween::new(0.0),
            pressed: None,
            quiet: false,
        }
    }

    /// Тихий вид: подписи-метки, рамка, выбранный залит `selection`.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Выбрать из программы (без ответа `Selected`).
    pub fn set_selected(&mut self, i: usize) {
        if i < self.options.len() {
            self.selected = i;
            self.shown = Tween::new(i as f64);
            self.came = i as f64;
        }
    }

    fn select(&mut self, cx: &Cx, i: usize) -> Option<Response> {
        if i >= self.options.len() || i == self.selected {
            return None;
        }
        self.selected = i;
        let motion = cx.motion("choice", "move", &self.id);
        self.came = self.shown.value(cx.now);
        self.shown.go(i as f64, &motion, cx.now);
        Some(Response::Selected(i))
    }

    fn ensure(&mut self, cx: &mut Cx) {
        let quiet = self.quiet;
        let c = &cx.theme.colors;
        let (text, on) = if quiet {
            (c.text_muted, c.text_strong)
        } else {
            (c.text, c.accent_text)
        };
        for (option, layout) in self.options.iter().zip(&mut self.layouts) {
            if layout.is_none() {
                *layout = Some(if quiet {
                    (
                        cx.styled(option, TextStyle::LABEL, text),
                        cx.styled(option, TextStyle::LABEL, on),
                    )
                } else {
                    (cx.text(option, text), cx.text(option, on))
                });
            }
        }
    }

    fn segments(&self, rect: Rect) -> Vec<Rect> {
        let mut x = rect.x0;
        self.widths
            .iter()
            .map(|w| {
                let r = Rect::new(x, rect.y0, x + w, rect.y1);
                x += w;
                r
            })
            .collect()
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        self.segments(rect).iter().position(|r| r.contains(p))
    }
}

impl Widget for Choice {
    fn kind(&self) -> &'static str {
        "choice"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts.iter_mut().for_each(|layout| *layout = None);
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.ensure(cx);
        let pad = cx.theme.shape.padding;
        let mut height: f64 = 0.0;
        self.widths = self
            .layouts
            .iter()
            .flatten()
            .map(|(l, _)| {
                height = height.max(f64::from(l.height().ceil()));
                f64::from(l.width().ceil()) + pad * 4.0
            })
            .collect();
        (self.widths.iter().sum(), height + pad * 2.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.ensure(cx);
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        if self.quiet {
            painter.stroke(rect.inset(-0.5), radius, 1.0, c.line);
        } else {
            painter.fill(rect, radius, c.surface);
        }
        let segments = self.segments(rect);
        if segments.is_empty() {
            return;
        }
        if let Some(h) = self.hover.filter(|&h| h != self.selected) {
            let shown = self.hover_shown.value(cx.now);
            painter.fill(
                segments[h].inset(-2.0),
                radius - 2.0,
                c.surface_hover.fade(shown),
            );
        }
        // Подсветка между двумя пунктами, пока едет.
        let at = self
            .shown
            .value(cx.now)
            .clamp(0.0, (segments.len() - 1) as f64);
        let to = self.selected as f64;
        // Между пунктами — тоже место: перехватили на полпути.
        let place = |at: f64| {
            let (a, b) = (at.floor() as usize, at.ceil() as usize);
            let (ra, rb, t) = (segments[a], segments[b], at - at.floor());
            Rect::new(
                ra.x0 + (rb.x0 - ra.x0) * t,
                ra.y0,
                ra.x1 + (rb.x1 - ra.x1) * t,
                ra.y1,
            )
        };
        let pill = if at == to {
            place(to)
        } else if cx.theme.appear.look("widgets") == Look::Mercury {
            let came = self.came.clamp(0.0, (segments.len() - 1) as f64);
            let t = (at - came) / (to - came);
            glide(cx.theme, place(came), place(to), t.clamp(0.0, 1.0))
        } else {
            place(at)
        };
        let pill_color = if self.quiet { c.selection } else { c.accent };
        painter.fill(pill.inset(-2.0), radius - 2.0, pill_color);
        for (i, (segment, layout)) in segments.iter().zip(&self.layouts).enumerate() {
            let Some((normal, on)) = layout else { continue };
            let layout = if (at - i as f64).abs() < 0.5 {
                on
            } else {
                normal
            };
            let x = segment.x0 + (segment.width() - f64::from(layout.width())) / 2.0;
            let y = segment.y0 + (segment.height() - f64::from(layout.height())) / 2.0;
            painter.text(layout, x, y);
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("choice", "hover", &self.id);
        match input {
            Input::Enter(p) | Input::Move(p) => {
                let at = self.at(rect, p);
                if at != self.hover {
                    self.hover = at;
                    self.hover_shown = Tween::new(0.0);
                    self.hover_shown.go(1.0, &hover, cx.now);
                }
            }
            Input::Leave => {
                self.pressed = None;
                self.hover_shown.go(0.0, &hover, cx.now);
            }
            Input::Press(p) => self.pressed = self.at(rect, p),
            Input::Release(p) => {
                let pressed = self.pressed.take();
                if pressed.is_some() && pressed == self.at(rect, p) {
                    return self.select(cx, pressed?);
                }
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.shown.moving(now) | self.hover_shown.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::RadioGroup);
        node.set_label(self.label.clone());
        node.set_bounds(bounds(rect));
        node
    }
    fn access_children(&self, rect: Rect) -> Vec<Node> {
        self.options
            .iter()
            .zip(self.segments(rect))
            .enumerate()
            .map(|(i, (option, segment))| {
                let mut node = Node::new(Role::RadioButton);
                node.set_label(option.clone());
                node.set_toggled(if i == self.selected {
                    Toggled::True
                } else {
                    Toggled::False
                });
                node.add_action(Action::Click);
                node.set_bounds(bounds(segment));
                node
            })
            .collect()
    }
    fn access_active(&self) -> Option<usize> {
        Some(self.selected)
    }
    fn child_action(
        &mut self,
        cx: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        (request.action == Action::Click)
            .then(|| self.select(cx, child))
            .flatten()
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        let last = self.options.len().checked_sub(1)?;
        let to = match key.name {
            KeyName::Left | KeyName::Up => self.selected.checked_sub(1)?,
            KeyName::Right | KeyName::Down => (self.selected + 1).min(last),
            KeyName::Home => 0,
            KeyName::End => last,
            _ => return None,
        };
        self.select(cx, to)
    }
    fn takes_key(&self, key: &Key) -> bool {
        matches!(key.name, KeyName::Home | KeyName::End)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{theme::Theme, ui::Ui};
    use accesskit::{ActionRequest, TreeId};

    const T: Duration = Duration::ZERO;

    fn ui() -> Ui {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Choice::new(
            "layout",
            "Макет",
            &["scrolling", "tiling", "floating"],
            0,
        ));
        ui.resize(500.0, 40.0);
        ui
    }

    #[test]
    fn click_keys_and_screen_reader_choose() {
        let mut ui = ui();
        ui.keyboard_focus(true, T);
        let tree = ui.access_tree(T);
        // Окно, группа выбора и три пункта.
        assert_eq!(tree.nodes.len(), 5);
        let third = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("floating"));
        let (_, node) = third.unwrap();
        let b = node.bounds().unwrap();
        let p = Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
        ui.pointer(Input::Enter(p), T);
        ui.pointer(Input::Press(p), T);
        let out = ui.pointer(Input::Release(p), T);
        assert_eq!(out, vec![("layout".into(), Response::Selected(2))]);
        assert!(ui.animating(Duration::from_millis(1)), "подсветка едет");

        let out = ui.key(&Key::new(KeyName::Left), T);
        assert_eq!(out, vec![("layout".into(), Response::Selected(1))]);
        assert!(ui.key(&Key::new(KeyName::End), T).len() == 1);
        assert!(
            ui.key(&Key::new(KeyName::Right), T).is_empty(),
            "дальше некуда"
        );

        let request = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("scrolling"))
                .unwrap()
                .0,
            data: None,
        };
        let out = ui.access_action(&request, T);
        assert_eq!(out, Some(("layout".into(), Response::Selected(0))));
    }
}
