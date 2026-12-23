//! Переключатель окон (Alt+Tab): окна по тому, как давно у них был фокус,
//! живыми миниатюрами посередине монитора в фокусе.
//!
//! `switcher next` открывает его на окне, у которого фокус был до этого,
//! `switcher prev` — на самом давнем. Пока держат модификаторы сочетания
//! (Alt у Alt+Tab), то же сочетание листает дальше, Shift — назад;
//! отпустили — фокус выбранному окну. Быстрое Alt+Tab переключает между
//! двумя последними окнами, не показывая миниатюр (`delay`).
//!
//! Пока он открыт: Tab, стрелки и колесо листают, Return — выбрать, Escape и
//! щелчок мимо — отменить, курсор над миниатюрой выбирает её, щелчок —
//! фокус ей, средняя кнопка — закрыть окно. Открыли без модификаторов (из
//! `alchemist msg action`) — он ждёт Return или щелчка.
//!
//! Какие окна (второе слово действия или `scope`): `all` — все, `monitor` —
//! столов монитора в фокусе, `workspace` — открытого стола, `app` — той же
//! программы, что окно в фокусе.

use std::time::{Duration, Instant};

use alchemist_api::{
    Button, Color, Core, Element, Extension, Input, Knob, Modifiers, Plugin, Point, Rect, Settings,
    Size, Tween, View, WindowId, WorkspaceId,
};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin = Plugin::new(
    "switcher",
    "Переключатель окон Alt+Tab: окна по тому, как давно у них был фокус",
)
.with_extension(new)
.with_actions(&["switcher"])
.with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::choice(
        "scope",
        "Какие окна",
        "Если сочетание не говорит само",
        &[
            ("все", "all"),
            ("монитор", "monitor"),
            ("стол", "workspace"),
            ("программа", "app"),
        ],
    ),
    Knob::number(
        "delay",
        "Задержка",
        "Отпустили раньше — без миниатюр",
        (0.0, 1000.0, 10.0),
        "мс",
    ),
    Knob::number(
        "duration",
        "Проявление",
        "0 — сразу",
        (0.0, 1000.0, 10.0),
        "мс",
    ),
    Knob::number("height", "Высота", "Миниатюры", (80.0, 480.0, 10.0), "px").group("размеры"),
    Knob::number("gap", "Зазор", "Между миниатюрами", (0.0, 64.0, 2.0), "px").group("размеры"),
    Knob::number(
        "padding",
        "Поля",
        "От края подложки",
        (0.0, 64.0, 2.0),
        "px",
    )
    .group("размеры"),
    Knob::color("backdrop", "Затемнение", "Весь монитор под переключателем").group("цвета"),
    Knob::color("panel", "Подложка", "Под миниатюрами").group("цвета"),
    Knob::color("ring", "Рамка выбора", "Выбранное окно").group("цвета"),
    Knob::number(
        "ring-width",
        "Толщина рамки",
        "0 — без неё",
        (0.0, 8.0, 1.0),
        "px",
    )
    .group("цвета"),
];

/// Таблица `[switcher]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Через сколько мс показать миниатюры; отпустили раньше — переключится
    /// без них.
    delay: u64,
    /// Проявление и исчезание, мс; 0 — сразу.
    duration: u64,
    /// Высота миниатюры; много окон — меньше и в несколько рядов.
    height: i32,
    gap: i32,
    /// Отступ от края подложки до миниатюр.
    padding: i32,
    /// Затемнение всего монитора под переключателем.
    backdrop: Color,
    /// Подложка под миниатюрами.
    panel: Color,
    /// Рамка выбранного окна.
    ring: Color,
    ring_width: i32,
    /// Какие окна, если действие не сказало.
    scope: Scope,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            delay: 150,
            duration: 120,
            height: 180,
            gap: 16,
            padding: 20,
            backdrop: Color::rgba(0x00000040),
            panel: Color::rgba(0x1b1c22f0),
            ring: Color::rgba(0xc8cad4ff),
            ring_width: 3,
            scope: Scope::All,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    #[default]
    All,
    Monitor,
    Workspace,
    App,
}

impl Scope {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "all" => Self::All,
            "monitor" => Self::Monitor,
            "workspace" => Self::Workspace,
            "app" => Self::App,
            _ => return None,
        })
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if config.height < 24 {
        return Err(format!("height = {}: нужно 24 или больше", config.height));
    }
    if config.gap < 0 || config.padding < 0 || config.ring_width < 0 {
        return Err("gap, padding и ring-width — 0 или больше".into());
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Switcher {
        config: parse(settings)?,
        open: None,
        generation: 0,
    }))
}

struct Open {
    /// Окна по недавности фокуса.
    windows: Vec<WindowId>,
    selected: usize,
    /// Модификаторы сочетания, кроме Shift: все отпустили — выбор. Пусто —
    /// ждать Return или щелчка.
    hold: Modifiers,
    monitor: String,
    /// Миниатюры видны.
    shown: bool,
    /// 0 — не видно, 1 — видно.
    fade: Tween,
    /// Выбрали или отменили: тает, ввод уже вернулся окнам.
    closing: bool,
    /// Миниатюры в последнем кадре, в координатах монитора.
    rects: Vec<(WindowId, Rect)>,
    /// Колесо до целого щелчка.
    wheel: f64,
}

struct Switcher {
    config: Config,
    open: Option<Open>,
    /// Номер открытия: таймер от прошлого открытия не показывает нынешнее.
    generation: u64,
}

impl Switcher {
    fn duration(&self) -> Duration {
        Duration::from_millis(self.config.duration)
    }

    /// Окна для переключателя, сначала то, у которого фокус был последним.
    fn windows(&self, scope: Scope, monitor: &str, core: &dyn Core) -> Vec<WindowId> {
        let recent = core.recent_windows();
        let on = |id: WindowId, set: &[WorkspaceId]| {
            core.workspace_of(id).is_some_and(|ws| set.contains(&ws))
        };
        let overlay = core.overlay(monitor);
        match scope {
            Scope::All => recent,
            Scope::Monitor => {
                let mut set = core.workspaces(monitor);
                set.extend(overlay);
                recent.into_iter().filter(|&id| on(id, &set)).collect()
            }
            Scope::Workspace => {
                let set: Vec<_> = core
                    .shown_workspace(monitor)
                    .into_iter()
                    .chain(overlay)
                    .collect();
                recent.into_iter().filter(|&id| on(id, &set)).collect()
            }
            Scope::App => {
                let app = |id| core.window_info(id).and_then(|w| w.app_id);
                let Some(current) = core.focused_window().or(recent.first().copied()) else {
                    return Vec::new();
                };
                let wanted = app(current);
                recent.into_iter().filter(|&id| app(id) == wanted).collect()
            }
        }
    }

    fn start(&mut self, back: bool, scope: Scope, core: &mut dyn Core) {
        let Some(monitor) = core
            .focused_monitor()
            .or(core.monitors().into_iter().next())
        else {
            return;
        };
        let windows = self.windows(scope, &monitor, core);
        let current = core.focused_window();
        // Окно в фокусе — первое в списке: Alt+Tab ведёт к тому, что до него.
        let first = usize::from(!windows.is_empty() && windows.first().copied() == current);
        match windows.len() {
            0 => return,
            1 => {
                if current != Some(windows[0]) {
                    core.activate_window(windows[0]);
                }
                return;
            }
            _ => {}
        }
        let selected = if back {
            windows.len() - 1
        } else {
            first.min(windows.len() - 1)
        };
        let hold = Modifiers {
            shift: false,
            ..core.modifiers()
        };
        self.generation += 1;
        let now = Instant::now();
        let show_now = !hold.any() || self.config.delay == 0;
        self.open = Some(Open {
            windows,
            selected,
            hold,
            monitor,
            shown: show_now,
            fade: Tween {
                from: 0.0,
                to: 1.0,
                start: now,
                duration: self.duration(),
            },
            closing: false,
            rects: Vec::new(),
            wheel: 0.0,
        });
        core.grab_input();
        if show_now {
            core.redraw();
        } else {
            core.timer(Duration::from_millis(self.config.delay), self.generation);
        }
    }

    fn step(&mut self, by: isize, core: &mut dyn Core) {
        let Some(open) = self.open.as_mut().filter(|o| !o.closing) else {
            return;
        };
        let n = open.windows.len() as isize;
        open.selected = (open.selected as isize + by).rem_euclid(n) as usize;
        core.redraw();
    }

    /// Закрыть: фокус выбранному окну или (`pick = false`) никуда.
    fn finish(&mut self, pick: bool, core: &mut dyn Core) {
        let duration = self.duration();
        let Some(open) = self.open.as_mut().filter(|o| !o.closing) else {
            return;
        };
        // Сначала фокус, потом ввод: окно получит клавиатуру сразу, без
        // прежнего окна посередине.
        if pick && let Some(&id) = open.windows.get(open.selected) {
            core.activate_window(id);
        }
        core.release_input();
        if open.shown {
            open.closing = true;
            open.fade.retarget(0.0, Instant::now(), duration);
            core.redraw();
        } else {
            self.open = None;
        }
    }

    /// Какая миниатюра под точкой монитора.
    fn under(&self, monitor: &str, at: Point) -> Option<usize> {
        let open = self
            .open
            .as_ref()
            .filter(|o| o.monitor == monitor && o.shown)?;
        let (id, _) = open.rects.iter().find(|(_, r)| r.contains(at))?;
        open.windows.iter().position(|w| w == id)
    }

    fn on_panel(&self, monitor: &str, at: Point) -> bool {
        let Some(open) = self.open.as_ref().filter(|o| o.monitor == monitor) else {
            return false;
        };
        let pad = self.config.padding;
        open.rects.iter().any(|(_, r)| {
            Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad).contains(at)
        })
    }
}

/// Ширина к высоте у миниатюры: очень узкие и очень широкие окна не
/// ломают ряд.
fn aspect(size: Size) -> f64 {
    if size.w <= 0 || size.h <= 0 {
        return 16.0 / 10.0;
    }
    (size.w as f64 / size.h as f64).clamp(0.5, 3.0)
}

/// Миниатюры в ряды, не шире и не выше `max`: высота `height`, а если не
/// влезают — меньше. Ряды по центру. Ответ — места миниатюр от левого
/// верхнего угла и размер всего.
fn arrange(sizes: &[Size], max: Size, height: i32, gap: i32) -> (Vec<Rect>, Size) {
    let gap = gap as f64;
    let mut h = height as f64;
    loop {
        let widths: Vec<f64> = sizes.iter().map(|&s| aspect(s) * h).collect();
        let mut rows: Vec<(Vec<usize>, f64)> = Vec::new();
        for (i, &w) in widths.iter().enumerate() {
            match rows.last_mut() {
                Some((row, width)) if *width + gap + w <= max.w as f64 => {
                    row.push(i);
                    *width += gap + w;
                }
                _ => rows.push((vec![i], w)),
            }
        }
        let widest = rows.iter().map(|(_, w)| *w).fold(0.0, f64::max);
        let total = rows.len() as f64 * (h + gap) - gap;
        if (widest <= max.w as f64 && total <= max.h as f64) || h <= 24.0 {
            let mut rects = vec![Rect::default(); sizes.len()];
            for (k, (row, width)) in rows.iter().enumerate() {
                let mut x = (widest - width) / 2.0;
                let y = k as f64 * (h + gap);
                for &i in row {
                    rects[i] = Rect::new(
                        x.round() as i32,
                        y.round() as i32,
                        widths[i].round() as i32,
                        h.round() as i32,
                    );
                    x += widths[i] + gap;
                }
            }
            return (
                rects,
                Size::new(widest.round() as i32, total.round() as i32),
            );
        }
        h = (h * 0.85).max(24.0);
    }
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

impl Extension for Switcher {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = parse(settings)?;
        Ok(())
    }

    fn action(&mut self, name: &str, args: &str, core: &mut dyn Core) {
        if name != "switcher" {
            return;
        }
        let mut back = false;
        let mut scope = self.config.scope;
        for word in args.split_whitespace() {
            match word {
                "next" => back = false,
                "prev" => back = true,
                other => scope = Scope::named(other).unwrap_or(scope),
            }
        }
        match &self.open {
            Some(open) if !open.closing => self.step(if back { -1 } else { 1 }, core),
            _ => self.start(back, scope, core),
        }
    }

    fn timer(&mut self, token: u64, core: &mut dyn Core) {
        if token != self.generation {
            return;
        }
        if let Some(open) = self.open.as_mut().filter(|o| !o.closing && !o.shown) {
            open.shown = true;
            open.fade.start = Instant::now();
            core.redraw();
        }
    }

    fn window_left(&mut self, id: WindowId, _from: WorkspaceId, gone: bool, core: &mut dyn Core) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if !gone {
            return;
        }
        let Some(i) = open.windows.iter().position(|&w| w == id) else {
            return;
        };
        open.windows.remove(i);
        if i < open.selected {
            open.selected -= 1;
        }
        open.rects.retain(|(w, _)| *w != id);
        if open.windows.is_empty() {
            if open.closing {
                self.open = None;
            } else {
                self.finish(false, core);
            }
            return;
        }
        open.selected = open.selected.min(open.windows.len() - 1);
        core.redraw();
    }

    fn view(&mut self, monitor: &str, core: &mut dyn Core) -> Option<View> {
        let now = Instant::now();
        let open = self.open.as_ref()?;
        if open.monitor != monitor || !open.shown {
            return None;
        }
        if open.closing && open.fade.done(now) {
            self.open = None;
            return None;
        }
        let size = core.monitor_size(monitor)?;
        let config = &self.config;
        let sizes: Vec<Size> = open
            .windows
            .iter()
            .map(|&id| core.window_size(id).unwrap_or(Size::new(16, 10)))
            .collect();
        let max = Size::new(
            (size.w as f64 * 0.9) as i32 - 2 * config.padding,
            (size.h as f64 * 0.8) as i32 - 2 * config.padding,
        );
        let (places, content) = arrange(&sizes, max, config.height, config.gap);
        let panel = Rect::new(
            (size.w - content.w) / 2 - config.padding,
            (size.h - content.h) / 2 - config.padding,
            content.w + 2 * config.padding,
            content.h + 2 * config.padding,
        );
        let alpha = open.fade.value(now) as f32;
        let mut elements = vec![
            Element::Solid {
                rect: Rect::new(0, 0, size.w, size.h),
                color: config.backdrop.faded(alpha),
            },
            Element::Solid {
                rect: panel,
                color: config.panel.faded(alpha),
            },
        ];
        let mut rects = Vec::with_capacity(places.len());
        for (&id, place) in open.windows.iter().zip(places) {
            let rect = Rect::new(
                panel.x + config.padding + place.x,
                panel.y + config.padding + place.y,
                place.w,
                place.h,
            );
            elements.push(Element::Window { id, rect, alpha });
            rects.push((id, rect));
        }
        if let Some(&(_, rect)) = rects.get(open.selected) {
            elements.extend(ring(rect, config.ring_width, config.ring.faded(alpha)));
        }
        let animating = !open.fade.done(now);
        if let Some(open) = self.open.as_mut() {
            open.rects = rects;
        }
        Some(View {
            elements,
            cover: false,
            animating,
        })
    }

    fn grabbed(&mut self, input: &Input, core: &mut dyn Core) {
        let Some(open) = self.open.as_mut().filter(|o| !o.closing) else {
            return;
        };
        match *input {
            Input::Key {
                name,
                pressed: true,
                modifiers,
            } => match name {
                "Escape" => self.finish(false, core),
                "Return" | "KP_Enter" | "space" => self.finish(true, core),
                "Tab" => self.step(if modifiers.shift { -1 } else { 1 }, core),
                "ISO_Left_Tab" | "Left" | "Up" => self.step(-1, core),
                "Right" | "Down" => self.step(1, core),
                "Home" => {
                    open.selected = 0;
                    core.redraw();
                }
                "End" => {
                    open.selected = open.windows.len() - 1;
                    core.redraw();
                }
                _ => {}
            },
            Input::Key {
                pressed: false,
                modifiers,
                ..
            } => {
                if open.hold.any() && !modifiers.intersects(open.hold) {
                    self.finish(true, core);
                }
            }
            Input::Motion { monitor, at } => {
                if let Some(i) = self.under(monitor, at)
                    && let Some(open) = self.open.as_mut()
                    && open.selected != i
                {
                    open.selected = i;
                    core.redraw();
                }
            }
            Input::Button {
                monitor,
                at,
                button,
                pressed: true,
            } => {
                let under = self.under(monitor, at);
                match (button, under) {
                    (Button::Left, Some(i)) => {
                        if let Some(open) = self.open.as_mut() {
                            open.selected = i;
                        }
                        self.finish(true, core);
                    }
                    (Button::Middle, Some(i)) => {
                        if let Some(&id) = self.open.as_ref().and_then(|o| o.windows.get(i)) {
                            core.close_window(id);
                        }
                    }
                    _ if !self.on_panel(monitor, at) => self.finish(false, core),
                    _ => {}
                }
            }
            Input::Button { .. } => {}
            Input::Scroll { y, .. } => {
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

    #[test]
    fn thumbnails_keep_the_shape_of_windows() {
        let sizes = [Size::new(1600, 1000), Size::new(500, 1000)];
        let (rects, size) = arrange(&sizes, Size::new(1000, 600), 100, 10);
        assert_eq!(rects[0], Rect::new(0, 0, 160, 100));
        assert_eq!(rects[1], Rect::new(170, 0, 50, 100));
        assert_eq!(size, Size::new(220, 100));
    }

    #[test]
    fn too_many_wrap_and_shrink() {
        let sizes = vec![Size::new(1600, 1000); 20];
        let max = Size::new(1000, 400);
        let (rects, size) = arrange(&sizes, max, 180, 10);
        assert!(size.w <= max.w && size.h <= max.h, "{size:?}");
        assert!(rects.iter().any(|r| r.y > 0), "в несколько рядов");
        assert!(rects[0].h < 180);
        // Ни одна не налезает на другую.
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y
                );
            }
        }
    }

    #[test]
    fn last_row_is_centered() {
        let sizes = vec![Size::new(100, 100); 3];
        let (rects, size) = arrange(&sizes, Size::new(210, 1000), 100, 10);
        assert_eq!(size, Size::new(210, 210));
        assert_eq!(rects[2], Rect::new(55, 110, 100, 100));
    }

    #[test]
    fn config_checks_values() {
        let settings = |s: &str| Settings::new(toml::from_str(s).unwrap());
        assert!(parse(&settings("height = 120\nscope = \"app\"")).is_ok());
        assert!(parse(&settings("height = 4")).is_err());
        assert!(parse(&settings("scope = \"desk\"")).is_err());
        assert!(parse(&settings("hieght = 120")).is_err());
    }
}
