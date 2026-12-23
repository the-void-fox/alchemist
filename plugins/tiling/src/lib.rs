//! Тайлинг деревом, как dwindle в Hyprland: новое окно делит пополам окно в
//! фокусе, вдоль его длинной стороны, поэтому окна закручиваются спиралью.
//! Закрытое окно отдаёт место соседу по делению.

use alchemist_api::{
    Command, Ctx, Edges, Knob, Layout, Placement, Plugin, Rect, Response, Settings, WindowId,
    WindowInfo, neighbor,
};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin = Plugin::new("tiling", "Тайлинг деревом, как dwindle в Hyprland")
    .with_layout(new)
    .with_commands(&["grow"])
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::number(
        "gap",
        "Зазор",
        "Между окнами и от края",
        (0.0, 64.0, 1.0),
        "px",
    ),
    Knob::number(
        "ratio",
        "Доля",
        "Старому окну при делении",
        (0.1, 0.9, 0.05),
        "",
    ),
];

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Зазор между окнами и от края экрана.
    gap: i32,
    /// Доля старого окна при делении.
    ratio: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self { gap: 8, ratio: 0.5 }
    }
}

/// Таблица плагина, проверенная.
fn config(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if !(0.1..=0.9).contains(&config.ratio) {
        return Err(format!("ratio = {}: нужно от 0.1 до 0.9", config.ratio));
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Layout>, String> {
    Ok(Box::new(Tiling {
        config: config(settings)?,
        root: None,
    }))
}

enum Node {
    Leaf(WindowId),
    Split(Box<Split>),
}

struct Split {
    /// Доля первой половины.
    ratio: f32,
    a: Node,
    b: Node,
}

impl Node {
    fn leaves(&self, out: &mut Vec<WindowId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split(s) => {
                s.a.leaves(out);
                s.b.leaves(out);
            }
        }
    }

    fn first_leaf(&self) -> WindowId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split(s) => s.a.first_leaf(),
        }
    }

    fn is_leaf(&self, id: WindowId) -> bool {
        matches!(self, Node::Leaf(x) if *x == id)
    }

    /// Поделить лист `target`: старое окно в первой половине, новое — во второй.
    fn split_leaf(&mut self, target: WindowId, new: WindowId, ratio: f32) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split(Box::new(Split {
                    ratio,
                    a: Node::Leaf(target),
                    b: Node::Leaf(new),
                }));
                true
            }
            Node::Leaf(_) => false,
            Node::Split(s) => {
                s.a.split_leaf(target, new, ratio) || s.b.split_leaf(target, new, ratio)
            }
        }
    }

    /// Убрать лист из-под этого узла. Место отдаётся соседу по делению, его
    /// первое окно и возвращается.
    fn remove(&mut self, id: WindowId) -> Option<WindowId> {
        let Node::Split(split) = self else {
            return None;
        };
        let (in_a, in_b) = (split.a.is_leaf(id), split.b.is_leaf(id));
        if in_a || in_b {
            let Node::Split(split) = std::mem::replace(self, Node::Leaf(id)) else {
                unreachable!("выше проверено, что это деление");
            };
            let Split { a, b, .. } = *split;
            *self = if in_a { b } else { a };
            return Some(self.first_leaf());
        }
        split.a.remove(id).or_else(|| split.b.remove(id))
    }

    fn swap(&mut self, x: WindowId, y: WindowId) {
        match self {
            Node::Leaf(id) if *id == x => *id = y,
            Node::Leaf(id) if *id == y => *id = x,
            Node::Leaf(_) => {}
            Node::Split(s) => {
                s.a.swap(x, y);
                s.b.swap(x, y);
            }
        }
    }

    /// Увеличить на `delta` долю окна `id` в его делении.
    fn grow(&mut self, id: WindowId, delta: f32) -> bool {
        let Node::Split(s) = self else {
            return false;
        };
        let sign = if s.a.is_leaf(id) {
            1.0
        } else if s.b.is_leaf(id) {
            -1.0
        } else {
            return s.a.grow(id, delta) || s.b.grow(id, delta);
        };
        s.ratio = (s.ratio + sign * delta).clamp(0.1, 0.9);
        true
    }

    /// Сдвинуть границы делений так, чтобы края `edges` окна `id` (`rect` —
    /// клетка этого узла) встали по `to`. Каждый край двигает ближайшее к
    /// окну деление, которое проходит по нему. `None` — окна под узлом нет,
    /// иначе — края, которые ещё не сдвинуты.
    fn resize(
        &mut self,
        rect: Rect,
        id: WindowId,
        edges: Edges,
        to: Rect,
        gap: i32,
    ) -> Option<Edges> {
        let Node::Split(s) = self else {
            return self.is_leaf(id).then_some(edges);
        };
        let side_by_side = rect.w >= rect.h;
        let (a, b) = rect.split(s.ratio, side_by_side);
        let (mut left, in_a) = match s.a.resize(a, id, edges, to, gap) {
            Some(left) => (left, true),
            None => (s.b.resize(b, id, edges, to, gap)?, false),
        };
        // Видимый край окна — на ползазора от границы клеток.
        let half = gap / 2;
        let divider = match (side_by_side, in_a) {
            (true, true) if left.right => {
                left.right = false;
                Some((to.x + to.w + half - rect.x, rect.w))
            }
            (true, false) if left.left => {
                left.left = false;
                Some((to.x - half - rect.x, rect.w))
            }
            (false, true) if left.bottom => {
                left.bottom = false;
                Some((to.y + to.h + half - rect.y, rect.h))
            }
            (false, false) if left.top => {
                left.top = false;
                Some((to.y - half - rect.y, rect.h))
            }
            _ => None,
        };
        if let Some((at, len)) = divider {
            s.ratio = (at as f32 / len.max(1) as f32).clamp(0.1, 0.9);
        }
        Some(left)
    }

    fn arrange(&self, rect: Rect, gap: i32, out: &mut Vec<Placement>) {
        match self {
            Node::Leaf(id) => out.push(Placement::tiled(*id, rect.shrink(gap / 2))),
            Node::Split(s) => {
                let (a, b) = rect.split(s.ratio, rect.w >= rect.h);
                s.a.arrange(a, gap, out);
                s.b.arrange(b, gap, out);
            }
        }
    }
}

struct Tiling {
    config: Config,
    root: Option<Node>,
}

impl Tiling {
    fn rects(&self, ctx: &Ctx) -> Vec<(WindowId, Rect)> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.arrange(
                ctx.area.shrink(self.config.gap / 2),
                self.config.gap,
                &mut out,
            );
        }
        out.into_iter()
            .map(|p| (p.id, Rect::from_parts(p.loc, p.size.unwrap_or_default())))
            .collect()
    }
}

impl Layout for Tiling {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = config(settings)?;
        Ok(())
    }

    fn add(&mut self, window: &WindowInfo, ctx: &Ctx) {
        let Some(root) = &mut self.root else {
            self.root = Some(Node::Leaf(window.id));
            return;
        };
        let mut leaves = Vec::new();
        root.leaves(&mut leaves);
        let target = ctx
            .focused
            .filter(|f| leaves.contains(f))
            .or(leaves.last().copied())
            .expect("в непустом дереве есть лист");
        root.split_leaf(target, window.id, self.config.ratio);
    }

    fn remove(&mut self, id: WindowId, _ctx: &Ctx) -> Option<WindowId> {
        match &mut self.root {
            Some(root) if root.is_leaf(id) => {
                self.root = None;
                None
            }
            Some(root) => root.remove(id),
            None => None,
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
                if let (Some(other), Some(root)) =
                    (neighbor(&self.rects(ctx), focused, *dir), &mut self.root)
                {
                    root.swap(focused, other);
                }
                Response::Done
            }
            Command::Custom { name, args } if name == "grow" => {
                let Some(delta) = args.first().and_then(|a| a.parse::<f32>().ok()) else {
                    return Response::Ignored;
                };
                if let Some(root) = &mut self.root {
                    root.grow(focused, delta);
                }
                Response::Done
            }
            _ => Response::Ignored,
        }
    }

    fn resize(&mut self, id: WindowId, edges: Edges, to: Rect, ctx: &Ctx) -> bool {
        let gap = self.config.gap;
        let Some(root) = &mut self.root else {
            return false;
        };
        root.resize(ctx.area.shrink(gap / 2), id, edges, to, gap)
            .is_some_and(|left| left != edges)
    }

    fn arrange(&mut self, ctx: &Ctx) -> Vec<Placement> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.arrange(
                ctx.area.shrink(self.config.gap / 2),
                self.config.gap,
                &mut out,
            );
        }
        out
    }

    fn windows(&self) -> Vec<WindowId> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.leaves(&mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::{Direction, Settings, Size};

    fn size(_: WindowId) -> Size {
        Size::default()
    }

    fn ctx(focused: Option<u64>) -> Ctx<'static> {
        Ctx::new(Rect::new(0, 0, 1000, 600), focused.map(WindowId), &size)
    }

    fn layout(n: u64) -> Box<dyn Layout> {
        let mut l = (PLUGIN.layout().unwrap())(&Settings::default()).unwrap();
        for id in 1..=n {
            l.add(&WindowInfo::new(WindowId(id)), &ctx(Some(id - 1)));
        }
        l
    }

    fn rect(l: &mut Box<dyn Layout>, id: u64) -> Rect {
        let p = l
            .arrange(&ctx(None))
            .into_iter()
            .find(|p| p.id == WindowId(id))
            .unwrap();
        Rect::from_parts(p.loc, p.size.unwrap())
    }

    #[test]
    fn one_window_fills_area_with_gaps() {
        let mut l = layout(1);
        assert_eq!(rect(&mut l, 1), Rect::new(8, 8, 984, 584));
    }

    #[test]
    fn windows_spiral() {
        let mut l = layout(3);
        // 1 слева, 2 справа сверху, 3 справа снизу: правая половина выше,
        // чем шире, и делится поперёк.
        assert_eq!(rect(&mut l, 1), Rect::new(8, 8, 488, 584));
        assert_eq!(rect(&mut l, 2), Rect::new(504, 8, 488, 288));
        assert_eq!(rect(&mut l, 3), Rect::new(504, 304, 488, 288));
    }

    #[test]
    fn closing_gives_space_to_sibling() {
        let mut l = layout(3);
        assert_eq!(l.remove(WindowId(3), &ctx(Some(3))), Some(WindowId(2)));
        assert_eq!(rect(&mut l, 2), Rect::new(504, 8, 488, 584));
        assert_eq!(l.remove(WindowId(1), &ctx(Some(1))), Some(WindowId(2)));
        assert_eq!(l.remove(WindowId(2), &ctx(Some(2))), None);
        assert!(l.windows().is_empty());
    }

    #[test]
    fn mouse_moves_the_nearest_divider() {
        let mut l = layout(3);
        let c = ctx(Some(1));
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        // Правый край окна 1 — на 100 правее: граница с 2 и 3 едет вместе.
        let to = right.apply(rect(&mut l, 1), alchemist_api::Point::new(100, 0));
        assert!(l.resize(WindowId(1), right, to, &c));
        assert_eq!(rect(&mut l, 1).w, 588);
        assert_eq!(rect(&mut l, 2).x, 604);
        // Нижний край окна 2 — граница с 3.
        let bottom = Edges {
            bottom: true,
            ..Edges::default()
        };
        let to = bottom.apply(rect(&mut l, 2), alchemist_api::Point::new(0, -100));
        assert!(l.resize(WindowId(2), bottom, to, &c));
        assert_eq!(rect(&mut l, 2).h, 188);
        // У окна 1 сверху границы нет.
        let top = Edges {
            top: true,
            ..Edges::default()
        };
        let from = rect(&mut l, 1);
        assert!(!l.resize(WindowId(1), top, from, &c));
    }

    #[test]
    fn focus_move_and_grow() {
        let mut l = layout(3);
        let c = ctx(Some(1));
        assert_eq!(
            l.command(&Command::Focus(Direction::Right), &c),
            Response::Focus(WindowId(2))
        );
        l.command(&Command::Move(Direction::Right), &c);
        assert_eq!(l.windows(), vec![WindowId(2), WindowId(1), WindowId(3)]);
        let grow = Command::Custom {
            name: "grow".into(),
            args: vec!["+0.1".into()],
        };
        assert_eq!(l.command(&grow, &ctx(Some(2))), Response::Done);
        // 992 × 0.6 = 595, минус зазоры.
        assert_eq!(rect(&mut l, 2).w, 587);
    }
}
