//! Виджеты и то, что их держит вместе (`Ui`): раскладка в ряд (Taffy), мышь,
//! анимации, дерево доступности.
//!
//! Прототип: модель пока простая — программа держит `Ui`, виджеты сообщают
//! о нажатиях и изменениях по своему имени (`id`), программа меняет их через
//! `Ui::get_mut`. Каждая анимация виджета называется `вид.что` и
//! настраивается в теме вплоть до одного виджета (см. `theme.toml`).
//!
//! Клавиатура: Tab и Shift+Tab ведут фокус по виджетам, которые его берут
//! (`Widget::focusable`); рамка фокуса видна, пока работают с клавиатуры, и
//! появляется анимацией `вид.focus`. Буфер обмена — `Cx::copy` и `Cx::paste`.
//!
//! Перетаскивание (drag & drop) — между любыми программами Wayland: виджет
//! просит начать его через `Cx::start_drag`, а принимает — через
//! `Widget::accepts` и `Widget::drop_data`. Протоколом занимается `shell`.

use std::{any::Any, time::Duration};

use accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate,
};
use parley::Layout;
use taffy::{
    AlignItems, AvailableSpace, Dimension, FlexDirection, LengthPercentage, Size, Style, TaffyTree,
};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    dnd::Drag,
    paint::Painter,
    text::Fonts,
    theme::{Rgba, Theme},
};

/// Что виджету нужно, чтобы считать и рисовать.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub fonts: &'a mut Fonts,
    pub now: Duration,
    drag: &'a mut Option<Drag>,
    clipboard: &'a mut Clipboard,
}

/// Просьбы к буферу обмена: исполняет их `shell`.
#[derive(Default)]
struct Clipboard {
    copy: Option<String>,
    paste: bool,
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

    pub fn motion(&self, kind: &str, what: &str, id: &str) -> Motion {
        self.theme.motion(kind, what, id)
    }

    pub fn text(&mut self, text: &str, color: Rgba) -> Layout<Rgba> {
        let font = &self.theme.font;
        self.fonts
            .layout(text, &font.family, font.size, color, None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Enter(Point),
    Move(Point),
    Leave,
    Press(Point),
    Release(Point),
    /// Колесо: шаги, вниз — положительные.
    Scroll(f64),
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
}

pub trait Widget: Any {
    /// Вид — первая часть имени анимаций: `button`, `slider`.
    fn kind(&self) -> &'static str;
    fn id(&self) -> &str;
    /// Желаемый размер в логических точках.
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64);
    /// Забирает свободное место в ряду.
    fn grows(&self) -> bool {
        false
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect);
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response>;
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
    /// Фокус клавиатуры пришёл или ушёл.
    fn focus(&mut self, _cx: &mut Cx, _focused: bool) {}
    /// Клавиша, пока у виджета фокус.
    fn key(&mut self, _cx: &mut Cx, _rect: Rect, _key: &Key) -> Option<Response> {
        None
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
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Виджет, на который бросили: данные придут позже, по трубе.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropTarget(usize);

/// Виджет, который ждёт текст из буфера обмена.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PasteTarget(usize);

pub struct Ui {
    pub theme: Theme,
    fonts: Fonts,
    widgets: Vec<Box<dyn Widget>>,
    rects: Vec<Rect>,
    size: (f64, f64),
    hover: Option<usize>,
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
}

impl Ui {
    pub fn new(theme: Theme, title: &str) -> Self {
        Self {
            theme,
            fonts: Fonts::new(),
            widgets: Vec::new(),
            rects: Vec::new(),
            size: (0.0, 0.0),
            hover: None,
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
        }
    }

    pub fn push(&mut self, widget: impl Widget) -> &mut Self {
        self.widgets.push(Box::new(widget));
        self.rings.push(Tween::new(0.0));
        self.stale = true;
        self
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
                now,
                drag: &mut self.drag,
                clipboard: &mut self.clipboard,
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

    /// Ряд слева направо: отступы и промежутки из темы, по высоте —
    /// посередине.
    fn layout(&mut self, now: Duration) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let (width, height) = self.size;
        let shape = self.theme.shape.clone();
        let (mut cx, widgets) = self.cx(now);
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let mut children = Vec::with_capacity(widgets.len());
        // Выше ряда виджет не бывает: панель задаёт высоту, не он.
        let inner = (height - 2.0 * shape.padding).max(0.0);
        for widget in widgets.iter_mut() {
            let (w, h) = widget.measure(&mut cx);
            let h = h.min(inner);
            let style = Style {
                size: Size {
                    width: Dimension::length(w as f32),
                    height: Dimension::length(h as f32),
                },
                flex_grow: if widget.grows() { 1.0 } else { 0.0 },
                flex_shrink: if widget.grows() { 1.0 } else { 0.0 },
                ..Style::default()
            };
            children.push(tree.new_leaf(style).expect("лист раскладки"));
        }
        let pad = LengthPercentage::length(shape.padding as f32);
        let root = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::CENTER,
                    gap: Size {
                        width: LengthPercentage::length(shape.spacing as f32),
                        height: LengthPercentage::length(0.0),
                    },
                    padding: taffy::Rect {
                        left: pad,
                        right: pad,
                        top: pad,
                        bottom: pad,
                    },
                    size: Size {
                        width: Dimension::length(width as f32),
                        height: Dimension::length(height as f32),
                    },
                    ..Style::default()
                },
                &children,
            )
            .expect("корень раскладки");
        let space = Size {
            width: AvailableSpace::Definite(width as f32),
            height: AvailableSpace::Definite(height as f32),
        };
        if tree.compute_layout(root, space).is_err() {
            return;
        }
        self.rects = children
            .iter()
            .map(|&node| {
                let l = tree.layout(node).expect("посчитано выше");
                Rect::new(
                    f64::from(l.location.x),
                    f64::from(l.location.y),
                    f64::from(l.location.x + l.size.width),
                    f64::from(l.location.y + l.size.height),
                )
            })
            .collect();
    }

    pub fn paint(&mut self, painter: &mut Painter, now: Duration) {
        self.layout(now);
        let (w, h) = self.size;
        let background = self.theme.colors.background;
        painter.fill(Rect::new(0.0, 0.0, w, h), 0.0, background);
        let rects = self.rects.clone();
        let (mut cx, widgets) = self.cx(now);
        for (widget, rect) in widgets.iter_mut().zip(&rects) {
            widget.paint(&mut cx, painter, *rect);
        }
        let focus = self.theme.colors.focus;
        let radius = self.theme.shape.radius;
        for (ring, rect) in self.rings.iter().zip(&rects) {
            let shown = ring.value(now);
            if shown > 0.0 {
                let mut color = focus;
                color.0[3] = (f64::from(color.0[3]) * shown).round() as u8;
                painter.stroke(rect.inflate(2.5, 2.5), radius + 2.5, 2.0, color);
            }
        }
    }

    pub fn animating(&mut self, now: Duration) -> bool {
        let mut any = false;
        for widget in &mut self.widgets {
            any |= widget.animating(now);
        }
        for ring in &mut self.rings {
            any |= ring.moving(now);
        }
        any
    }

    fn at(&self, pos: Point) -> Option<usize> {
        self.rects.iter().position(|r| r.contains(pos))
    }

    /// Мышь: кому что досталось. Нажатый виджет получает движение и отпускание,
    /// даже когда курсор ушёл с него (тянуть ползунок).
    pub fn pointer(&mut self, input: Input, now: Duration) -> Vec<(String, Response)> {
        self.layout(now);
        let mut out = Vec::new();
        // Курсор ушёл с окна. Пока кнопка нажата, так бывает, только если
        // мышь забрал композитор (началось перетаскивание): нажатие кончилось.
        if input == Input::Leave {
            let hover = self.hover.take();
            let pressed = self.pressed.take();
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
        if let Input::Press(p) = input {
            let focus = self.at(p).filter(|&i| self.widgets[i].focusable());
            self.focus_visible = false;
            self.set_focus(focus, now);
        }
        if let Some(i) = target {
            if !matches!(input, Input::Enter(_) | Input::Leave) {
                self.send(i, input, now, &mut out);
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
            let id = NodeId(i as u64 + 1);
            children.push(id);
            let mut node = widget.access(*rect);
            if widget.focusable() {
                node.add_action(Action::Focus);
            }
            nodes.push((id, node));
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
            focus: self.focused.map_or(NodeId(0), |i| NodeId(i as u64 + 1)),
        }
    }

    /// Просьба от диктора или клавиатурной навигации: нажать, сдвинуть.
    pub fn access_action(
        &mut self,
        request: &ActionRequest,
        now: Duration,
    ) -> Option<(String, Response)> {
        let i = usize::try_from(request.target_node.0)
            .ok()?
            .checked_sub(1)?;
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

pub(crate) fn bounds(rect: Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.x0,
        y0: rect.y0,
        x1: rect.x1,
        y1: rect.y1,
    }
}

// ── Надпись ─────────────────────────────────────────────────────────────

pub struct Label {
    id: String,
    text: String,
    muted: bool,
    /// Ширина — не меньше, чем у этого текста: соседи не скачут, когда
    /// текст меняется («5%» → «100%»).
    reserve: Option<String>,
    layout: Option<Layout<Rgba>>,
}

impl Label {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            muted: false,
            reserve: None,
            layout: None,
        }
    }

    /// Держать место под самый длинный текст, что здесь будет.
    pub fn reserve(mut self, widest: &str) -> Self {
        self.reserve = Some(widest.into());
        self
    }

    /// Второстепенная: приглушённым цветом.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.layout = None;
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = if self.muted {
            cx.theme.colors.text_muted
        } else {
            cx.theme.colors.text
        };
        self.layout
            .get_or_insert_with(|| cx.text(&self.text, color))
    }
}

impl Widget for Label {
    fn kind(&self) -> &'static str {
        "label"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let reserved = match &self.reserve {
            Some(widest) => cx.text(widest, Rgba::default()).width(),
            None => 0.0,
        };
        let layout = self.ensure(cx);
        let width = layout.width().max(reserved);
        (f64::from(width.ceil()), f64::from(layout.height().ceil()))
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let layout = self.ensure(cx);
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, rect.x0, y);
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Label);
        node.set_value(self.text.clone());
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

// ── Кнопка ──────────────────────────────────────────────────────────────

pub struct Button {
    id: String,
    text: String,
    layout: Option<Layout<Rgba>>,
    hover: Tween,
    press: Tween,
}

impl Button {
    pub fn new(id: &str, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            layout: None,
            hover: Tween::new(0.0),
            press: Tween::new(0.0),
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let color = cx.theme.colors.text;
        self.layout
            .get_or_insert_with(|| cx.text(&self.text, color))
    }
}

impl Widget for Button {
    fn kind(&self) -> &'static str {
        "button"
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
        let fill = c
            .surface
            .mix(c.surface_hover, self.hover.value(cx.now))
            .mix(c.surface_pressed, self.press.value(cx.now));
        let radius = cx.theme.shape.radius;
        painter.fill(rect, radius, fill);
        let layout = self.ensure(cx);
        let x = rect.x0 + (rect.width() - f64::from(layout.width())) / 2.0;
        let y = rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0;
        painter.text(layout, x, y);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("button", "hover", &self.id);
        let press = cx.motion("button", "press", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.hover.go(0.0, &hover, cx.now);
                self.press.go(0.0, &press, cx.now);
            }
            Input::Press(_) => self.press.go(1.0, &press, cx.now),
            Input::Release(p) => {
                self.press.go(0.0, &press, cx.now);
                if rect.contains(p) {
                    return Some(Response::Clicked);
                }
            }
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now) | self.press.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.text.clone());
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        let plain = key.mods == Mods::default();
        (plain && matches!(key.name, KeyName::Enter | KeyName::Space)).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

// ── Ползунок ────────────────────────────────────────────────────────────

pub struct Slider {
    id: String,
    label: String,
    /// От 0 до 1.
    value: f64,
    shown: Tween,
    hover: Tween,
    dragging: bool,
    width: f64,
}

impl Slider {
    pub fn new(id: &str, label: &str, value: f64) -> Self {
        let value = value.clamp(0.0, 1.0);
        Self {
            id: id.into(),
            label: label.into(),
            value,
            shown: Tween::new(value),
            hover: Tween::new(0.0),
            dragging: false,
            width: 160.0,
        }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// Новое значение: `animate` — поехать к нему, иначе сразу (тянут мышью).
    fn set(&mut self, cx: &Cx, value: f64, animate: bool) -> Option<Response> {
        let value = value.clamp(0.0, 1.0);
        let motion = if animate {
            cx.motion("slider", "move", &self.id)
        } else {
            Motion {
                enabled: false,
                ..Motion::default()
            }
        };
        self.shown.go(value, &motion, cx.now);
        if value == self.value {
            return None;
        }
        self.value = value;
        Some(Response::Changed(value))
    }

    fn knob(rect: Rect) -> f64 {
        rect.height() / 2.0
    }

    fn value_at(rect: Rect, x: f64) -> f64 {
        let r = Self::knob(rect);
        (x - rect.x0 - r) / (rect.width() - 2.0 * r).max(1.0)
    }
}

impl Widget for Slider {
    fn kind(&self) -> &'static str {
        "slider"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        (
            self.width,
            f64::from(cx.theme.font.size) + cx.theme.shape.padding * 2.0,
        )
    }
    fn grows(&self) -> bool {
        true
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let r = Self::knob(rect);
        let track = 4.0 + 2.0 * self.hover.value(cx.now);
        let mid = rect.center().y;
        let line = Rect::new(
            rect.x0 + r,
            mid - track / 2.0,
            rect.x1 - r,
            mid + track / 2.0,
        );
        painter.fill(line, track / 2.0, c.surface_hover);
        let x = line.x0 + line.width() * self.shown.value(cx.now).clamp(0.0, 1.0);
        painter.fill(
            Rect::new(line.x0, line.y0, x, line.y1),
            track / 2.0,
            c.accent,
        );
        let knob = Rect::new(x - r * 0.7, mid - r * 0.7, x + r * 0.7, mid + r * 0.7);
        painter.shadow(knob, r * 0.7, 3.0, Rgba([0, 0, 0, 120]));
        painter.fill(knob, r * 0.7, c.text);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let hover = cx.motion("slider", "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.dragging = false;
                self.hover.go(0.0, &hover, cx.now);
            }
            Input::Press(p) => {
                self.dragging = true;
                return self.set(cx, Self::value_at(rect, p.x), true);
            }
            Input::Move(p) if self.dragging => {
                return self.set(cx, Self::value_at(rect, p.x), false);
            }
            Input::Release(p) => {
                self.dragging = false;
                if !rect.contains(p) {
                    self.hover.go(0.0, &hover, cx.now);
                }
            }
            Input::Scroll(steps) => {
                let to = self.shown.target() - steps * 0.05;
                return self.set(cx, to, true);
            }
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.shown.moving(now) | self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Slider);
        node.set_label(self.label.clone());
        node.set_numeric_value(self.value * 100.0);
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value_step(5.0);
        node.add_action(Action::Increment);
        node.add_action(Action::Decrement);
        node.add_action(Action::SetValue);
        node.set_bounds(bounds(rect));
        node
    }
    fn focusable(&self) -> bool {
        true
    }
    /// Стрелки — на 5 %, PageUp/PageDown — на 20 %, Home/End — до края.
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        let to = match key.name {
            KeyName::Left | KeyName::Down => step(self.value, -0.05),
            KeyName::Right | KeyName::Up => step(self.value, 0.05),
            KeyName::PageDown => step(self.value, -0.2),
            KeyName::PageUp => step(self.value, 0.2),
            KeyName::Home => 0.0,
            KeyName::End => 1.0,
            _ => return None,
        };
        self.set(cx, to, true)
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        match (request.action, &request.data) {
            (Action::Increment, _) => self.set(cx, step(self.value, 0.05), true),
            (Action::Decrement, _) => self.set(cx, step(self.value, -0.05), true),
            (Action::SetValue, Some(ActionData::NumericValue(v))) => self.set(cx, v / 100.0, true),
            _ => None,
        }
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Сдвинуть значение на шаг и округлить до сотых: шаги не копят ошибку,
/// двадцать раз по 5 % — ровно 100.
fn step(value: f64, by: f64) -> f64 {
    ((value + by) * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(ui.get_mut::<Slider>("volume").unwrap().value, 0.0);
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
}
