//! Обзор, как в niri: столы монитора уменьшены и стоят друг под другом,
//! открытый — посередине. Окна в них живые.
//!
//! Действие `overview` открывает обзор на всех мониторах и закрывает его.
//! Пока он открыт, клавиатура и мышь — его:
//! - щелчок по окну — фокус ему, обзор закрывается; по столу — открыть стол;
//!   мимо столов или правой кнопкой — закрыть;
//! - окно тащат левой кнопкой, как Mod+мышью: в колонку, вкладкой, между
//!   окнами, на другой стол, хоть на другом мониторе; подсказка показывает,
//!   куда оно встанет;
//! - средняя кнопка по окну — закрыть окно;
//! - колесо, Up и Down (k, j, Page_Up, Page_Down) — соседний стол
//!   посередине; цифры — стол с этим номером; Escape и Return — закрыть,
//!   открыв стол, который посередине.
//!
//! Видны столы с окнами, открытый и первый пустой после них — туда можно
//! перенести окно (`show = "all"` — все девять). Видны и окна за краем стола
//! (колонки scrolling): не влезают в ширину экрана — стол уменьшен сильнее.
//! На столах — обои монитора (`wallpaper`).
//! Открывается и закрывается плавно: открытый стол уменьшается из себя
//! самого.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use alchemist_api::{
    Button, Color, Core, Element, Extension, Input, Knob, Plugin, Point, Rect, Settings, Size,
    Tween, View, WindowId, WorkspaceId, map_rect,
};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin = Plugin::new(
    "overview",
    "Обзор: столы монитора уменьшены, окно можно выбрать или перенести",
)
.with_extension(new)
.with_actions(&["overview"])
.with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::number(
        "zoom",
        "Масштаб",
        "Во сколько раз уменьшен стол",
        (0.2, 0.9, 0.05),
        "",
    ),
    Knob::number("gap", "Зазор", "Между столами", (0.0, 96.0, 4.0), "px"),
    Knob::number(
        "duration",
        "Длительность",
        "Открыть и закрыть; 0 — сразу",
        (0.0, 1000.0, 10.0),
        "мс",
    ),
    Knob::choice(
        "show",
        "Столы",
        "Какие видны",
        &[("занятые", "occupied"), ("все", "all")],
    ),
    Knob::choice(
        "wallpaper",
        "Обои",
        "На каждом столе или под всеми",
        &[
            ("на столе", "workspace"),
            ("позади", "backdrop"),
            ("нет", "none"),
        ],
    )
    .group("обои"),
    Knob::number(
        "dim",
        "Затемнение",
        "Для обоев позади столов",
        (0.0, 1.0, 0.05),
        "",
    )
    .group("обои"),
    Knob::color("backdrop", "Фон", "Вокруг столов").group("цвета"),
    Knob::color("card", "Стол", "Там, где нет окон и обоев").group("цвета"),
    Knob::color("ring", "Рамка выбора", "Окно под курсором").group("цвета"),
    Knob::number(
        "ring-width",
        "Толщина рамки",
        "0 — без неё",
        (0.0, 8.0, 1.0),
        "px",
    )
    .group("цвета"),
];

/// Таблица `[overview]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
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
    /// Где обои.
    wallpaper: Wallpaper,
    /// Насколько фон обзора закрывает обои при `wallpaper = "backdrop"`:
    /// 0 — не закрывает, 1 — совсем.
    dim: f64,
    /// Рамка окна под курсором.
    ring: Color,
    ring_width: i32,
    /// Какие столы видны.
    show: Show,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Wallpaper {
    /// На каждом столе: уменьшаются вместе с ним.
    #[default]
    Workspace,
    /// Во весь экран под столами, на месте.
    Backdrop,
    /// Без обоев: цвета `backdrop` и `card`.
    None,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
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
            wallpaper: Wallpaper::Workspace,
            dim: 0.6,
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
    if !(0.0..=1.0).contains(&config.dim) {
        return Err(format!("dim = {}: нужно от 0 до 1", config.dim));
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

/// Что посередине на мониторе и куда едет прокрутка.
struct Scroll {
    selected: WorkspaceId,
    /// Ряд посередине, дробный, пока едет.
    pos: Option<Tween>,
}

/// Ряд обзора: куда встаёт место для окон стола (`rect`) и что из ряда
/// видно (`clip`: во всю ширину экрана — видны и окна за краем стола).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    rect: Rect,
    clip: Rect,
}

/// Окно в ряду: видимая часть (по ней ищет мышь) и всё окно.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Thumb {
    id: WindowId,
    visible: Rect,
    full: Rect,
}

/// Что видно на мониторе в последнем кадре: по этому ищется, куда попала
/// мышь.
#[derive(Default)]
struct Frame {
    /// Размер места для окон: в его координатах окна столов.
    work: Size,
    rows: Vec<(WorkspaceId, Row)>,
    /// Окна в рядах, снизу вверх.
    windows: Vec<Thumb>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Window(Thumb),
    Workspace(WorkspaceId),
    Nothing,
}

/// Нажатая левая кнопка: щелчок или перенос окна.
struct Press {
    /// Где нажали.
    monitor: String,
    from: Point,
    /// Где курсор сейчас.
    at_monitor: String,
    at: Point,
    target: Target,
    moved: bool,
    /// Окно макета вынуто: соседи сдвинулись, бросят — встанет по точке.
    lifted: bool,
}

impl Press {
    /// Окно, которое тащат, и где оно на мониторе курсора.
    fn dragged(&self) -> Option<(WindowId, Rect)> {
        let Target::Window(thumb) = self.target else {
            return None;
        };
        if !self.moved {
            return None;
        }
        let r = thumb.full;
        let rect = Rect::new(
            self.at.x - (self.from.x - r.x),
            self.at.y - (self.from.y - r.y),
            r.w,
            r.h,
        );
        Some((thumb.id, rect))
    }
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
        // Закрыли, пока тащили окно, — оно возвращается на место.
        if let Some(press) = open.press.take()
            && press.lifted
            && let Target::Window(thumb) = press.target
        {
            core.unlift_window(thumb.id);
        }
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
        if let Some(thumb) = frame.windows.iter().rev().find(|t| t.visible.contains(at)) {
            return Target::Window(*thumb);
        }
        match frame.rows.iter().find(|(_, r)| r.clip.contains(at)) {
            Some(&(ws, _)) => Target::Workspace(ws),
            None => Target::Nothing,
        }
    }

    /// Ряд под точкой монитора и размер места для окон.
    fn row_at(&self, monitor: &str, at: Point) -> Option<(WorkspaceId, Row, Size)> {
        let frame = self.open.as_ref()?.frames.get(monitor)?;
        let &(ws, row) = frame.rows.iter().find(|(_, r)| r.clip.contains(at))?;
        Some((ws, row, frame.work))
    }

    fn release(&mut self, monitor: &str, at: Point, core: &mut dyn Core) {
        let Some(press) = self.open.as_mut().and_then(|o| o.press.take()) else {
            return;
        };
        if press.moved {
            if let Some((id, rect)) = press.dragged() {
                match self.row_at(monitor, at) {
                    // Бросили на стол: макет ставит окно по точке, плавающее
                    // встаёт туда, где его отпустили.
                    Some((ws, row, work)) => {
                        let point = unmap(at, row.rect, work);
                        let corner = unmap(rect.loc(), row.rect, work);
                        core.drop_window(id, ws, point, corner);
                    }
                    None if press.lifted => core.unlift_window(id),
                    None => {}
                }
            }
            core.redraw();
            return;
        }
        match press.target {
            Target::Window(thumb) => self.close(Some(thumb.id), core),
            Target::Workspace(ws) => {
                if let Some(scroll) = self.open.as_mut().and_then(|o| o.monitors.get_mut(monitor)) {
                    scroll.selected = ws;
                }
                self.close(None, core);
            }
            Target::Nothing => self.close(None, core),
        }
    }

    fn motion(&mut self, monitor: &str, at: Point, core: &mut dyn Core) {
        let hover = match self.target(monitor, at) {
            Target::Window(thumb) => Some(thumb.id),
            _ => None,
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let mut lift = None;
        if let Some(press) = &mut open.press {
            press.at_monitor = monitor.to_owned();
            press.at = at;
            let far = press.at_monitor != press.monitor
                || (at.x - press.from.x).abs() > DRAG_START
                || (at.y - press.from.y).abs() > DRAG_START;
            if far && !press.moved {
                press.moved = true;
                if let Target::Window(thumb) = press.target {
                    lift = Some(thumb.id);
                }
            }
        }
        let dragging = open.press.as_ref().is_some_and(|p| p.moved);
        if hover != open.hover || dragging {
            open.hover = hover;
            core.redraw();
        }
        // Окно макета вынимается, как у Mod+мышью: соседи сдвигаются.
        if let Some(id) = lift {
            let lifted = core.lift_window(id);
            if let Some(press) = self.open.as_mut().and_then(|o| o.press.as_mut()) {
                press.lifted = lifted;
            }
        }
    }
}

/// Где окна стола по горизонтали, вместе с самим местом для окон: от и до,
/// в координатах места.
fn extent(windows: &[(WindowId, Rect)], width: i32) -> (i32, i32) {
    windows.iter().fold((0, width), |(lo, hi), (_, r)| {
        (lo.min(r.x), hi.max(r.x + r.w))
    })
}

/// Точку ряда — в координаты места для окон его стола.
fn unmap(p: Point, rect: Rect, work: Size) -> Point {
    let x = (p.x - rect.x) as f64 * work.w as f64 / rect.w.max(1) as f64;
    let y = (p.y - rect.y) as f64 * work.h as f64 / rect.h.max(1) as f64;
    Point::new(x.round() as i32, y.round() as i32)
}

/// Ряды обзора на мониторе `size`. `work` — место для окон (в координатах
/// монитора), `extents` — где у каждого стола окна по горизонтали
/// (`extent`), `scroll` — какой ряд посередине (дробный), `t` — 0: стол как
/// есть, 1: обзор. При `t = 0` ряд `scroll` — ровно `work`, поэтому обзор
/// раскрывается из самого стола. Стол, чьи окна не влезают в ширину
/// экрана, уменьшен сильнее и сдвинут так, чтобы видно было все.
fn layout_rows(
    size: Size,
    work: Rect,
    extents: &[(i32, i32)],
    scroll: f64,
    t: f64,
    zoom: f64,
    gap: i32,
) -> Vec<Row> {
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let (sw, sh) = (size.w as f64, size.h as f64);
    let (ww, wh) = (work.w as f64, work.h as f64);
    let step = wh * (1.0 - (1.0 - zoom) * t) + gap as f64 * t;
    let cy = lerp(work.y as f64 + wh / 2.0, sh / 2.0);
    let margin = gap as f64;
    let room = (sw - 2.0 * margin).max(1.0);
    // Видно: сначала только стол, в обзоре — во всю ширину экрана.
    let clip_x = lerp(work.x as f64, 0.0);
    let clip_w = lerp(ww, sw);
    extents
        .iter()
        .enumerate()
        .map(|(k, &(lo, hi))| {
            let s = zoom.min(room / (hi - lo).max(1) as f64);
            // Стол посередине, но окна за его краем не уходят с экрана.
            let x0 = (sw - ww * s) / 2.0;
            let left = x0 + lo as f64 * s;
            let right = x0 + hi as f64 * s;
            let shift = if left < margin {
                margin - left
            } else if right > sw - margin {
                sw - margin - right
            } else {
                0.0
            };
            let cx = lerp(work.x as f64 + ww / 2.0, x0 + shift + ww * s / 2.0);
            let z = 1.0 - (1.0 - s) * t;
            let (w, h) = (ww * z, wh * z);
            let y = cy + (k as f64 - scroll) * step;
            let rect = Rect::new(
                (cx - w / 2.0).round() as i32,
                (y - h / 2.0).round() as i32,
                w.round() as i32,
                h.round() as i32,
            );
            let clip = Rect::new(clip_x.round() as i32, rect.y, clip_w.round() as i32, rect.h);
            Row { rect, clip }
        })
        .collect()
}

/// Обои стола `row`: где весь монитор `size` и что из него видно. `near` —
/// насколько стол посередине. При `t = 0` у того, что посередине, — ровно
/// обои экрана, вместе с местом под панелями; в обзоре — только сам стол.
fn wallpaper(size: Size, work: Rect, row: Rect, near: f64, t: f64) -> (Rect, Rect) {
    let screen = Rect::new(0, 0, size.w, size.h);
    let full = map_rect(screen, work, row);
    let k = (1.0 - t) * near;
    let lerp = |a: i32, b: i32| (f64::from(a) + f64::from(b - a) * k).round() as i32;
    let (x, y) = (lerp(row.x, full.x), lerp(row.y, full.y));
    let right = lerp(row.x + row.w, full.x + full.w);
    let bottom = lerp(row.y + row.h, full.y + full.h);
    (full, Rect::new(x, y, right - x, bottom - y))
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
        // Окна столов — в координатах места для окон, от его угла.
        let local = Rect::new(0, 0, work.w, work.h);
        let placed: Vec<Vec<(WindowId, Rect)>> =
            rows.iter().map(|&ws| core.window_rects(ws)).collect();
        let extents: Vec<(i32, i32)> = placed.iter().map(|p| extent(p, work.w)).collect();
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

        let layout = layout_rows(size, work, &extents, s, t, config.zoom, config.gap);
        // Обои экрана ядро рисует под видом. На столах свои — экранные закрыть
        // сразу, иначе в переходе видно и те, и другие: стол посередине
        // начинает со всего экрана. Нет своих — фон проявляется.
        let own = config.wallpaper == Wallpaper::Workspace && core.has_wallpaper(monitor);
        let shade = match config.wallpaper {
            Wallpaper::Backdrop => t * config.dim,
            _ => t,
        };
        let ground = if own { 1.0 } else { shade };
        let mut elements = vec![Element::Solid {
            rect: Rect::new(0, 0, size.w, size.h),
            color: config.backdrop.faded(ground as f32),
        }];
        let mut frame = Frame {
            work: Size::new(work.w, work.h),
            ..Frame::default()
        };
        let screen = Rect::new(0, 0, size.w, size.h);
        for (k, ((&ws, row), windows)) in rows.iter().zip(&layout).zip(&placed).enumerate() {
            if intersect(row.clip, screen).is_none() {
                continue;
            }
            // Соседи проявляются вместе с обзором; тот, что посередине, виден
            // всегда.
            let near = (1.0 - (k as f64 - s).abs()).clamp(0.0, 1.0);
            // Быстро: сквозь окна не должно просвечивать то, что под ними.
            let alpha = (3.0 * t.max(near)).min(1.0) as f32;
            elements.push(Element::Solid {
                rect: row.rect,
                color: config.card.faded(shade as f32),
            });
            if own {
                let (rect, clip) = wallpaper(size, work, row.rect, near, t);
                elements.push(Element::Wallpaper { rect, clip, alpha });
            }
            elements.push(Element::Workspace {
                id: ws,
                rect: row.rect,
                clip: row.clip,
                alpha,
            });
            // Полоски вкладок, как на столе.
            for bar in core.tab_bars(ws) {
                for (id, segment) in bar.segments() {
                    let color = if id == bar.window {
                        bar.active_color
                    } else {
                        bar.color
                    };
                    if let Some(rect) = intersect(map_rect(segment, local, row.rect), row.clip) {
                        elements.push(Element::Solid {
                            rect,
                            color: color.faded(alpha),
                        });
                    }
                }
            }
            frame.rows.push((ws, *row));
            for &(id, placed) in windows {
                let full = map_rect(placed, local, row.rect);
                if let Some(visible) = intersect(full, row.clip) {
                    frame.windows.push(Thumb { id, visible, full });
                }
            }
        }
        if !open.closing {
            match &open.press {
                // Окно тащат: подсказка, куда встанет, и оно само под
                // курсором — только на мониторе курсора.
                Some(press) if press.moved => {
                    if press.at_monitor == monitor
                        && let Some((id, rect)) = press.dragged()
                    {
                        elements.push(Element::Window {
                            id,
                            rect,
                            alpha: 0.85,
                        });
                        // Подсказка — поверх окна, которое тащат: оно её
                        // закрыло бы.
                        if press.lifted
                            && let Some(&(ws, row)) =
                                frame.rows.iter().find(|(_, r)| r.clip.contains(press.at))
                            && let Some(hint) =
                                core.drop_hint(ws, unmap(press.at, row.rect, frame.work))
                            && let Some(rect) =
                                intersect(map_rect(hint.rect, local, row.rect), row.clip)
                        {
                            elements.push(Element::Solid {
                                rect,
                                color: hint.color.faded(t as f32),
                            });
                        }
                    }
                }
                _ => {
                    if let Some(thumb) = open
                        .hover
                        .and_then(|id| frame.windows.iter().rev().find(|t| t.id == id))
                    {
                        elements.extend(ring(
                            thumb.visible,
                            config.ring_width,
                            config.ring.faded(t as f32),
                        ));
                    }
                }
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
            Input::Motion { monitor, at } => self.motion(monitor, at, core),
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
                            monitor: monitor.to_owned(),
                            from: at,
                            at_monitor: monitor.to_owned(),
                            at,
                            target,
                            moved: false,
                            lifted: false,
                        });
                    }
                }
                (Button::Left, false) => self.release(monitor, at, core),
                (Button::Middle, true) => {
                    if let Target::Window(thumb) = self.target(monitor, at) {
                        core.close_window(thumb.id);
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

    const FITS: (i32, i32) = (0, 1920);

    #[test]
    fn opens_out_of_the_workspace_itself() {
        let rows = layout_rows(SIZE, WORK, &[FITS; 3], 1.0, 0.0, 0.5, 24);
        assert_eq!(rows[1].rect, WORK);
        // Видно только сам стол; соседи — за краем экрана.
        assert_eq!(rows[1].clip, WORK);
        assert!(rows[0].rect.y + rows[0].rect.h <= WORK.y);
        assert!(rows[2].rect.y >= WORK.y + WORK.h);
    }

    #[test]
    fn open_overview_centers_the_selected_workspace() {
        let rows = layout_rows(SIZE, WORK, &[FITS; 3], 1.0, 1.0, 0.5, 24);
        assert_eq!(rows[1].rect, Rect::new(480, 280, 960, 520));
        assert_eq!(rows[1].clip, Rect::new(0, 280, 1920, 520));
        assert_eq!(rows[0].rect.y, 280 - 520 - 24);
        assert_eq!(rows[2].rect.y, 280 + 520 + 24);
    }

    #[test]
    fn windows_past_the_edge_stay_on_screen() {
        // Одна колонка за правым краем: стол чуть левее, масштаб тот же.
        let one = layout_rows(SIZE, WORK, &[(0, 2880)], 0.0, 1.0, 0.5, 24)[0].rect;
        assert_eq!(one.w, 960);
        assert_eq!(one.x + 2880 / 2, 1920 - 24);
        // Три экрана колонок: уменьшен так, чтобы влезли все.
        let three = layout_rows(SIZE, WORK, &[(0, 5760)], 0.0, 1.0, 0.5, 24)[0];
        let s = three.rect.w as f64 / 1920.0;
        assert!(s < 0.5);
        assert!(three.rect.x >= 24);
        assert!(three.rect.x as f64 + 5760.0 * s <= 1920.0 - 23.0);
        // Ряд по-прежнему по вертикали посередине своего места.
        assert_eq!(three.rect.y + three.rect.h / 2, 540);
    }

    #[test]
    fn points_map_back_into_the_workspace() {
        let row = Rect::new(480, 280, 960, 520);
        let work = Size::new(1920, 1040);
        assert_eq!(unmap(Point::new(480, 280), row, work), Point::new(0, 0));
        assert_eq!(unmap(Point::new(960, 540), row, work), Point::new(960, 520));
        let windows = [
            (WindowId(1), Rect::new(-100, 0, 50, 50)),
            (WindowId(2), Rect::new(1900, 0, 300, 50)),
        ];
        assert_eq!(extent(&windows, 1920), (-100, 2200));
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
    fn wallpaper_starts_as_the_screen_and_shrinks_with_the_workspace() {
        let screen = Rect::new(0, 0, SIZE.w, SIZE.h);
        // Обзор только открывается: обои ровно там, где были.
        assert_eq!(wallpaper(SIZE, WORK, WORK, 1.0, 0.0), (screen, screen));
        // Открыт: видно только на самом столе, место под панелью — нет.
        let row = Rect::new(480, 280, 960, 520);
        let (rect, clip) = wallpaper(SIZE, WORK, row, 1.0, 1.0);
        assert_eq!(rect, Rect::new(480, 260, 960, 540));
        assert_eq!(clip, row);
        // Сосед на стол посередине не заходит.
        let next = Rect::new(0, 1080, 1920, 1040);
        assert_eq!(wallpaper(SIZE, WORK, next, 0.0, 0.0).1, next);
    }

    #[test]
    fn config_checks_zoom() {
        let settings = |s: &str| Settings::new(toml::from_str(s).unwrap());
        assert!(parse(&settings("zoom = 0.3")).is_ok());
        assert!(parse(&settings("zoom = 2.0")).is_err());
        assert!(parse(&settings("wallpaper = \"backdrop\"\ndim = 0.3")).is_ok());
        assert!(parse(&settings("wallpaper = \"desk\"")).is_err());
        assert!(parse(&settings("dim = 3.0")).is_err());
        assert!(parse(&settings("zom = 0.3")).is_err());
        assert!(parse(&settings("backdrop = \"#00000080\"")).is_ok());
    }
}
