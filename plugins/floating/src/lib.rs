//! Плавающие окна: каждое стоит там, куда его поставили, размер выбирает само
//! окно, пока его не потянули мышью за край. Новое появляется по центру, следующие — лесенкой. Окно в фокусе —
//! поверх остальных.

use std::collections::HashMap;

use alchemist_api::{
    Command, Ctx, Edges, Knob, Layout, Placement, Plugin, Point, Rect, Response, Settings, Size,
    WindowId, WindowInfo, neighbor,
};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin = Plugin::new("floating", "Плавающие окна, как в обычном столе")
    .with_layout(new)
    .with_commands(&["center"])
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::number(
        "cascade",
        "Лесенка",
        "Сдвиг каждого нового окна",
        (0.0, 128.0, 4.0),
        "px",
    ),
    Knob::number(
        "step",
        "Шаг",
        "Сдвиг окна клавишами",
        (1.0, 200.0, 1.0),
        "px",
    ),
];

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Сдвиг каждого следующего нового окна от центра.
    cascade: i32,
    /// Шаг команды `move` в пикселях.
    step: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cascade: 32,
            step: 48,
        }
    }
}

fn new(settings: &Settings) -> Result<Box<dyn Layout>, String> {
    Ok(Box::new(Floating {
        config: settings.parse()?,
        order: Vec::new(),
        spots: HashMap::new(),
        sizes: HashMap::new(),
        opened: 0,
    }))
}

/// Меньше окно мышью не сжать.
const MIN_SIZE: i32 = 32;

#[derive(Clone, Copy)]
enum Spot {
    /// По центру со сдвигом на n ступенек лесенки: пока окно не двигали,
    /// оно остаётся по центру, даже если меняет размер.
    Centered(i32),
    At(Point),
}

struct Floating {
    config: Config,
    /// Снизу вверх.
    order: Vec<WindowId>,
    spots: HashMap<WindowId, Spot>,
    /// Размер, до которого окно растянули мышью.
    sizes: HashMap<WindowId, Size>,
    opened: i32,
}

impl Floating {
    fn size(&self, id: WindowId, ctx: &Ctx) -> Size {
        self.sizes.get(&id).copied().unwrap_or_else(|| ctx.size(id))
    }

    fn loc(&self, id: WindowId, ctx: &Ctx) -> Point {
        match self.spots.get(&id).copied().unwrap_or(Spot::Centered(0)) {
            Spot::At(point) => point,
            Spot::Centered(step) => {
                let size = self.size(id, ctx);
                let shift = step * self.config.cascade;
                let area = ctx.area;
                Point::new(
                    area.x + (area.w - size.w) / 2 + shift,
                    area.y + (area.h - size.h) / 2 + shift,
                )
            }
        }
    }

    fn rects(&self, ctx: &Ctx) -> Vec<(WindowId, Rect)> {
        self.order
            .iter()
            .map(|&id| (id, Rect::from_parts(self.loc(id, ctx), self.size(id, ctx))))
            .collect()
    }
}

impl Layout for Floating {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = settings.parse()?;
        Ok(())
    }

    fn add(&mut self, window: &WindowInfo, _ctx: &Ctx) {
        self.order.push(window.id);
        // Лесенка в восемь ступенек, потом снова с центра.
        self.spots
            .insert(window.id, Spot::Centered(self.opened % 8));
        self.opened += 1;
    }

    fn remove(&mut self, id: WindowId, _ctx: &Ctx) -> Option<WindowId> {
        self.order.retain(|&w| w != id);
        self.spots.remove(&id);
        self.sizes.remove(&id);
        self.order.last().copied()
    }

    fn focus(&mut self, id: WindowId) {
        if let Some(pos) = self.order.iter().position(|&w| w == id) {
            let id = self.order.remove(pos);
            self.order.push(id);
        }
    }

    fn command(&mut self, command: &Command, ctx: &Ctx) -> Response {
        let Some(focused) = ctx.focused else {
            return Response::Ignored;
        };
        match command {
            Command::Focus(dir) => match neighbor(&self.rects(ctx), focused, *dir) {
                Some(id) => Response::Focus(id),
                None => Response::Done,
            },
            Command::Move(dir) => {
                let loc = self.loc(focused, ctx);
                let step = dir.delta();
                let to = Point::new(
                    loc.x + step.x * self.config.step,
                    loc.y + step.y * self.config.step,
                );
                self.spots.insert(focused, Spot::At(to));
                Response::Done
            }
            Command::Custom { name, .. } if name == "center" => {
                self.spots.insert(focused, Spot::Centered(0));
                Response::Done
            }
            _ => Response::Ignored,
        }
    }

    fn drag(&mut self, id: WindowId, to: Point, _ctx: &Ctx) -> bool {
        self.spots.insert(id, Spot::At(to));
        true
    }

    fn resize(&mut self, id: WindowId, _edges: Edges, to: Rect, _ctx: &Ctx) -> bool {
        if !self.order.contains(&id) {
            return false;
        }
        self.spots.insert(id, Spot::At(to.loc()));
        self.sizes
            .insert(id, Size::new(to.w.max(MIN_SIZE), to.h.max(MIN_SIZE)));
        true
    }

    fn arrange(&mut self, ctx: &Ctx) -> Vec<Placement> {
        self.order
            .iter()
            .map(|&id| Placement {
                id,
                loc: self.loc(id, ctx),
                size: self.sizes.get(&id).copied(),
            })
            .collect()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.order.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::{Direction, Settings, Size};

    fn layout() -> Box<dyn Layout> {
        (PLUGIN.layout().unwrap())(&Settings::default()).unwrap()
    }

    fn size(_: WindowId) -> Size {
        Size::new(200, 100)
    }

    fn ctx(focused: Option<u64>) -> Ctx<'static> {
        Ctx::new(Rect::new(0, 0, 1000, 800), focused.map(WindowId), &size)
    }

    #[test]
    fn new_windows_cascade_from_center() {
        let mut l = layout();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        l.add(&WindowInfo::new(WindowId(2)), &ctx(Some(1)));
        let p = l.arrange(&ctx(Some(2)));
        assert_eq!(p[0].loc, Point::new(400, 350));
        assert_eq!(p[1].loc, Point::new(432, 382));
        assert!(p.iter().all(|p| p.size.is_none()));
    }

    #[test]
    fn focus_raises_and_drag_pins() {
        let mut l = layout();
        for id in 1..=3 {
            l.add(&WindowInfo::new(WindowId(id)), &ctx(None));
        }
        l.focus(WindowId(1));
        assert_eq!(l.windows(), vec![WindowId(2), WindowId(3), WindowId(1)]);
        assert!(l.drag(WindowId(1), Point::new(5, 6), &ctx(Some(1))));
        let top = *l.arrange(&ctx(Some(1))).last().unwrap();
        assert_eq!(top, Placement::floating(WindowId(1), Point::new(5, 6)));
    }

    #[test]
    fn mouse_resize_keeps_the_size() {
        let mut l = layout();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        let left = Edges {
            left: true,
            ..Edges::default()
        };
        let to = left.apply(Rect::new(400, 350, 200, 100), Point::new(-50, 0));
        assert!(l.resize(WindowId(1), left, to, &ctx(Some(1))));
        let p = l.arrange(&ctx(Some(1)))[0];
        assert_eq!(
            (p.loc, p.size),
            (Point::new(350, 350), Some(Size::new(250, 100)))
        );
    }

    #[test]
    fn keyboard_move_and_close() {
        let mut l = layout();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        l.add(&WindowInfo::new(WindowId(2)), &ctx(None));
        assert_eq!(
            l.command(&Command::Move(Direction::Left), &ctx(Some(1))),
            Response::Done
        );
        assert_eq!(l.arrange(&ctx(Some(1)))[0].loc, Point::new(352, 350));
        assert_eq!(l.remove(WindowId(2), &ctx(Some(2))), Some(WindowId(1)));
    }
}
