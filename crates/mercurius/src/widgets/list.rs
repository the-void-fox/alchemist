//! Список строк: выбрать — щелчком или стрелками, открыть — Enter или
//! двойным щелчком. Длинный прокручивается колесом и клавишами, прокрутка
//! едет анимацией `list.scroll`. Диктор видит каждую строку.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::Painter,
    theme::Rgba,
    widget::{Cx, Grow, Input, Key, KeyName, Response, Scroll, Wheel, Widget, bounds},
    widgets::icon::Source,
};

/// Сколько между щелчками, чтобы это был двойной.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Строка списка: текст, а справа — приглушённая подробность; слева —
/// значок.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub text: String,
    pub detail: Option<String>,
    pub icon: Option<String>,
}

impl ListItem {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            detail: None,
            icon: None,
        }
    }

    pub fn detail(mut self, detail: &str) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Значок из темы.
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = Some(name.into());
        self
    }
}

/// Свёрстанные текст строки и её подробность.
type RowText = (Layout<Rgba>, Option<Layout<Rgba>>);

pub struct List {
    id: String,
    label: String,
    items: Vec<ListItem>,
    layouts: Vec<Option<RowText>>,
    selected: Option<usize>,
    hover: Option<usize>,
    pressed: Option<usize>,
    last_click: Option<(usize, Duration)>,
    /// Насколько прокручено, в точках.
    scroll: Tween,
    /// Высота строки — считается при раскладке.
    row: f64,
    /// Сколько строк видно, если места не дали больше.
    rows: usize,
}

impl List {
    pub fn new(id: &str, label: &str, items: Vec<ListItem>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            layouts: items.iter().map(|_| None).collect(),
            items,
            selected: None,
            hover: None,
            pressed: None,
            last_click: None,
            scroll: Tween::new(0.0),
            row: 0.0,
            rows: 6,
        }
    }

    /// Сколько строк видно, если места не дали больше.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows.max(1);
        self
    }

    pub fn items(&self) -> &[ListItem] {
        &self.items
    }

    /// Новые строки: выбор остаётся, если такой номер ещё есть.
    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.layouts = items.iter().map(|_| None).collect();
        self.items = items;
        self.selected = self.selected.filter(|&i| i < self.items.len());
        self.hover = None;
        self.pressed = None;
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Выбрать из программы (без ответа `Selected`).
    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|&i| i < self.items.len());
    }

    fn ensure(&mut self, cx: &mut Cx) {
        let (text, muted) = (cx.theme.colors.text, cx.theme.colors.text_muted);
        for (item, layout) in self.items.iter().zip(&mut self.layouts) {
            if layout.is_none() {
                let detail = item.detail.as_deref().map(|d| cx.text(d, muted));
                *layout = Some((cx.text(&item.text, text), detail));
            }
        }
    }

    fn max_scroll(&self, rect: Rect) -> f64 {
        (self.items.len() as f64 * self.row - rect.height()).max(0.0)
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        if !rect.contains(p) || self.row <= 0.0 {
            return None;
        }
        let i = ((p.y - rect.y0 + self.scroll.target()) / self.row).floor();
        (i >= 0.0 && (i as usize) < self.items.len()).then_some(i as usize)
    }

    fn scroll_to(&mut self, cx: &Cx, rect: Rect, to: f64) {
        let to = to.clamp(0.0, self.max_scroll(rect));
        if to != self.scroll.target() {
            let motion = cx.motion("list", "scroll", &self.id);
            self.scroll.go(to, &motion, cx.now);
        }
    }

    /// Прокрутить так, чтобы строка `i` была видна целиком.
    fn reveal(&mut self, cx: &Cx, rect: Rect, i: usize) {
        let (top, bottom) = (i as f64 * self.row, (i + 1) as f64 * self.row);
        let at = self.scroll.target();
        if top < at {
            self.scroll_to(cx, rect, top);
        } else if bottom > at + rect.height() {
            self.scroll_to(cx, rect, bottom - rect.height());
        }
    }

    fn choose(&mut self, cx: &Cx, rect: Rect, i: usize) -> Option<Response> {
        self.reveal(cx, rect, i);
        if self.selected == Some(i) {
            return None;
        }
        self.selected = Some(i);
        Some(Response::Selected(i))
    }
}

impl Widget for List {
    fn kind(&self) -> &'static str {
        "list"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts.iter_mut().for_each(|layout| *layout = None);
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let line = f64::from(cx.text("Ag", Rgba::default()).height().ceil());
        self.row = line.max(cx.theme.icons.size) + pad * 2.0;
        let rows = self.items.len().clamp(1, self.rows);
        (240.0, self.row * rows as f64)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.ensure(cx);
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let pad = cx.theme.shape.padding;
        let icon_size = cx.theme.icons.size;
        painter.fill(rect, radius, c.surface);
        // Окно стало выше — прокрутка не должна оставлять пустоту внизу.
        let max = self.max_scroll(rect);
        if self.scroll.target() > max {
            self.scroll = Tween::new(max);
        }
        let offset = self.scroll.value(cx.now);
        let first = (offset / self.row).floor().max(0.0) as usize;
        let last = (((offset + rect.height()) / self.row).ceil() as usize).min(self.items.len());
        let icons: Vec<_> = self.items[first..last]
            .iter()
            .map(|item| {
                item.icon
                    .as_ref()
                    .and_then(|n| Source::Named(n.clone()).resolve(cx))
            })
            .collect();
        painter.clipped(rect, |p| {
            for (i, icon) in (first..last).zip(icons) {
                let y = rect.y0 + i as f64 * self.row - offset;
                let row = Rect::new(rect.x0, y, rect.x1, y + self.row).inset(-2.0);
                if self.selected == Some(i) {
                    p.fill(row, radius - 2.0, c.selection);
                } else if self.hover == Some(i) {
                    p.fill(row, radius - 2.0, c.surface_hover);
                }
                let mut x = rect.x0 + pad * 2.0;
                if let Some(svg) = icon {
                    let iy = y + (self.row - icon_size) / 2.0;
                    let r = Rect::new(x, iy, x + icon_size, iy + icon_size);
                    svg.paint(p, r, svg.symbolic.then_some(c.text));
                    x += icon_size + pad * 1.5;
                }
                let Some((text, detail)) = &self.layouts[i] else {
                    continue;
                };
                let mut right = rect.x1 - pad * 2.0;
                if let Some(detail) = detail {
                    right -= f64::from(detail.width());
                    let dy = y + (self.row - f64::from(detail.height())) / 2.0;
                    p.text(detail, right, dy);
                    right -= pad * 2.0;
                }
                let ty = y + (self.row - f64::from(text.height())) / 2.0;
                p.clipped(Rect::new(x, y, right.max(x), y + self.row), |p| {
                    p.text(text, x, ty);
                });
            }
            // Полоса прокрутки — только когда есть что прокручивать.
            if max > 0.0 {
                let h = rect.height() * rect.height() / (rect.height() + max);
                let top = rect.y0 + (rect.height() - h) * (offset / max).clamp(0.0, 1.0);
                let bar = Rect::new(rect.x1 - 5.0, top + 2.0, rect.x1 - 2.0, top + h - 2.0);
                p.fill(bar, 1.5, c.text_muted.fade(0.5));
            }
        });
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => self.hover = self.at(rect, p),
            Input::Leave => {
                self.hover = None;
                self.pressed = None;
            }
            Input::Press(p) => self.pressed = self.at(rect, p),
            Input::Release(p) => {
                let i = self
                    .pressed
                    .take()
                    .filter(|&i| Some(i) == self.at(rect, p))?;
                let double = self
                    .last_click
                    .is_some_and(|(j, t)| j == i && cx.now.saturating_sub(t) < DOUBLE_CLICK);
                if double {
                    self.last_click = None;
                    return Some(Response::Activated(i));
                }
                self.last_click = Some((i, cx.now));
                return self.choose(cx, rect, i);
            }
            Input::Scroll(Scroll { steps, .. }) => {
                let to = self.scroll.target() + steps * self.row * 3.0;
                self.scroll_to(cx, rect, to);
            }
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.scroll.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::ListBox);
        node.set_label(self.label.clone());
        node.set_bounds(bounds(rect));
        node
    }
    fn access_children(&self, rect: Rect) -> Vec<Node> {
        let offset = self.scroll.target();
        self.items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut node = Node::new(Role::ListBoxOption);
                node.set_label(item.text.clone());
                if let Some(detail) = &item.detail {
                    node.set_description(detail.clone());
                }
                node.set_selected(self.selected == Some(i));
                node.add_action(Action::Click);
                let y = rect.y0 + i as f64 * self.row - offset;
                node.set_bounds(bounds(Rect::new(rect.x0, y, rect.x1, y + self.row)));
                node
            })
            .collect()
    }
    fn access_active(&self) -> Option<usize> {
        self.selected
    }
    fn child_action(
        &mut self,
        _: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        if request.action != Action::Click || child >= self.items.len() {
            return None;
        }
        if self.selected == Some(child) {
            return Some(Response::Activated(child));
        }
        self.selected = Some(child);
        Some(Response::Selected(child))
    }
    fn focusable(&self) -> bool {
        !self.items.is_empty()
    }
    fn key(&mut self, cx: &mut Cx, rect: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        let last = self.items.len().checked_sub(1)?;
        let page = ((rect.height() / self.row).floor() as usize).max(1);
        let at = self.selected;
        let to = match key.name {
            KeyName::Enter => return at.map(Response::Activated),
            KeyName::Down => at.map_or(0, |i| (i + 1).min(last)),
            KeyName::Up => at.map_or(0, |i| i.saturating_sub(1)),
            KeyName::PageDown => at.map_or(0, |i| (i + page).min(last)),
            KeyName::PageUp => at.map_or(0, |i| i.saturating_sub(page)),
            KeyName::Home => 0,
            KeyName::End => last,
            _ => return None,
        };
        self.choose(cx, rect, to)
    }
    fn wheel(&self) -> Wheel {
        Wheel::Own
    }
    fn takes_key(&self, key: &Key) -> bool {
        matches!(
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
    use crate::{layout::Group, theme::Theme, ui::Ui};

    const T: Duration = Duration::ZERO;
    const MS: Duration = Duration::from_millis(1);

    fn ui() -> Ui {
        let items = (0..20)
            .map(|i| ListItem::new(&format!("строка {i}")).detail("деталь"))
            .collect();
        let theme = Theme::default();
        let pad = theme.shape.padding;
        let mut ui = Ui::new(theme, "test").root(Group::column());
        ui.push(List::new("files", "Файлы", items).rows(4));
        // Места — ровно на четыре строки.
        let row = {
            ui.access_tree(T);
            ui.get_mut::<List>("files").unwrap().row
        };
        ui.resize(300.0, row * 4.0 + 2.0 * pad);
        ui.keyboard_focus(true, T);
        ui
    }

    fn list(ui: &mut Ui) -> &mut List {
        ui.get_mut::<List>("files").unwrap()
    }

    #[test]
    fn keys_select_and_scroll_into_view() {
        let mut ui = ui();
        ui.key(&Key::new(KeyName::Tab), T);
        let out = ui.key(&Key::new(KeyName::Down), T);
        assert_eq!(out, vec![("files".into(), Response::Selected(0))]);
        for _ in 0..5 {
            ui.key(&Key::new(KeyName::Down), T);
        }
        let row = list(&mut ui).row;
        // Шестая строка (номер 5) видна последней из четырёх.
        assert_eq!(list(&mut ui).scroll.target(), row * 2.0);
        let out = ui.key(&Key::new(KeyName::End), T);
        assert_eq!(out, vec![("files".into(), Response::Selected(19))]);
        assert_eq!(list(&mut ui).scroll.target(), row * 16.0);
        let out = ui.key(&Key::new(KeyName::Enter), T);
        assert_eq!(out, vec![("files".into(), Response::Activated(19))]);
        // Диктор видит все двадцать строк, активна выбранная.
        let tree = ui.access_tree(T);
        assert_eq!(tree.nodes.len(), 1 + 20 + 1);
        let listbox = &tree.nodes[0].1;
        assert!(listbox.active_descendant().is_some());
    }

    #[test]
    fn click_selects_double_click_opens_wheel_scrolls() {
        let mut ui = ui();
        let tree = ui.access_tree(T);
        let b = tree.nodes[2].1.bounds().unwrap(); // строка 1
        let p = Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
        ui.pointer(Input::Enter(p), T);
        ui.pointer(Input::Press(p), T);
        let out = ui.pointer(Input::Release(p), MS);
        assert_eq!(out, vec![("files".into(), Response::Selected(1))]);
        ui.pointer(Input::Press(p), 100 * MS);
        let out = ui.pointer(Input::Release(p), 101 * MS);
        assert_eq!(out, vec![("files".into(), Response::Activated(1))]);
        // Медленно — снова просто щелчок, а он уже выбран: молчим.
        ui.pointer(Input::Press(p), 900 * MS);
        assert!(ui.pointer(Input::Release(p), 901 * MS).is_empty());

        ui.pointer(Input::Scroll(Scroll::wheel(100.0)), 1000 * MS);
        let row = list(&mut ui).row;
        assert_eq!(list(&mut ui).scroll.target(), row * 16.0, "не дальше конца");
        assert!(ui.animating(1001 * MS));
    }
}
