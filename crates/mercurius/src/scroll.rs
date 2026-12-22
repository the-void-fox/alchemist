//! Прокрутка группы ([`crate::layout::Group::scroll`]): на сколько уехало
//! содержимое и полоса у правого края. Держит её `Ui` по имени группы —
//! так смещение переживает пересборку окна.

use std::time::Duration;

use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::Rect;

/// Сколько полоса держится после того, как крутить перестали, прежде чем
/// таять. В это время кадров нет: `shell` ждёт по таймеру
/// ([`crate::ui::Ui::wake_at`]).
pub(crate) const BAR_HOLD: Duration = Duration::from_millis(700);
/// Полоса: толщина, отступ от краёв окна группы, самая короткая.
const BAR_W: f64 = 2.0;
const BAR_INSET: f64 = 3.0;
const BAR_MIN: f64 = 24.0;
/// Сколько у правого края мышь находит полосу и может её тянуть.
const BAR_GRIP: f64 = 12.0;

pub(crate) struct Scroller {
    pub id: String,
    /// Чья: группа в `Ui::groups` с последней раскладки.
    pub group: usize,
    /// Внешняя прокрутка, внутри которой лежит эта.
    pub parent: Option<usize>,
    /// Группа есть в текущей раскладке.
    pub alive: bool,
    /// Окно в содержимое: место группы, как его разложили (без прокрутки).
    pub view: Rect,
    /// Высота содержимого с отступами группы.
    pub content: f64,
    offset: Tween,
    /// Полоса: видна (1) или нет (0).
    pub bar: Tween,
    /// Когда полоса начнёт таять.
    pub hold: Option<Duration>,
    /// Мышь над полосой или тянет её: полоса ярче и не тает.
    pub hover: bool,
    /// Смещение стоит, и об этом уже знают: доехало — дереву диктора
    /// новые места.
    pub settled: bool,
}

impl Scroller {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            group: 0,
            parent: None,
            alive: false,
            view: Rect::ZERO,
            content: 0.0,
            offset: Tween::new(0.0),
            bar: Tween::new(0.0),
            hold: None,
            hover: false,
            settled: true,
        }
    }

    /// Насколько можно уехать вниз: на столько содержимое выше окна.
    pub fn max(&self) -> f64 {
        (self.content - self.view.height()).max(0.0)
    }

    /// Куда едет (или где стоит).
    pub fn target(&self) -> f64 {
        self.offset.target()
    }

    /// Где сейчас, не дальше краёв.
    pub fn at(&self, now: Duration) -> f64 {
        self.offset.value(now).clamp(0.0, self.max())
    }

    /// Ехать к `to`, не дальше краёв: анимацией `motion` или сразу.
    /// `true` — сдвинулось.
    pub fn go(&mut self, to: f64, motion: Option<&Motion>, now: Duration) -> bool {
        let to = to.clamp(0.0, self.max());
        if to == self.offset.target() {
            return false;
        }
        match motion {
            Some(motion) => self.offset.go(to, motion, now),
            None => self.offset = Tween::new(to),
        }
        self.settled = false;
        true
    }

    /// Сразу в начало, полосу спрятать: сменилась страница.
    pub fn reset(&mut self) {
        self.settled &= self.offset.target() == 0.0;
        self.offset = Tween::new(0.0);
        self.bar = Tween::new(0.0);
        self.hold = None;
    }

    /// Новая раскладка: содержимое стало короче — не стоять за краем.
    pub fn clamp(&mut self, now: Duration) {
        if self.offset.target() > self.max() {
            self.offset = Tween::new(self.at(now));
            self.settled = false;
        }
    }

    /// Ещё едет: нужен следующий кадр.
    pub fn moving(&mut self, now: Duration) -> bool {
        self.offset.moving(now)
    }

    /// Показать полосу: таять она начнёт через [`BAR_HOLD`] после `until`
    /// (когда смещение доедет).
    pub fn poke(&mut self, until: Duration, motion: &Motion, now: Duration) {
        self.bar.go(1.0, motion, now);
        self.hold = (!self.hover).then_some(until + BAR_HOLD);
    }

    /// Мышь пришла на полосу (`true`) или ушла с неё.
    pub fn set_hover(&mut self, hover: bool, motion: &Motion, now: Duration) {
        if hover == self.hover {
            return;
        }
        self.hover = hover;
        if hover {
            self.bar.go(1.0, motion, now);
            self.hold = None;
        } else {
            self.hold = Some(now + BAR_HOLD);
        }
    }

    /// Полоса отстояла своё — таять (с того мгновения, когда было пора).
    pub fn tick(&mut self, motion: &Motion, now: Duration) {
        if let Some(at) = self.hold
            && now >= at
        {
            self.hold = None;
            self.bar.go(0.0, motion, at);
        }
    }

    /// Дорожка полосы у правого края окна `view` (как оно видно сейчас).
    fn track(view: Rect) -> Rect {
        Rect::new(
            view.x1 - BAR_INSET - BAR_W,
            view.y0 + BAR_INSET,
            view.x1 - BAR_INSET,
            (view.y1 - BAR_INSET).max(view.y0 + BAR_INSET),
        )
    }

    /// Бегунок полосы в окне `view`. Прокручивать нечего — его нет.
    pub fn thumb(&self, view: Rect, now: Duration) -> Option<Rect> {
        let max = self.max();
        if max <= 0.0 || self.content <= 0.0 {
            return None;
        }
        let track = Self::track(view);
        let room = track.height();
        let h = (room * self.view.height() / self.content).clamp(BAR_MIN.min(room), room);
        let y = track.y0 + (room - h) * (self.at(now) / max);
        Some(Rect::new(track.x0, y, track.x1, y + h))
    }

    /// Где мышь берётся за полосу: полоска у правого края окна.
    pub fn grip(&self, view: Rect) -> Option<Rect> {
        (self.max() > 0.0).then(|| Rect::new(view.x1 - BAR_GRIP, view.y0, view.x1, view.y1))
    }

    /// Тянут полосу: верх бегунка — на `top` (точки окна).
    pub fn drag_to(&mut self, view: Rect, top: f64, now: Duration) -> bool {
        let Some(thumb) = self.thumb(view, now) else {
            return false;
        };
        let track = Self::track(view);
        let room = track.height() - thumb.height();
        if room <= 0.0 {
            return false;
        }
        let share = ((top - track.y0) / room).clamp(0.0, 1.0);
        self.go(share * self.max(), None, now)
    }

    /// Толщина полосы: скругление — половина.
    pub fn bar_radius() -> f64 {
        BAR_W / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scroller() -> Scroller {
        let mut s = Scroller::new("page");
        s.view = Rect::new(0.0, 0.0, 100.0, 200.0);
        s.content = 800.0;
        s
    }

    #[test]
    fn stays_inside_its_edges() {
        let mut s = scroller();
        assert_eq!(s.max(), 600.0);
        assert!(s.go(1000.0, None, Duration::ZERO));
        assert_eq!(s.target(), 600.0);
        assert!(
            !s.go(700.0, None, Duration::ZERO),
            "дальше края — ни с места"
        );
        s.go(-50.0, None, Duration::ZERO);
        assert_eq!(s.target(), 0.0);
        // Содержимое стало короче — смещение не за краем.
        s.go(600.0, None, Duration::ZERO);
        s.content = 300.0;
        s.clamp(Duration::ZERO);
        assert_eq!(s.target(), 100.0);
    }

    #[test]
    fn thumb_follows_the_offset_and_the_drag() {
        let mut s = scroller();
        let view = s.view;
        let thumb = s.thumb(view, Duration::ZERO).unwrap();
        // Окно — четверть содержимого: бегунок — четверть дорожки.
        assert_eq!(thumb.y0, BAR_INSET);
        assert!((thumb.height() - (200.0 - 2.0 * BAR_INSET) / 4.0).abs() < 1e-9);
        assert!(thumb.x1 <= view.x1 && thumb.x0 >= view.x1 - BAR_GRIP);
        s.go(600.0, None, Duration::ZERO);
        let end = s.thumb(view, Duration::ZERO).unwrap();
        assert!((end.y1 - (200.0 - BAR_INSET)).abs() < 1e-9, "{end:?}");
        // Бегунок вытянули на середину дорожки — и смещение посередине.
        let room = 200.0 - 2.0 * BAR_INSET - end.height();
        s.drag_to(view, BAR_INSET + room / 2.0, Duration::ZERO);
        assert!((s.target() - 300.0).abs() < 1e-9);
        // Прокручивать нечего — полосы нет.
        s.content = 150.0;
        assert_eq!(s.thumb(view, Duration::ZERO), None);
        assert_eq!(s.grip(view), None);
    }
}
