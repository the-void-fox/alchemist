//! Список результатов лаунчера: знак слева, название и пояснение двумя
//! строками; буквы, что совпали с запросом, ярче и плотнее. Выбранная
//! строка — подложкой `selection`, чертой слева и подсказками клавиш
//! справа; значки программ (`icons = "apps"`) — серыми, у выбранной — в
//! цвете. Мышь
//! подсвечивает, щелчок открывает. Выбор двигает программа (стрелки
//! остаются у поля ввода).

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::{TextStyle, ink_bounds},
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Scroll, Wheel, Widget},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use super::item::{Action as Do, Icon, Item, highlight, runs};

/// Высота строки, логические точки.
const ROW: f64 = 56.0;
/// Воздух над первой и под последней строкой.
const PAD: f64 = 8.0;

/// Между знаком клавиши и её подписью, и между подсказками.
const HINT_GAP: f64 = 7.0;
const HINT_BETWEEN: f64 = 20.0;

/// Подсказки клавиш у выбранной строки — (клавиша, подпись): только те, что
/// в лаунчере есть.
pub fn hints(action: &Do) -> Vec<(&'static str, &'static str)> {
    let mut out = match action {
        Do::Copy(_) => vec![("↵", "скопировать")],
        // Запись истории в строку поиска не дополняется: она не для неё.
        Do::Clip(_) => return vec![("↵", "скопировать"), ("⇧⌦", "забыть")],
        Do::ClearClips => return vec![("↵", "очистить")],
        _ => vec![("↵", "открыть")],
    };
    if matches!(action, Do::Launch { .. } | Do::Shell { .. }) {
        out.push(("⇧↵", "в терминале"));
    }
    out.push(("⇥", "дополнить"));
    out
}

/// Знак клавиши: в Geist стрелки крупнее и одной руки, а в моноширинном их
/// нет — запасной шрифт рисует их мельче строчных букв.
const KEY_SCALE: f32 = 0.92;

/// Свёрстанная подсказка: знак клавиши и подпись, с местом их краски —
/// знак встаёт по середине подписи, а не по рамке строки.
struct Hint {
    key: Layout<Rgba>,
    label: Layout<Rgba>,
    /// На сколько ниже середины строки начинать знак и подпись.
    key_dy: f64,
    label_dy: f64,
}

impl Hint {
    fn new(cx: &mut Cx, key: &str, label: &str, ink: Rgba) -> Self {
        let key = cx.styled(key, TextStyle::BODY.scale(KEY_SCALE), ink);
        let label = cx.styled(label, TextStyle::LABEL, ink);
        let middle =
            |l: &Layout<Rgba>| -ink_bounds(l).map_or(f64::from(l.height()) / 2.0, |r| r.center().y);
        Self {
            key_dy: middle(&key),
            label_dy: middle(&label),
            key,
            label,
        }
    }

    fn width(&self) -> f64 {
        f64::from(self.key.width()) + HINT_GAP + f64::from(self.label.width())
    }

    fn paint(&self, p: &mut Painter, x: f64, mid: f64) {
        p.text(&self.key, x, mid + self.key_dy);
        let x = x + f64::from(self.key.width()) + HINT_GAP;
        p.text(&self.label, x, mid + self.label_dy);
    }
}

struct Texts {
    /// Название кусками: совпавшие с запросом — отдельно.
    title: Vec<Layout<Rgba>>,
    subtitle: Option<Layout<Rgba>>,
    hints: Vec<Hint>,
    glyph: Option<Layout<Rgba>>,
    /// Цвет, которым свёрстано: выбор поменялся — заново.
    selected: bool,
}

pub struct Results {
    id: String,
    items: Vec<Item>,
    texts: Vec<Option<Texts>>,
    selected: usize,
    hover: Option<usize>,
    pressed: Option<usize>,
    scroll: Tween,
    /// Где список был в прошлый раз: прокрутить к выбранной строке.
    rect: Rect,
    /// Чёрта выбора едет к новой строке.
    bar: Tween,
    /// Строка спрашивает «точно?» (выключение).
    armed: Option<usize>,
    /// Что набрано (без префикса): по нему подсвечиваются буквы.
    query: String,
    empty: String,
    empty_layout: Option<Layout<Rgba>>,
}

impl Results {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            texts: Vec::new(),
            selected: 0,
            hover: None,
            pressed: None,
            scroll: Tween::new(0.0),
            rect: Rect::ZERO,
            bar: Tween::new(0.0),
            armed: None,
            query: String::new(),
            empty: "Ничего не нашлось".into(),
            empty_layout: None,
        }
    }

    pub fn set_items(&mut self, items: Vec<Item>, query: &str) {
        self.query = query.into();
        self.texts = items.iter().map(|_| None).collect();
        self.items = items;
        self.selected = 0;
        self.hover = None;
        self.pressed = None;
        self.armed = None;
        self.scroll = Tween::new(0.0);
        self.bar = Tween::new(0.0);
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn selected(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Строка с «точно?»: подпись меняется на вопрос.
    pub fn arm(&mut self, i: Option<usize>) {
        if self.armed != i {
            for j in [self.armed, i].into_iter().flatten() {
                if let Some(t) = self.texts.get_mut(j) {
                    *t = None;
                }
            }
            self.armed = i;
        }
    }

    pub fn armed(&self) -> Option<usize> {
        self.armed
    }

    pub fn set_empty(&mut self, text: &str) {
        if self.empty != text {
            self.empty = text.into();
            self.empty_layout = None;
        }
    }

    /// Сдвинуть выбор на `by` строк (по кругу на краях — нет, упирается).
    pub fn step(&mut self, by: isize, cx_now: Duration, motion: &transmutatio::Motion) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() as isize - 1;
        let to = (self.selected as isize + by).clamp(0, last) as usize;
        self.select(to, cx_now, motion);
    }

    pub fn select(&mut self, to: usize, now: Duration, motion: &transmutatio::Motion) {
        if to >= self.items.len() || to == self.selected {
            return;
        }
        for j in [self.selected, to] {
            if let Some(t) = self.texts.get_mut(j) {
                *t = None;
            }
        }
        self.selected = to;
        self.arm(None);
        self.bar.go(to as f64, motion, now);
        // Видна ли строка целиком.
        let h = self.rect.height();
        if h > 0.0 {
            let (top, bottom) = (to as f64 * ROW, (to + 1) as f64 * ROW);
            let at = self.scroll.target();
            let max = (self.items.len() as f64 * ROW - h).max(0.0);
            let goal = if top < at {
                top
            } else if bottom > at + h {
                bottom - h
            } else {
                at
            };
            if goal != at {
                self.scroll.go(goal.clamp(0.0, max), motion, now);
            }
        }
    }

    /// Куда прокручено.
    pub fn scroll(&self) -> f64 {
        self.scroll.target()
    }

    /// Строки заменили, а выбор и прокрутку оставить, где были (запись
    /// забыли): без анимации, в пределах нового списка.
    pub fn restore(&mut self, index: usize, scroll: f64) {
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };
        let index = index.min(last);
        let max = (self.items.len() as f64 * ROW - self.rect.height()).max(0.0);
        let top = index as f64 * ROW;
        // Строка видна целиком: прокрутка не выше её верха и не ниже низа.
        let low = (top + ROW - self.rect.height()).max(0.0).min(top);
        self.selected = index;
        self.bar = Tween::new(index as f64);
        self.scroll = Tween::new(scroll.clamp(low, top).min(max));
    }

    /// Сколько строк помещается.
    pub fn page(&self) -> isize {
        ((self.rect.height() / ROW).floor() as isize).max(1)
    }

    fn ensure(&mut self, cx: &mut Cx, i: usize) {
        if self.texts[i].is_some() {
            return;
        }
        let c = cx.theme.colors.clone();
        let item = &self.items[i];
        let selected = i == self.selected;
        let armed = self.armed == Some(i);
        let (strong, plain) = (
            TextStyle::BODY.scale(1.15).weight(500.0),
            TextStyle::BODY.scale(1.15),
        );
        let rest = if selected { c.text } else { c.text_muted };
        let spans = highlight(&item.title, &self.query);
        let title = runs(&item.title, &spans)
            .into_iter()
            .map(|(part, hit)| {
                if hit {
                    cx.styled(part, strong, c.text_strong)
                } else {
                    cx.styled(part, plain, rest)
                }
            })
            .collect();
        let subtitle = if armed {
            Some(cx.styled(
                "Точно? Enter — да, Esc — нет",
                TextStyle::BODY.scale(0.92),
                c.signal,
            ))
        } else {
            item.subtitle
                .as_deref()
                .map(|s| cx.styled(s, TextStyle::BODY.scale(0.92), c.text_faint))
        };
        let hints = if selected && !armed {
            hints(&item.action)
                .into_iter()
                .map(|(key, label)| Hint::new(cx, key, label, c.text_faint))
                .collect()
        } else {
            Vec::new()
        };
        let ink = if selected {
            c.text_strong
        } else {
            c.text_muted
        };
        let glyph = match &item.icon {
            Icon::Glyph(g) => Some(cx.styled(g, TextStyle::SYMBOL.scale(1.385), ink)),
            Icon::Mono(g) => Some(cx.styled(g, TextStyle::MONO.scale(1.385), ink)),
            // Значка не найдётся — первая буква названия, с засечками.
            Icon::App(_) => {
                let first: String = item
                    .title
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .collect();
                Some(cx.styled(&first, TextStyle::DISPLAY.scale(1.15), ink))
            }
            Icon::None => None,
        };
        self.texts[i] = Some(Texts {
            title,
            subtitle,
            hints,
            glyph,
            selected,
        });
    }

    fn at(&self, rect: Rect, p: Point) -> Option<usize> {
        if !rect.contains(p) {
            return None;
        }
        let i = ((p.y - rect.y0 + self.scroll.target()) / ROW).floor();
        (i >= 0.0 && (i as usize) < self.items.len()).then_some(i as usize)
    }
}

/// Где строки: без воздуха сверху и снизу.
fn inner(rect: Rect) -> Rect {
    Rect::new(
        rect.x0,
        rect.y0 + PAD,
        rect.x1,
        (rect.y1 - PAD).max(rect.y0 + PAD),
    )
}

impl Widget for Results {
    fn kind(&self) -> &'static str {
        "results"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.texts.iter_mut().for_each(|t| *t = None);
        self.empty_layout = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (320.0, ROW * 3.0 + PAD * 2.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let rect = inner(rect);
        self.rect = rect;
        let c = cx.theme.colors.clone();
        if self.items.is_empty() {
            let empty = &self.empty;
            let layout = self
                .empty_layout
                .get_or_insert_with(|| cx.styled(empty, TextStyle::LABEL, c.text_faint));
            let (w, h) = (f64::from(layout.width()), f64::from(layout.height()));
            painter.text(layout, rect.center().x - w / 2.0, rect.center().y - h / 2.0);
            return;
        }
        let max = (self.items.len() as f64 * ROW - rect.height()).max(0.0);
        let offset = self.scroll.value(cx.now).clamp(0.0, max);
        let first = (offset / ROW).floor().max(0.0) as usize;
        let last = (((offset + rect.height()) / ROW).ceil() as usize).min(self.items.len());
        for i in first..last {
            if self.texts[i]
                .as_ref()
                .is_some_and(|t| t.selected != (i == self.selected))
            {
                self.texts[i] = None;
            }
            self.ensure(cx, i);
        }
        let icons: Vec<_> = (first..last)
            .map(|i| match &self.items[i].icon {
                Icon::App(name) => cx.icons.app(name),
                _ => None,
            })
            .collect();
        let bar_at = self.bar.value(cx.now);
        let selected = self.selected;
        let hover = self.hover;
        let texts = &self.texts;
        painter.clipped(rect, |p| {
            for (i, icon) in (first..last).zip(icons) {
                let y = rect.y0 + i as f64 * ROW - offset;
                let row = Rect::new(rect.x0, y, rect.x1, y + ROW);
                if i == selected {
                    p.fill(row, 0.0, c.selection);
                } else if hover == Some(i) {
                    p.fill(row, 0.0, c.surface);
                }
                let Some(t) = &texts[i] else { continue };
                let mid = y + ROW / 2.0;
                let icon_rect = Rect::new(rect.x0 + 20.0, mid - 11.0, rect.x0 + 44.0, mid + 11.0);
                if let Some(icon) = icon {
                    icon.paint(p, icon_rect, i == selected, 1.0);
                } else if let Some(glyph) = &t.glyph {
                    let (gw, gh) = (f64::from(glyph.width()), f64::from(glyph.height()));
                    p.text(glyph, icon_rect.center().x - gw / 2.0, mid - gh / 2.0);
                }
                let mut right = rect.x1 - 20.0;
                for hint in t.hints.iter().rev() {
                    right -= hint.width();
                    hint.paint(p, right, mid);
                    right -= HINT_BETWEEN;
                }
                let x = rect.x0 + 62.0;
                let th = t
                    .title
                    .iter()
                    .map(|l| f64::from(l.height()))
                    .fold(0.0, f64::max);
                let gap = if t.subtitle.is_some() { 3.0 } else { 0.0 };
                let block = th + gap + t.subtitle.as_ref().map_or(0.0, |s| f64::from(s.height()));
                let top = mid - block / 2.0;
                p.clipped(Rect::new(x, y, right.max(x), y + ROW), |p| {
                    let mut at = x;
                    for part in &t.title {
                        p.text(part, at, top + (th - f64::from(part.height())) / 2.0);
                        at += f64::from(part.width());
                    }
                    if let Some(s) = &t.subtitle {
                        p.text(s, x, top + th + gap);
                    }
                });
            }
            // Чёрта выбора слева: едет от строки к строке.
            let y = rect.y0 + bar_at * ROW - offset;
            p.fill(
                Rect::new(rect.x0, y, rect.x0 + 2.0, y + ROW),
                0.0,
                c.text_strong,
            );
            if max > 0.0 {
                let h = rect.height() * rect.height() / (rect.height() + max);
                let top = rect.y0 + (rect.height() - h) * (offset / max);
                p.fill(
                    Rect::new(rect.x1 - 3.0, top, rect.x1 - 1.0, top + h),
                    0.0,
                    c.line,
                );
            }
        });
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let rect = inner(rect);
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
                return Some(Response::Activated(i));
            }
            Input::Scroll(Scroll { steps, .. }) => {
                let max = (self.items.len() as f64 * ROW - rect.height()).max(0.0);
                let to = (self.scroll.target() + steps * ROW * 2.0).clamp(0.0, max);
                let motion = cx.motion("results", "scroll", &self.id);
                self.scroll.go(to, &motion, cx.now);
            }
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.scroll.moving(now) | self.bar.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::ListBox);
        node.set_label("Результаты");
        node.set_bounds(accesskit::Rect {
            x0: rect.x0,
            y0: rect.y0,
            x1: rect.x1,
            y1: rect.y1,
        });
        node
    }
    fn access_children(&self, rect: Rect) -> Vec<Node> {
        let rect = inner(rect);
        let offset = self.scroll.target();
        self.items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut node = Node::new(Role::ListBoxOption);
                node.set_label(item.title.clone());
                if let Some(s) = &item.subtitle {
                    node.set_description(s.clone());
                }
                node.set_selected(i == self.selected);
                node.add_action(Action::Click);
                let y = rect.y0 + i as f64 * ROW - offset;
                node.set_bounds(accesskit::Rect {
                    x0: rect.x0,
                    y0: y,
                    x1: rect.x1,
                    y1: y + ROW,
                });
                node
            })
            .collect()
    }
    fn access_active(&self) -> Option<usize> {
        (!self.items.is_empty()).then_some(self.selected)
    }
    fn child_action(
        &mut self,
        _: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        (request.action == Action::Click && child < self.items.len())
            .then_some(Response::Activated(child))
    }
    fn wheel(&self) -> Wheel {
        Wheel::Own
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_only_for_what_exists() {
        let launch = Do::Launch {
            argv: vec!["x".into()],
            terminal: false,
        };
        let labels = |action: &Do| -> Vec<&str> { hints(action).iter().map(|h| h.1).collect() };
        assert_eq!(labels(&launch), ["открыть", "в терминале", "дополнить"]);
        let copy = labels(&Do::Copy("a".into()));
        assert_eq!(copy, ["скопировать", "дополнить"]);
        assert!(!labels(&Do::FocusWindow(1)).contains(&"в терминале"));
        assert_eq!(labels(&Do::Clip(3)), ["скопировать", "забыть"]);
        assert_eq!(labels(&Do::ClearClips), ["очистить"]);
    }
}
