//! Меню панели — трея (dbusmenu), Bluetooth, выбора плеера. Каждый уровень
//! — своя всплывающая поверхность: меню — от панели, подменю — от пункта
//! уровня ниже. Здесь — один уровень (виджет [`Menu`]: карточка, черта у
//! выбранного пункта, флажки, «›» у пункта с подменю), дерево пунктов и что
//! значат клавиши; поверхности открывает и закрывает панель.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role, Toggled};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, KeyName, Response, Widget, bounds},
};
use parley::Layout;
use vello_cpu::kurbo::{Point, Rect};

/// Пункт меню: из dbusmenu трея, из списка устройств Bluetooth, плеер.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    /// Флажок или переключатель: включён ли.
    pub toggle: Option<bool>,
    /// Подменю.
    pub children: Vec<Entry>,
}

/// Пункты уровня `path`: путь — номера пунктов с подменю, от корня.
/// Пункта по пути нет — `None`.
pub fn level<'a>(entries: &'a [Entry], path: &[usize]) -> Option<&'a [Entry]> {
    let mut at = entries;
    for &i in path {
        at = &at.get(i)?.children;
    }
    Some(at)
}

/// Что значит клавиша в открытом меню.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Выбрать следующий пункт (вниз) или предыдущий.
    Step(bool),
    /// Открыть подменю выбранного пункта и встать на его первый пункт.
    Open,
    /// Выбранный пункт — сделать.
    Pick,
    /// Закрыть верхний уровень, вернуться к пункту под ним.
    Back,
    /// Закрыть меню целиком.
    Close,
    /// Не меню: клавишу не трогать.
    Ignore,
}

/// Клавиша на верхнем из `depth` открытых уровней; `selected` — выбран ли
/// пункт и есть ли у него подменю.
pub fn key_action(key: KeyName, depth: usize, selected: Option<bool>) -> KeyAction {
    match (key, selected) {
        (KeyName::Up, _) => KeyAction::Step(false),
        (KeyName::Down, _) => KeyAction::Step(true),
        (KeyName::Right, Some(true)) => KeyAction::Open,
        (KeyName::Enter | KeyName::Space, Some(true)) => KeyAction::Open,
        (KeyName::Enter | KeyName::Space, Some(false)) => KeyAction::Pick,
        (KeyName::Enter, None) => KeyAction::Close,
        (KeyName::Left, _) if depth > 1 => KeyAction::Back,
        (KeyName::Escape, _) if depth > 1 => KeyAction::Back,
        (KeyName::Escape, _) => KeyAction::Close,
        _ => KeyAction::Ignore,
    }
}

/// Строка уровня.
struct Row {
    /// Номер пункта в списке уровня; у черты — нет.
    entry: Option<usize>,
    label: String,
    enabled: bool,
    separator: bool,
    toggle: Option<bool>,
    submenu: bool,
    layout: Option<Layout<Rgba>>,
}

/// Строки уровня из пунктов: черты по краям и подряд — лишние.
fn rows(entries: &[Entry]) -> Vec<Row> {
    let mut rows: Vec<Row> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| Row {
            entry: (!e.separator).then_some(i),
            label: e.label.clone(),
            enabled: e.enabled,
            separator: e.separator,
            toggle: e.toggle,
            submenu: !e.separator && !e.children.is_empty(),
            layout: None,
        })
        .collect();
    rows.dedup_by(|a, b| a.separator && b.separator);
    while rows.first().is_some_and(|r| r.separator) {
        rows.remove(0);
    }
    while rows.last().is_some_and(|r| r.separator) {
        rows.pop();
    }
    rows
}

const ROW: f64 = 30.0;
const SEP: f64 = 9.0;
/// Поля карточки: по бокам — целиком, сверху и снизу — пополам.
const PAD: f64 = 10.0;
/// Место под флажок слева.
const CHECK: f64 = 20.0;
/// Место под «›» справа.
const ARROW: f64 = 16.0;
/// Строки уже карточки на столько с каждого бока.
const INSET: f64 = 4.0;

/// Верх первой строки — на столько ниже верха карточки: подменю встаёт
/// выше пункта на столько же, и строки идут вровень.
pub const FIRST_ROW: f64 = PAD / 2.0;

/// Один уровень меню во всю поверхность: карточка внутри полей под тень.
pub struct Menu {
    id: String,
    rows: Vec<Row>,
    /// Поля под тень вокруг карточки.
    shadow: f64,
    hover: Option<usize>,
    /// Строка, чьё подменю открыто: подсвечена, пока курсор не на другой.
    open: Option<usize>,
    pressed: bool,
    arrow: Option<Layout<Rgba>>,
    card: Rect,
    row_rects: Vec<Rect>,
}

impl Menu {
    pub fn new(id: &str, entries: &[Entry], shadow: f64) -> Self {
        Self {
            id: id.into(),
            rows: rows(entries),
            shadow,
            hover: None,
            open: None,
            pressed: false,
            arrow: None,
            card: Rect::ZERO,
            row_rects: Vec::new(),
        }
    }

    fn clickable(&self, i: usize) -> bool {
        self.rows
            .get(i)
            .is_some_and(|r| r.entry.is_some() && r.enabled && !r.separator)
    }

    /// Номер пункта (в списке уровня) в строке `row`, если его можно выбрать.
    pub fn entry(&self, row: usize) -> Option<usize> {
        self.clickable(row).then(|| self.rows[row].entry).flatten()
    }

    /// У пункта в строке `row` есть подменю.
    pub fn submenu(&self, row: usize) -> bool {
        self.clickable(row) && self.rows[row].submenu
    }

    fn row_at(&self, p: Point) -> Option<usize> {
        self.row_rects
            .iter()
            .position(|r| r.contains(p))
            .filter(|&i| self.clickable(i))
    }

    /// Стрелками: следующий пункт, который можно выбрать.
    pub fn step(&mut self, down: bool) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let mut i = self.hover.unwrap_or(if down { n - 1 } else { 0 });
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if self.clickable(i) {
                self.hover = Some(i);
                return;
            }
        }
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hover
    }

    /// Выбрать строку (вернулись из подменю — на пункт, что его открыл).
    pub fn select(&mut self, row: Option<usize>) {
        self.hover = row.filter(|&r| self.clickable(r));
    }

    /// Строка, чьё подменю открыто; `None` — закрыто.
    pub fn set_open(&mut self, row: Option<usize>) {
        self.open = row;
    }

    pub fn open_row(&self) -> Option<usize> {
        self.open
    }

    /// Пункт в строке `row` поперёк всей карточки: у него встаёт подменю.
    pub fn anchor(&self, row: usize) -> Option<Rect> {
        let r = self.row_rects.get(row)?;
        Some(Rect::new(self.card.x0, r.y0, self.card.x1, r.y1))
    }

    /// Текст строк — по теме.
    fn texts(&mut self, cx: &mut Cx) {
        let c = &cx.theme.colors;
        let (text, faint, muted) = (c.text, c.text_faint, c.text_muted);
        for r in &mut self.rows {
            if r.layout.is_none() && !r.separator {
                let color = if r.enabled { text } else { faint };
                r.layout = Some(cx.styled(&r.label, TextStyle::BODY.scale(0.95), color));
            }
        }
        if self.arrow.is_none() && self.rows.iter().any(|r| r.submenu) {
            self.arrow = Some(cx.styled("›", TextStyle::BODY, muted));
        }
    }

    /// Размер карточки.
    fn card_size(&self) -> (f64, f64) {
        let widest = (self.rows.iter())
            .map(|r| r.layout.as_ref().map_or(0.0, |l| f64::from(l.width())))
            .fold(0.0, f64::max);
        let arrow = if self.arrow.is_some() { ARROW } else { 0.0 };
        let w = (widest + CHECK + arrow + PAD * 2.0 + INSET * 2.0).clamp(200.0, 440.0);
        let h: f64 = (self.rows.iter())
            .map(|r| if r.separator { SEP } else { ROW })
            .sum::<f64>()
            + PAD;
        (w.ceil(), h.ceil())
    }

    /// Карточка и строки в поверхности `rect`.
    fn place(&mut self, rect: Rect) {
        let (w, h) = self.card_size();
        let (x, y) = (rect.x0 + self.shadow, rect.y0 + self.shadow);
        self.card = Rect::new(x, y, x + w, y + h);
        self.row_rects.clear();
        let mut top = y + FIRST_ROW;
        for r in &self.rows {
            let rh = if r.separator { SEP } else { ROW };
            self.row_rects
                .push(Rect::new(x + INSET, top, x + w - INSET, top + rh));
            top += rh;
        }
    }
}

impl Widget for Menu {
    fn kind(&self) -> &'static str {
        "menu"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        for r in &mut self.rows {
            r.layout = None;
        }
        self.arrow = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.texts(cx);
        let (w, h) = self.card_size();
        let size = (w + 2.0 * self.shadow, h + 2.0 * self.shadow);
        self.place(Rect::new(0.0, 0.0, size.0, size.1));
        size
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.texts(cx);
        self.place(rect);
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let [r, g, b, _] = c.background.0;
        painter.shadow(self.card, radius, self.shadow / 2.5, Rgba([r, g, b, 120]));
        // Плашка — как у самой панели, рамка внутри, точно по пикселям.
        painter.fill(self.card, radius, c.card);
        painter.stroke(self.card.inset(-0.5), (radius - 0.5).max(0.0), 1.0, c.line);
        let lit = self.hover.or(self.open);
        for (i, (row, r)) in self.row_rects.iter().zip(&self.rows).enumerate() {
            if r.separator {
                let y = row.center().y.floor();
                let line = Rect::new(row.x0 + 6.0, y, row.x1 - 6.0, y + 1.0);
                painter.fill(line, 0.0, c.separator);
                continue;
            }
            if lit == Some(i) {
                painter.fill(*row, radius, c.surface_hover);
                let bar = Rect::new(row.x0, row.y0 + 6.0, row.x0 + 2.0, row.y1 - 6.0);
                painter.fill(bar, 0.0, c.text);
            }
            if let Some(on) = r.toggle {
                let center = Point::new(row.x0 + PAD + CHECK / 2.0 - 2.0, row.center().y);
                let mark = Rect::from_center_size(center, (8.0, 8.0));
                if on {
                    painter.fill(mark, 1.0, c.text);
                } else {
                    painter.stroke(mark, 1.0, 1.0, c.line_strong);
                }
            }
            if let Some(l) = &r.layout {
                let y = row.center().y - f64::from(l.height()) / 2.0;
                painter.text(l, row.x0 + PAD + CHECK, y);
            }
            if r.submenu
                && let Some(a) = &self.arrow
            {
                let (w, h) = (f64::from(a.width()), f64::from(a.height()));
                let x = row.x1 - PAD - (ARROW + w) / 2.0;
                painter.text(a, x, row.center().y - h / 2.0);
            }
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => {
                let at = self.row_at(p);
                if at != self.hover {
                    self.hover = at;
                    return at.map(Response::Hovered);
                }
            }
            Input::Leave => self.hover = None,
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                if std::mem::take(&mut self.pressed) {
                    return self.row_at(p).map(Response::Selected);
                }
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn plate(&self, _: Rect) -> Option<Rect> {
        Some(self.card)
    }
    fn supports(&self, _: Rect) -> Vec<Rect> {
        let rules = (self.row_rects.iter().zip(&self.rows))
            .filter(|(_, r)| r.separator)
            .map(|(row, _)| {
                let y = row.center().y.floor();
                Rect::new(row.x0 + 6.0, y, row.x1 - 6.0, y + 1.0)
            });
        std::iter::once(self.card).chain(rules).collect()
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Menu);
        node.set_bounds(bounds(rect));
        node
    }
    fn access_children(&self, _: Rect) -> Vec<Node> {
        (self.rows.iter().zip(&self.row_rects))
            .map(|(r, rect)| {
                if r.separator {
                    let mut node = Node::new(Role::Splitter);
                    node.set_bounds(bounds(*rect));
                    return node;
                }
                let role = match r.toggle {
                    Some(_) => Role::MenuItemCheckBox,
                    None => Role::MenuItem,
                };
                let mut node = Node::new(role);
                node.set_label(r.label.clone());
                node.set_bounds(bounds(*rect));
                if let Some(on) = r.toggle {
                    node.set_toggled(if on { Toggled::True } else { Toggled::False });
                }
                if r.submenu {
                    node.set_has_popup(accesskit::HasPopup::Menu);
                }
                if r.enabled {
                    node.add_action(Action::Click);
                } else {
                    node.set_disabled();
                }
                node
            })
            .collect()
    }
    fn access_active(&self) -> Option<usize> {
        self.hover
    }
    fn child_action(
        &mut self,
        _: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        (request.action == Action::Click && self.clickable(child))
            .then_some(Response::Selected(child))
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i32, label: &str) -> Entry {
        Entry {
            id,
            label: label.into(),
            enabled: true,
            separator: false,
            toggle: None,
            children: Vec::new(),
        }
    }

    fn sep() -> Entry {
        Entry {
            separator: true,
            ..item(-1, "")
        }
    }

    fn sub(id: i32, label: &str, children: Vec<Entry>) -> Entry {
        Entry {
            children,
            ..item(id, label)
        }
    }

    /// Открыть, ещё (настройки, вид › крупно), выйти.
    fn tree() -> Vec<Entry> {
        vec![
            item(1, "Открыть"),
            sep(),
            sub(
                4,
                "Ещё",
                vec![item(5, "Настройки"), sub(8, "Вид", vec![item(9, "Крупно")])],
            ),
            item(7, "Выйти"),
        ]
    }

    #[test]
    fn levels_follow_the_path() {
        let t = tree();
        assert_eq!(level(&t, &[]).map(<[Entry]>::len), Some(4));
        let more = level(&t, &[2]).unwrap();
        assert_eq!(more[0].label, "Настройки");
        assert_eq!(level(&t, &[2, 1]).unwrap()[0].id, 9);
        // Пункта нет — и уровня нет; у пункта без подменю уровень пустой.
        assert!(level(&t, &[9]).is_none());
        assert_eq!(level(&t, &[0]).map(<[Entry]>::len), Some(0));
    }

    #[test]
    fn rows_drop_extra_separators_and_mark_submenus() {
        let entries = vec![sep(), item(1, "a"), sep(), sep(), tree().remove(2), sep()];
        let menu = Menu::new("m", &entries, 0.0);
        let kinds: Vec<_> = menu.rows.iter().map(|r| (r.separator, r.submenu)).collect();
        assert_eq!(kinds, [(false, false), (true, false), (false, true)]);
        // Строка → номер пункта в списке уровня, мимо черт.
        assert_eq!(menu.entry(0), Some(1));
        assert_eq!(menu.entry(1), None);
        assert_eq!(menu.entry(2), Some(4));
        assert!(menu.submenu(2) && !menu.submenu(0));
    }

    #[test]
    fn arrows_skip_separators_and_disabled() {
        let mut t = tree();
        t[3].enabled = false;
        let mut menu = Menu::new("m", &t, 0.0);
        menu.step(true);
        assert_eq!(menu.hovered(), Some(0));
        menu.step(true);
        assert_eq!(menu.hovered(), Some(2), "мимо черты");
        menu.step(true);
        assert_eq!(menu.hovered(), Some(0), "мимо недоступного, по кругу");
        menu.step(false);
        assert_eq!(menu.hovered(), Some(2));
        menu.select(Some(1));
        assert_eq!(menu.hovered(), None, "черту не выбрать");
    }

    #[test]
    fn keys_walk_levels() {
        use KeyAction::*;
        // Один уровень: стрелки ходят, вправо — только к подменю.
        assert_eq!(key_action(KeyName::Down, 1, None), Step(true));
        assert_eq!(key_action(KeyName::Up, 1, Some(false)), Step(false));
        assert_eq!(key_action(KeyName::Right, 1, Some(true)), Open);
        assert_eq!(key_action(KeyName::Right, 1, Some(false)), Ignore);
        assert_eq!(key_action(KeyName::Enter, 1, Some(true)), Open);
        assert_eq!(key_action(KeyName::Enter, 1, Some(false)), Pick);
        assert_eq!(key_action(KeyName::Space, 1, Some(false)), Pick);
        // Влево с первого уровня некуда, Esc закрывает меню.
        assert_eq!(key_action(KeyName::Left, 1, Some(false)), Ignore);
        assert_eq!(key_action(KeyName::Escape, 1, None), Close);
        // В подменю влево и Esc — на уровень ниже.
        assert_eq!(key_action(KeyName::Left, 2, None), Back);
        assert_eq!(key_action(KeyName::Escape, 3, Some(true)), Back);
        assert_eq!(key_action(KeyName::Letter('a'), 2, None), Ignore);
    }

    #[test]
    fn submenu_anchor_spans_the_card() {
        let mut menu = Menu::new("m", &tree(), 20.0);
        // Без шрифтов — по ширине не меньше 200.
        menu.place(Rect::new(0.0, 0.0, 300.0, 200.0));
        let a = menu.anchor(2).unwrap();
        assert_eq!((a.x0, a.x1), (menu.card.x0, menu.card.x1));
        // Строка «Ещё» — после «Открыть» и черты.
        assert_eq!(a.y0, 20.0 + FIRST_ROW + ROW + SEP);
        assert_eq!(a.height(), ROW);
        assert_eq!(menu.card.x0, 20.0, "карточка внутри полей под тень");
    }
}
