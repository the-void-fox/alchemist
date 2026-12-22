//! Трей на панели: ряд значков (серые, в цвете — под курсором). Меню значка
//! — в `menu.rs`.
//!
//! Новый значок проявляется, раздвигая соседей, ушедший гаснет, и место
//! схлопывается (`tray.icon`); подсветка под курсором загорается и гаснет
//! плавно (`cell.hover`, как у ячеек).

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    icons::AppIcon,
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Значок, готовый к показу.
#[derive(Clone)]
pub struct Icon {
    pub key: String,
    pub title: String,
    pub icon: Option<AppIcon>,
    /// Программа просит внимания: метка цвета сигнала.
    pub attention: bool,
}

/// Между местами значков и насколько место больше значка: подсветка под
/// мышью — с полем вокруг.
const GAP: f64 = 6.0;
const PAD: f64 = 6.0;
/// Насколько виден значок, пока мыши над ним нет: вровень с приглушённым
/// текстом.
const IDLE: f64 = 0.75;

/// Значок в ряду. Новый проявляется, а его место раздвигается; ушедший
/// гаснет, место схлопывается, и только потом он убирается (`tray.icon`).
struct Slot {
    icon: Icon,
    letter: Option<Layout<Rgba>>,
    /// Насколько он есть: 0 — нет (и места нет), 1 — целиком.
    presence: Tween,
    /// Ушёл: гаснет и будет убран.
    leaving: bool,
    /// Подсветка под курсором: 0 — нет, 1 — целиком.
    hover: Tween,
}

pub struct TrayIcons {
    id: String,
    /// Значки по порядку, уходящие — там, где были.
    slots: Vec<Slot>,
    size: f64,
    gray: bool,
    /// Поле по краям: до соседнего модуля вместе с ним — промежуток.
    pad: f64,
    /// Ключи значков под курсором и нажатого.
    hover: Option<String>,
    pressed: Option<String>,
    /// Уже рисовали: первые значки — сразу, без анимации.
    placed: bool,
    /// Где значки (без уходящих) с их ключами — с прошлого кадра. По
    /// ключу: ушедший с тех пор не нажмётся вместо соседа.
    rects: Vec<(String, Rect)>,
}

impl TrayIcons {
    pub fn new(id: &str, size: f64, gray: bool) -> Self {
        Self {
            id: id.into(),
            slots: Vec::new(),
            size,
            gray,
            pad: 0.0,
            hover: None,
            pressed: None,
            placed: false,
            rects: Vec::new(),
        }
    }

    /// Половина промежутка до соседних модулей — от самого значка, а не от
    /// его места.
    pub fn pad(mut self, pad: f64) -> Self {
        self.pad = (pad - PAD / 2.0).max(0.0);
        self
    }

    /// Есть что показать?
    pub fn visible(&self) -> bool {
        self.present().next().is_some()
    }

    /// Новый список значков. Те, что были, остаются со своей подсветкой;
    /// новые проявятся, пропавшие погаснут там, где стояли.
    pub fn set_icons(&mut self, icons: Vec<Icon>) {
        let keys: Vec<String> = icons.iter().map(|i| i.key.clone()).collect();
        let mut old: Vec<Option<Slot>> = std::mem::take(&mut self.slots)
            .into_iter()
            .map(Some)
            .collect();
        let mut slots = Vec::with_capacity(icons.len());
        let gone = |slot: &mut Option<Slot>, slots: &mut Vec<Slot>| {
            if slot.as_ref().is_some_and(|s| !keys.contains(&s.icon.key)) {
                let mut slot = slot.take().expect("проверено");
                slot.leaving = true;
                slots.push(slot);
            }
        };
        // Пропавшие встают перед тем, кто шёл за ними.
        let mut next = 0;
        for icon in icons {
            let found =
                (old.iter()).position(|s| s.as_ref().is_some_and(|s| s.icon.key == icon.key));
            let Some(j) = found else {
                slots.push(Slot {
                    icon,
                    letter: None,
                    presence: Tween::new(0.0),
                    leaving: false,
                    hover: Tween::new(0.0),
                });
                continue;
            };
            for slot in old.iter_mut().take(j).skip(next) {
                gone(slot, &mut slots);
            }
            next = next.max(j + 1);
            let mut slot = old[j].take().expect("найден");
            slot.icon = icon;
            slot.letter = None;
            slot.leaving = false;
            slots.push(slot);
        }
        for slot in &mut old {
            gone(slot, &mut slots);
        }
        if !self.placed {
            slots.retain(|s| !s.leaving);
            for slot in &mut slots {
                slot.presence = Tween::new(1.0);
            }
        }
        self.slots = slots;
        if (self.hover.as_deref()).is_some_and(|k| self.index(k).is_none()) {
            self.hover = None;
        }
        // Подсвечен только тот, что под курсором: ушедший из-под него и
        // вернувшийся с тем же ключом не останется гореть.
        for slot in &mut self.slots {
            if self.hover.as_deref() != Some(slot.icon.key.as_str()) && slot.hover.target() > 0.0 {
                slot.hover = Tween::new(0.0);
            }
        }
        if (self.pressed.as_deref()).is_some_and(|k| self.index(k).is_none()) {
            self.pressed = None;
        }
    }

    /// Значки, которые есть (без уходящих).
    fn present(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| !s.leaving)
    }

    fn index(&self, key: &str) -> Option<usize> {
        self.present().position(|s| s.icon.key == key)
    }

    /// Какой значок в точке (координаты поверхности).
    pub fn at(&self, p: Point) -> Option<usize> {
        let (key, _) = self.rects.iter().find(|(_, r)| r.contains(p))?;
        self.index(key)
    }

    pub fn key(&self, i: usize) -> Option<&str> {
        self.present().nth(i).map(|s| s.icon.key.as_str())
    }

    pub fn rect(&self, i: usize) -> Option<Rect> {
        let key = self.key(i)?;
        self.rects.iter().find(|(k, _)| k == key).map(|&(_, r)| r)
    }

    pub fn hovered(&self) -> Option<usize> {
        self.index(self.hover.as_deref()?)
    }

    /// Подсветить значок `key` (или никакой): прежний гаснет, новый
    /// загорается.
    fn set_hover(&mut self, key: Option<String>, motion: &transmutatio::Motion, now: Duration) {
        if key == self.hover {
            return;
        }
        for slot in &mut self.slots {
            let on = key.as_deref() == Some(slot.icon.key.as_str());
            slot.hover.go(if on { 1.0 } else { 0.0 }, motion, now);
        }
        self.hover = key;
    }

    /// Нарисовать значки на местах `places` (место и насколько есть).
    fn draw_slots(&mut self, cx: &mut Cx, painter: &mut Painter, places: &[(Rect, f64)]) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        for (slot, &(r, p)) in self.slots.iter_mut().zip(places) {
            if p <= 0.0 {
                continue;
            }
            let hover = slot.hover.value(cx.now);
            if hover > 0.0 {
                painter.fill(r, radius, c.surface_hover.fade(hover * p));
            }
            // Проявляется, чуть вырастая.
            let side = self.size * (0.6 + 0.4 * p);
            let inner = Rect::from_center_size(r.center(), (side, side));
            let on = slot.hover.target() > 0.0;
            match &slot.icon.icon {
                // Одноцветный значок — чернилами темы: свой цвет у него
                // тёмный, на тёмной плашке его не видно.
                Some(AppIcon::Svg(svg)) if svg.symbolic => {
                    let ink = c.text_muted.mix(c.text, hover).fade(p);
                    svg.paint(painter, inner, Some(ink));
                }
                Some(icon) => {
                    let alpha = p * (IDLE + (1.0 - IDLE) * hover);
                    icon.paint(painter, inner, on || !self.gray, alpha);
                }
                None => {
                    // Значка нет — первая буква названия.
                    if slot.letter.is_none() {
                        let letter: String = (slot.icon.title.chars().next())
                            .map(|c| c.to_uppercase().collect())
                            .unwrap_or_else(|| "·".into());
                        slot.letter =
                            Some(cx.styled(&letter, TextStyle::MONO.scale(0.85), c.text_muted));
                    }
                    painter.stroke(inner, radius, 1.0, c.line_strong.fade(p));
                    if let Some(l) = &slot.letter {
                        let (w, h) = (f64::from(l.width()), f64::from(l.height()));
                        let (mx, my) = (inner.center().x, inner.center().y);
                        painter.text_faded(l, mx - w / 2.0, my - h / 2.0, p);
                    }
                }
            }
            if slot.icon.attention {
                let dot = Rect::from_center_size(Point::new(r.x1 - 3.0, r.y1 - 3.0), (4.0, 4.0));
                painter.fill(dot, 2.0, c.signal.fade(p));
            }
        }
    }

    fn key_at(&self, p: Point) -> Option<String> {
        self.at(p).and_then(|i| self.key(i)).map(String::from)
    }
}

impl Widget for TrayIcons {
    fn kind(&self) -> &'static str {
        "tray"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        for slot in &mut self.slots {
            slot.letter = None;
        }
    }
    fn smooth_size(&self) -> bool {
        true
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        let n = self.present().count() as f64;
        let cell = self.size + PAD;
        if n == 0.0 {
            // Последний ещё гаснет — высоту держит.
            let h = if self.slots.is_empty() { 0.0 } else { cell };
            return (0.0, h);
        }
        (n * cell + (n - 1.0) * GAP + self.pad * 2.0, cell)
    }
    fn grow(&self) -> Grow {
        // Щёлкнуть можно по всей высоте плашки, а не только по значку.
        Grow::Y
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        // Пришли и ушли с прошлого кадра — с этого мгновения и едут.
        let motion = cx.motion("tray", "icon", &self.id);
        for slot in &mut self.slots {
            let want = if slot.leaving { 0.0 } else { 1.0 };
            if slot.presence.target() != want {
                slot.presence.go(want, &motion, cx.now);
            }
        }
        self.placed = true;
        // Место каждого — по тому, насколько значок есть: соседи съезжают.
        let cell = self.size + PAD;
        let y = rect.center().y - cell / 2.0;
        let (mut x, edge) = (rect.x0 + self.pad, rect.x1 - self.pad);
        let places: Vec<(Rect, f64)> = (self.slots.iter())
            .map(|slot| {
                let p = slot.presence.value(cx.now).clamp(0.0, 1.0);
                let r = Rect::new(x, y, x + cell * p, y + cell);
                x += (cell + GAP) * p;
                (r, p)
            })
            .collect();
        // Щёлкнуть можно только то, что в своей ширине: за ней — сосед.
        self.rects = (self.slots.iter().zip(&places))
            .filter(|(slot, _)| !slot.leaving)
            .map(|(slot, (r, _))| {
                let hit = Rect::new(r.x0, rect.y0, r.x1.min(edge).max(r.x0), rect.y1);
                (slot.icon.key.clone(), hit)
            })
            .collect();
        // Значки едут своей анимацией (`tray.icon`), ширина — своей
        // (`tray.size`): за край не рисовать, там сосед.
        if places.iter().any(|(r, _)| r.x1 > edge + 0.5) {
            let area = Rect::new(rect.x0, y - cell, rect.x1, y + cell * 2.0);
            painter.clipped(area, |painter| self.draw_slots(cx, painter, &places));
        } else {
            self.draw_slots(cx, painter, &places);
        }
    }
    fn input(&mut self, cx: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        let motion = cx.motion("cell", "hover", &self.id);
        match input {
            Input::Enter(p) | Input::Move(p) => self.set_hover(self.key_at(p), &motion, cx.now),
            Input::Leave => {
                self.set_hover(None, &motion, cx.now);
                self.pressed = None;
            }
            Input::Press(p) => self.pressed = self.key_at(p),
            Input::Release(p) => {
                let key = self.pressed.take()?;
                let i = self.at(p)?;
                // Свой `key` (ключ значка), а не `Widget::key` (клавиша).
                return (TrayIcons::key(self, i) == Some(key.as_str()))
                    .then_some(Response::Selected(i));
            }
            Input::Scroll(Scroll { steps, .. }) => {
                return self.hover.as_ref().map(|_| Response::Changed(steps));
            }
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        let mut any = false;
        for slot in &mut self.slots {
            any |= slot.presence.moving(now);
            any |= slot.hover.moving(now);
        }
        // Погасшие убрать: их уже не видно, и места они не занимают.
        self.slots
            .retain(|s| !(s.leaving && s.presence.target() == 0.0 && s.presence.value(now) <= 0.0));
        any
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Toolbar);
        let names: Vec<&str> = self.present().map(|s| s.icon.title.as_str()).collect();
        node.set_label(format!("Трей: {}", names.join(", ")));
        node.set_bounds(bounds(rect));
        node
    }
    fn wheel(&self) -> Wheel {
        Wheel::Value
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use mercurius::{theme::Theme, ui::Ui};

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn icon(key: &str) -> Icon {
        Icon {
            key: key.into(),
            title: key.into(),
            icon: None,
            attention: false,
        }
    }

    fn tray(theme: Theme, keys: &[&str]) -> Ui {
        let mut ui = Ui::new(theme, "test");
        ui.push(TrayIcons::new("tray", 16.0, true));
        ui.resize(400.0, 30.0);
        icons(&mut ui, keys);
        ui
    }

    fn icons(ui: &mut Ui, keys: &[&str]) {
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        t.set_icons(keys.iter().map(|k| icon(k)).collect());
    }

    fn frame(ui: &mut Ui, now: Duration) {
        let mut painter = Painter::new();
        painter.begin(400, 30, 1.0);
        ui.paint(&mut painter, now);
    }

    fn rects(ui: &mut Ui) -> Vec<Rect> {
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        (0..).map_while(|i| t.rect(i)).collect()
    }

    fn keys(ui: &mut Ui) -> Vec<String> {
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        (0..)
            .map_while(|i| TrayIcons::key(t, i).map(String::from))
            .collect()
    }

    #[test]
    fn first_icons_are_there_at_once() {
        let mut ui = tray(Theme::default(), &["a", "b"]);
        frame(&mut ui, Duration::ZERO);
        assert!(!ui.animating(Duration::ZERO));
        assert_eq!(rects(&mut ui).len(), 2);
    }

    #[test]
    fn icons_come_and_go_smoothly() {
        let mut ui = tray(Theme::default(), &["a", "b"]);
        frame(&mut ui, Duration::ZERO);
        let before = rects(&mut ui);
        let len = ui.theme.motion("tray", "icon", "tray").length();

        // Пришёл третий: проявляется, его место раздвигается.
        icons(&mut ui, &["a", "c", "b"]);
        let start = Duration::from_secs(1);
        frame(&mut ui, start);
        assert!(ui.animating(start));
        frame(&mut ui, start + len / 2);
        let middle = rects(&mut ui);
        assert!(middle[1].width() > 0.0 && middle[1].width() < before[1].width());
        assert!(middle[2].x0 > before[1].x0, "«b» съезжает вправо");
        frame(&mut ui, start + len);
        frame(&mut ui, start + len * 2);
        assert!(
            !ui.animating(start + len * 2),
            "доехали — кадров больше нет"
        );
        assert_eq!(rects(&mut ui)[1].width(), before[1].width());

        // «a» ушёл: сразу не нажать, гаснет на месте, потом убран.
        icons(&mut ui, &["c", "b"]);
        assert_eq!(keys(&mut ui), ["c", "b"]);
        let gone = start * 3;
        frame(&mut ui, gone);
        assert!(ui.animating(gone));
        frame(&mut ui, gone + len / 2);
        let r = rects(&mut ui);
        assert!(r[0].x0 > before[0].x0, "«c» ещё не на месте «a»: {r:?}");
        frame(&mut ui, gone + len);
        frame(&mut ui, gone + len * 2);
        assert!(!ui.animating(gone + len * 2));
        assert_eq!(rects(&mut ui)[0], before[0], "«c» — на месте «a»");
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        assert_eq!(t.slots.len(), 2, "погасший убран");
    }

    #[test]
    fn icon_motion_off_is_instant() {
        let theme = Theme::parse(Some("[motion.tray]\nenabled = false\n")).unwrap();
        let mut ui = tray(theme, &["a"]);
        frame(&mut ui, Duration::ZERO);
        icons(&mut ui, &["a", "b"]);
        frame(&mut ui, MS);
        assert!(!ui.animating(MS));
        assert_eq!(rects(&mut ui).len(), 2);
        icons(&mut ui, &["b"]);
        frame(&mut ui, 2 * MS);
        assert!(!ui.animating(2 * MS));
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        assert_eq!(t.slots.len(), 1);
    }

    #[test]
    fn icons_stay_in_their_width_and_clicks_follow_keys() {
        // Ширина трея — сразу, значки — плавно: уходящий не вылезает на
        // соседа справа, а щёлкнуть можно только то, что в ширине трея.
        let theme = Theme::parse(Some("[motion.\"tray.size\"]\nenabled = false\n")).unwrap();
        let mut ui = tray(theme, &["a", "b", "c"]);
        frame(&mut ui, Duration::ZERO);
        let before = rects(&mut ui);
        icons(&mut ui, &["a", "c"]);
        // До кадра: место ушедшего «b» — не «c».
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        assert_eq!(t.at(before[1].center()), None);
        assert_eq!(t.at(before[2].center()), Some(1), "«c» — по-прежнему «c»");
        let len = ui.theme.motion("tray", "icon", "tray").length();
        let start = Duration::from_secs(1);
        frame(&mut ui, start);
        frame(&mut ui, start + len / 2);
        let edge = before[1].x1;
        let r = rects(&mut ui);
        assert!(r.iter().all(|r| r.x1 <= edge + 1e-9), "{r:?} за {edge}");
        assert!(r[1].width() < before[2].width(), "«c» за краем не нажать");
    }

    #[test]
    fn hover_does_not_stick_to_a_returning_icon() {
        let mut ui = tray(Theme::default(), &["a", "b"]);
        frame(&mut ui, Duration::ZERO);
        let r = rects(&mut ui);
        ui.pointer(Input::Enter(r[0].center()), MS);
        icons(&mut ui, &["b"]);
        icons(&mut ui, &["a", "b"]);
        let t = ui.get_mut::<TrayIcons>("tray").unwrap();
        assert_eq!(t.hovered(), None);
        assert!(t.slots.iter().all(|s| s.hover.target() == 0.0), "не горит");
    }

    #[test]
    fn hover_fades_in_and_out() {
        let mut ui = tray(Theme::default(), &["a", "b"]);
        frame(&mut ui, Duration::ZERO);
        let r = rects(&mut ui);
        let len = ui.theme.motion("cell", "hover", "tray").length();
        ui.pointer(Input::Enter(r[0].center()), MS);
        assert!(ui.animating(2 * MS));
        assert!(!ui.animating(MS + len));
        ui.pointer(Input::Leave, MS + len);
        assert!(ui.animating(2 * MS + len), "гаснет плавно");
        assert!(!ui.animating(MS + len * 2));
    }
}
