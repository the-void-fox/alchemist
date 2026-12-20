//! Ячейка панели: мелкая метка прописными (VOL, CPU) и значение
//! моноширинным, иногда со знаком впереди. Под мышью — лёгкая подложка,
//! если по ячейке щёлкают (`cell.hover`); щелчок — `Clicked`, колесо —
//! `Changed(шаги)`.
//!
//! Новый текст сменяет старый прозрачностью (`cell.text`), а ширина
//! ячейки едет (`cell.size`, см. [`Widget::smooth_size`]): соседи
//! сдвигаются плавно. Пустая ячейка не видна — она так же гаснет и
//! схлопывается, а появляется наоборот.

use std::{any::Any, time::Duration};

use accesskit::{Action, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Насколько заметно значение.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Full,
    Muted,
    Faint,
    /// Тревога: единственный цвет темы.
    Signal,
}

/// Часть ячейки — знак, подпись или значение: текст, цвет и вёрстка.
struct Part {
    text: String,
    color: Rgba,
    layout: Layout<Rgba>,
}

impl Part {
    fn width(&self) -> f64 {
        f64::from(self.layout.width())
    }

    fn height(&self) -> f64 {
        f64::from(self.layout.height())
    }
}

/// Свёрстанное содержимое: знак, подпись, значение и ширина, меньше
/// которой значению не бывать.
struct Shown {
    parts: [Option<Part>; 3],
    reserve: f64,
}

/// Какая из частей — значение: оно обрезается по краю ячейки.
const VALUE: usize = 2;

impl Shown {
    /// Части и где каждая начинается от левого поля ячейки.
    fn placed(&self) -> [Option<(&Part, f64)>; 3] {
        let mut out = [None; 3];
        let mut x = 0.0;
        for (slot, part) in out.iter_mut().zip(&self.parts) {
            if let Some(part) = part {
                *slot = Some((part, x));
                x += part.width() + GAP;
            }
        }
        out
    }

    fn size(&self) -> (f64, f64) {
        let mut w = PAD * 2.0;
        let mut h: f64 = 0.0;
        let mut count = 0;
        for (i, part) in self.parts.iter().enumerate() {
            let Some(part) = part else { continue };
            w += if i == VALUE {
                part.width().max(self.reserve)
            } else {
                part.width()
            };
            h = h.max(part.height());
            count += 1;
        }
        w += GAP * f64::from((count - 1).max(0));
        (w.ceil(), h.ceil() + 6.0)
    }
}

pub struct Cell {
    id: String,
    glyph: Option<String>,
    label: Option<String>,
    value: String,
    ink: Ink,
    /// Значение — обычным шрифтом, а не моноширинным (заголовок окна).
    plain: bool,
    /// Не короче этого (часы, проценты — соседи не скачут).
    reserve: Option<String>,
    clickable: bool,
    grow: bool,
    /// Что видно сейчас; `None` — ячейка пустая.
    shown: Option<Shown>,
    /// Сверстать заново: поменялся текст или тема.
    stale: bool,
    /// Текст поменялся с прошлой вёрстки: сменить плавно.
    changed: bool,
    /// Уже верстали: самое первое содержимое — сразу, без анимации.
    seen: bool,
    /// Прежнее содержимое, пока гаснет, и насколько проявилось новое:
    /// 0 — видно только прежнее, 1 — только новое.
    old: Option<Shown>,
    fade: Tween,
    /// Высота, пока видна: опустевшая держит её, пока гаснет.
    height: f64,
    /// Кончилась ли смена: прежнее больше не рисуется, когда и текст
    /// сменился, и ширина доехала.
    settled: bool,
    /// Где нарисована в последний раз (пустой — не видна).
    rect: Rect,
    hover: Tween,
    pressed: bool,
}

const PAD: f64 = 8.0;
const GAP: f64 = 6.0;

impl Cell {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            glyph: None,
            label: None,
            value: String::new(),
            ink: Ink::Full,
            plain: false,
            reserve: None,
            clickable: false,
            grow: false,
            shown: None,
            stale: true,
            changed: false,
            seen: false,
            old: None,
            fade: Tween::new(1.0),
            height: 0.0,
            settled: true,
            rect: Rect::ZERO,
            hover: Tween::new(0.0),
            pressed: false,
        }
    }

    pub fn label(mut self, label: &str) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn glyph(mut self, glyph: &str) -> Self {
        self.glyph = Some(glyph.into());
        self
    }

    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    pub fn reserve(mut self, widest: &str) -> Self {
        self.reserve = Some(widest.into());
        self
    }

    pub fn clickable(mut self) -> Self {
        self.clickable = true;
        self
    }

    /// Забрать свободное место в ряду (заголовок окна): длинное обрежется.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Поменялся текст: сверстать заново и сменить плавно.
    fn touch(&mut self) {
        self.stale = true;
        self.changed = true;
    }

    /// Новое значение и его заметность. Пустое — ячейки не видно.
    /// `false` — всё как было: перерисовывать нечего.
    pub fn set(&mut self, value: impl Into<String>, ink: Ink) -> bool {
        let value = value.into();
        if value == self.value && ink == self.ink {
            return false;
        }
        self.value = value;
        self.ink = ink;
        self.touch();
        true
    }

    pub fn set_glyph(&mut self, glyph: Option<&str>) -> bool {
        if self.glyph.as_deref() == glyph {
            return false;
        }
        self.glyph = glyph.map(String::from);
        self.touch();
        true
    }

    pub fn set_label(&mut self, label: Option<&str>) -> bool {
        if self.label.as_deref() == label {
            return false;
        }
        self.label = label.map(String::from);
        self.touch();
        true
    }

    /// Точка (координаты поверхности) на ячейке? Для правой и средней
    /// кнопок, которые виджеты не получают.
    pub fn contains(&self, p: Point) -> bool {
        self.rect.contains(p)
    }

    /// Где ячейка нарисована в последний раз: от неё открывается меню.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    fn hidden(&self) -> bool {
        self.value.is_empty() && self.glyph.is_none()
    }

    fn lay_out(&self, cx: &mut Cx) -> Shown {
        let c = &cx.theme.colors;
        let color = match self.ink {
            Ink::Full => c.text,
            Ink::Muted => c.text_muted,
            Ink::Faint => c.text_faint,
            Ink::Signal => c.signal,
        };
        let faint = c.text_faint;
        let style = if self.plain {
            TextStyle::BODY.scale(0.95)
        } else {
            TextStyle::MONO.scale(0.9)
        };
        let mut part = |text: &str, style: TextStyle, color: Rgba| Part {
            text: text.into(),
            color,
            layout: cx.styled(text, style, color),
        };
        let glyph = (self.glyph.as_deref()).map(|g| part(g, TextStyle::SYMBOL.scale(1.35), color));
        let label = (self.label.as_deref()).map(|l| part(l, TextStyle::LABEL, faint));
        let value = (!self.value.is_empty()).then(|| part(&self.value, style, color));
        let reserve = (self.reserve.as_deref())
            .map_or(0.0, |r| f64::from(cx.styled(r, style, color).width()));
        Shown {
            parts: [glyph, label, value],
            reserve,
        }
    }

    /// Сверстать, если что-то поменялось. Поменялся текст — прежнее
    /// гаснет, новое проявляется (`cell.text`); выключено — сразу.
    fn ensure(&mut self, cx: &mut Cx) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let next = (!self.hidden()).then(|| self.lay_out(cx));
        let fade = std::mem::take(&mut self.changed) && self.seen;
        self.seen = true;
        let prev = std::mem::replace(&mut self.shown, next);
        if let Some(shown) = &self.shown {
            self.height = shown.size().1;
        }
        if fade && (prev.is_some() || self.shown.is_some()) {
            let motion = cx.motion("cell", "text", &self.id);
            self.old = prev;
            // Кончилась ли смена, скажет первый же кадр с ней.
            self.settled = false;
            self.fade = Tween::new(0.0);
            self.fade.go(1.0, &motion, cx.now);
        } else {
            // Тема поменялась или первая вёрстка: без смены.
            self.old = None;
            self.fade = Tween::new(1.0);
        }
    }
}

/// Нарисовать часть `part`, которая начинается на `dx` от поля ячейки.
/// Правее `right` (если задано) — не рисовать: длинное значение
/// обрезается краем ячейки, сменяющаяся подпись — едущим за ней значением.
fn draw_part(
    painter: &mut Painter,
    rect: Rect,
    (part, dx): (&Part, f64),
    right: Option<f64>,
    opacity: f64,
) {
    let x = rect.x0 + PAD + dx;
    let y = rect.center().y - part.height() / 2.0;
    match right {
        Some(right) => painter.clipped(Rect::new(x, rect.y0, right.max(x), rect.y1), |p| {
            p.text_faded(&part.layout, x, y, opacity);
        }),
        None => painter.text_faded(&part.layout, x, y, opacity),
    }
}

impl Widget for Cell {
    fn kind(&self) -> &'static str {
        "cell"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.stale = true;
        self.old = None;
    }
    fn grow(&self) -> Grow {
        if self.grow { Grow::X } else { Grow::NONE }
    }
    fn smooth_size(&self) -> bool {
        // Растущая (заголовок) и так забирает всё свободное место.
        !self.grow
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.ensure(cx);
        match &self.shown {
            Some(shown) => shown.size(),
            // Пустая — без ширины, но высоту держит, пока гаснет.
            None => (0.0, self.height),
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.ensure(cx);
        let t = self.fade.value(cx.now).clamp(0.0, 1.0);
        // Насколько ширина доехала от прежней к новой (её ведёт `Ui`,
        // анимацией `cell.size`); не менялась или ячейка растущая (её
        // ширина — от соседей) — как смена текста.
        let width = |s: Option<&Shown>| s.map_or(0.0, |s| s.size().0);
        let (from, to) = (width(self.old.as_ref()), width(self.shown.as_ref()));
        let resizing = cx.resizing();
        let moved = if self.old.is_some() && !self.grow && (to - from).abs() >= 1.0 {
            if resizing {
                ((rect.width() - from) / (to - from)).clamp(0.0, 1.0)
            } else {
                1.0
            }
        } else {
            t
        };
        // Смена кончилась, когда и текст сменился, и ширина доехала.
        self.settled = t >= 1.0 && !resizing;
        let old = self.old.as_ref().filter(|_| !self.settled);
        // Опустевшая, пока гаснет, рисуется, но щёлкнуть по ней уже нельзя.
        self.rect = if self.shown.is_some() {
            rect
        } else {
            Rect::ZERO
        };
        if self.shown.is_none() && old.is_none() {
            return;
        }
        let hover = self.hover.value(cx.now);
        if hover > 0.0 && self.clickable && self.shown.is_some() {
            let c = cx.theme.colors.surface_hover.fade(hover);
            painter.fill(rect, cx.theme.shape.radius, c);
        }
        let edge = rect.x1 - PAD;
        let clip = |i: usize| (i == VALUE).then_some(edge);
        let new = self.shown.as_ref().map(Shown::placed).unwrap_or_default();
        let Some(old) = old else {
            // Прежнего нет (ячейка появилась) — новое проявляется.
            for (i, part) in new.into_iter().enumerate() {
                if let Some(part) = part {
                    draw_part(painter, rect, part, clip(i), t);
                }
            }
            return;
        };
        // Смена: что не поменялось — один раз, целиком, а сдвинулось —
        // едет вместе с краем ячейки (часы, когда дата стала длинной).
        let pairs: Vec<_> = old.placed().into_iter().zip(new).collect();
        let kept: Vec<Option<(&Part, f64)>> = (pairs.iter())
            .map(|&(was, now)| match (was, now) {
                (Some((a, ax)), Some((b, bx))) if a.text == b.text && a.color == b.color => {
                    Some((b, ax + (bx - ax) * moved))
                }
                _ => None,
            })
            .collect();
        for (i, &(was, now)) in pairs.iter().enumerate() {
            if let Some(part) = kept[i] {
                draw_part(painter, rect, part, clip(i), 1.0);
                continue;
            }
            // Остальное: прежнее гаснет, новое проявляется — левее того,
            // что едет следом, чтобы не лечь на него.
            let next = (kept[i + 1..].iter().flatten())
                .map(|&(_, x)| rect.x0 + PAD + x - GAP)
                .next();
            let right = match (clip(i), next) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(was) = was {
                draw_part(painter, rect, was, right, 1.0 - t);
            }
            if let Some(now) = now {
                draw_part(painter, rect, now, right, t);
            }
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let motion = cx.motion("cell", "hover", &self.id);
        match input {
            // Подложка — только у тех, по которым щёлкают.
            Input::Enter(_) if self.clickable => self.hover.go(1.0, &motion, cx.now),
            Input::Enter(_) => {}
            Input::Leave => {
                self.pressed = false;
                self.hover.go(0.0, &motion, cx.now);
            }
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                let clicked = std::mem::take(&mut self.pressed) && rect.contains(p);
                // Опустевшая гаснет — по ней уже не щёлкнуть.
                let clicked = clicked && self.clickable && !self.hidden();
                return clicked.then_some(Response::Clicked);
            }
            Input::Scroll(steps) => return Some(Response::Changed(steps)),
            Input::Move(_) => {}
        }
        None
    }
    fn tracks_motion(&self) -> bool {
        // Подсветка — по входу и выходу, движение внутри ничего не меняет.
        false
    }
    fn tracks_hover(&self) -> bool {
        // Без щелчка подсветки нет: вход и выход мыши кадра не стоят.
        self.clickable
    }
    fn animating(&mut self, now: Duration) -> bool {
        let fading = self.fade.moving(now);
        if !fading && self.settled {
            self.old = None;
        }
        self.hover.moving(now) | fading
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(if self.clickable {
            Role::Button
        } else {
            Role::Label
        });
        let text = [self.label.as_deref(), Some(self.value.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        node.set_label(text);
        if self.clickable {
            node.add_action(Action::Click);
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &accesskit::ActionRequest) -> Option<Response> {
        (self.clickable && request.action == Action::Click).then_some(Response::Clicked)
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
    const W: u16 = 400;
    const H: u16 = 30;

    /// Ряд, как на панели: VPN (пока пустой), процессор и звук.
    fn bar(theme: Theme) -> Ui {
        let mut ui = Ui::new(theme, "test");
        ui.push(Cell::new("vpn").label("vpn"))
            .push(Cell::new("cpu").label("cpu").reserve("100%"))
            .push(Cell::new("audio").label("vol").clickable());
        ui.resize(f64::from(W), f64::from(H));
        ui.get_mut::<Cell>("cpu").unwrap().set("7%", Ink::Full);
        ui.get_mut::<Cell>("audio").unwrap().set("40%", Ink::Full);
        ui
    }

    fn frame(ui: &mut Ui, now: Duration) {
        let mut painter = Painter::new();
        painter.begin(W, H, 1.0);
        ui.paint(&mut painter, now);
    }

    fn rect(ui: &mut Ui, id: &str) -> Rect {
        ui.get_mut::<Cell>(id).unwrap().rect()
    }

    fn length(ui: &Ui, what: &str, id: &str) -> Duration {
        ui.theme.motion("cell", what, id).length()
    }

    #[test]
    fn first_text_is_there_at_once() {
        let mut ui = bar(Theme::default());
        frame(&mut ui, Duration::ZERO);
        assert!(!ui.animating(Duration::ZERO), "первый кадр — без смены");
        assert!(rect(&mut ui, "cpu").width() > 0.0);
        assert_eq!(rect(&mut ui, "vpn"), Rect::ZERO, "пустая не видна");
    }

    #[test]
    fn new_text_fades_and_then_sleeps() {
        let mut ui = bar(Theme::default());
        frame(&mut ui, Duration::ZERO);
        let before = rect(&mut ui, "cpu");
        let cell = ui.get_mut::<Cell>("cpu").unwrap();
        assert!(!cell.set("7%", Ink::Full), "тот же текст — ничего");
        assert!(cell.set("12%", Ink::Full));
        let start = Duration::from_secs(1);
        let len = length(&ui, "text", "cpu");
        assert!(len >= 100 * MS && len <= 160 * MS, "короткая: {len:?}");
        frame(&mut ui, start);
        assert!(ui.animating(start), "смена началась");
        frame(&mut ui, start + len / 2);
        assert!(ui.animating(start + len / 2));
        frame(&mut ui, start + len);
        assert!(!ui.animating(start + len), "кончилась — кадров больше нет");
        assert_eq!(rect(&mut ui, "cpu"), before, "место занято заранее");
    }

    #[test]
    fn appearing_cell_pushes_neighbours_smoothly() {
        let mut ui = bar(Theme::default());
        frame(&mut ui, Duration::ZERO);
        let cpu = rect(&mut ui, "cpu");
        let cell = ui.get_mut::<Cell>("vpn").unwrap();
        cell.set_glyph(Some("🜔"));
        cell.set("wg0", Ink::Full);
        let start = Duration::from_secs(1);
        let len = length(&ui, "size", "vpn");
        frame(&mut ui, start);
        assert!(ui.animating(start));
        assert!(rect(&mut ui, "vpn").width() < 1.0, "растёт с нуля");
        frame(&mut ui, start + len / 2);
        let (vpn, moved) = (rect(&mut ui, "vpn"), rect(&mut ui, "cpu"));
        frame(&mut ui, start + len);
        let (full, end) = (rect(&mut ui, "vpn"), rect(&mut ui, "cpu"));
        assert!(!ui.animating(start + len), "доехала — кадров больше нет");
        assert!(
            vpn.width() > 1.0 && vpn.width() < full.width(),
            "на середине {vpn:?}, в конце {full:?}"
        );
        assert!(moved.x0 > cpu.x0 && moved.x0 < end.x0, "сосед едет");
        assert_eq!(end.x0 - cpu.x0, full.width(), "и доезжает");

        // Опустела — гаснет и схлопывается.
        let cell = ui.get_mut::<Cell>("vpn").unwrap();
        cell.set_glyph(None);
        cell.set("", Ink::Full);
        let gone = start * 2;
        frame(&mut ui, gone);
        assert!(ui.animating(gone));
        frame(&mut ui, gone + len);
        assert!(!ui.animating(gone + len));
        assert_eq!(rect(&mut ui, "cpu"), cpu, "сосед вернулся");
    }

    #[test]
    fn motion_off_puts_everything_in_place_at_once() {
        let theme = Theme::parse(Some("[motion.cell]\nenabled = false\n")).unwrap();
        let mut ui = bar(theme);
        frame(&mut ui, Duration::ZERO);
        let cpu = rect(&mut ui, "cpu");
        let cell = ui.get_mut::<Cell>("vpn").unwrap();
        cell.set("wg0", Ink::Full);
        frame(&mut ui, MS);
        assert!(!ui.animating(MS), "ни смены, ни ширины");
        let vpn = rect(&mut ui, "vpn");
        assert!(vpn.width() > 0.0);
        assert!(rect(&mut ui, "cpu").x0 > cpu.x0, "сосед сразу на месте");
    }

    #[test]
    fn kept_part_rides_the_width_even_without_text_fade() {
        // Смена текста выключена, ширина едет: подпись длиннее, значение
        // то же — оно едет с краем всю анимацию ширины, а не прыгает.
        let theme = Theme::parse(Some("[motion.\"cell.text\"]\nenabled = false\n")).unwrap();
        let mut ui = bar(theme);
        frame(&mut ui, Duration::ZERO);
        let cell = ui.get_mut::<Cell>("cpu").unwrap();
        assert!(cell.set_label(Some("процессор")));
        let start = Duration::from_secs(1);
        let len = length(&ui, "size", "cpu");
        for now in [start, start + len / 2] {
            frame(&mut ui, now);
            assert!(ui.animating(now));
            let cell = ui.get_mut::<Cell>("cpu").unwrap();
            assert!(cell.old.is_some(), "прежнее держится, пока ширина едет");
        }
        frame(&mut ui, start + len);
        assert!(!ui.animating(start + len), "доехала — кадров больше нет");
        assert!(ui.get_mut::<Cell>("cpu").unwrap().old.is_none());
    }

    #[test]
    fn only_clickable_cells_light_up() {
        let mut ui = bar(Theme::default());
        frame(&mut ui, Duration::ZERO);
        let p = rect(&mut ui, "cpu").center();
        ui.pointer(Input::Enter(p), MS);
        assert!(!ui.pointer_changed(), "по процессору не щёлкают");
        assert!(!ui.animating(MS));
        let p = rect(&mut ui, "audio").center();
        ui.pointer(Input::Move(p), 2 * MS);
        assert!(ui.pointer_changed());
        assert!(ui.animating(3 * MS), "подсветка плавная");
        let len = length(&ui, "hover", "audio");
        assert!(!ui.animating(2 * MS + len));
    }
}
