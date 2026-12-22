//! Карточка часов: сегодняшнее число полностью и календарь месяца. Неделя
//! — с понедельника, над днями — их планеты. Листают стрелки, колесо и
//! щелчок по ‹ ›; щелчок по названию месяца, Home и Enter возвращают к
//! текущему. Месяц сменяется анимацией `calendar.move`.

use std::{any::Any, collections::HashMap, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    ui::Ui,
    widget::{Cx, Input, Key, KeyName, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use super::{Ask, Facts, parts::crisp};
use crate::{
    bar::Config,
    clock::{self, Time},
};

/// Високосный ли год.
fn leap(year: i32) -> bool {
    year % 4 == 0 && year % 100 != 0 || year % 400 == 0
}

/// День недели: 0 — воскресенье, как в C и у [`clock::planet`].
fn weekday(year: i32, month: u32, day: u32) -> u32 {
    // Год — с марта: високосный день тогда последний, и месяцы идут
    // ровно по 153 дня на каждые пять.
    let (y, m) = if month > 2 {
        (i64::from(year), month - 3)
    } else {
        (i64::from(year) - 1, month + 9)
    };
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + i64::from((153 * m + 2) / 5)
        + i64::from(day)
        - 1;
    // Первое марта нулевого года — среда.
    (days + 3).rem_euclid(7) as u32
}

/// Месяц года; `month` — с 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub month: u32,
}

/// Клетка календаря.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Day {
    number: u32,
    /// Своего месяца, а не соседнего.
    inside: bool,
}

/// Недель бывает от четырёх до шести; высота — всегда под шесть.
const WEEKS: usize = 6;

impl Month {
    /// Через `by` месяцев (назад — отрицательное).
    pub fn shift(self, by: i32) -> Self {
        let months = i64::from(self.year) * 12 + i64::from(self.month) - 1 + i64::from(by);
        // Дальше девяти тысяч лет листать незачем.
        let months = months.clamp(12, 9999 * 12 + 11);
        Self {
            year: months.div_euclid(12) as i32,
            month: months.rem_euclid(12) as u32 + 1,
        }
    }

    pub fn days(self) -> u32 {
        match self.month {
            4 | 6 | 9 | 11 => 30,
            2 if leap(self.year) => 29,
            2 => 28,
            _ => 31,
        }
    }

    /// В каком столбце первое число: 0 — понедельник.
    fn first_column(self) -> usize {
        (weekday(self.year, self.month, 1) as usize + 6) % 7
    }

    /// Недели месяца, края добраны днями соседних.
    fn weeks(self) -> Vec<[Day; 7]> {
        let lead = self.first_column();
        let (days, before) = (self.days() as usize, self.shift(-1).days() as usize);
        (0..(lead + days).div_ceil(7))
            .map(|week| {
                std::array::from_fn(|column| {
                    let i = week * 7 + column;
                    let (number, inside) = if i < lead {
                        (before + i + 1 - lead, false)
                    } else if i < lead + days {
                        (i + 1 - lead, true)
                    } else {
                        (i + 1 - lead - days, false)
                    };
                    Day {
                        number: number as u32,
                        inside,
                    }
                })
            })
            .collect()
    }

    fn title(self) -> String {
        let name = [
            "январь",
            "февраль",
            "март",
            "апрель",
            "май",
            "июнь",
            "июль",
            "август",
            "сентябрь",
            "октябрь",
            "ноябрь",
            "декабрь",
        ][(self.month as usize + 11) % 12];
        format!("{name} {}", self.year)
    }
}

impl From<Time> for Month {
    fn from(t: Time) -> Self {
        Self {
            year: t.year,
            month: t.month,
        }
    }
}

const COLUMN: f64 = 40.0;
const WEEK: f64 = 30.0;
/// Верх частей, от верха виджета: день недели, число, черта, ‹ месяц ›,
/// планеты, дни недели, недели.
const DAY_NAME: f64 = 2.0;
const DATE: f64 = 18.0;
const LINE: f64 = 58.0;
const NAV: f64 = 70.0;
const NAV_HEIGHT: f64 = 28.0;
const PLANETS: f64 = 106.0;
const NAMES: f64 = 126.0;
const GRID: f64 = 146.0;
/// На сколько точек сдвигаются месяцы, сменяя друг друга.
const SLIDE: f64 = 14.0;

/// Что под мышью: по чему щёлкают.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Previous,
    /// Название месяца: к текущему.
    Title,
    Next,
}

const SPOTS: [Spot; 3] = [Spot::Previous, Spot::Title, Spot::Next];

pub struct Calendar {
    id: String,
    today: Time,
    month: Month,
    /// Прежний месяц, пока его сменяют: куда листали (1 — вперёд).
    old: Option<(Month, f64)>,
    turn: Tween,
    /// Начать смену: с какой анимацией, известно только при рисовании.
    turned: bool,
    hover: Option<Spot>,
    pressed: Option<Spot>,
    /// Недокрученное колесом (тачпад шлёт доли шага).
    wheel: f64,
    /// Числа — одни и те же каждый кадр: по числу и цвету.
    numbers: HashMap<(u32, [u8; 4]), Layout<Rgba>>,
    /// Остальное свёрстанное: надписи по тексту и цвету.
    words: HashMap<(String, [u8; 4]), Layout<Rgba>>,
}

impl Calendar {
    pub fn new(id: &str, today: Time) -> Self {
        Self {
            id: id.into(),
            today,
            month: today.into(),
            old: None,
            turn: Tween::new(1.0),
            turned: false,
            hover: None,
            pressed: None,
            wheel: 0.0,
            numbers: HashMap::new(),
            words: HashMap::new(),
        }
    }

    /// Наступил другой день. Показан текущий месяц — и дальше он же.
    /// `true` — на вид другое.
    pub fn set_today(&mut self, today: Time) -> bool {
        let day = |t: Time| (t.year, t.month, t.day);
        if day(today) == day(self.today) {
            return false;
        }
        let follow = self.month == self.today.into();
        self.today = today;
        if follow {
            self.show(today.into());
        }
        true
    }

    fn show(&mut self, month: Month) {
        if month == self.month {
            return;
        }
        let order = |m: Month| (m.year, m.month);
        let side = if order(month) > order(self.month) {
            1.0
        } else {
            -1.0
        };
        self.old = Some((self.month, side));
        self.month = month;
        self.turned = true;
    }

    fn page(&mut self, by: i32) {
        self.show(self.month.shift(by));
    }

    fn act(&mut self, spot: Spot) {
        match spot {
            Spot::Previous => self.page(-1),
            Spot::Title => self.show(self.today.into()),
            Spot::Next => self.page(1),
        }
    }

    fn spot_rect(rect: Rect, spot: Spot) -> Rect {
        let (y0, y1) = (rect.y0 + NAV, rect.y0 + NAV + NAV_HEIGHT);
        let (x0, x1) = match spot {
            Spot::Previous => (rect.x0, rect.x0 + COLUMN),
            Spot::Title => (rect.x0 + COLUMN, rect.x1 - COLUMN),
            Spot::Next => (rect.x1 - COLUMN, rect.x1),
        };
        Rect::new(x0, y0, x1, y1)
    }

    fn at(rect: Rect, p: Point) -> Option<Spot> {
        SPOTS
            .into_iter()
            .find(|&s| Self::spot_rect(rect, s).contains(p))
    }

    /// Надпись по центру `x` (или от него, `left`) на высоте `y` строки в
    /// `height` точек.
    #[allow(clippy::too_many_arguments)]
    fn word(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        text: &str,
        style: TextStyle,
        color: Rgba,
        at: Point,
        left: bool,
        opacity: f64,
    ) {
        let layout = (self.words)
            .entry((text.into(), color.0))
            .or_insert_with(|| cx.styled(text, style, color));
        // Разрядка есть и после последней буквы: центр — без неё.
        let tail = f64::from(style.spacing * style.scale * cx.theme.font.size);
        let x = if left {
            at.x
        } else {
            at.x - (f64::from(layout.width()) - tail) / 2.0
        };
        painter.text_faded(layout, x, at.y - f64::from(layout.height()) / 2.0, opacity);
    }

    /// Недели месяца, сдвинутые на `dx`, непрозрачностью `opacity`.
    fn weeks(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        rect: Rect,
        month: Month,
        dx: f64,
        opacity: f64,
    ) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let current = month == Month::from(self.today);
        for (week, days) in month.weeks().into_iter().enumerate() {
            for (column, day) in days.into_iter().enumerate() {
                let center = Point::new(
                    rect.x0 + (column as f64 + 0.5) * COLUMN + dx,
                    rect.y0 + GRID + (week as f64 + 0.5) * WEEK,
                );
                let today = current && day.inside && day.number == self.today.day;
                if today {
                    let (x, y) = (crisp(painter, center.x), crisp(painter, center.y));
                    let mark = Rect::new(x - 15.0, y - 12.0, x + 15.0, y + 12.0);
                    painter.fill(mark, radius, c.accent.fade(opacity));
                }
                let color = match day {
                    _ if today => c.accent_text,
                    Day { inside: false, .. } => c.text_faint.fade(0.6),
                    _ if column >= 5 => c.text_muted,
                    _ => c.text,
                };
                let layout = (self.numbers)
                    .entry((day.number, color.0))
                    .or_insert_with(|| cx.styled(&day.number.to_string(), TextStyle::MONO, color));
                let (w, h) = (f64::from(layout.width()), f64::from(layout.height()));
                painter.text_faded(layout, center.x - w / 2.0, center.y - h / 2.0, opacity);
            }
        }
    }
}

impl Widget for Calendar {
    fn kind(&self) -> &'static str {
        "calendar"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.numbers.clear();
        self.words.clear();
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (COLUMN * 7.0, GRID + WEEK * WEEKS as f64)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        if std::mem::take(&mut self.turned) {
            let motion = cx.motion("calendar", "move", &self.id);
            self.turn = Tween::new(0.0);
            self.turn.go(1.0, &motion, cx.now);
        }
        let t = self.turn.value(cx.now).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.old = None;
        }
        // Листали долго — названия прошлых месяцев больше не нужны.
        if self.words.len() > 96 {
            self.words.clear();
        }
        let c = cx.theme.colors.clone();
        // Сегодня: день недели и число — вровень с первым столбцом.
        let left = rect.x0 + COLUMN / 2.0 - 8.0;
        let today = self.today;
        let name = clock::weekday_long(today.weekday);
        let at = Point::new(left, rect.y0 + DAY_NAME + 6.0);
        self.word(
            cx,
            painter,
            name,
            TextStyle::LABEL,
            c.text_faint,
            at,
            true,
            1.0,
        );
        let date = format!(
            "{} {} {}",
            today.day,
            clock::month_genitive(today.month),
            today.year
        );
        let at = Point::new(left, rect.y0 + DATE + 14.0);
        let style = TextStyle::DISPLAY.scale(1.85);
        self.word(cx, painter, &date, style, c.text_strong, at, true, 1.0);
        let y = crisp(painter, rect.y0 + LINE);
        let line = Rect::new(left, y, rect.x1 - (left - rect.x0), y + 1.0);
        painter.fill(line, 0.0, c.separator);

        // ‹ месяц ›: под мышью — ярче.
        for spot in [Spot::Previous, Spot::Next] {
            let hot = self.hover == Some(spot);
            let ink = if hot { c.text_strong } else { c.text_muted };
            let arrow = if spot == Spot::Next { "›" } else { "‹" };
            let at = Self::spot_rect(rect, spot).center();
            let style = TextStyle::BODY.scale(1.3);
            self.word(cx, painter, arrow, style, ink, at, false, 1.0);
        }
        let ink = if self.hover == Some(Spot::Title) {
            c.text_strong
        } else {
            c.text
        };
        let title = TextStyle::LABEL.scale(0.77);
        let at = Self::spot_rect(rect, Spot::Title).center();
        if let Some((old, _)) = self.old {
            self.word(cx, painter, &old.title(), title, ink, at, false, 1.0 - t);
        }
        let shown = self.month.title();
        self.word(cx, painter, &shown, title, ink, at, false, t);

        // Дни недели: сегодняшний — заметнее, пока показан его месяц.
        let current = self.month == Month::from(today);
        for column in 0..7u32 {
            let day = (column + 1) % 7;
            let hot = current && day == today.weekday;
            let (sign, name) = if hot {
                (c.text_strong, c.text)
            } else {
                (c.text_muted, c.text_faint)
            };
            let x = rect.x0 + (f64::from(column) + 0.5) * COLUMN;
            let style = TextStyle::SYMBOL.scale(1.0);
            let at = Point::new(x, rect.y0 + PLANETS + 8.0);
            self.word(cx, painter, clock::planet(day), style, sign, at, false, 1.0);
            let at = Point::new(x, rect.y0 + NAMES + 6.0);
            let (text, style) = (clock::weekday_short(day), TextStyle::LABEL);
            self.word(cx, painter, text, style, name, at, false, 1.0);
        }

        if let Some((old, side)) = self.old {
            self.weeks(cx, painter, rect, old, -side * SLIDE * t, 1.0 - t);
            let from = side * SLIDE * (1.0 - t);
            self.weeks(cx, painter, rect, self.month, from, t);
        } else {
            self.weeks(cx, painter, rect, self.month, 0.0, 1.0);
        }
    }
    fn input(&mut self, _: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => self.hover = Self::at(rect, p),
            Input::Leave => (self.hover, self.pressed) = (None, None),
            Input::Press(p) => self.pressed = Self::at(rect, p),
            Input::Release(p) => {
                let pressed = self.pressed.take();
                if let Some(spot) = pressed.filter(|_| pressed == Self::at(rect, p)) {
                    self.act(spot);
                }
            }
            Input::Scroll(Scroll { steps, .. }) => {
                self.wheel += steps;
                let whole = self.wheel.trunc();
                self.wheel -= whole;
                if whole != 0.0 {
                    self.page(whole as i32);
                }
            }
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.turned | self.turn.moving(now)
    }
    fn focusable(&self) -> bool {
        true
    }
    /// На карточке он один: рамка вокруг всего ни к чему.
    fn focus_ring(&self) -> bool {
        false
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        match key.name {
            KeyName::Left | KeyName::Up | KeyName::PageUp => self.page(-1),
            KeyName::Right | KeyName::Down | KeyName::PageDown => self.page(1),
            KeyName::Home | KeyName::Enter | KeyName::Space => self.act(Spot::Title),
            _ => {}
        }
        None
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Group);
        node.set_label(self.month.title());
        node.set_value(self.today.date_long());
        node.set_bounds(bounds(rect));
        node
    }
    fn access_children(&self, rect: Rect) -> Vec<Node> {
        SPOTS
            .into_iter()
            .map(|spot| {
                let mut node = Node::new(Role::Button);
                node.set_label(match spot {
                    Spot::Previous => "предыдущий месяц",
                    Spot::Title => "к текущему месяцу",
                    Spot::Next => "следующий месяц",
                });
                node.add_action(Action::Click);
                node.set_bounds(bounds(Self::spot_rect(rect, spot)));
                node
            })
            .collect()
    }
    fn child_action(
        &mut self,
        _: &mut Cx,
        child: usize,
        request: &ActionRequest,
    ) -> Option<Response> {
        if request.action == Action::Click
            && let Some(&spot) = SPOTS.get(child)
        {
            self.act(spot);
        }
        None
    }
    fn wheel(&self) -> Wheel {
        Wheel::Value
    }
    fn takes_key(&self, key: &Key) -> bool {
        matches!(
            key.name,
            KeyName::PageUp | KeyName::PageDown | KeyName::Home
        )
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Карточка часов: ничего не читает, день ей говорят часы панели.
pub struct Today(pub Time);

impl Facts for Today {
    fn shape(&self) -> String {
        String::new()
    }
    fn build(&self, ui: &mut Ui, _: &Config) {
        ui.push(Calendar::new("calendar", self.0));
    }
    fn fill(&self, ui: &mut Ui, _: &Config) -> bool {
        (ui.get_mut::<Calendar>("calendar")).is_some_and(|c| c.set_today(self.0))
    }
    fn respond(&mut self, _: &str, _: &Response, _: &Config) -> Vec<Ask> {
        Vec::new()
    }
    fn first(&self) -> Option<String> {
        Some("calendar".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn month(year: i32, month: u32) -> Month {
        Month { year, month }
    }

    fn time(year: i32, month: u32, day: u32) -> Time {
        Time {
            year,
            month,
            day,
            weekday: weekday(year, month, day),
            hour: 12,
            minute: 0,
            second: 0,
        }
    }

    #[test]
    fn leap_years_and_month_lengths() {
        assert!(leap(2024) && leap(2000) && leap(2400));
        assert!(!leap(2026) && !leap(1900) && !leap(2100));
        assert_eq!(month(2024, 2).days(), 29);
        assert_eq!(month(2100, 2).days(), 28);
        let year: Vec<u32> = (1..=12).map(|m| month(2026, m).days()).collect();
        assert_eq!(year, [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]);
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(1970, 1, 1), 4, "четверг");
        assert_eq!(weekday(2000, 1, 1), 6);
        assert_eq!(weekday(2000, 2, 29), 2);
        assert_eq!(weekday(2024, 2, 29), 4);
        assert_eq!(weekday(2024, 3, 1), 5);
        assert_eq!(weekday(2026, 12, 21), 1);
        assert_eq!(weekday(2100, 3, 1), 1, "2100-й не високосный");
        // Подряд идущие дни — подряд, и через границы лет и веков.
        let mut last = weekday(1999, 12, 31);
        for m in (0..12 * 120).map(|i| month(2000, 1).shift(i)) {
            for d in 1..=m.days() {
                let next = weekday(m.year, m.month, d);
                assert_eq!(next, (last + 1) % 7, "{m:?} {d}");
                last = next;
            }
        }
    }

    #[test]
    fn paging_crosses_years() {
        assert_eq!(month(2026, 12).shift(1), month(2027, 1));
        assert_eq!(month(2026, 1).shift(-1), month(2025, 12));
        assert_eq!(month(2026, 5).shift(-29), month(2023, 12));
        assert_eq!(month(2026, 5).shift(0), month(2026, 5));
        assert_eq!(month(9999, 12).shift(5), month(9999, 12), "дальше некуда");
        assert_eq!(month(1, 1).shift(-1), month(1, 1));
        assert_eq!(month(2026, 12).title(), "декабрь 2026");
    }

    #[test]
    fn weeks_start_on_monday_and_are_filled_from_neighbours() {
        // Декабрь 2026 — со вторника: перед ним 30 ноября.
        let weeks = month(2026, 12).weeks();
        assert_eq!(weeks.len(), 5);
        let day = |number, inside| Day { number, inside };
        assert_eq!(weeks[0][0], day(30, false));
        assert_eq!(weeks[0][1], day(1, true));
        assert_eq!(weeks[3][0], day(21, true));
        assert_eq!(weeks[4][3..], [31, 1, 2, 3].map(|n| day(n, n == 31)));
        // Февраль 2027 — ровно четыре недели, без соседей.
        let weeks = month(2027, 2).weeks();
        assert_eq!(weeks.len(), 4);
        assert!(weeks.iter().flatten().all(|d| d.inside));
        // Январь: слева — декабрь прошлого года. Шесть недель — август 2026.
        assert_eq!(month(2027, 1).weeks()[0][0], day(28, false));
        assert_eq!(month(2026, 8).weeks().len(), WEEKS);
        for m in (0..48).map(|i| month(2024, 1).shift(i)) {
            let inside = m.weeks().iter().flatten().filter(|d| d.inside).count();
            assert_eq!(inside, m.days() as usize, "{m:?}");
        }
    }

    #[test]
    fn midnight_moves_the_shown_month_only_if_it_was_current() {
        let mut c = Calendar::new("c", time(2026, 12, 31));
        assert!(!c.set_today(time(2026, 12, 31)));
        assert!(c.set_today(time(2027, 1, 1)));
        assert_eq!(c.month, month(2027, 1));
        c.page(-3);
        assert_eq!(c.month, month(2026, 10));
        assert!(c.set_today(time(2027, 1, 2)));
        assert_eq!(c.month, month(2026, 10), "листали — остаётся");
        c.act(Spot::Title);
        assert_eq!(c.month, month(2027, 1));
    }

    #[test]
    fn wheel_arrows_and_clicks_turn_pages() {
        let now = Duration::ZERO;
        let mut ui = Ui::new(mercurius::theme::Theme::default(), "test")
            .root(mercurius::layout::Group::row().padding(0.0));
        ui.push(Calendar::new("c", time(2026, 12, 21)));
        let (w, h) = ui.natural_size(now);
        ui.resize(w, h);
        ui.keyboard_focus(true, now);
        ui.focus_widget("c", now);
        fn shown(ui: &mut Ui) -> Month {
            ui.get_mut::<Calendar>("c").unwrap().month
        }
        let y = NAV + NAV_HEIGHT / 2.0;
        let click = |ui: &mut Ui, x: f64| {
            let p = Point::new(x, y);
            for input in [Input::Enter(p), Input::Press(p), Input::Release(p)] {
                ui.pointer(input, now);
            }
        };
        click(&mut ui, w - 5.0);
        assert_eq!(shown(&mut ui), month(2027, 1));
        ui.pointer(Input::Scroll(Scroll::wheel(2.0)), now);
        assert_eq!(shown(&mut ui), month(2027, 3));
        ui.key(&Key::new(KeyName::Left), now);
        assert_eq!(shown(&mut ui), month(2027, 2));
        click(&mut ui, w / 2.0);
        assert_eq!(shown(&mut ui), month(2026, 12), "по названию — назад");
        click(&mut ui, 5.0);
        assert_eq!(shown(&mut ui), month(2026, 11));
    }
}
