//! Смена страницы: содержимое прокручиваемой группы сменилось другим
//! (раздел настроек) или в неё добавились строки (раскрылся плагин).
//! Прежнее уходит, новое приходит — видом из `[appear] page` темы:
//!
//! - `fade` — прежнее гаснет, новое проявляется со сдвигом (`page.leave`,
//!   `page.enter`);
//! - `construct` — от выбранного раздела идут линии, части — вслед за ними
//!   (`construct.…`, у страницы — `#page.…`);
//! - `mercury` — новая страница заливает прежнюю из выбранного раздела
//!   (`page.flow`).
//!
//! Щёлкать по новому можно сразу: виджеты уже на своих местах.

use std::{collections::HashSet, time::Duration};

use transmutatio::{Motion, Tween};
#[cfg(feature = "construct")]
use vello_cpu::kurbo::Point;
use vello_cpu::kurbo::Rect;

#[cfg(feature = "construct")]
use super::Stage;
use super::{Part, Ui, plate, within};
#[cfg(feature = "construct")]
use crate::construct::{Plan, Timing};
#[cfg(any(feature = "construct", feature = "liquid"))]
use crate::theme::Look;
use crate::{paint::Painter, widget::Widget};

/// На сколько точек ниже своего места новая страница, пока проявляется.
const RISE: f64 = 10.0;

/// Что и откуда меняется.
#[derive(Clone, Copy, Debug)]
pub struct Page<'a> {
    /// Прокручиваемая группа со страницей.
    pub group: &'a str,
    /// Виджет, от которого всё идёт: раздел слева, кнопка «Настроить».
    pub from: &'a str,
    /// Страница другая целиком; иначе показываются только новые виджеты.
    pub whole: bool,
}

pub(super) struct Turn {
    group: String,
    #[cfg_attr(not(any(feature = "construct", feature = "liquid")), allow(dead_code))]
    from: String,
    /// Имена, что были и до смены: они стоят на месте. `None` — новое всё.
    known: Option<HashSet<String>>,
    ghosts: Ghosts,
    kind: Kind,
    leave: Motion,
    /// Когда началась; до первого кадра — `None`.
    pub(super) start: Option<Duration>,
}

enum Kind {
    Fade(Motion),
    #[cfg(feature = "construct")]
    Construct(Box<Timing>),
    #[cfg(feature = "liquid")]
    Flow(Motion),
}

/// Прежняя страница: стоит, где стояла, пока её не сменят.
#[derive(Default)]
struct Ghosts {
    widgets: Vec<(Box<dyn Widget>, Rect, Option<Rect>)>,
    /// Плашки: место, обрезка, есть ли рамка.
    plates: Vec<(Rect, Option<Rect>, bool)>,
    lines: Vec<(Rect, Option<Rect>)>,
}

/// Доля пути анимации через `t` после начала.
fn along(motion: &Motion, t: Duration) -> f64 {
    let mut tween = Tween::new(0.0);
    tween.go(1.0, motion, Duration::ZERO);
    tween.value(t)
}

impl Turn {
    fn length(&self) -> Duration {
        let new = match &self.kind {
            Kind::Fade(motion) => motion.length(),
            #[cfg(feature = "construct")]
            Kind::Construct(timing) => timing.length(),
            #[cfg(feature = "liquid")]
            Kind::Flow(motion) => motion.length(),
        };
        new.max(self.leave.length())
    }

    pub(super) fn over(&self, now: Duration) -> bool {
        (self.start).is_some_and(|start| now.saturating_sub(start) >= self.length())
    }

    /// За работу взялись: у построения — сразу все части.
    pub(super) fn hurry(&mut self, now: Duration) {
        #[cfg(feature = "construct")]
        if let (Kind::Construct(timing), Some(start)) = (&self.kind, &mut self.start) {
            *start = (*start).min(now.saturating_sub(timing.settled()));
        }
        #[cfg(not(feature = "construct"))]
        let _ = now;
    }
}

impl Ui {
    /// [`Ui::rebuild`], после которого содержимое `page.group` сменяется
    /// анимацией. Что пережило пересборку (`keep`), не уходит.
    pub fn rebuild_page(
        &mut self,
        keep: &[&str],
        now: Duration,
        page: Page,
        build: impl FnOnce(&mut Self),
    ) {
        let kind = self.page_kind();
        let scroll = self.scrolls.iter().position(|s| s.id == page.group);
        let (Some(kind), Some(scroll)) = (kind, scroll) else {
            self.turn = None;
            return self.rebuild(keep, now, build);
        };
        let inside = |s: &Option<usize>| self.scroll_inside(*s, scroll);
        let within: Vec<bool> = self.widget_scroll.iter().map(inside).collect();
        let mut ghosts = Ghosts::default();
        let known = (!page.whole).then(|| self.ids().map(str::to_owned).collect());
        if page.whole {
            for (g, rect) in self.group_rects.iter().enumerate() {
                let group = &self.groups[g];
                if group.card && inside(&self.group_scroll[g]) {
                    (ghosts.plates).push((*rect, self.group_clips[g], group.outline));
                }
            }
            for (i, rect) in self.separators.iter().enumerate() {
                if inside(&self.separator_scroll[i]) {
                    ghosts.lines.push((*rect, self.separator_clips[i]));
                }
            }
        }
        let places: Vec<_> = (self.rects.iter().copied())
            .zip(self.clips.iter().copied())
            .collect();
        let gone = self.rebuild_with(keep, now, build);
        if page.whole {
            for (i, widget) in gone {
                // Уехавшее за край прокрутки не видно и так.
                if let Some(&(rect, clip)) = places.get(i)
                    && within.get(i) == Some(&true)
                    && clip.is_none_or(|c| c.overlaps(rect))
                {
                    ghosts.widgets.push((widget, rect, clip));
                }
            }
        }
        self.turn = Some(Turn {
            group: page.group.into(),
            from: page.from.into(),
            known,
            ghosts,
            kind,
            leave: self.theme.motion("page", "leave", page.group),
            start: None,
        });
    }

    /// Каким видом сменится страница; `None` — сразу.
    fn page_kind(&self) -> Option<Kind> {
        let motion = |what| self.theme.motion("page", what, "page");
        let kind = match self.theme.appear.look("page") {
            #[cfg(feature = "construct")]
            Look::Construct => Kind::Construct(Box::new(Timing::new(&self.theme, "page")?)),
            #[cfg(feature = "liquid")]
            Look::Mercury => Kind::Flow(motion("flow")),
            _ => Kind::Fade(motion("enter")),
        };
        match &kind {
            Kind::Fade(m) if m.length().is_zero() => None,
            #[cfg(feature = "liquid")]
            Kind::Flow(m) if m.length().is_zero() => None,
            _ => Some(kind),
        }
    }

    /// Нарисовать всё, пока страница `turn` сменяется.
    pub(super) fn paint_turn(&mut self, painter: &mut Painter, now: Duration, turn: &mut Turn) {
        let Some(scroll) = (self.scrolls.iter()).position(|s| s.alive && s.id == turn.group) else {
            return self.paint_parts(painter, now, None, &Part::All, None);
        };
        let t = turn.start.map_or(Duration::ZERO, |s| now.saturating_sub(s));
        let fresh: Vec<bool> = (self.widgets.iter().enumerate())
            .map(|(i, w)| {
                self.scroll_inside(self.widget_scroll[i], scroll)
                    && (turn.known.as_ref()).is_none_or(|known| !known.contains(w.id()))
            })
            .collect();
        let whole = turn.known.is_none();
        let old = Part::Old {
            scroll,
            fresh: &fresh,
            whole,
        };
        let new = Part::New {
            scroll,
            fresh: &fresh,
            whole,
        };
        #[cfg(any(feature = "construct", feature = "liquid"))]
        let from = self.widgets.iter().position(|w| w.id() == turn.from);
        #[cfg(any(feature = "construct", feature = "liquid"))]
        let (view, _) = self.scroll_views[scroll];
        #[cfg(any(feature = "construct", feature = "liquid"))]
        let start = from.map_or(view, |i| self.rects[i]);
        match &turn.kind {
            Kind::Fade(enter) => {
                self.paint_parts(painter, now, None, &old, None);
                self.paint_ghosts(painter, now, &mut turn.ghosts, 1.0 - along(&turn.leave, t));
                let shown = along(enter, t).clamp(0.0, 1.0);
                painter.faded(shown, |p| {
                    p.shifted(0.0, RISE * (1.0 - shown), |p| {
                        self.paint_parts(p, now, None, &new, None);
                    });
                });
            }
            #[cfg(feature = "construct")]
            Kind::Construct(timing) => {
                let sign = from.map(|i| (i, timing.turn(t)));
                self.paint_parts(painter, now, None, &old, sign);
                self.paint_ghosts(painter, now, &mut turn.ghosts, 1.0 - along(&turn.leave, t));
                let origin = Point::new(view.x0, start.center().y.clamp(view.y0, view.y1));
                let supports = self.page_supports(&new, view);
                let stage = Stage {
                    timing: (**timing).clone(),
                    plan: Plan::new(origin, view, &supports),
                    origin,
                    sign: None,
                    popup: false,
                    at: t,
                };
                self.paint_parts(painter, now, Some(&stage), &new, None);
                painter.clipped(view, |p| stage.paint_lines(p));
            }
            #[cfg(feature = "liquid")]
            Kind::Flow(motion) => {
                let t = along(motion, t);
                self.paint_parts(painter, now, None, &old, None);
                let c = self.theme.colors.clone();
                let line = c.line_strong.fade((1.0 - t).clamp(0.0, 0.25) * 4.0);
                if whole {
                    self.paint_ghosts(painter, now, &mut turn.ghosts, 1.0);
                    let edge = crate::liquid::front(view, start.center().y, t);
                    let path = crate::liquid::flooded(view, &edge);
                    painter.fill_path(&path, if self.sheet { c.card } else { c.background });
                    painter.clipped_path(&path, |p| {
                        self.paint_parts(p, now, None, &new, None);
                    });
                    painter.clipped(view, |p| p.polyline(&edge, 1.0, line));
                } else {
                    // Новые строки вытекают из своей кнопки.
                    let rects = self.rects.iter().zip(&fresh).filter(|(_, new)| **new);
                    let Some(all) = rects.map(|(r, _)| *r).reduce(|a, b| a.union(b)) else {
                        return;
                    };
                    let all = all.inflate(8.0, 8.0).intersect(view);
                    let radius = self.theme.shape.radius;
                    let shape = crate::liquid::pour(start, all, radius, t.min(1.0));
                    shape.paint(painter, c.card, line);
                    let shown = ((t - 0.3) / 0.7).clamp(0.0, 1.0);
                    painter.clipped_path(&shape.body, |p| {
                        p.faded(shown, |p| self.paint_parts(p, now, None, &new, None));
                    });
                }
            }
        }
    }

    /// Опоры линий — только у того, что приходит и видно.
    #[cfg(feature = "construct")]
    fn page_supports(&self, new: &Part, view: Rect) -> Vec<Rect> {
        let mut out = Vec::new();
        for (g, rect) in self.group_rects.iter().enumerate() {
            if self.groups[g].card && new.takes_box(self, self.group_scroll[g]) {
                out.push(*rect);
            }
        }
        for (i, line) in self.separators.iter().enumerate() {
            if new.takes_box(self, self.separator_scroll[i]) {
                out.push(*line);
            }
        }
        for (i, (widget, rect)) in self.widgets.iter().zip(&self.rects).enumerate() {
            if new.takes_widget(i) {
                out.extend(widget.supports(*rect));
            }
        }
        out.retain(|r| r.y1 > view.y0 && r.y0 < view.y1);
        out
    }

    fn paint_ghosts(
        &mut self,
        painter: &mut Painter,
        now: Duration,
        ghosts: &mut Ghosts,
        shown: f64,
    ) {
        if shown <= 0.0 || (ghosts.widgets.is_empty() && ghosts.lines.is_empty()) {
            return;
        }
        painter.faded(shown.min(1.0), |painter| {
            for (rect, clip, outline) in &ghosts.plates {
                within(painter, *clip, *rect, |p| {
                    plate(p, &self.theme, *rect, *outline);
                });
            }
            for (line, clip) in &ghosts.lines {
                let color = self.theme.colors.separator;
                within(painter, *clip, *line, |p| p.fill(*line, 0.0, color));
            }
            let (mut cx, _) = self.cx(now);
            for (widget, rect, clip) in &mut ghosts.widgets {
                within(painter, *clip, *rect, |p| widget.paint(&mut cx, p, *rect));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        layout::Group,
        theme::Theme,
        widget::{Input, Response},
        widgets::{Button, Label},
    };
    use vello_cpu::kurbo::Point;

    const T: Duration = Duration::ZERO;
    const MS: fn(u64) -> Duration = Duration::from_millis;
    const PAGE: Page = Page {
        group: "content",
        from: "nav:b",
        whole: true,
    };

    fn build(ui: &mut Ui, page: &str) {
        ui.group(Group::column().scroll("side"), |ui| {
            for id in ["nav:a", "nav:b"] {
                ui.push(Button::new(id, id));
            }
        });
        ui.mark("nav", Some(&format!("nav:{page}")));
        ui.separator();
        ui.group(Group::column().grow().scroll("content"), |ui| {
            for i in 0..4 {
                ui.push(Label::new(&format!("{page}:{i}"), "Строка"));
                ui.separator();
            }
            ui.push(Button::new(&format!("{page}:go"), "Дальше"));
        });
    }

    fn ui(theme: &str) -> Ui {
        let theme = Theme::parse(Some(theme)).unwrap();
        let mut ui = Ui::new(theme, "test").root(Group::row());
        build(&mut ui, "a");
        ui.resize(400.0, 300.0);
        ui.committed(T);
        paint(&mut ui, T);
        ui
    }

    fn paint(ui: &mut Ui, now: Duration) -> Vec<u8> {
        let mut painter = Painter::new();
        painter.begin(400, 300, 1.0);
        ui.paint(&mut painter, now);
        let mut out = vec![0; 400 * 300 * 4];
        painter.finish(&mut out);
        ui.committed(now);
        out
    }

    #[test]
    fn every_look_ends_on_the_plain_page() {
        for look in ["fade", "construct", "mercury"] {
            let mut ui = ui(&format!("[appear]\nstyle = \"{look}\""));
            let before = paint(&mut ui, T);
            // «a:go» просили сохранить, но новой странице он не нужен.
            ui.rebuild_page(&["a:go"], T, PAGE, |ui| build(ui, "b"));
            let turn = ui.turn.as_ref().expect(look);
            let length = turn.length();
            assert!(length > MS(100) && length < MS(900), "{look}: {length:?}");
            // Прежние строки ещё стоят, время — от первого кадра.
            assert_eq!(turn.ghosts.widgets.len(), 5);
            assert_eq!(turn.ghosts.lines.len(), 4);
            paint(&mut ui, MS(50));
            let mid = paint(&mut ui, MS(50) + length / 3);
            assert!(mid != before, "{look}");
            assert!(ui.animating(MS(50) + length / 2));
            let end = paint(&mut ui, MS(2000));
            assert!(ui.turn.is_none());
            assert!(mid != end, "{look}: на трети пути ещё не всё");
            ui.rebuild(&[], MS(2000), |ui| build(ui, "b"));
            assert!(end == paint(&mut ui, MS(4000)), "{look}: следов нет");
            assert!(!ui.animating(MS(4000)));
        }
    }

    #[test]
    fn new_page_answers_at_once() {
        let mut ui = ui("[appear]\nstyle = \"construct\"");
        ui.rebuild_page(&[], T, PAGE, |ui| build(ui, "b"));
        paint(&mut ui, T);
        let at = (ui.widgets.iter()).position(|w| w.id() == "b:go").unwrap();
        let p: Point = ui.rects[at].center();
        ui.pointer(Input::Enter(p), MS(10));
        ui.pointer(Input::Press(p), MS(10));
        assert_eq!(
            ui.pointer(Input::Release(p), MS(20)),
            vec![("b:go".into(), Response::Clicked)]
        );
    }

    #[test]
    fn switched_off_it_is_sudden() {
        for off in [
            "[motion.default]\nenabled = false",
            "[motion.page]\nenabled = false\n[motion.construct]\nenabled = false",
        ] {
            for look in ["fade", "construct", "mercury"] {
                let mut ui = ui(&format!("[appear]\nstyle = \"{look}\"\n{off}"));
                ui.rebuild_page(&[], T, PAGE, |ui| build(ui, "b"));
                assert!(ui.turn.is_none(), "{look} {off}");
            }
        }
    }

    #[test]
    fn only_new_rows_come_when_something_unfolds() {
        for look in ["fade", "construct", "mercury"] {
            let mut ui = ui(&format!("[appear]\nstyle = \"{look}\""));
            let page = Page {
                from: "a:go",
                whole: false,
                ..PAGE
            };
            ui.rebuild_page(&[], T, page, |ui| {
                build(ui, "a");
                ui.push(Label::new("new", "Новая"));
            });
            let turn = ui.turn.as_ref().unwrap();
            assert!(turn.ghosts.widgets.is_empty(), "стоящее не двоится");
            assert!(!turn.known.as_ref().unwrap().contains("new"));
            for ms in [0, 60, 200] {
                paint(&mut ui, MS(ms));
            }
        }
    }
}
