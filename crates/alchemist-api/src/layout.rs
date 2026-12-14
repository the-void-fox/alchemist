use crate::{Direction, Edges, Point, Rect, Size};

/// Номер окна. Ядро выдаёт его один раз и больше не повторяет.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// Что известно об окне, когда оно появляется.
#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub id: WindowId,
    pub app_id: Option<String>,
    pub title: Option<String>,
}

impl WindowInfo {
    pub fn new(id: WindowId) -> Self {
        Self {
            id,
            app_id: None,
            title: None,
        }
    }
}

/// Что ядро сообщает макету при каждом вызове.
pub struct Ctx<'a> {
    /// Свободная часть монитора. Окна макет ставит в неё, а прокручиваемый
    /// макет — и за её край.
    pub area: Rect,
    /// Окно в фокусе на этом столе.
    pub focused: Option<WindowId>,
    sizes: &'a dyn Fn(WindowId) -> Size,
}

impl<'a> Ctx<'a> {
    /// `sizes` — размер, который окно выбрало себе само: он нужен макетам,
    /// которые размер окну не навязывают.
    pub fn new(area: Rect, focused: Option<WindowId>, sizes: &'a dyn Fn(WindowId) -> Size) -> Self {
        Self {
            area,
            focused,
            sizes,
        }
    }

    pub fn size(&self, id: WindowId) -> Size {
        (self.sizes)(id)
    }
}

/// Где стоит окно.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub id: WindowId,
    /// Левый верхний угол окна (без теней, которые рисует само окно).
    pub loc: Point,
    /// `Some` — окно обязано принять этот размер (тайлинг). `None` — размер
    /// выбирает окно, макет решает только, где оно стоит.
    pub size: Option<Size>,
}

impl Placement {
    pub fn tiled(id: WindowId, rect: Rect) -> Self {
        Self {
            id,
            loc: rect.loc(),
            size: Some(rect.size()),
        }
    }

    pub fn floating(id: WindowId, loc: Point) -> Self {
        Self {
            id,
            loc,
            size: None,
        }
    }
}

/// Команда с клавиатуры.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Фокус на соседнее окно.
    Focus(Direction),
    /// Сдвинуть окно в фокусе.
    Move(Direction),
    /// Развернуть окно в фокусе или вернуть, как умеет макет (scrolling —
    /// колонку на всю ширину ленты). `Ignored` — ядро развернёт окно само,
    /// поверх макета.
    Maximize,
    /// Команда, которую знает только макет: имя и аргументы, как в конфиге.
    /// Встроенные макеты договорились об одной общей: `grow <±доля>` —
    /// увеличить или уменьшить окно в фокусе.
    Custom { name: String, args: Vec<String> },
}

/// Ответ макета на команду.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    /// Макет такую команду не знает.
    Ignored,
    /// Выполнено, фокус остаётся где был.
    Done,
    /// Выполнено, фокус — этому окну.
    Focus(WindowId),
}

/// Макет: как окна стоят на одном рабочем столе.
///
/// У каждого стола свой экземпляр. Ядро зовёт `arrange` после любого
/// изменения и ставит окна туда, куда он скажет.
pub trait Layout {
    /// Новое окно. В `ctx.focused` — окно, которое было в фокусе до него;
    /// рядом с ним макеты обычно и ставят новое.
    fn add(&mut self, window: &WindowInfo, ctx: &Ctx);

    /// Окно закрылось или ушло на другой стол. Возвращает окно, которому
    /// отдать фокус, если ушло окно в фокусе.
    fn remove(&mut self, id: WindowId, ctx: &Ctx) -> Option<WindowId>;

    /// Фокус перешёл к окну: кликом, новым окном, командой ядра.
    fn focus(&mut self, _id: WindowId) {}

    fn command(&mut self, _command: &Command, _ctx: &Ctx) -> Response {
        Response::Ignored
    }

    /// Окно тащат мышью: его левый верхний угол хотят поставить в `to`.
    /// `false` — макет перетаскивание не поддерживает.
    fn drag(&mut self, _id: WindowId, _to: Point, _ctx: &Ctx) -> bool {
        false
    }

    /// Окно тянут мышью за края `edges` и хотят видеть его прямоугольником
    /// `to` (в координатах `ctx.area`). Макет двигает свои границы, чтобы
    /// окно стало ближе к нему: ширину колонки, долю деления. `false` —
    /// макет размер окон мышью не меняет.
    fn resize(&mut self, _id: WindowId, _edges: Edges, _to: Rect, _ctx: &Ctx) -> bool {
        false
    }

    /// Окно, которое тащили мышью, бросили в точку `at`: поставить его туда.
    /// `false` — макет места по точке не ищет, и ядро добавит окно через
    /// `add`, как новое рядом с окном под точкой (`ctx.focused`).
    fn insert_at(&mut self, _window: &WindowInfo, _at: Point, _ctx: &Ctx) -> bool {
        false
    }

    /// Где стоят окна, снизу вверх. Окна, которых нет в ответе, спрятаны.
    fn arrange(&mut self, ctx: &Ctx) -> Vec<Placement>;

    /// Все окна макета. В этом порядке их получит другой макет, когда стол
    /// переключат на него.
    fn windows(&self) -> Vec<WindowId>;
}

/// Ближайшее окно в сторону `dir` от `from` — общая логика фокуса и
/// перемещения для макетов, где окна стоят на плоскости.
///
/// Сравниваются центры. Смещение поперёк направления весит вдвое больше,
/// чем вдоль: окно прямо справа ближе, чем окно справа и выше.
pub fn neighbor(rects: &[(WindowId, Rect)], from: WindowId, dir: Direction) -> Option<WindowId> {
    let origin = rects.iter().find(|(id, _)| *id == from)?.1.center();
    let step = dir.delta();
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, rect)| {
            let c = rect.center();
            let (dx, dy) = (c.x - origin.x, c.y - origin.y);
            let along = dx * step.x + dy * step.y;
            let across = if step.x != 0 { dy.abs() } else { dx.abs() };
            (along > 0).then_some((along + 2 * across, *id))
        })
        .min()
        .map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbor_prefers_straight_line() {
        let rects = [
            (WindowId(1), Rect::new(0, 0, 100, 100)),
            (WindowId(2), Rect::new(200, 0, 100, 100)),
            (WindowId(3), Rect::new(150, 300, 100, 100)),
        ];
        assert_eq!(
            neighbor(&rects, WindowId(1), Direction::Right),
            Some(WindowId(2))
        );
        assert_eq!(
            neighbor(&rects, WindowId(1), Direction::Down),
            Some(WindowId(3))
        );
        assert_eq!(neighbor(&rects, WindowId(1), Direction::Left), None);
        assert_eq!(neighbor(&rects, WindowId(9), Direction::Left), None);
    }
}
