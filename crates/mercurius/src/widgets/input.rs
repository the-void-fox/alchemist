//! Поле ввода в одну строку. Само редактирование — `parley::PlainEditor`:
//! курсор, выделение, слова, ввод через IME. Здесь — вид, прокрутка
//! длинного текста, мышь, клавиши и буфер обмена.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionData, ActionRequest, Node, Role};
use parley::{FontFamily, Layout, PlainEditor, PlainEditorDriver, StyleProperty};
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Key, KeyName, Response, Widget},
};

pub struct TextInput {
    id: String,
    placeholder: String,
    editor: PlainEditor<Rgba>,
    /// Шрифт и цвет из темы уже даны редактору.
    styled: bool,
    placeholder_layout: Option<Layout<Rgba>>,
    /// Высота строки: по ней поле и середина текста.
    line: f64,
    focused: bool,
    /// Мышь нажата в поле и тянет выделение.
    selecting: bool,
    width: f64,
    grow: bool,
    /// Насколько текст уехал влево, чтобы курсор был виден.
    scroll: f64,
    hover: Tween,
    focus: Tween,
    /// Без подложки и рамки: поле — просто строка текста (лаунчер).
    plain: bool,
    /// Текст и курсор — цветом `text-strong` (главная строка лаунчера).
    strong: bool,
    text_style: TextStyle,
    /// Текст задали из программы: курсор — в конец, когда дойдут руки.
    to_end: bool,
}

impl TextInput {
    pub fn new(id: &str, placeholder: &str) -> Self {
        Self {
            id: id.into(),
            placeholder: placeholder.into(),
            editor: PlainEditor::new(14.0),
            styled: false,
            placeholder_layout: None,
            line: 0.0,
            focused: false,
            selecting: false,
            width: 220.0,
            grow: false,
            scroll: 0.0,
            hover: Tween::new(0.0),
            focus: Tween::new(0.0),
            plain: false,
            strong: false,
            text_style: TextStyle::BODY,
            to_end: false,
        }
    }

    /// Без подложки и рамки.
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// Текст ярче обычного: `text-strong`.
    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }

    /// Шрифт поля: крупнее, моноширинный (см. `TextStyle`).
    pub fn style(mut self, style: TextStyle) -> Self {
        self.text_style = style;
        self
    }

    /// Растягиваться в ширину, если есть место.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    pub fn text(&self) -> String {
        self.editor.text().to_string()
    }

    /// Новый текст; курсор — в конец.
    pub fn set_text(&mut self, text: &str) {
        self.editor.set_text(text);
        self.scroll = 0.0;
        self.to_end = true;
    }

    fn apply_style(&mut self, cx: &mut Cx) {
        if self.styled {
            return;
        }
        self.styled = true;
        let font = &cx.theme.font;
        let style = self.text_style;
        self.editor.set_scale(1.0);
        let styles = self.editor.edit_styles();
        styles.insert(StyleProperty::FontFamily(FontFamily::Source(
            style.family(font).to_owned().into(),
        )));
        styles.insert(StyleProperty::FontSize(font.size * style.scale));
        styles.insert(StyleProperty::FontWeight(parley::FontWeight::new(
            style.weight,
        )));
        styles.insert(StyleProperty::Brush(if self.strong {
            cx.theme.colors.text_strong
        } else {
            cx.theme.colors.text
        }));
        let muted = cx.theme.colors.text_faint;
        let layout = cx.styled(&self.placeholder, style, muted);
        self.line = f64::from(layout.height().ceil());
        self.placeholder_layout = Some(layout);
    }

    fn driver<'a>(&'a mut self, cx: &'a mut Cx) -> PlainEditorDriver<'a, Rgba> {
        let (font_cx, layout_cx) = cx.fonts.contexts();
        self.editor.driver(font_cx, layout_cx)
    }

    /// Где в поле начинается текст: отступ слева, середина по высоте,
    /// минус прокрутка.
    fn origin(&self, rect: Rect, cx: &Cx) -> Point {
        let pad = if self.plain {
            0.0
        } else {
            cx.theme.shape.padding
        };
        Point::new(
            rect.x0 + pad * 2.0 - self.scroll,
            rect.y0 + (rect.height() - self.line) / 2.0,
        )
    }

    fn inner(&self, rect: Rect, cx: &Cx) -> Rect {
        let pad = if self.plain {
            0.0
        } else {
            cx.theme.shape.padding
        };
        Rect::new(rect.x0 + pad * 2.0, rect.y0, rect.x1 - pad * 2.0, rect.y1)
    }

    /// Текст поменялся — сообщить, если и правда другой.
    fn edited(&self, before: &str) -> Option<Response> {
        let now = self.text();
        (now != before).then_some(Response::Edited(now))
    }
}

impl Widget for TextInput {
    fn kind(&self) -> &'static str {
        "input"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn grow(&self) -> Grow {
        if self.grow { Grow::X } else { Grow::NONE }
    }
    fn theme_changed(&mut self) {
        // Шрифт и цвета — заново, при следующей раскладке.
        self.styled = false;
        self.placeholder_layout = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.apply_style(cx);
        (self.width, self.line + cx.theme.shape.padding * 2.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.apply_style(cx);
        if std::mem::take(&mut self.to_end) {
            self.driver(cx).move_to_text_end();
        }
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let focus = self.focus.value(cx.now);
        let hover = self.hover.value(cx.now);
        if !self.plain {
            painter.fill(rect, radius, c.surface.mix(c.surface_hover, hover * 0.5));
            painter.stroke(rect.inset(-0.5), radius, 1.0, c.line.mix(c.accent, focus));
        }

        // Курсор должен быть виден: длинный текст уезжает влево.
        let inner = self.inner(rect, cx);
        let (font_cx, layout_cx) = cx.fonts.contexts();
        let text_width = f64::from(self.editor.layout(font_cx, layout_cx).width());
        if let Some(caret) = self.editor.cursor_geometry(1.5) {
            if caret.x1 - self.scroll > inner.width() {
                self.scroll = caret.x1 - inner.width();
            }
            if caret.x0 - self.scroll < 0.0 {
                self.scroll = caret.x0;
            }
        }
        self.scroll = self
            .scroll
            .min((text_width - inner.width()).max(0.0))
            .max(0.0);

        let origin = self.origin(rect, cx);
        let selection = self.editor.selection_geometry();
        let caret = self
            .editor
            .cursor_geometry(1.5)
            .filter(|_| self.focused && selection.is_empty());
        let empty = self.editor.raw_text().is_empty();
        let layout = self.editor.try_layout();
        let placeholder = self.placeholder_layout.as_ref();
        let selected = c.selection;
        painter.clipped(inner.inflate(1.0, 0.0), |p| {
            for (bb, _) in &selection {
                let r = Rect::new(bb.x0, bb.y0, bb.x1, bb.y1) + origin.to_vec2();
                p.fill(r, 0.0, selected);
            }
            match (empty, layout, placeholder) {
                (true, _, Some(placeholder)) => p.text(placeholder, origin.x, origin.y),
                (false, Some(layout), _) => p.text(layout, origin.x, origin.y),
                _ => {}
            }
            if let Some(bb) = caret {
                let r = Rect::new(bb.x0, bb.y0, bb.x1, bb.y1) + origin.to_vec2();
                p.fill(r, 0.0, if self.strong { c.text_strong } else { c.text });
            }
        });
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("input", "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.selecting = false;
                self.hover.go(0.0, &hover, cx.now);
            }
            Input::Press(p) => {
                self.selecting = true;
                let at = p - self.origin(rect, cx).to_vec2();
                self.driver(cx).move_to_point(at.x as f32, at.y as f32);
            }
            Input::Move(p) if self.selecting => {
                let at = p - self.origin(rect, cx).to_vec2();
                self.driver(cx)
                    .extend_selection_to_point(at.x as f32, at.y as f32);
            }
            Input::Release(_) => self.selecting = false,
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now) | self.focus.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::TextInput);
        node.set_label(self.placeholder.clone());
        node.set_value(self.text());
        node.add_action(Action::SetValue);
        node.set_bounds(crate::widget::bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        match (&request.action, &request.data) {
            (Action::SetValue, Some(ActionData::Value(value))) => {
                let before = self.text();
                self.set_text(value);
                self.edited(&before)
            }
            _ => None,
        }
    }
    fn focus_ring(&self) -> bool {
        !self.plain
    }
    fn focusable(&self) -> bool {
        true
    }
    fn focus(&mut self, cx: &mut Cx, focused: bool) {
        self.focused = focused;
        let motion = cx.motion("input", "focus", &self.id);
        self.focus
            .go(if focused { 1.0 } else { 0.0 }, &motion, cx.now);
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        let before = self.text();
        if std::mem::take(&mut self.to_end) {
            self.driver(cx).move_to_text_end();
        }
        // Буфер обмена — до того, как занять шрифты редактором.
        if key.ctrl('c') || key.ctrl('x') {
            if let Some(selected) = self.editor.selected_text() {
                cx.copy(selected.to_string());
            }
            if key.ctrl('c') {
                return None;
            }
        }
        if key.ctrl('v') {
            cx.paste();
            return None;
        }
        let (shift, word) = (key.mods.shift, key.mods.ctrl);
        let mut d = self.driver(cx);
        match key.name {
            KeyName::Left => match (shift, word) {
                (false, false) => d.move_left(),
                (true, false) => d.select_left(),
                (false, true) => d.move_word_left(),
                (true, true) => d.select_word_left(),
            },
            KeyName::Right => match (shift, word) {
                (false, false) => d.move_right(),
                (true, false) => d.select_right(),
                (false, true) => d.move_word_right(),
                (true, true) => d.select_word_right(),
            },
            KeyName::Home if shift => d.select_to_line_start(),
            KeyName::Home => d.move_to_line_start(),
            KeyName::End if shift => d.select_to_line_end(),
            KeyName::End => d.move_to_line_end(),
            KeyName::Backspace if word => d.backdelete_word(),
            KeyName::Backspace => d.backdelete(),
            KeyName::Delete if word => d.delete_word(),
            KeyName::Delete => d.delete(),
            KeyName::Enter => return Some(Response::Submitted(before)),
            _ if key.ctrl('a') => d.select_all(),
            _ if key.ctrl('x') => d.delete_selection(),
            _ => d.insert_or_replace_selection(key.typed()?),
        }
        self.edited(&before)
    }
    fn paste(&mut self, cx: &mut Cx, text: &str) -> Option<Response> {
        let before = self.text();
        // Строка одна: переводы строк — пробелами.
        let line = text
            .trim_end_matches(['\r', '\n'])
            .replace(['\r', '\n'], " ");
        self.driver(cx).insert_or_replace_selection(&line);
        self.edited(&before)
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
    use crate::{theme::Theme, ui::Ui, widget::Mods};

    const T: Duration = Duration::ZERO;

    fn ui() -> Ui {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(TextInput::new("name", "имя"));
        ui.resize(400.0, 40.0);
        ui.keyboard_focus(true, T);
        ui.key(&Key::new(KeyName::Tab), T);
        ui
    }

    fn typed(ui: &mut Ui, text: &str) -> Vec<(String, Response)> {
        text.chars()
            .flat_map(|c| ui.key(&Key::text(&c.to_string()), T))
            .collect()
    }

    fn value(ui: &mut Ui) -> String {
        ui.get_mut::<TextInput>("name").unwrap().text()
    }

    #[test]
    fn typing_editing_and_submit() {
        let mut ui = ui();
        let out = typed(&mut ui, "привет мир");
        assert_eq!(
            out.last(),
            Some(&("name".into(), Response::Edited("привет мир".into())))
        );
        // Ctrl+Backspace — слово целиком.
        ui.key(&Key::new(KeyName::Backspace).with(Mods::CTRL), T);
        assert_eq!(value(&mut ui), "привет ");
        ui.key(&Key::new(KeyName::Home), T);
        typed(&mut ui, ">");
        assert_eq!(value(&mut ui), ">привет ");
        let out = ui.key(&Key::new(KeyName::Enter), T);
        assert_eq!(
            out,
            vec![("name".into(), Response::Submitted(">привет ".into()))]
        );
        // Ctrl+буква не печатается.
        assert!(ui.key(&Key::text("b").with(Mods::CTRL), T).is_empty());
        assert_eq!(value(&mut ui), ">привет ");
    }

    #[test]
    fn select_cut_and_paste() {
        let mut ui = ui();
        typed(&mut ui, "раз два");
        ui.key(&Key::text("a").with(Mods::CTRL), T);
        ui.key(&Key::text("x").with(Mods::CTRL), T);
        assert_eq!(ui.take_copy().as_deref(), Some("раз два"));
        assert_eq!(value(&mut ui), "");

        ui.key(&Key::text("v").with(Mods::CTRL), T);
        let target = ui.take_paste().expect("поле попросило вставку");
        let out = ui.paste(target, "три\nчетыре\n", T);
        assert_eq!(
            out,
            Some(("name".into(), Response::Edited("три четыре".into())))
        );
        // Shift+стрелка выделяет, ввод заменяет выделенное.
        for _ in 0..6 {
            ui.key(&Key::new(KeyName::Left).with(Mods::SHIFT), T);
        }
        typed(&mut ui, "5");
        assert_eq!(value(&mut ui), "три 5");
    }
}
