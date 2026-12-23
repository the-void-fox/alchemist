//! Экран блокировки на одном мониторе — один виджет во всю поверхность,
//! как рисунок обоев. Круг — тот же, что у `mercurius wallpaper`
//! (`crate::sign`), только в середине — знак дня. Вид `center`: круг по
//! центру, внутри знак дня, часы, дата и поле. Вид `side`: круг на месте
//! обоев, знак дня в его середине, часы и поле колонкой слева. Размеры —
//! по макету 2560×1440: у частей внутри круга — от его радиуса, у
//! остального — от меньшей стороны экрана.
//!
//! Что показывать, у всех мониторов общее ([`State`]): программа меняет его
//! и просит перерисовать поверхности. Поле, плеер, питание и уведомления —
//! только на мониторе с курсором; на остальных — круг и часы.

use std::{
    any::Any,
    cell::RefCell,
    f64::consts::TAU,
    rc::Rc,
    time::{Duration, Instant},
};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    text::{Figures, TextStyle, ink_bounds},
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{BezPath, Point, Rect, Vec2};

use super::{
    Config, LockLayout, Notifications,
    build::{Build, Frame},
    day::Day,
    field::{Field, Phase},
};
use crate::{
    clock::Time,
    sign::{BELT, Look, Parts, SignArt, SignKind, TICK, Turn, sign_path, sign_stroke},
};

/// Что играет — для плеера внизу слева.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    /// Как плеер себя называет.
    pub label: String,
    pub playing: bool,
    pub length: Option<Duration>,
    /// Где была песня и когда это узнали.
    pub position: Option<(Duration, Instant)>,
}

impl Track {
    /// Сколько прошло к `at`: пока играет — по часам, не дальше длины.
    pub fn elapsed(&self, at: Instant) -> Option<Duration> {
        let (position, asked) = self.position?;
        let gone = if self.playing {
            position + at.saturating_duration_since(asked)
        } else {
            position
        };
        Some(self.length.map_or(gone, |length| gone.min(length)))
    }

    /// Время под названием: с секундами — «2:14 / 5:40» (кадр и так раз в
    /// секунду), без них — только длина: место в песне устарело бы за
    /// минуту между кадрами.
    pub fn time_text(&self, seconds: bool, at: Instant) -> Option<String> {
        let length = self.length.map(mmss);
        match (seconds, self.elapsed(at), length) {
            (true, Some(gone), Some(length)) => Some(format!("{} / {length}", mmss(gone))),
            (true, Some(gone), None) => Some(mmss(gone)),
            (_, _, length) => length,
        }
    }
}

/// «2:14», «1:02:03».
fn mmss(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// «3 уведомления».
pub fn notifications_text(n: usize) -> String {
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => "уведомлений",
        (1, _) => "уведомление",
        (2..=4, _) => "уведомления",
        _ => "уведомлений",
    };
    format!("{n} {word}")
}

/// Не длиннее `max` знаков, обрезанное — с «…».
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.into();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Общее для всех мониторов.
pub struct State {
    pub config: Config,
    pub field: Field,
    pub time: Time,
    /// «21:04» — когда заперли.
    pub locked_at: String,
    /// Имя сеанса в углу: «ALCHEMIST».
    pub title: String,
    pub track: Option<Track>,
    /// Пропущено уведомлений.
    pub missed: usize,
    /// Кнопка питания, которую нажали раз и ждут второго (номер в
    /// `config.power`).
    pub armed: Option<usize>,
    /// Монитор с полем: тот, где курсор.
    pub primary: Option<String>,
    /// Насколько видно всё, кроме круга: появление и уход.
    pub shown: Tween,
    /// Появление ждёт первого кадра: до него время не считается.
    pub enter_pending: bool,
    /// Появление «построением», пока идёт.
    pub build: Build,
    /// Поворот крупной шкалы, в делениях.
    pub turn: Tween,
    /// Пароль не подошёл: 0 → 1 — вздрог и стирание ромбов.
    pub shake: Tween,
    /// Когда пароль ушёл на проверку: капля бежит от этого мгновения.
    pub checking_since: Duration,
}

impl State {
    pub fn new(config: Config, time: Time, title: String) -> Self {
        Self {
            config,
            field: Field::new(),
            locked_at: time.clock(false),
            time,
            title,
            track: None,
            missed: 0,
            armed: None,
            primary: None,
            shown: Tween::new(0.0),
            enter_pending: true,
            build: Build::default(),
            turn: Tween::new(0.0),
            shake: Tween::new(1.0),
            checking_since: Duration::ZERO,
        }
    }
}

/// Куда нажали.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Previous,
    PlayPause,
    Next,
    /// Кнопка питания: номер в `power`.
    Power(usize),
}

impl Hit {
    /// Число для `Response::Activated`.
    pub fn code(self) -> usize {
        match self {
            Self::Previous => 0,
            Self::PlayPause => 1,
            Self::Next => 2,
            Self::Power(i) => 10 + i,
        }
    }

    pub fn from_code(code: usize) -> Option<Self> {
        match code {
            0 => Some(Self::Previous),
            1 => Some(Self::PlayPause),
            2 => Some(Self::Next),
            10.. => Some(Self::Power(code - 10)),
            _ => None,
        }
    }
}

/// Что рисуем в этом кадре: снимок [`State`].
struct View<'a> {
    config: &'a Config,
    time: Time,
    day: Day,
    /// Насколько видно всё, кроме круга.
    shown: f64,
    turn: f64,
    shake: f64,
    checking_since: Duration,
    title: &'a str,
    locked_at: &'a str,
    track: Option<&'a Track>,
    missed: usize,
    armed: Option<usize>,
}

/// Где круг на этом мониторе и какие у него части: как у обоев.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub position: f64,
    pub size: f64,
    pub motto: bool,
    pub construction: bool,
    pub grain: bool,
    pub margin_note: bool,
    /// Тексты, углы и зерно — тоже как у обоев.
    pub look: Look,
}

/// Для чего построен круг.
#[derive(Clone, Copy, PartialEq)]
struct ArtKey {
    big: f64,
    size: (f64, f64),
    sign: SignKind,
    parts: Parts,
}

pub struct Screen {
    id: String,
    output: String,
    state: Rc<RefCell<State>>,
    place: Place,
    art: Option<(ArtKey, SignArt)>,
    /// Что можно нажать и где — с прошлого кадра.
    hits: Vec<(Rect, Hit)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    /// Анимации с прошлого кадра: `animating` по ним знает, ждать ли.
    dot: Duration,
    check: Motion,
    /// Где легли часы, дата и день в прошлом кадре — для проверок.
    #[cfg(test)]
    inked: Option<Inked>,
}

/// Часы — в размерах текста темы (`font.size`). Высота цифр как в макете
/// 2560×1440 при font.size = 13: по центру круга ≈ 93 точки (шрифт ≈ 140),
/// колонкой слева ≈ 118 (шрифт ≈ 180). Макет рисован цифрами «старого
/// стиля» в 220 и 280: у 1 и 2 они высотой со строчную; прописные той же
/// высоты — в ⅔ размера.
const CLOCK_CENTER: f64 = 10.8;
const CLOCK_SIDE: f64 = 13.8;
/// Дата — не ближе этой доли размера часов под низом цифр.
const DATE_GAP: f64 = 0.15;

/// Краска часов, даты и строки дня на экране и размер часов.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
struct Inked {
    clock: Rect,
    date: Rect,
    line: Rect,
    size: f64,
}

/// Где краска у вёрстки, поставленной левым верхним углом в `x`, `y`; без
/// контуров (нет шрифта) — рамка вёрстки.
fn inked(layout: &Layout<Rgba>, x: f64, y: f64) -> Rect {
    match ink_bounds(layout) {
        Some(ink) => ink + Vec2::new(x, y),
        None => Rect::new(x, y, x + width(layout), y + height(layout)),
    }
}

/// Перо текста: стиль темы, размер и разрядка в точках.
fn style(cx: &Cx, base: TextStyle, px: f64, spacing: f64, weight: f32) -> TextStyle {
    let size = f64::from(cx.theme.font.size).max(1.0);
    TextStyle {
        scale: (px / size) as f32,
        spacing: if px > 0.0 { (spacing / px) as f32 } else { 0.0 },
        weight,
        ..base
    }
}

/// Метка: моноширинный, прописными, вразрядку.
fn tag(cx: &mut Cx, text: &str, px: f64, spacing: f64, color: Rgba) -> Layout<Rgba> {
    let st = style(cx, TextStyle::TAG, px, spacing, 400.0).upper();
    cx.styled(text, st, color)
}

fn width(layout: &Layout<Rgba>) -> f64 {
    f64::from(layout.width())
}

fn height(layout: &Layout<Rgba>) -> f64 {
    f64::from(layout.height())
}

fn baseline(layout: &Layout<Rgba>) -> f64 {
    layout
        .lines()
        .next()
        .map_or(height(layout), |l| f64::from(l.metrics().baseline))
}

/// Текст серединой строки на высоте `cy`.
fn put(p: &mut Painter, layout: &Layout<Rgba>, x: f64, cy: f64, alpha: f64) {
    p.text_faded(layout, x, cy - height(layout) / 2.0, alpha);
}

fn diamond(c: Point, r: f64) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((c.x, c.y - r));
    path.line_to((c.x + r, c.y));
    path.line_to((c.x, c.y + r));
    path.line_to((c.x - r, c.y));
    path.close_path();
    path
}

impl Screen {
    pub fn new(output: &str, state: Rc<RefCell<State>>, place: Place) -> Self {
        Self {
            id: "screen".into(),
            output: output.into(),
            state,
            place,
            art: None,
            hits: Vec::new(),
            hover: None,
            pressed: None,
            dot: Duration::ZERO,
            check: Motion::default(),
            #[cfg(test)]
            inked: None,
        }
    }

    pub fn set_place(&mut self, place: Place) {
        if place != self.place {
            self.place = place;
            self.art = None;
        }
    }

    fn hit(&self, at: Point) -> Option<Hit> {
        (self.hits.iter())
            .find(|(rect, _)| rect.contains(at))
            .map(|(_, hit)| *hit)
    }

    /// Круг: тот же, что на обоях, в середине — знак дня (вид `side`).
    fn paint_circle(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        rect: Rect,
        view: &View,
        frame: &Frame,
    ) {
        let side = view.config.layout == LockLayout::Side;
        let (center, big) = self.circle(rect, side);
        let parts = Parts {
            sign: side && view.config.day_sign,
            motto: self.place.motto,
            construction: side && self.place.construction,
            // По центру поверх круга — часы и поле: построения нет, оси
            // остаются.
            axes: !side || self.place.construction,
            grain: self.place.grain,
            margin_note: self.place.margin_note,
            caption: false,
        };
        let key = ArtKey {
            big,
            size: (rect.width(), rect.height()),
            sign: view.day.sign,
            parts,
        };
        if self.art.as_ref().is_none_or(|(k, _)| *k != key) {
            let art = SignArt::new(
                cx,
                view.day.sign,
                0,
                big,
                (rect.width(), rect.height()),
                parts,
                &self.place.look,
            );
            self.art = Some((key, art));
        }
        if let Some((_, art)) = &self.art {
            let turn = Turn {
                small: 0.0,
                large: view.turn * TICK,
            };
            let colors = &cx.theme.colors;
            let (sign, ring) = (view.shown * frame.sign().0, frame.ring());
            art.paint_drawn(painter, colors, rect, center, turn, sign, ring);
        }
    }

    /// Середина круга и радиус его внешнего кольца.
    fn circle(&self, rect: Rect, side: bool) -> (Point, f64) {
        let position = if side { self.place.position } else { 0.5 };
        let center = Point::new(
            rect.x0 + rect.width() * position.clamp(0.0, 1.0),
            rect.center().y,
        );
        let side = rect.width().min(rect.height());
        (
            center,
            (side * self.place.size.clamp(0.1, 1.5) / 2.0).round(),
        )
    }

    /// Часы, дата и день: по центру круга (`center`) или колонкой слева.
    /// Цифры — прописные одной ширины: у Cormorant по умолчанию 4 и 7
    /// спускаются под строку, на дату.
    fn paint_clock(&mut self, cx: &mut Cx, p: &mut Painter, view: &View, at: Clock) {
        let c = cx.theme.colors.clone();
        let a = view.shown;
        let s = at.scale;
        let clock = view.time.clock(view.config.seconds);
        let digits = TextStyle {
            scale: (at.clock_size * s) as f32,
            weight: 300.0,
            spacing: 0.0,
            ..TextStyle::DISPLAY
        }
        .figures(Figures::Tabular);
        let size = f64::from(cx.theme.font.size) * at.clock_size * s;
        let clock = cx.styled(&clock, digits, c.text_strong);
        let date = format!(
            "{} · {} {}",
            crate::clock::weekday_long(view.time.weekday),
            view.time.day,
            crate::clock::month_genitive(view.time.month)
        );
        let date = tag(cx, &date, at.date_px * s, 6.0 * s, c.text);
        let line = tag(cx, &view.day.line(), 11.0 * s, 4.0 * s, c.text_faint);
        let x = |l: &Layout<Rgba>| {
            if at.centered {
                at.x - width(l) / 2.0
            } else {
                at.x
            }
        };
        let (clock_x, clock_y) = (x(&clock), at.baseline - baseline(&clock));
        p.text_faded(&clock, clock_x, clock_y, a);
        let clock_ink = inked(&clock, clock_x, clock_y);
        // Дата — где в макете, но не ближе DATE_GAP размера часов к низу
        // цифр: другой шрифт темы не положит часы на неё.
        let by_mockup = at.baseline + at.date_dy * s - height(&date) / 2.0;
        let date_ink = ink_bounds(&date).map_or(0.0, |r| r.y0);
        let date_y = by_mockup.max(clock_ink.y1 + DATE_GAP * size - date_ink);
        let shift = date_y - by_mockup;
        p.text_faded(&date, x(&date), date_y, a);
        let line_cy = at.baseline + at.line_dy * s + shift;
        let mut line_x = x(&line);
        if !at.centered && view.config.day_sign {
            // Колонкой — знак дня маленьким перед строкой.
            let glyph = style(cx, TextStyle::SYMBOL, 12.0 * s, 0.0, 400.0);
            let glyph = cx.styled(view.day.sign.glyph(), glyph, c.text_faint);
            put(p, &glyph, line_x, line_cy, a);
            line_x += width(&glyph) + 14.0 * s;
        }
        put(p, &line, line_x, line_cy, a);
        #[cfg(test)]
        {
            self.inked = Some(Inked {
                clock: clock_ink,
                date: inked(&date, x(&date), date_y),
                line: inked(&line, line_x, line_cy - height(&line) / 2.0),
                size,
            });
        }
    }

    /// Поле пароля: метка, ромбы, черта, подсказка. `top` — середина
    /// строки метки, `s` — масштаб.
    #[allow(clippy::too_many_arguments)]
    fn paint_field(
        &self,
        cx: &mut Cx,
        p: &mut Painter,
        view: &View,
        field: &Field,
        x: f64,
        top: f64,
        w: f64,
        s: f64,
    ) {
        let c = cx.theme.colors.clone();
        let a = view.shown;
        let now = cx.now;
        let phase = field.phase();
        let label = tag(cx, "пароль", 10.5 * s, 4.0 * s, c.text_faint);
        put(p, &label, x, top, a);

        // Справа: Caps Lock (только включённый) и раскладка; пока идёт
        // проверка — «PAM».
        let mut right: Vec<Layout<Rgba>> = Vec::new();
        if phase == Phase::Checking {
            right.push(tag(cx, "PAM", 10.5 * s, 3.0 * s, c.text_muted));
        } else {
            if field.caps_lock {
                right.push(tag(cx, "caps lock", 10.5 * s, 3.0 * s, c.text_strong));
            }
            if let Some(layout) = &field.layout {
                if !right.is_empty() {
                    right.push(tag(cx, "·", 10.5 * s, 3.0 * s, c.text_faint));
                }
                right.push(tag(cx, layout, 10.5 * s, 3.0 * s, c.text_muted));
            }
        }
        let mut rx = x + w;
        for (i, l) in right.iter().enumerate().rev() {
            rx -= width(l);
            put(p, l, rx, top, a);
            if i > 0 {
                rx -= 14.0 * s;
            }
        }

        let row = top + 38.0 * s;
        let line_y = top + 70.0 * s;
        let pitch = 25.3 * s;
        let most = (((w - 30.0 * s) / pitch).floor() as usize).max(1);
        let failed = phase == Phase::Failed;
        // Не подошёл: 0 → 1 — вздрагивает, ромбы стираются справа налево,
        // проявляется подпись.
        let shake = if failed { view.shake } else { 1.0 };
        let dx = if failed && view.config.shake && shake < 1.0 {
            6.0 * s * (shake * 3.0 * TAU).sin()
        } else {
            0.0
        };
        match phase {
            Phase::Idle => {
                let st = style(cx, TextStyle::BODY, 15.0 * s, 0.0, 400.0);
                let hint = cx.styled("Начните печатать", st, c.text_muted);
                put(p, &hint, x, row, a);
            }
            Phase::Typing | Phase::Checking | Phase::Open => {
                let dots = field.dots();
                let shown = dots.len().min(most);
                let ink = if phase == Phase::Typing {
                    c.text_strong
                } else {
                    c.text_faint
                };
                for (i, at) in dots[dots.len() - shown..].iter().enumerate() {
                    // Каждый ромб проявляется за `lock.dot`.
                    let t = if self.dot.is_zero() {
                        1.0
                    } else {
                        (now.saturating_sub(*at).as_secs_f64() / self.dot.as_secs_f64()).min(1.0)
                    };
                    let center = Point::new(x + 6.0 * s + i as f64 * pitch, row);
                    let r = 5.5 * s * (0.5 + 0.5 * t);
                    p.fill_path(&diamond(center, r), ink.fade(a * t));
                }
                if phase == Phase::Typing {
                    let cx_ = x + 6.0 * s + (shown as f64 - 1.0) * pitch + 20.0 * s;
                    let caret = Rect::new(cx_, row - 11.0 * s, cx_ + 1.5 * s, row + 11.0 * s);
                    p.fill(caret, 0.0, c.text_strong.fade(a));
                }
            }
            Phase::Failed => {
                let n = field.failed().map_or(0, |(_, n)| n).min(most);
                let left = (n as f64 * (1.0 - shake)).ceil() as usize;
                for i in 0..left {
                    let center = Point::new(x + dx + 6.0 * s + i as f64 * pitch, row);
                    p.fill_path(&diamond(center, 5.5 * s), c.text_strong.fade(a));
                }
                let st = style(cx, TextStyle::BODY, 15.0 * s, 0.0, 400.0);
                let text = cx.styled("Пароль не подошёл", st, c.signal);
                put(p, &text, x + dx, row, a * shake);
            }
        }

        // Черта: ярче при вводе, цветом `signal` при ошибке; пока проверка —
        // по ней бежит капля.
        let ink = match phase {
            Phase::Idle | Phase::Open => c.line,
            Phase::Typing => c.line_strong,
            Phase::Checking => c.line,
            Phase::Failed => c.signal,
        };
        p.fill(
            Rect::new(x + dx, line_y, x + dx + w, line_y + 1.0),
            0.0,
            ink.fade(a),
        );
        if phase == Phase::Checking {
            let drop_w = 64.0 * s;
            let period = self.check.length();
            let t = if period.is_zero() {
                0.5
            } else {
                let gone = now.saturating_sub(view.checking_since).as_secs_f64();
                self.check.curve.at((gone / period.as_secs_f64()).fract())
            };
            let x0 = x + (w - drop_w) * t;
            let drop = Rect::new(x0, line_y - 1.0, x0 + drop_w, line_y + 2.0);
            p.fill(drop, 0.0, c.text_strong.fade(a));
        }

        let hint = match phase {
            Phase::Checking | Phase::Open => "проверка · ввод закрыт".to_string(),
            Phase::Failed => match field.note() {
                Some(note) => shorten(&note.replace('\n', " "), 64),
                None => format!("попытка {} · печатайте снова", field.failures() + 1),
            },
            Phase::Idle | Phase::Typing => "↵ открыть · esc стереть".to_string(),
        };
        let hint = tag(cx, &hint, 9.5 * s, 3.0 * s, c.text_faint);
        put(p, &hint, x, top + 88.0 * s, a);
    }

    /// Углы и низ: имя сеанса, питание, плеер, уведомления.
    fn paint_corners(&mut self, cx: &mut Cx, p: &mut Painter, rect: Rect, view: &View, s: f64) {
        let c = cx.theme.colors.clone();
        let a = view.shown;
        let x0 = rect.x0 + 160.0 * s;

        // Вверху слева: «☿ ALCHEMIST · ЗАПЕРТО В 21:04».
        let glyph = style(cx, TextStyle::SYMBOL, 12.0 * s, 0.0, 400.0);
        let glyph = cx.styled("☿", glyph, c.text_faint);
        let title = format!("{} · заперто в {}", view.title, view.locked_at);
        let title = tag(cx, &title, 11.0 * s, 5.0 * s, c.text_faint);
        let top = rect.y0 + 62.0 * s;
        put(p, &glyph, x0, top, a);
        put(p, &title, x0 + width(&glyph) + 18.0 * s, top, a);

        // Вверху справа: питание, с переспросом.
        let mut right = rect.x1 - 64.0 * s;
        let top = rect.y0 + 57.0 * s;
        let power = &view.config.power;
        for (i, what) in power.iter().enumerate().rev() {
            let armed = view.armed == Some(i);
            let hovered = self.hover == Some(Hit::Power(i));
            let (text, ink) = if armed {
                (format!("{} — ещё раз", what.label()), c.text_strong)
            } else if hovered {
                (what.label().to_string(), c.text_muted)
            } else {
                (what.label().to_string(), c.text_faint)
            };
            let l = tag(cx, &text, 9.5 * s, 4.0 * s, ink);
            right -= width(&l);
            put(p, &l, right, top, a);
            let area = Rect::new(right, top - 12.0 * s, right + width(&l), top + 12.0 * s);
            self.hits
                .push((area.inflate(6.0 * s, 4.0 * s), Hit::Power(i)));
            if i > 0 {
                let dot = tag(cx, "·", 9.5 * s, 4.0 * s, c.text_faint);
                right -= 18.0 * s + width(&dot);
                put(p, &dot, right, top, a);
                right -= 18.0 * s;
            }
        }

        // Внизу слева: плеер.
        let bottom = rect.y1;
        if view.config.media
            && let Some(track) = &view.track
        {
            let card = Rect::new(x0, bottom - 175.0 * s, x0 + 480.0 * s, bottom - 121.0 * s);
            let radius = cx.theme.shape.radius;
            p.fill(card, radius, c.card.fade(a));
            p.stroke(card.inset(-0.5), radius, 1.0, c.line.fade(a));
            let cy = card.center().y;
            let buttons = [
                (Hit::Previous, "‹", 26.0),
                (Hit::PlayPause, if track.playing { "‖" } else { "▷" }, 53.0),
                (Hit::Next, "›", 81.0),
            ];
            for (hit, glyph, at) in buttons {
                let ink = if self.hover == Some(hit) {
                    c.text_strong
                } else {
                    c.text
                };
                let st = style(cx, TextStyle::BODY, 16.0 * s, 0.0, 400.0);
                let l = cx.styled(glyph, st, ink);
                let gx = card.x0 + at * s;
                put(p, &l, gx - width(&l) / 2.0, cy, a);
                let area = Rect::from_center_size((gx, cy), (24.0 * s, card.height()));
                self.hits.push((area, hit));
            }
            let label = tag(cx, &track.label, 9.5 * s, 3.0 * s, c.text_faint);
            put(p, &label, card.x1 - 20.0 * s - width(&label), cy, a);
            let text_x = card.x0 + 105.0 * s;
            let st = style(cx, TextStyle::BODY, 14.0 * s, 0.0, 400.0);
            let title = if track.title.trim().is_empty() {
                track.label.clone()
            } else {
                track.title.clone()
            };
            let title = cx.styled(&shorten(&title, 34), st, c.text_strong);
            put(p, &title, text_x, cy - 8.0 * s, a);
            let time = track.time_text(view.config.seconds, Instant::now());
            let sub = match (track.artist.trim(), time) {
                ("", Some(time)) => time,
                (artist, None) => shorten(artist, 30),
                (artist, Some(time)) => format!("{} · {time}", shorten(artist, 24)),
            };
            let sub = tag(cx, &sub, 9.5 * s, 3.0 * s, c.text_faint);
            put(p, &sub, text_x, cy + 12.0 * s, a);
        }

        // Пропущенные уведомления: только число.
        if view.config.notifications == Notifications::Count && view.missed > 0 {
            let text = format!("{} · текст скрыт до входа", notifications_text(view.missed));
            let l = tag(cx, &text, 9.5 * s, 4.0 * s, c.text_faint);
            put(p, &l, x0, bottom - 95.0 * s, a);
        }
    }
}

/// Где часы: середина (`centered`) или левый край строк, базовая линия
/// цифр, размер цифр (в размерах текста темы), размер даты и отступы — в
/// макетных точках, масштаб.
#[derive(Clone, Copy)]
struct Clock {
    x: f64,
    baseline: f64,
    centered: bool,
    /// Размер цифр — в размерах текста темы.
    clock_size: f64,
    date_px: f64,
    /// Середины строк даты и дня — ниже базовой линии цифр.
    date_dy: f64,
    line_dy: f64,
    scale: f64,
}

/// Опоры «построения»: черта под часами, черта поля, строки в углах.
fn supports(
    rect: Rect,
    center: Point,
    k: f64,
    s: f64,
    side: bool,
    primary: bool,
    player: bool,
) -> Vec<Rect> {
    let rule = |x: f64, y: f64, w: f64| Rect::new(x, y.floor(), x + w, y.floor() + 1.0);
    let x0 = rect.x0 + 160.0 * s;
    let (clock, field) = if side {
        let cy = rect.center().y;
        (
            rule(x0, cy - 28.0 * s, 480.0 * s),
            rule(x0, cy + 286.0 * s, 480.0 * s),
        )
    } else {
        let (x, w) = (center.x - 210.0 * k, 420.0 * k);
        (
            rule(x, center.y + 27.0 * k, w),
            rule(x, center.y + 233.0 * k, w),
        )
    };
    let mut out = vec![clock];
    if primary {
        out.push(field);
        out.push(rule(x0, rect.y0 + 80.0 * s, 400.0 * s));
        out.push(rule(rect.x1 - 400.0 * s, rect.y0 + 75.0 * s, 336.0 * s));
        if player {
            let y = rect.y1 - 175.0 * s;
            out.push(Rect::new(x0, y, x0 + 480.0 * s, y + 54.0 * s));
        }
    }
    out
}

impl Widget for Screen {
    fn kind(&self) -> &'static str {
        "lock"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.art = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }

    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let now = cx.now;
        let state = self.state.clone();
        let mut st = state.borrow_mut();
        if st.enter_pending {
            // Время появления — от первого кадра, а не от запуска.
            st.enter_pending = false;
            let enter = cx.motion("lock", "enter", &self.id);
            if !enter.length().is_zero() && st.build.start(cx.theme, now) {
                st.shown = Tween::new(1.0);
            } else {
                st.shown = Tween::new(0.0);
                st.shown.go(1.0, &enter, now);
            }
        }
        self.dot = cx.motion("lock", "dot", &self.id).length();
        self.check = cx.motion("lock", "check", &self.id);
        let mut view = View {
            config: &st.config,
            time: st.time,
            day: Day::of(st.time.weekday),
            shown: st.shown.value(now).clamp(0.0, 1.0),
            turn: st.turn.value(now),
            shake: st.shake.value(now).clamp(0.0, 1.0),
            checking_since: st.checking_since,
            title: &st.title,
            locked_at: &st.locked_at,
            track: st.track.as_ref(),
            missed: st.missed,
            armed: st.armed,
        };
        let primary = st.primary.as_deref().is_none_or(|p| p == self.output);
        self.hits.clear();

        let side = view.config.layout == LockLayout::Side;
        let (center, big) = self.circle(rect, side);
        let k = big / BELT;
        let s = (rect.width().min(rect.height()) / 1440.0).clamp(0.5, 2.0);
        // «Построение»: от знака дня к кругам, часам, полю и углам.
        let origin = if side {
            center
        } else {
            Point::new(center.x, center.y - 220.0 * k)
        };
        let player = view.config.media && view.track.is_some();
        let supports = supports(rect, center, k, s, side, primary, player);
        let rings = [440.0 * k, 540.0 * k, 575.0 * k];
        let frame = (st.build).frame(now, origin, rect, &supports, center, &rings);
        let shown = view.shown;
        let part = |x: f64, y: f64| shown * frame.part(Point::new(x, y));

        self.paint_circle(cx, painter, rect, &view, &frame);
        if !side {
            // Внутри круга: знак дня, часы, дата, день, поле — от радиуса.
            if view.config.day_sign {
                let small = 0.25 * k;
                let path = sign_path(view.day.sign, small);
                let (seen, turn) = frame.sign();
                let ink = cx.theme.colors.text_strong.fade(shown * seen);
                painter.shifted(origin.x, origin.y, |p| {
                    p.turned(Point::ZERO, turn, |p| {
                        p.stroke_path(&path, sign_stroke(small), ink);
                    });
                });
            }
            let at = Clock {
                x: center.x,
                baseline: center.y + 15.0 * k,
                centered: true,
                clock_size: CLOCK_CENTER,
                date_px: 15.0,
                date_dy: 36.0,
                line_dy: 65.0,
                scale: k,
            };
            view.shown = part(center.x, center.y);
            self.paint_clock(cx, painter, &view, at);
            if primary {
                let w = 420.0 * k;
                let x = center.x - w / 2.0;
                view.shown = part(center.x, center.y + 163.0 * k);
                self.paint_field(cx, painter, &view, &st.field, x, center.y + 163.0 * k, w, k);
            }
        } else {
            // Колонкой слева — от размера экрана.
            let x = rect.x0 + 160.0 * s;
            let cy = rect.center().y;
            let at = Clock {
                x,
                baseline: cy - 40.0 * s,
                centered: false,
                clock_size: CLOCK_SIDE,
                date_px: 16.0,
                date_dy: 50.0,
                line_dy: 90.0,
                scale: s,
            };
            view.shown = part(x, cy);
            self.paint_clock(cx, painter, &view, at);
            if primary {
                view.shown = part(x, cy + 216.0 * s);
                self.paint_field(
                    cx,
                    painter,
                    &view,
                    &st.field,
                    x,
                    cy + 216.0 * s,
                    480.0 * s,
                    s,
                );
            }
        }
        if primary {
            view.shown = part(rect.x0 + 160.0 * s, center.y);
            self.paint_corners(cx, painter, rect, &view, s);
        }
        frame.paint_lines(painter);
    }

    fn input(&mut self, _: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        let hovered = |hit: Option<Hit>| Response::Hovered(hit.map_or(usize::MAX, Hit::code));
        match input {
            Input::Enter(at) | Input::Move(at) => {
                let hit = self.hit(at);
                (hit != self.hover).then(|| {
                    self.hover = hit;
                    hovered(hit)
                })
            }
            Input::Leave => self.hover.take().map(|_| hovered(None)),
            Input::Press(at) => {
                self.pressed = self.hit(at);
                None
            }
            Input::Release(at) => {
                let hit = self.hit(at);
                let pressed = self.pressed.take();
                hit.filter(|h| Some(*h) == pressed)
                    .map(|h| Response::Activated(h.code()))
            }
            Input::Scroll(_) => None,
        }
    }

    // Движение мыши само кадр не просит: только когда сменилась кнопка под
    // ней (`Response::Hovered`).
    fn tracks_motion(&self) -> bool {
        false
    }
    fn tracks_hover(&self) -> bool {
        false
    }

    fn animating(&mut self, now: Duration) -> bool {
        let mut st = self.state.borrow_mut();
        let mut any = st.enter_pending;
        any |= st.shown.moving(now);
        any |= st.build.moving(now);
        any |= st.turn.moving(now);
        any |= st.shake.moving(now);
        any |= st.field.phase() == Phase::Checking && !self.check.length().is_zero();
        any |= (st.field.dots().last()).is_some_and(|at| now < *at + self.dot);
        any
    }

    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Window);
        let st = self.state.borrow();
        let label = match st.field.phase() {
            Phase::Checking => "Сеанс заперт. Пароль проверяется".to_string(),
            Phase::Failed => "Сеанс заперт. Пароль не подошёл, введите снова".to_string(),
            _ => format!(
                "Сеанс заперт. Введите пароль: набрано знаков — {}",
                st.field.dots().len()
            ),
        };
        node.set_label(label);
        node.set_bounds(bounds(rect));
        node
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plural_of_notifications() {
        assert_eq!(notifications_text(1), "1 уведомление");
        assert_eq!(notifications_text(3), "3 уведомления");
        assert_eq!(notifications_text(5), "5 уведомлений");
        assert_eq!(notifications_text(11), "11 уведомлений");
        assert_eq!(notifications_text(21), "21 уведомление");
        assert_eq!(notifications_text(112), "112 уведомлений");
    }

    #[test]
    fn track_time() {
        let t0 = Instant::now();
        let mut track = Track {
            playing: true,
            length: Some(Duration::from_secs(340)),
            position: Some((Duration::from_secs(134), t0)),
            ..Track::default()
        };
        assert_eq!(track.time_text(true, t0).as_deref(), Some("2:14 / 5:40"));
        // Без секунд — только длина.
        assert_eq!(track.time_text(false, t0).as_deref(), Some("5:40"));
        // Пока играет — идёт, не дальше длины.
        let later = t0 + Duration::from_secs(6);
        assert_eq!(track.elapsed(later), Some(Duration::from_secs(140)));
        assert_eq!(
            track.elapsed(t0 + Duration::from_secs(900)),
            Some(Duration::from_secs(340))
        );
        track.playing = false;
        assert_eq!(track.elapsed(later), Some(Duration::from_secs(134)));
        track.length = None;
        assert_eq!(track.time_text(false, t0), None);
        assert_eq!(track.time_text(true, t0).as_deref(), Some("2:14"));
        assert_eq!(mmss(Duration::from_secs(3723)), "1:02:03");
    }

    /// Часы не ложатся на дату ни в одном виде: от низа цифр до даты — не
    /// меньше DATE_GAP размера часов, строка дня — под датой.
    #[test]
    fn clock_stays_above_the_date() {
        use mercurius::{layout::Group, theme::Theme, ui::Ui};
        let base: Config = toml::from_str(crate::lock::BUILTIN).unwrap();
        // 21:47: у Cormorant без lnum 4 и 7 спускаются под строку.
        let time = Time {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 2,
            hour: 21,
            minute: 47,
            second: 0,
        };
        let place = Place {
            position: 0.621,
            size: 0.8,
            motto: false,
            construction: false,
            grain: false,
            margin_note: false,
            look: Look::default(),
        };
        for layout in [LockLayout::Center, LockLayout::Side] {
            let config = Config {
                layout,
                ..base.clone()
            };
            let state = State::new(config, time, "alchemist".into());
            let screen = Screen::new("DP-1", Rc::new(RefCell::new(state)), place.clone());
            let mut ui =
                Ui::new(Theme::default(), "проверка").root(Group::column().padding(0.0).gap(0.0));
            ui.push(screen);
            ui.resize(2560.0, 1440.0);
            let mut painter = Painter::new();
            painter.begin(2560, 1440, 1.0);
            ui.paint(&mut painter, Duration::from_secs(1));
            let ink = ui.get_mut::<Screen>("screen").unwrap().inked.unwrap();
            assert!(
                ink.date.y0 - ink.clock.y1 >= DATE_GAP * ink.size - 0.5,
                "{layout:?}: {ink:?}"
            );
            assert!(ink.line.y0 >= ink.date.y1, "{layout:?}: {ink:?}");
            assert!(ink.clock.intersect(ink.date).area() <= 0.0);
        }
    }

    #[test]
    fn hit_codes_round_trip() {
        for hit in [Hit::Previous, Hit::PlayPause, Hit::Next, Hit::Power(2)] {
            assert_eq!(Hit::from_code(hit.code()), Some(hit));
        }
        assert_eq!(Hit::from_code(7), None);
    }

    #[test]
    fn long_titles_are_cut() {
        assert_eq!(shorten("коротко", 10), "коротко");
        assert_eq!(shorten("очень длинное название", 7), "очень…");
    }

    #[test]
    fn power_labels() {
        assert_eq!(crate::lock::Power::Reboot.label(), "перезагрузка");
    }
}
