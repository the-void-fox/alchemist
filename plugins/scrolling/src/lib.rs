//! Прокручиваемый тайлинг, как в niri: окна стоят колонками на бесконечной
//! ленте, а экран — окошко в неё. Новое окно открывается новой колонкой справа
//! от фокуса. Лента сдвигается ровно настолько, чтобы колонка в фокусе была
//! видна целиком.

use alchemist_api::{
    Command, Ctx, Direction, Edges, Layout, Placement, Plugin, Point, Rect, Response, WindowId,
    WindowInfo,
};
use serde::Deserialize;

pub static PLUGIN: Plugin = Plugin::new("scrolling", "Колонки на прокручиваемой ленте, как в niri")
    .with_layout(new)
    .with_commands(&["grow", "consume", "expel"]);

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Зазор между колонками, окнами и краем экрана.
    gap: i32,
    /// Ширина новой колонки, доля экрана.
    width: f32,
    /// Держать колонку в фокусе посередине экрана.
    center: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gap: 8,
            width: 0.5,
            center: false,
        }
    }
}

fn new(settings: &alchemist_api::Settings) -> Result<Box<dyn Layout>, String> {
    let config: Config = settings.parse()?;
    if !(0.1..=1.0).contains(&config.width) {
        return Err(format!("width = {}: нужно от 0.1 до 1.0", config.width));
    }
    Ok(Box::new(Scrolling {
        config,
        columns: Vec::new(),
        active: 0,
        offset: 0,
    }))
}

struct Column {
    /// Сверху вниз.
    windows: Vec<WindowId>,
    active: usize,
    /// Доля экрана.
    width: f32,
}

struct Scrolling {
    config: Config,
    columns: Vec<Column>,
    active: usize,
    /// Насколько лента сдвинута влево.
    offset: i32,
}

impl Scrolling {
    fn find(&self, id: WindowId) -> Option<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .find_map(|(c, col)| col.windows.iter().position(|&w| w == id).map(|w| (c, w)))
    }

    fn focused(&self) -> Option<WindowId> {
        let col = self.columns.get(self.active)?;
        col.windows.get(col.active).copied()
    }

    /// Фокус мог уйти мимо макета (клик мышью), сверяемся с ядром.
    fn sync(&mut self, focused: Option<WindowId>) {
        if let Some((c, w)) = focused.and_then(|id| self.find(id)) {
            self.active = c;
            self.columns[c].active = w;
        }
    }

    fn column_width(&self, area_w: i32, share: f32) -> i32 {
        let gap = self.config.gap;
        // Две колонки по 0.5 с тремя зазорами занимают ровно экран.
        ((((area_w - gap) as f32) * share).round() as i32 - gap).max(1)
    }

    /// Доля экрана, при которой колонка шириной `w` — обратное к
    /// `column_width`.
    fn share(&self, area_w: i32, w: i32) -> f32 {
        let gap = self.config.gap;
        ((w + gap) as f32 / (area_w - gap).max(1) as f32).clamp(0.1, 1.0)
    }

    /// Колонки на ленте: левый край и ширина, без сдвига ленты.
    fn spans(&self, area_w: i32) -> Vec<(i32, i32)> {
        let gap = self.config.gap;
        let mut spans = Vec::with_capacity(self.columns.len());
        let mut x = gap;
        for col in &self.columns {
            let w = self.column_width(area_w, col.width);
            spans.push((x, w));
            x += w + gap;
        }
        spans
    }

    fn consume(&mut self) {
        if self.active == 0 {
            return;
        }
        let col = &mut self.columns[self.active];
        let id = col.windows.remove(col.active);
        col.active = col.active.min(col.windows.len().saturating_sub(1));
        if col.windows.is_empty() {
            self.columns.remove(self.active);
        }
        self.active -= 1;
        let target = &mut self.columns[self.active];
        target.windows.push(id);
        target.active = target.windows.len() - 1;
    }

    fn expel(&mut self) {
        let width = self.config.width;
        let col = &mut self.columns[self.active];
        if col.windows.len() < 2 {
            return;
        }
        let id = col.windows.remove(col.active);
        col.active = col.active.min(col.windows.len() - 1);
        self.active += 1;
        self.columns.insert(
            self.active,
            Column {
                windows: vec![id],
                active: 0,
                width,
            },
        );
    }
}

impl Layout for Scrolling {
    fn add(&mut self, window: &WindowInfo, ctx: &Ctx) {
        self.sync(ctx.focused);
        let at = if self.columns.is_empty() {
            0
        } else {
            self.active + 1
        };
        let column = Column {
            windows: vec![window.id],
            active: 0,
            width: self.config.width,
        };
        self.columns.insert(at, column);
        self.active = at;
    }

    fn remove(&mut self, id: WindowId, _ctx: &Ctx) -> Option<WindowId> {
        let Some((c, w)) = self.find(id) else {
            return self.focused();
        };
        let col = &mut self.columns[c];
        col.windows.remove(w);
        if col.windows.is_empty() {
            self.columns.remove(c);
            // Закрыли колонку в фокусе — фокус переходит на соседа слева.
            if c < self.active || (c == self.active && self.active > 0) {
                self.active -= 1;
            }
        } else if w < col.active || col.active == col.windows.len() {
            col.active -= 1;
        }
        self.focused()
    }

    fn focus(&mut self, id: WindowId) {
        self.sync(Some(id));
    }

    fn command(&mut self, command: &Command, ctx: &Ctx) -> Response {
        self.sync(ctx.focused);
        if self.columns.is_empty() {
            return Response::Ignored;
        }
        let last = self.columns.len() - 1;
        match command {
            Command::Focus(dir) => {
                let col = &mut self.columns[self.active];
                match dir {
                    Direction::Left => self.active = self.active.saturating_sub(1),
                    Direction::Right => self.active = (self.active + 1).min(last),
                    Direction::Up => col.active = col.active.saturating_sub(1),
                    Direction::Down => col.active = (col.active + 1).min(col.windows.len() - 1),
                }
                self.focused().map_or(Response::Done, Response::Focus)
            }
            Command::Move(dir) => {
                let col = &mut self.columns[self.active];
                match dir {
                    Direction::Left if self.active > 0 => {
                        self.columns.swap(self.active, self.active - 1);
                        self.active -= 1;
                    }
                    Direction::Right if self.active < last => {
                        self.columns.swap(self.active, self.active + 1);
                        self.active += 1;
                    }
                    Direction::Up if col.active > 0 => {
                        col.windows.swap(col.active, col.active - 1);
                        col.active -= 1;
                    }
                    Direction::Down if col.active + 1 < col.windows.len() => {
                        col.windows.swap(col.active, col.active + 1);
                        col.active += 1;
                    }
                    _ => {}
                }
                Response::Done
            }
            Command::Custom { name, args } => match name.as_str() {
                "grow" => {
                    let Some(delta) = args.first().and_then(|a| a.parse::<f32>().ok()) else {
                        return Response::Ignored;
                    };
                    let col = &mut self.columns[self.active];
                    col.width = (col.width + delta).clamp(0.1, 1.0);
                    Response::Done
                }
                // Окно в фокусе — в колонку слева, под её окна.
                "consume" => {
                    self.consume();
                    Response::Done
                }
                // Окно в фокусе — из колонки в свою колонку справа.
                "expel" => {
                    self.expel();
                    Response::Done
                }
                _ => Response::Ignored,
            },
        }
    }

    /// Ширину колонки меняют левый и правый края; высоту окна в колонке
    /// мышью пока не меняют.
    fn resize(&mut self, id: WindowId, edges: Edges, to: Rect, ctx: &Ctx) -> bool {
        let Some((c, _)) = self.find(id) else {
            return false;
        };
        if !(edges.left || edges.right) {
            return false;
        }
        self.columns[c].width = self.share(ctx.area.w, to.w);
        true
    }

    /// Бросили на левую половину колонки — новая колонка перед ней, на
    /// правую — после. Левее всех или правее всех — в начало или в конец.
    fn insert_at(&mut self, window: &WindowInfo, at: Point, ctx: &Ctx) -> bool {
        let x = at.x - ctx.area.x + self.offset;
        let at = self
            .spans(ctx.area.w)
            .iter()
            .position(|&(start, w)| x < start + w / 2)
            .unwrap_or(self.columns.len());
        self.columns.insert(
            at,
            Column {
                windows: vec![window.id],
                active: 0,
                width: self.config.width,
            },
        );
        self.active = at;
        true
    }

    fn arrange(&mut self, ctx: &Ctx) -> Vec<Placement> {
        self.sync(ctx.focused);
        let area = ctx.area;
        let gap = self.config.gap;

        let spans = self.spans(area.w);
        let strip = spans.last().map_or(gap, |&(x, w)| x + w + gap);

        if let Some(&(x, w)) = spans.get(self.active) {
            if self.config.center {
                self.offset = x + w / 2 - area.w / 2;
            } else {
                if x - gap < self.offset {
                    self.offset = x - gap;
                } else if x + w + gap > self.offset + area.w {
                    self.offset = x + w + gap - area.w;
                }
                // Справа от последней колонки пустоты не оставляем.
                self.offset = self.offset.clamp(0, (strip - area.w).max(0));
            }
        }

        let mut out = Vec::new();
        for (col, &(x, w)) in self.columns.iter().zip(&spans) {
            let n = col.windows.len() as i32;
            let h = ((area.h - gap * (n + 1)) / n).max(1);
            for (j, &id) in col.windows.iter().enumerate() {
                let y = gap + j as i32 * (h + gap);
                out.push(Placement::tiled(
                    id,
                    Rect::new(area.x + x - self.offset, area.y + y, w, h),
                ));
            }
        }
        out
    }

    fn windows(&self) -> Vec<WindowId> {
        self.columns
            .iter()
            .flat_map(|c| c.windows.iter().copied())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::{Settings, Size};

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

    fn rect(l: &mut Box<dyn Layout>, focused: u64, id: u64) -> Rect {
        let p = l
            .arrange(&ctx(Some(focused)))
            .into_iter()
            .find(|p| p.id == WindowId(id))
            .unwrap();
        Rect::from_parts(p.loc, p.size.unwrap())
    }

    fn custom(name: &str, args: &[&str]) -> Command {
        Command::Custom {
            name: name.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn strip_scrolls_to_focused_column() {
        let mut l = layout(3);
        // Колонка по 488: третья не влезает, лента уехала на 496.
        assert_eq!(rect(&mut l, 3, 3), Rect::new(504, 8, 488, 584));
        assert_eq!(rect(&mut l, 3, 1).x, -488);
        assert_eq!(
            l.command(&Command::Focus(Direction::Left), &ctx(Some(3))),
            Response::Focus(WindowId(2))
        );
        assert_eq!(
            l.command(&Command::Focus(Direction::Left), &ctx(Some(2))),
            Response::Focus(WindowId(1))
        );
        assert_eq!(rect(&mut l, 1, 1).x, 8);
    }

    #[test]
    fn consume_and_expel() {
        let mut l = layout(3);
        l.command(&custom("consume", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 1), Rect::new(8, 8, 488, 288));
        assert_eq!(rect(&mut l, 2, 2), Rect::new(8, 304, 488, 288));
        assert_eq!(rect(&mut l, 2, 3).x, 504);
        l.command(&custom("expel", &[]), &ctx(Some(2)));
        assert_eq!(l.windows(), vec![WindowId(1), WindowId(2), WindowId(3)]);
        assert_eq!(rect(&mut l, 2, 1).h, 584);
    }

    #[test]
    fn closing_focused_column_focuses_left() {
        let mut l = layout(3);
        l.focus(WindowId(2));
        assert_eq!(l.remove(WindowId(2), &ctx(Some(2))), Some(WindowId(1)));
        assert_eq!(l.remove(WindowId(1), &ctx(Some(1))), Some(WindowId(3)));
        assert_eq!(l.remove(WindowId(3), &ctx(Some(3))), None);
    }

    #[test]
    fn mouse_resizes_column_and_drops_between_columns() {
        let mut l = layout(2);
        let c = ctx(Some(1));
        let from = rect(&mut l, 1, 1);
        let to = Edges {
            right: true,
            ..Edges::default()
        }
        .apply(from, Point::new(100, 0));
        assert!(l.resize(
            WindowId(1),
            Edges {
                right: true,
                ..Edges::default()
            },
            to,
            &c
        ));
        assert_eq!(rect(&mut l, 1, 1).w, 588);
        assert!(!l.resize(
            WindowId(1),
            Edges {
                top: true,
                ..Edges::default()
            },
            to,
            &c
        ));
        // Между колонками 1 и 2: левее середины второй.
        l.insert_at(&WindowInfo::new(WindowId(3)), Point::new(620, 100), &c);
        assert_eq!(l.windows(), vec![WindowId(1), WindowId(3), WindowId(2)]);
        l.insert_at(
            &WindowInfo::new(WindowId(4)),
            Point::new(-50, 100),
            &ctx(Some(1)),
        );
        assert_eq!(l.windows()[0], WindowId(4));
    }

    #[test]
    fn grow_and_move() {
        let mut l = layout(2);
        l.command(&custom("grow", &["+0.5"]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2), Rect::new(8, 8, 984, 584));
        l.command(&Command::Move(Direction::Left), &ctx(Some(2)));
        assert_eq!(l.windows(), vec![WindowId(2), WindowId(1)]);
    }
}
