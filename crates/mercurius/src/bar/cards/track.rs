//! Ползунок карточки: дорожка в одну точку, пройденное — вдвое толще и
//! ярче, на конце засечка, справа число. Или то же самое, но только
//! показывает (заряд). Мышь, колесо, стрелки; ответ — `Changed(проценты)`.
//!
//! Анимации — те же слои, что у обычного ползунка: `slider.move` и
//! `slider.hover`.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionData, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Key, KeyName, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use super::parts::{PAD, crisp};

const HEIGHT: f64 = 24.0;
/// Место под число справа и промежуток до него.
const NUMBER: f64 = 30.0;
const GAP: f64 = 12.0;
/// Засечка: высота и насколько она растёт под мышью.
const NOTCH: f64 = 8.0;
const NOTCH_GROW: f64 = 4.0;

/// Как показать значение.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Plain,
    /// Без звука: всё бледное, но громкость видна.
    Quiet,
    /// Тревога: единственный цвет темы.
    Alarm,
}

pub struct Track {
    id: String,
    label: String,
    percent: u32,
    /// Правый край дорожки, проценты.
    limit: u32,
    step: u32,
    mood: Mood,
    /// Только показывает: ни мыши, ни фокуса.
    still: bool,
    /// После числа: «%» у заряда.
    unit: &'static str,
    /// Где засечка: доля дорожки. `None` — ещё не рисовали: сразу на месте.
    shown: Option<Tween>,
    /// Тянут мышью: засечка — ровно под курсором.
    dragging: bool,
    hover: Tween,
    /// Недокрученное колесом (тачпад шлёт доли шага).
    wheel: f64,
    number: Option<Layout<Rgba>>,
}

impl Track {
    pub fn new(id: &str, label: &str, limit: u32, step: u32) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            percent: 0,
            limit: limit.max(1),
            step: step.max(1),
            mood: Mood::Plain,
            still: false,
            unit: "",
            shown: None,
            dragging: false,
            hover: Tween::new(0.0),
            wheel: 0.0,
            number: None,
        }
    }

    /// Только показывать.
    pub fn still(mut self) -> Self {
        self.still = true;
        self
    }

    pub fn unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    /// Значение извне. Пока тянут мышью — своё. `true` — на вид другое.
    pub fn set(&mut self, percent: u32, mood: Mood) -> bool {
        let percent = if self.dragging { self.percent } else { percent };
        if (percent, mood) == (self.percent, self.mood) {
            return false;
        }
        self.percent = percent;
        self.mood = mood;
        self.number = None;
        true
    }

    fn share(&self) -> f64 {
        (f64::from(self.percent) / f64::from(self.limit)).clamp(0.0, 1.0)
    }

    /// Дорожка в ячейке `rect`: левый и правый край. У ползунка слева —
    /// знак, а та, что только показывает, начинается вровень с текстом.
    fn line(&self, rect: Rect) -> (f64, f64) {
        let left = rect.x0 + if self.still { PAD } else { 0.0 };
        (left, (rect.x1 - PAD - NUMBER - GAP).max(left + 1.0))
    }

    fn at(&self, rect: Rect, x: f64) -> u32 {
        let (left, right) = self.line(rect);
        let share = ((x - left) / (right - left)).clamp(0.0, 1.0);
        (share * f64::from(self.limit)).round() as u32
    }

    /// Поменял человек.
    fn change(&mut self, percent: u32) -> Option<Response> {
        let percent = percent.min(self.limit);
        if percent == self.percent {
            return None;
        }
        self.percent = percent;
        self.number = None;
        Some(Response::Changed(f64::from(percent)))
    }

    fn nudge(&mut self, by: i64) -> Option<Response> {
        let to = i64::from(self.percent).saturating_add(by);
        self.change(to.clamp(0, i64::from(self.limit)) as u32)
    }
}

impl Widget for Track {
    fn kind(&self) -> &'static str {
        "slider"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.number = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (PAD + NUMBER + GAP + 60.0, HEIGHT)
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let (quiet, ink) = match self.mood {
            Mood::Plain => (false, c.text_strong),
            Mood::Quiet => (true, c.text_faint),
            Mood::Alarm => (false, c.signal),
        };
        let (all, tick) = (c.line_strong, c.text_faint);
        let share = self.share();
        let motion = cx.motion("slider", "move", &self.id);
        let shown = self.shown.get_or_insert_with(|| Tween::new(share));
        if self.dragging {
            *shown = Tween::new(share);
        } else if shown.target() != share {
            shown.go(share, &motion, cx.now);
        }
        let share = shown.value(cx.now).clamp(0.0, 1.0);

        let (left, right) = self.line(rect);
        let y = crisp(painter, rect.center().y);
        painter.fill(Rect::new(left, y, right, y + 1.0), 0.0, all);
        if self.limit > 100 {
            // Дорожка длиннее 100 %: где они.
            let x = left + (right - left) * 100.0 / f64::from(self.limit);
            let x = crisp(painter, x);
            painter.fill(Rect::new(x, y - 2.0, x + 1.0, y + 3.0), 0.0, tick);
        }
        let x = crisp(painter, left + (right - left) * share);
        let thick = if quiet { 1.0 } else { 2.0 };
        painter.fill(Rect::new(left, y + 1.0 - thick, x, y + 1.0), 0.0, ink);
        let half = (NOTCH + NOTCH_GROW * self.hover.value(cx.now)) / 2.0;
        painter.fill(Rect::new(x, y - half, x + 1.0, y + half), 0.0, ink);

        let number = (self.number).get_or_insert_with(|| {
            let style = TextStyle::MONO.weight(500.0);
            cx.styled(&format!("{}{}", self.percent, self.unit), style, ink)
        });
        let (w, h) = (f64::from(number.width()), f64::from(number.height()));
        painter.text(number, rect.x1 - PAD - w, rect.center().y - h / 2.0);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        if self.still {
            return None;
        }
        let hover = cx.motion("slider", "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &hover, cx.now),
            Input::Leave => {
                self.dragging = false;
                self.hover.go(0.0, &hover, cx.now);
            }
            // По числу — не «на всю громкость»: тянут только дорожку.
            Input::Press(p) if p.x <= self.line(rect).1 + GAP / 2.0 => {
                self.dragging = true;
                return self.change(self.at(rect, p.x));
            }
            Input::Move(p) if self.dragging => return self.change(self.at(rect, p.x)),
            Input::Release(p) => {
                self.dragging = false;
                if !rect.contains(p) {
                    self.hover.go(0.0, &hover, cx.now);
                }
            }
            Input::Scroll(Scroll { steps, .. }) => {
                self.wheel -= steps * f64::from(self.step);
                let whole = self.wheel.trunc();
                self.wheel -= whole;
                return self.nudge(whole as i64);
            }
            _ => {}
        }
        None
    }
    fn tracks_motion(&self) -> bool {
        self.dragging
    }
    fn tracks_hover(&self) -> bool {
        !self.still
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.shown.as_mut().is_some_and(|s| s.moving(now)) | self.hover.moving(now)
    }
    fn focusable(&self) -> bool {
        !self.still
    }
    /// Влево и вправо — на шаг, PageUp и PageDown — на четыре, Home и End
    /// — до края. Вверх и вниз ходят по карточке.
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        if key.mods.ctrl || key.mods.alt || key.mods.logo {
            return None;
        }
        let step = i64::from(self.step);
        match key.name {
            KeyName::Left => self.nudge(-step),
            KeyName::Right => self.nudge(step),
            KeyName::PageDown => self.nudge(-4 * step),
            KeyName::PageUp => self.nudge(4 * step),
            KeyName::Home => self.change(0),
            KeyName::End => self.change(self.limit),
            _ => None,
        }
    }
    fn access(&self, rect: Rect) -> Node {
        let role = if self.still {
            Role::Meter
        } else {
            Role::Slider
        };
        let mut node = Node::new(role);
        node.set_label(self.label.clone());
        node.set_numeric_value(f64::from(self.percent));
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(f64::from(self.limit));
        if !self.still {
            node.set_numeric_value_step(f64::from(self.step));
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
            node.add_action(Action::SetValue);
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        if self.still {
            return None;
        }
        match (request.action, &request.data) {
            (Action::Increment, _) => self.nudge(i64::from(self.step)),
            (Action::Decrement, _) => self.nudge(-i64::from(self.step)),
            (Action::SetValue, Some(ActionData::NumericValue(v))) => {
                self.change(v.clamp(0.0, f64::from(self.limit)).round() as u32)
            }
            _ => None,
        }
    }
    fn wheel(&self) -> Wheel {
        Wheel::Value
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
    use mercurius::{theme::Theme, ui::Ui};
    use vello_cpu::kurbo::Point;

    use super::*;

    const NOW: Duration = Duration::ZERO;

    /// Дорожка 200 точек: ячейка на PAD, число и промежуток шире.
    fn ui(limit: u32) -> Ui {
        let mut ui =
            Ui::new(Theme::default(), "test").root(mercurius::layout::Group::row().padding(0.0));
        let mut track = Track::new("t", "Динамики", limit, 5);
        track.set(50, Mood::Plain);
        ui.push(track);
        ui.resize(200.0 + PAD + NUMBER + GAP, HEIGHT);
        ui.keyboard_focus(true, NOW);
        ui
    }

    fn changed(out: Vec<(String, Response)>) -> Option<f64> {
        out.into_iter().find_map(|(_, r)| match r {
            Response::Changed(v) => Some(v),
            _ => None,
        })
    }

    #[test]
    fn mouse_drags_and_the_number_is_not_a_track() {
        let mut ui = ui(100);
        let at = |x: f64| Point::new(x, 12.0);
        ui.pointer(Input::Enter(at(20.0)), NOW);
        assert_eq!(changed(ui.pointer(Input::Press(at(40.0)), NOW)), Some(20.0));
        assert_eq!(changed(ui.pointer(Input::Move(at(90.0)), NOW)), Some(45.0));
        // Пока тянут, новости извне засечку не дёргают.
        assert!(!ui.get_mut::<Track>("t").unwrap().set(10, Mood::Plain));
        assert_eq!(
            changed(ui.pointer(Input::Move(at(999.0)), NOW)),
            Some(100.0)
        );
        ui.pointer(Input::Release(at(90.0)), NOW);
        assert!(ui.get_mut::<Track>("t").unwrap().set(10, Mood::Plain));
        let number = at(200.0 + GAP + NUMBER / 2.0);
        assert_eq!(changed(ui.pointer(Input::Press(number), NOW)), None);
    }

    #[test]
    fn wheel_and_keys_stay_within_the_limit() {
        let mut ui = ui(60);
        ui.pointer(Input::Enter(Point::new(5.0, 5.0)), NOW);
        assert_eq!(
            changed(ui.pointer(Input::Scroll(Scroll::wheel(-1.0)), NOW)),
            Some(55.0)
        );
        // Доли шага тачпада копятся.
        assert_eq!(
            changed(ui.pointer(Input::Scroll(Scroll::wheel(0.1)), NOW)),
            None
        );
        assert_eq!(
            changed(ui.pointer(Input::Scroll(Scroll::wheel(0.1)), NOW)),
            Some(54.0)
        );
        ui.key(&Key::new(KeyName::Tab), NOW);
        assert_eq!(changed(ui.key(&Key::new(KeyName::Right), NOW)), Some(59.0));
        assert_eq!(changed(ui.key(&Key::new(KeyName::Right), NOW)), Some(60.0));
        assert_eq!(changed(ui.key(&Key::new(KeyName::Right), NOW)), None);
        assert_eq!(changed(ui.key(&Key::new(KeyName::Home), NOW)), Some(0.0));
        assert_eq!(changed(ui.key(&Key::new(KeyName::Up), NOW)), None);
    }
}
