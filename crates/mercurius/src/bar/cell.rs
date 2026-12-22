//! Ячейка панели: мелкая метка прописными (СЕТЬ, ЦП) и значение
//! моноширинным на одной базовой линии, иногда со знаком впереди. У окна и
//! часов — свой вид ([`Look`]). Под мышью — лёгкая подложка, если по ячейке
//! щёлкают (`cell.hover`); щелчок — `Clicked`, колесо — `Changed(шаги)`.
//!
//! Промежутки между модулями ячейки держат сами, по половине с каждой
//! стороны: схлопнулась ячейка — нет и промежутка. По высоте ячейка — во
//! всю плашку: промахнуться мимо модуля сверху или снизу нельзя.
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
    widget::{Cx, Grow, Input, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Насколько заметно значение.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    /// Главное: знак, часы.
    Strong,
    #[default]
    Full,
    Muted,
    Faint,
    /// Тревога: единственный цвет темы.
    Signal,
}

impl Ink {
    pub fn color(self, cx: &Cx) -> Rgba {
        let c = &cx.theme.colors;
        match self {
            Ink::Strong => c.text_strong,
            Ink::Full => c.text,
            Ink::Muted => c.text_muted,
            Ink::Faint => c.text_faint,
            Ink::Signal => c.signal,
        }
    }
}

/// Как одеты части ячейки: шрифты, цвета, порядок и промежуток.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    label: TextStyle,
    label_ink: Ink,
    value: TextStyle,
    /// Размер знака, доля размера шрифта темы.
    glyph: f32,
    /// Цвет знака; `None` — как у значения.
    glyph_ink: Option<Ink>,
    /// Между частями.
    gap: f64,
    /// Слева направо: значение, метка, знак — а не наоборот.
    value_first: bool,
    /// Метка и значение — на одной базовой линии, иначе — по центру.
    baseline: bool,
}

impl Look {
    /// Модуль: знак, метка, значение.
    pub const MODULE: Self = Self {
        label: TextStyle::LABEL,
        label_ink: Ink::Faint,
        value: TextStyle::MONO,
        glyph: 1.15,
        glyph_ink: None,
        gap: 7.0,
        value_first: false,
        baseline: true,
    };
    /// Знак слева, крупнее остальных.
    pub const SIGIL: Self = Self {
        glyph: 1.31,
        ..Self::MODULE
    };
    /// Значение — фраза обычным шрифтом (плеер).
    pub const PHRASE: Self = Self {
        value: TextStyle::BODY,
        ..Self::MODULE
    };
    /// Окно: программа — средним весом, рядом заголовок.
    pub const WINDOW: Self = Self {
        label: TextStyle {
            weight: 500.0,
            ..TextStyle::BODY
        },
        label_ink: Ink::Full,
        value: TextStyle::BODY,
        gap: 8.0,
        ..Self::MODULE
    };
    /// Часы: время, дата меткой, знак дня.
    pub const CLOCK: Self = Self {
        label: TextStyle {
            spacing: 0.22,
            ..TextStyle::LABEL
        },
        value: TextStyle {
            scale: 1.0,
            weight: 500.0,
            ..TextStyle::MONO
        },
        glyph: 1.08,
        glyph_ink: Some(Ink::Muted),
        gap: 12.0,
        value_first: true,
        baseline: false,
        ..Self::MODULE
    };
}

/// Часть ячейки — знак, метка или значение: текст, цвет и вёрстка.
struct Part {
    text: String,
    color: Rgba,
    layout: Layout<Rgba>,
    /// Без разрядки после последней буквы.
    width: f64,
    /// Знак: стоит по центру сам, не на базовой линии.
    glyph: bool,
}

impl Part {
    fn new(cx: &mut Cx, text: &str, style: TextStyle, color: Rgba, glyph: bool) -> Self {
        let layout = cx.styled(text, style, color);
        let tail = f64::from(style.spacing * style.scale * cx.theme.font.size);
        Self {
            text: text.into(),
            color,
            width: (f64::from(layout.width()) - tail).max(0.0),
            layout,
            glyph,
        }
    }

    fn height(&self) -> f64 {
        f64::from(self.layout.height())
    }

    /// Базовая линия, от верха вёрстки.
    fn baseline(&self) -> f64 {
        (self.layout.lines().next()).map_or(self.height(), |l| f64::from(l.metrics().baseline))
    }
}

/// Часть на своём месте: от левого края содержимого ячейки и от середины
/// её высоты.
#[derive(Clone, Copy)]
struct Spot<'a> {
    part: &'a Part,
    x: f64,
    y: f64,
}

/// Свёрстанное содержимое, слева направо, и ширина, меньше которой
/// значению не бывать.
struct Shown {
    parts: [Option<Part>; 3],
    /// Которая из частей — значение.
    value: usize,
    reserve: f64,
    /// Между частями и по краям ячейки.
    gap: f64,
    pad: f64,
    /// Метка и значение — на одной базовой линии.
    baseline: bool,
}

impl Shown {
    fn width_of(&self, i: usize, part: &Part) -> f64 {
        if i == self.value {
            part.width.max(self.reserve)
        } else {
            part.width
        }
    }

    /// Части на своих местах.
    fn placed(&self) -> [Option<Spot<'_>>; 3] {
        // Базовую линию задаёт значение (нет его — метка), стоя по центру.
        let main = (self.parts[self.value].as_ref())
            .or_else(|| self.parts.iter().flatten().find(|p| !p.glyph))
            .filter(|_| self.baseline)
            .map(|p| p.baseline() - p.height() / 2.0);
        let mut out = [None; 3];
        let mut x = 0.0;
        for (i, part) in self.parts.iter().enumerate() {
            let Some(part) = part else { continue };
            let y = match main {
                Some(line) if !part.glyph => line - part.baseline(),
                _ => -part.height() / 2.0,
            };
            out[i] = Some(Spot { part, x, y });
            x += self.width_of(i, part) + self.gap;
        }
        out
    }

    fn size(&self) -> (f64, f64) {
        let mut w = self.pad * 2.0;
        let mut h: f64 = 0.0;
        let mut count = 0;
        for (i, part) in self.parts.iter().enumerate() {
            let Some(part) = part else { continue };
            w += self.width_of(i, part);
            h = h.max(part.height());
            count += 1;
        }
        w += self.gap * f64::from((count - 1).max(0));
        (w.ceil(), h.ceil() + 6.0)
    }
}

pub struct Cell {
    id: String,
    look: Look,
    glyph: Option<String>,
    label: Option<String>,
    value: String,
    ink: Ink,
    /// Не короче этого (часы, проценты — соседи не скачут).
    reserve: Option<String>,
    clickable: bool,
    /// Уступить место, когда в ряду тесно (заголовок окна): обрежется.
    shrink: bool,
    /// Половина промежутка между модулями: своя с каждой стороны.
    pad: f64,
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

/// Промежуток, пока его не задали ([`Cell::pad`]), — половина.
const PAD: f64 = 8.0;
/// Высота подложки под мышью: сама ячейка — во всю плашку.
const HOVER: f64 = 20.0;

/// Подложка под мышью в ячейке `rect`: ниже самой ячейки, посередине.
pub fn hover_rect(rect: Rect) -> Rect {
    let half = HOVER.min(rect.height()) / 2.0;
    let y = rect.center().y;
    Rect::new(rect.x0, y - half, rect.x1, y + half)
}

impl Cell {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            look: Look::MODULE,
            glyph: None,
            label: None,
            value: String::new(),
            ink: Ink::Full,
            reserve: None,
            clickable: false,
            shrink: false,
            pad: PAD,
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

    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// Поле слева и справа — половина промежутка до соседа.
    pub fn pad(mut self, pad: f64) -> Self {
        self.pad = pad;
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

    /// Сжаться, когда в ряду тесно (заголовок окна): длинное обрежется.
    pub fn shrink(mut self) -> Self {
        self.shrink = true;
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

    /// Есть что показать? Пустая — не видна.
    pub fn visible(&self) -> bool {
        !self.value.is_empty() || self.glyph.is_some()
    }

    fn lay_out(&self, cx: &mut Cx) -> Shown {
        let look = self.look;
        let ink = self.ink.color(cx);
        let glyph = self.glyph.as_deref().map(|g| {
            let color = look.glyph_ink.map_or(ink, |i| i.color(cx));
            Part::new(cx, g, TextStyle::SYMBOL.scale(look.glyph), color, true)
        });
        let label = self.label.as_deref().map(|l| {
            let color = look.label_ink.color(cx);
            Part::new(cx, l, look.label, color, false)
        });
        let value =
            (!self.value.is_empty()).then(|| Part::new(cx, &self.value, look.value, ink, false));
        let reserve = (self.reserve.as_deref())
            .map_or(0.0, |r| Part::new(cx, r, look.value, ink, false).width);
        let (parts, value) = if look.value_first {
            ([value, label, glyph], 0)
        } else {
            ([glyph, label, value], 2)
        };
        Shown {
            parts,
            value,
            reserve,
            gap: look.gap,
            pad: self.pad,
            baseline: look.baseline,
        }
    }

    /// Сверстать, если что-то поменялось. Поменялся текст — прежнее
    /// гаснет, новое проявляется (`cell.text`); выключено — сразу.
    fn ensure(&mut self, cx: &mut Cx) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let next = self.visible().then(|| self.lay_out(cx));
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

/// Нарисовать часть на её месте в ячейке `rect`, содержимое которой
/// начинается с `left`. Правее `right` (если задано) — не рисовать: длинное
/// значение обрезается краем ячейки, сменяющаяся метка — едущим за ней
/// значением.
fn draw_part(
    painter: &mut Painter,
    rect: Rect,
    left: f64,
    spot: Spot,
    right: Option<f64>,
    opacity: f64,
) {
    let (x, y) = (left + spot.x, rect.center().y + spot.y);
    let layout = &spot.part.layout;
    match right {
        Some(right) => painter.clipped(Rect::new(x, rect.y0, right.max(x), rect.y1), |p| {
            p.text_faded(layout, x, y, opacity);
        }),
        None => painter.text_faded(layout, x, y, opacity),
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
        Grow {
            shrink: self.shrink,
            ..Grow::Y
        }
    }
    fn smooth_size(&self) -> bool {
        true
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
        // анимацией `cell.size`); не менялась или ячейка сжимается (её
        // ширина — ещё и от соседей) — как смена текста.
        let width = |s: Option<&Shown>| s.map_or(0.0, |s| s.size().0);
        let (from, to) = (width(self.old.as_ref()), width(self.shown.as_ref()));
        let resizing = cx.resizing();
        let moved = if self.old.is_some() && !self.shrink && (to - from).abs() >= 1.0 {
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
            painter.fill(hover_rect(rect), cx.theme.shape.radius, c);
        }
        let (left, edge) = (rect.x0 + self.pad, rect.x1 - self.pad);
        // Значение — не дальше края; сжатая ячейка обрезает и метку.
        let value = self.shown.as_ref().or(old).map(|s| s.value);
        let clip = |i: usize| (self.shrink || Some(i) == value).then_some(edge);
        let new = self.shown.as_ref().map(Shown::placed).unwrap_or_default();
        let Some(old) = old else {
            // Прежнего нет (ячейка появилась) — новое проявляется.
            for (i, part) in new.into_iter().enumerate() {
                if let Some(part) = part {
                    draw_part(painter, rect, left, part, clip(i), t);
                }
            }
            return;
        };
        // Смена: что не поменялось — один раз, целиком, а сдвинулось —
        // едет вместе с краем ячейки (часы, когда дата стала длинной).
        let pairs: Vec<_> = old.placed().into_iter().zip(new).collect();
        let kept: Vec<Option<Spot>> = (pairs.iter())
            .map(|&(was, now)| match (was, now) {
                (Some(a), Some(b)) if a.part.text == b.part.text => {
                    let x = a.x + (b.x - a.x) * moved;
                    (a.part.color == b.part.color).then_some(Spot { x, ..b })
                }
                _ => None,
            })
            .collect();
        for (i, &(was, now)) in pairs.iter().enumerate() {
            if let Some(part) = kept[i] {
                draw_part(painter, rect, left, part, clip(i), 1.0);
                continue;
            }
            // Остальное: прежнее гаснет, новое проявляется — левее того,
            // что едет следом, чтобы не лечь на него.
            let next = (kept[i + 1..].iter().flatten())
                .map(|spot| left + spot.x - self.look.gap)
                .next();
            let right = match (clip(i), next) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(was) = was {
                draw_part(painter, rect, left, was, right, 1.0 - t);
            }
            if let Some(now) = now {
                draw_part(painter, rect, left, now, right, t);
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
                let clicked = clicked && self.clickable && self.visible();
                return clicked.then_some(Response::Clicked);
            }
            Input::Scroll(Scroll { steps, .. }) => return Some(Response::Changed(steps)),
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

    /// Где у частей базовая линия — от середины ячейки.
    fn baselines(ui: &mut Ui, id: &str) -> Vec<f64> {
        let shown = ui.get_mut::<Cell>(id).unwrap().shown.as_ref().unwrap();
        (shown.placed().iter().flatten())
            .map(|s| s.y + s.part.baseline())
            .collect()
    }

    #[test]
    fn label_and_value_share_a_baseline() {
        let mut ui = bar(Theme::default());
        frame(&mut ui, Duration::ZERO);
        let [label, value] = baselines(&mut ui, "cpu")[..] else {
            panic!("метка и значение")
        };
        assert!((label - value).abs() < 1e-6, "{label} и {value}");
        // Значение — ровно по центру ячейки, метка — ниже его верха.
        let shown = ui.get_mut::<Cell>("cpu").unwrap().shown.as_ref().unwrap();
        let [_, Some(label), Some(value)] = shown.placed() else {
            panic!()
        };
        assert!((value.y + value.part.height() / 2.0).abs() < 1e-6);
        assert!(label.y > value.y);
        assert_eq!(value.x, label.part.width + Look::MODULE.gap);
    }

    #[test]
    fn clock_puts_time_first_and_centers_the_rest() {
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Cell::new("clock").look(Look::CLOCK).reserve("00:00"));
        ui.resize(f64::from(W), f64::from(H));
        let cell = ui.get_mut::<Cell>("clock").unwrap();
        cell.set("21:22", Ink::Strong);
        cell.set_label(Some("пт 18 дек"));
        cell.set_glyph(Some("♀"));
        frame(&mut ui, Duration::ZERO);
        let cell = ui.get_mut::<Cell>("clock").unwrap();
        let shown = cell.shown.as_ref().unwrap();
        let texts: Vec<(&str, bool)> = (shown.placed().iter().flatten())
            .map(|s| {
                let centered = (s.y + s.part.height() / 2.0).abs() < 1e-6;
                (s.part.text.as_str(), centered)
            })
            .collect();
        assert_eq!(texts, [("21:22", true), ("пт 18 дек", true), ("♀", true)]);
    }

    #[test]
    fn shrunk_title_keeps_its_place() {
        // Заголовок длиннее ряда: ячейка — до края, сосед слева цел.
        let mut ui = Ui::new(Theme::default(), "test");
        ui.push(Cell::new("cpu"));
        ui.push(Cell::new("title").look(Look::WINDOW).shrink());
        ui.resize(f64::from(W), f64::from(H));
        ui.get_mut::<Cell>("cpu").unwrap().set("7%", Ink::Full);
        let title = ui.get_mut::<Cell>("title").unwrap();
        title.set("очень длинный заголовок ".repeat(20), Ink::Faint);
        title.set_label(Some("foot"));
        frame(&mut ui, Duration::ZERO);
        let (cpu, title) = (rect(&mut ui, "cpu"), rect(&mut ui, "title"));
        assert!(cpu.width() > 20.0);
        assert_eq!(title.x1, f64::from(W) - ui.theme.shape.padding);
        // Заголовок короткий — ровно по себе.
        let short = ui.get_mut::<Cell>("title").unwrap();
        short.set("нет", Ink::Faint);
        let later = Duration::from_secs(1);
        frame(&mut ui, later);
        assert!(ui.animating(later), "ширина едет — и плашка с ней");
        frame(&mut ui, later * 2);
        assert!(rect(&mut ui, "title").width() < 100.0);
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
