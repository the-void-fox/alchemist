//! Обзор, как в niri: столы монитора уменьшены и стоят друг под другом,
//! открытый — посередине. Окна в них живые.
//!
//! Действие `overview` открывает обзор на всех мониторах и закрывает его.
//! Пока он открыт, клавиатура и мышь — его:
//! - щелчок по окну — фокус ему, обзор закрывается; по столу — открыть стол;
//!   мимо столов или правой кнопкой — закрыть;
//! - окно тащат левой кнопкой на другой стол — оно переезжает туда, хоть на
//!   другой монитор;
//! - средняя кнопка по окну — закрыть окно;
//! - колесо, Up и Down (k, j, Page_Up, Page_Down) — соседний стол
//!   посередине; цифры — стол с этим номером; Escape и Return — закрыть,
//!   открыв стол, который посередине.
//!
//! Видны столы с окнами, открытый и первый пустой после них — туда можно
//! перенести окно (`show = "all"` — все девять). Открывается и закрывается
//! плавно: открытый стол уменьшается из себя самого.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use alchemist_api::{
    Button, Color, Core, Element, Extension, Input, Plugin, Point, Rect, Settings, Size, View,
    WindowId, WorkspaceId, map_rect,
};
use serde::Deserialize;

pub static PLUGIN: Plugin = Plugin::new(
    "overview",
    "Обзор: столы монитора уменьшены, окно можно выбрать или перенести",
)
.with_extension(new)
.with_actions(&["overview"]);

/// Таблица `[overview]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Во сколько раз уменьшен стол.
    zoom: f64,
    /// Зазор между столами.
    gap: i32,
    /// Сколько длится открытие и закрытие, мс; 0 — сразу.
    duration: u64,
    /// Фон обзора.
    backdrop: Color,
    /// Стол без окон и место вокруг них.
    card: Color,
    /// Рамка окна под курсором.
    ring: Color,
    ring_width: i32,
    /// Какие столы видны.
    show: Show,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Show {
    /// С окнами, открытый и первый пустой после них.
    #[default]
    Occupied,
    /// Все девять.
    All,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            zoom: 0.5,
            gap: 24,
            duration: 250,
            backdrop: Color::rgba(0x0b0b0dff),
            card: Color::rgba(0x1b1c22ff),
            ring: Color::rgba(0xc8cad4ff),
            ring_width: 2,
            show: Show::Occupied,
        }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if !(0.05..=1.0).contains(&config.zoom) {
        return Err(format!("zoom = {}: нужно от 0.05 до 1", config.zoom));
    }
    if config.gap < 0 || config.ring_width < 0 {
        return Err("gap и ring-width — 0 или больше".into());
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Overview {
        config: parse(settings)?,
        open: None,
    }))
}

/// Плавный переход от одного числа к другому.
#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f64,
    to: f64,
    start: Instant,
    duration: Duration,
}

impl Tween {
    fn still(value: f64, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
        }
    }

    fn progress(&self, now: Instant) -> f64 {
        if self.duration.is_zero() {
            return 1.0;
        }
        (now.saturating_duration_since(self.start).as_secs_f64() / self.duration.as_secs_f64())
            .clamp(0.0, 1.0)
    }

    fn value(&self, now: Instant) -> f64 {
        // Быстро в начале, мягко в конце.
        let p = 1.0 - (1.0 - self.progress(now)).powi(3);
        self.from + (self.to - self.from) * p
    }

    fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.0
    }

    /// Ехать к `to` от того, где сейчас.
    fn retarget(&mut self, to: f64, now: Instant, duration: Duration) {
        if to != self.to {
            *self = Self {
                from: self.value(now),
                to,
                start: now,
                duration,
            };
        }
    }
}

/// Что посередине на мониторе и куда едет прокрутка.
struct Scroll {
    selected: WorkspaceId,
    /// Ряд посередине, дробный, пока едет.
    pos: Option<Tween>,
}

/// Что видно на мониторе в последнем кадре: по этому ищется, куда попала
/// мышь.
#[derive(Default)]
struct Frame {
    rows: Vec<(WorkspaceId, Rect)>,
    /// Окна в рядах, на экране, снизу вверх.
    windows: Vec<(WindowId, WorkspaceId, Rect)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Window(WindowId, WorkspaceId, Rect),
    Workspace(WorkspaceId),
    Nothing,
}

/// Нажатая левая кнопка: щелчок или начало переноса.
struct Press {
    from: Point,
    at: Point,
    target: Target,
    moved: bool,
}

struct Open {
    /// 0 — стол как есть, 1 — обзор.
    zoom: Tween,
    closing: bool,
    monitors: HashMap<String, Scroll>,
    frames: HashMap<String, Frame>,
    hover: Option<WindowId>,
    press: Option<Press>,
    /// Колесо до целого щелчка.
    wheel: f64,
}

struct Overview {
    config: Config,
    open: Option<Open>,
}

/// Сдвиг мыши, после которого нажатие — уже перенос, а не щелчок.
const DRAG_START: i32 = 6;

impl Overview {
    fn duration(&self) -> Duration {
        Duration::from_millis(self.config.duration)
    }

    fn open(&mut self, core: &mut dyn Core) {
        let now = Instant::now();
        let duration = self.duration();
        let zoom = match self.open.take() {
            // Закрывался — раскрыться обратно оттуда, где был.
            Some(mut open) => {
                open.zoom.retarget(1.0, now, duration);
                open.zoom
            }
            None => Tween {
                from: 0.0,
                to: 1.0,
                start: now,
                duration,
            },
        };
        let monitors = core
            .monitors()
            .into_iter()
            .filter_map(|m| {
                let selected = core.shown_workspace(&m)?;
                Some((
                    m,
                    Scroll {
                        selected,
                        pos: None,
                    },
                ))
            })
            .collect();
        self.open = Some(Open {
            zoom,
            closing: false,
            monitors,
            frames: HashMap::new(),
            hover: None,
            press: None,
            wheel: 0.0,
        });
        core.grab_input();
        core.redraw();
    }

    /// Закрыть: фокус окну `window` (его стол откроется) или открыть стол,
    /// который посередине у монитора под курсором.
    fn close(&mut self, window: Option<WindowId>, core: &mut dyn Core) {
        let duration = self.duration();
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match window {
            Some(id) => core.activate_window(id),
            None => {
                let monitor = core.pointer().map(|(m, _)| m).or(core.focused_monitor());
                let selected = monitor.and_then(|m| Some((open.monitors.get(&m)?.selected, m)));
                if let Some((ws, m)) = selected
                    && core.shown_workspace(&m) != Some(ws)
                {
                    core.show_workspace(ws);
                }
            }
        }
        // Каждый монитор возвращается к своему открытому столу.
        for (m, scroll) in &mut open.monitors {
            if let Some(shown) = core.shown_workspace(m) {
                scroll.selected = shown;
            }
        }
        open.closing = true;
        open.zoom.retarget(0.0, Instant::now(), duration);
        open.press = None;
        open.hover = None;
        core.release_input();
        core.redraw();
    }

    /// Столы обзора на мониторе.
    fn rows(&self, monitor: &str, core: &dyn Core) -> Vec<WorkspaceId> {
        let all = core.workspaces(monitor);
        if self.config.show == Show::All {
            return all;
        }
        let shown = core.shown_workspace(monitor);
        let occupied = |ws: WorkspaceId| !core.windows(ws).is_empty();
        let last = all.iter().rposition(|&ws| occupied(ws));
        all.iter()
            .enumerate()
            .filter(|&(i, &ws)| occupied(ws) || Some(ws) == shown || i == last.map_or(0, |l| l + 1))
            .map(|(_, &ws)| ws)
            .collect()
    }

    /// Соседний стол посередине на мониторе под курсором.
    fn step(&mut self, by: isize, core: &mut dyn Core) {
        let Some(monitor) = core.pointer().map(|(m, _)| m).or(core.focused_monitor()) else {
            return;
        };
        let rows = self.rows(&monitor, core);
        let Some(scroll) = self
            .open
            .as_mut()
            .and_then(|o| o.monitors.get_mut(&monitor))
        else {
            return;
        };
        let here = rows
            .iter()
            .position(|&ws| ws == scroll.selected)
            .unwrap_or(0);
        let to = (here as isize + by).clamp(0, rows.len() as isize - 1) as usize;
        if let Some(&ws) = rows.get(to) {
            scroll.selected = ws;
            core.redraw();
        }
    }

    /// Что под точкой `at` монитора.
    fn target(&self, monitor: &str, at: Point) -> Target {
        let Some(frame) = self.open.as_ref().and_then(|o| o.frames.get(monitor)) else {
            return Target::Nothing;
        };
        if let Some(&(id, ws, rect)) = frame.windows.iter().rev().find(|(_, _, r)| r.contains(at)) {
            return Target::Window(id, ws, rect);
        }
        match frame.rows.iter().find(|(_, r)| r.contains(at)) {
            Some(&(ws, _)) => Target::Workspace(ws),
            None => Target::Nothing,
        }
    }

    fn release(&mut self, monitor: &str, at: Point, core: &mut dyn Core) {
        let Some(press) = self.open.as_mut().and_then(|o| o.press.take()) else {
            return;
        };
        if press.moved {
            // Перенос: окно — на стол под курсором.
            if let Target::Window(id, from, _) = press.target
                && let Target::Window(_, to, _) | Target::Workspace(to) = self.target(monitor, at)
                && to != from
            {
                core.move_window(id, to);
            }
            core.redraw();
            return;
        }
        match press.target {
            Target::Window(id, ..) => self.close(Some(id), core),
            Target::Workspace(ws) => {
                if let Some(scroll) = self.open.as_mut().and_then(|o| o.monitors.get_mut(monitor)) {
                    scroll.selected = ws;
                }
                self.close(None, core);
            }
            Target::Nothing => self.close(None, core),
        }
    }
}

/// Где стоят столы обзора на мониторе `size`. `work` — место для окон
/// (в координатах монитора), `scroll` — какой ряд посередине (дробный),
/// `t` — 0: стол как есть, 1: обзор. При `t = 0` ряд `scroll` — ровно
/// `work`, поэтому обзор раскрывается из самого стола.
fn row_rects(
    size: Size,
    work: Rect,
    rows: usize,
    scroll: f64,
    t: f64,
    zoom: f64,
    gap: i32,
) -> Vec<Rect> {
    let z = 1.0 - (1.0 - zoom) * t;
    let (w, h) = (work.w as f64 * z, work.h as f64 * z);
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let cx = lerp(work.x as f64 + work.w as f64 / 2.0, size.w as f64 / 2.0);
    let cy = lerp(work.y as f64 + work.h as f64 / 2.0, size.h as f64 / 2.0);
    let step = h + gap as f64 * t;
    (0..rows)
        .map(|k| {
            let y = cy + (k as f64 - scroll) * step;
            Rect::new(
                (cx - w / 2.0).round() as i32,
                (y - h / 2.0).round() as i32,
                w.round() as i32,
                h.round() as i32,
            )
        })
        .collect()
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.w).min(b.x + b.w);
    let bottom = (a.y + a.h).min(b.y + b.h);
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}

/// Рамка толщиной `width` вокруг `r`, снаружи: четыре полосы.
fn ring(r: Rect, width: i32, color: Color) -> [Element; 4] {
    let solid = |rect| Element::Solid { rect, color };
    [
        solid(Rect::new(r.x - width, r.y - width, r.w + 2 * width, width)),
        solid(Rect::new(r.x - width, r.y + r.h, r.w + 2 * width, width)),
        solid(Rect::new(r.x - width, r.y, width, r.h)),
        solid(Rect::new(r.x + r.w, r.y, width, r.h)),
    ]
}

impl Extension for Overview {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = parse(settings)?;
        Ok(())
    }

    fn action(&mut self, name: &str, _args: &str, core: &mut dyn Core) {
        if name != "overview" {
            return;
        }
        match &self.open {
            Some(open) if !open.closing => self.close(None, core),
            _ => self.open(core),
        }
    }

    fn view(&mut self, monitor: &str, core: &mut dyn Core) -> Option<View> {
        let now = Instant::now();
        let duration = self.duration();
        let open = self.open.as_ref()?;
        if open.closing && open.zoom.done(now) {
            self.open = None;
            return None;
        }
        let t = open.zoom.value(now);
        let size = core.monitor_size(monitor)?;
        let rows = self.rows(monitor, core);
        let work = core.workspace_area(*rows.first()?)?;
        let config = self.config.clone();
        let open = self.open.as_mut()?;
        let scroll = open.monitors.entry(monitor.to_owned()).or_insert(Scroll {
            selected: core.shown_workspace(monitor)?,
            pos: None,
        });
        let index = match rows.iter().position(|&ws| ws == scroll.selected) {
            Some(i) => i,
            // Стол пропал из обзора (опустел) — открытый.
            None => {
                let shown = core.shown_workspace(monitor);
                let i = rows.iter().position(|&ws| Some(ws) == shown).unwrap_or(0);
                scroll.selected = rows[i];
                i
            }
        };
        let pos = scroll.pos.get_or_insert(Tween::still(index as f64, now));
        pos.retarget(index as f64, now, duration);
        let s = pos.value(now);
        let animating = !open.zoom.done(now) || !pos.done(now);

        let rects = row_rects(size, work, rows.len(), s, t, config.zoom, config.gap);
        let mut elements = vec![Element::Solid {
            rect: Rect::new(0, 0, size.w, size.h),
            color: config.backdrop.faded(t as f32),
        }];
        let mut frame = Frame::default();
        let screen = Rect::new(0, 0, size.w, size.h);
        for (k, (&ws, &rect)) in rows.iter().zip(&rects).enumerate() {
            if intersect(rect, screen).is_none() {
                continue;
            }
            // Соседи проявляются вместе с обзором; тот, что посередине, виден
            // всегда.
            let near = (1.0 - (k as f64 - s).abs()).clamp(0.0, 1.0);
            let alpha = t.max(near) as f32;
            elements.push(Element::Solid {
                rect,
                color: config.card.faded(t as f32),
            });
            elements.push(Element::Workspace {
                id: ws,
                rect,
                alpha,
            });
            frame.rows.push((ws, rect));
            for (id, placed) in core.window_rects(ws) {
                if let Some(on_screen) = intersect(map_rect(placed, work, rect), rect) {
                    frame.windows.push((id, ws, on_screen));
                }
            }
        }
        if !open.closing {
            if let Some(&(_, _, rect)) = open
                .hover
                .and_then(|id| frame.windows.iter().rev().find(|(w, ..)| *w == id))
            {
                elements.extend(ring(rect, config.ring_width, config.ring.faded(t as f32)));
            }
            // Окно, которое переносят, — под курсором, поверх всего.
            if let Some(Press {
                from,
                at,
                target: Target::Window(id, _, rect),
                moved: true,
            }) = &open.press
            {
                let rect = Rect::new(
                    rect.x + at.x - from.x,
                    rect.y + at.y - from.y,
                    rect.w,
                    rect.h,
                );
                elements.push(Element::Window {
                    id: *id,
                    rect,
                    alpha: 0.85,
                });
            }
        }
        open.frames.insert(monitor.to_owned(), frame);
        Some(View {
            elements,
            cover: true,
            animating,
        })
    }

    fn grabbed(&mut self, input: &Input, core: &mut dyn Core) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.closing {
            return;
        }
        match *input {
            Input::Key {
                name,
                pressed: true,
                ..
            } => match name {
                "Escape" | "Return" | "KP_Enter" => self.close(None, core),
                "Up" | "k" | "Page_Up" => self.step(-1, core),
                "Down" | "j" | "Page_Down" => self.step(1, core),
                digit => {
                    let Some(n) = digit.parse::<usize>().ok().filter(|n| (1..=9).contains(n))
                    else {
                        return;
                    };
                    let Some(monitor) = core.pointer().map(|(m, _)| m).or(core.focused_monitor())
                    else {
                        return;
                    };
                    if let Some(&ws) = core.workspaces(&monitor).get(n - 1)
                        && let Some(scroll) = open.monitors.get_mut(&monitor)
                    {
                        scroll.selected = ws;
                        self.close(None, core);
                    }
                }
            },
            Input::Key { .. } => {}
            Input::Motion { monitor, at } => {
                let hover = match self.target(monitor, at) {
                    Target::Window(id, ..) => Some(id),
                    _ => None,
                };
                let Some(open) = self.open.as_mut() else {
                    return;
                };
                if let Some(press) = &mut open.press {
                    press.at = at;
                    press.moved |= (at.x - press.from.x).abs() > DRAG_START
                        || (at.y - press.from.y).abs() > DRAG_START;
                }
                if hover != open.hover || open.press.as_ref().is_some_and(|p| p.moved) {
                    open.hover = hover;
                    core.redraw();
                }
            }
            Input::Button {
                monitor,
                at,
                button,
                pressed,
            } => match (button, pressed) {
                (Button::Left, true) => {
                    let target = self.target(monitor, at);
                    if let Some(open) = self.open.as_mut() {
                        open.press = Some(Press {
                            from: at,
                            at,
                            target,
                            moved: false,
                        });
                    }
                }
                (Button::Left, false) => self.release(monitor, at, core),
                (Button::Middle, true) => {
                    if let Target::Window(id, ..) = self.target(monitor, at) {
                        core.close_window(id);
                    }
                }
                (Button::Right, true) => self.close(None, core),
                _ => {}
            },
            Input::Scroll { y, .. } => {
                // Целые щелчки — столько столов; остаток — до следующего.
                open.wheel += y;
                let steps = open.wheel.trunc();
                open.wheel -= steps;
                if steps != 0.0 {
                    self.step(steps as isize, core);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size::new(1920, 1080);
    const WORK: Rect = Rect::new(0, 40, 1920, 1040);

    #[test]
    fn opens_out_of_the_workspace_itself() {
        let rows = row_rects(SIZE, WORK, 3, 1.0, 0.0, 0.5, 24);
        assert_eq!(rows[1], WORK);
        // Соседи — за краем экрана.
        assert!(rows[0].y + rows[0].h <= WORK.y);
        assert!(rows[2].y >= WORK.y + WORK.h);
    }

    #[test]
    fn open_overview_centers_the_selected_workspace() {
        let rows = row_rects(SIZE, WORK, 3, 1.0, 1.0, 0.5, 24);
        assert_eq!(rows[1], Rect::new(480, 280, 960, 520));
        assert_eq!(rows[0].y, 280 - 520 - 24);
        assert_eq!(rows[2].y, 280 + 520 + 24);
    }

    #[test]
    fn rects_meet_only_where_they_overlap() {
        let a = Rect::new(0, 0, 100, 100);
        assert_eq!(
            intersect(a, Rect::new(50, 50, 100, 100)),
            Some(Rect::new(50, 50, 50, 50))
        );
        assert_eq!(intersect(a, Rect::new(100, 0, 10, 10)), None);
    }

    #[test]
    fn tween_ends_where_it_was_sent() {
        let now = Instant::now();
        let mut t = Tween::still(0.0, now);
        t.retarget(1.0, now, Duration::from_millis(100));
        assert_eq!(t.value(now), 0.0);
        assert!(!t.done(now));
        let later = now + Duration::from_millis(100);
        assert_eq!(t.value(later), 1.0);
        assert!(t.done(later));
    }

    #[test]
    fn config_checks_zoom() {
        let settings = |s: &str| Settings::new(toml::from_str(s).unwrap());
        assert!(parse(&settings("zoom = 0.3")).is_ok());
        assert!(parse(&settings("zoom = 2.0")).is_err());
        assert!(parse(&settings("zom = 0.3")).is_err());
        assert!(parse(&settings("backdrop = \"#00000080\"")).is_ok());
    }
}
