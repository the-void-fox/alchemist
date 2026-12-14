//! Прокручиваемый тайлинг, как в niri: окна стоят колонками на бесконечной
//! ленте, а экран — окошко в неё. Новое окно открывается новой колонкой справа
//! от фокуса. Лента сдвигается ровно настолько, чтобы колонка в фокусе была
//! видна целиком.
//!
//! Команды: `grow ±доля` — шире или уже; `consume` и `expel` — окно в
//! колонку слева и обратно в свою; `cycle-width` — следующая ширина из
//! `presets`; `full-width` — колонка на весь экран и обратно (так же
//! `maximize`, если не `maximize = "window"`); `center` —
//! колонку в середину экрана; `focus-first` и `focus-last` — к первой и
//! последней колонке.
//!
//! Высота окон в колонке: `grow-height ±доля`, `cycle-height` — следующая
//! из `height-presets`, `reset-height` — всем поровну; мышью — за верхний
//! или нижний край окна. `tabbed` — колонка вкладками: видно одно окно,
//! над ним полоска с отрезком на каждое, focus up и down листают.

use alchemist_api::{
    Color, Command, Ctx, Direction, Edges, Layout, MIN_SIZE, Placement, Plugin, Point, Rect,
    Response, TabBar, WindowId, WindowInfo,
};
use serde::Deserialize;

pub static PLUGIN: Plugin = Plugin::new("scrolling", "Колонки на прокручиваемой ленте, как в niri")
    .with_layout(new)
    .with_commands(&[
        "grow",
        "consume",
        "expel",
        "cycle-width",
        "full-width",
        "center",
        "focus-first",
        "focus-last",
        "grow-height",
        "cycle-height",
        "reset-height",
        "tabbed",
    ]);

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Зазор между колонками, окнами и краем экрана.
    gap: i32,
    /// Ширина новой колонки, доля экрана.
    width: f32,
    /// Держать колонку в фокусе посередине экрана.
    center: bool,
    /// Одна колонка на столе — посередине экрана, а не у левого края.
    center_single: bool,
    /// Ширины для `cycle-width`, доли экрана, по возрастанию.
    presets: Vec<f32>,
    /// Что делает `maximize`: `column` — колонку на всю ширину, как
    /// `full-width` (новое окно встанет справа, лента сдвинется); `window` —
    /// ядро развернёт окно поверх ленты, а новое окно его свернёт.
    maximize: Maximize,
    /// Высоты для `cycle-height`, доли колонки, по возрастанию.
    height_presets: Vec<f32>,
    /// Как показывать новую колонку: окна друг под другом или вкладками.
    column_display: Display,
    /// Толщина полоски вкладок; 0 — без полоски.
    tab_bar: i32,
    tab_color: Color,
    tab_active_color: Color,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Display {
    #[default]
    Normal,
    Tabbed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Maximize {
    #[default]
    Column,
    Window,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gap: 8,
            width: 0.5,
            center: false,
            center_single: false,
            presets: vec![1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0],
            maximize: Maximize::Column,
            height_presets: vec![1.0 / 3.0, 0.5, 2.0 / 3.0],
            column_display: Display::Normal,
            tab_bar: 6,
            tab_color: Color::rgba(0x5c5f6eff),
            tab_active_color: Color::rgba(0xc8cad4ff),
        }
    }
}

fn new(settings: &alchemist_api::Settings) -> Result<Box<dyn Layout>, String> {
    let config: Config = settings.parse()?;
    if !(0.1..=1.0).contains(&config.width) {
        return Err(format!("width = {}: нужно от 0.1 до 1.0", config.width));
    }
    if config.presets.is_empty() {
        return Err("presets: нужна хоть одна ширина".into());
    }
    if let Some(bad) = config.presets.iter().find(|w| !(0.1..=1.0).contains(*w)) {
        return Err(format!("presets: {bad} — нужно от 0.1 до 1.0"));
    }
    if config.presets.windows(2).any(|w| w[0] >= w[1]) {
        return Err("presets: ширины — по возрастанию".into());
    }
    if let Some(bad) = config
        .height_presets
        .iter()
        .find(|h| !(MIN_SHARE..=MAX_SHARE).contains(*h))
    {
        return Err(format!(
            "height-presets: {bad} — нужно от {MIN_SHARE} до {MAX_SHARE}"
        ));
    }
    if config.height_presets.windows(2).any(|h| h[0] >= h[1]) {
        return Err("height-presets: высоты — по возрастанию".into());
    }
    if config.height_presets.is_empty() {
        return Err("height-presets: нужна хоть одна высота".into());
    }
    if !(0..=64).contains(&config.tab_bar) {
        return Err(format!("tab-bar = {}: нужно от 0 до 64", config.tab_bar));
    }
    Ok(Box::new(Scrolling {
        config,
        columns: Vec::new(),
        active: 0,
        offset: 0,
        centered: None,
        bars: Vec::new(),
    }))
}

/// Доля колонки у одного окна: не меньше и не больше.
const MIN_SHARE: f32 = 0.1;
const MAX_SHARE: f32 = 0.9;

struct Column {
    /// Сверху вниз.
    windows: Vec<WindowId>,
    /// Вес высоты каждого окна из `windows`: высоты — пропорционально.
    weights: Vec<f32>,
    active: usize,
    /// Доля экрана.
    width: f32,
    /// Ширина до `full-width`: колонка сейчас на весь экран.
    restore: Option<f32>,
    /// Вкладками: видно только окно `active`.
    tabbed: bool,
}

impl Column {
    fn new(id: WindowId, width: f32, tabbed: bool) -> Self {
        Self {
            windows: vec![id],
            weights: vec![1.0],
            active: 0,
            width,
            restore: None,
            tabbed,
        }
    }

    /// Ширину задали заново: `full-width` больше нечего возвращать.
    fn set_width(&mut self, width: f32) {
        self.width = width.clamp(0.1, 1.0);
        self.restore = None;
    }

    /// Окно в колонку на место `at`: высотой как в среднем у соседей.
    fn insert(&mut self, at: usize, id: WindowId) {
        let weight = self.weights.iter().sum::<f32>() / self.weights.len().max(1) as f32;
        self.windows.insert(at, id);
        self.weights
            .insert(at, if weight > 0.0 { weight } else { 1.0 });
    }

    fn remove(&mut self, at: usize) -> WindowId {
        self.weights.remove(at);
        self.windows.remove(at)
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.windows.swap(a, b);
        self.weights.swap(a, b);
    }

    /// Высоты окон, вместе ровно `free` пикселей.
    fn heights(&self, free: i32) -> Vec<i32> {
        let total: f32 = self.weights.iter().sum();
        let mut sum = 0.0;
        let mut top = 0;
        self.weights
            .iter()
            .map(|w| {
                sum += w;
                let bottom = (free as f32 * sum / total).round() as i32;
                let h = (bottom - top).max(1);
                top = bottom;
                h
            })
            .collect()
    }

    /// Какая доля колонки у окна `i`.
    fn height_share(&self, i: usize) -> f32 {
        self.weights[i] / self.weights.iter().sum::<f32>()
    }

    /// Окну `i` — долю `share`, остальным — остаток в прежней пропорции.
    fn set_height_share(&mut self, i: usize, share: f32) {
        let others: f32 = self.weights.iter().sum::<f32>() - self.weights[i];
        if others <= 0.0 {
            return;
        }
        let share = share.clamp(MIN_SHARE, MAX_SHARE);
        self.weights[i] = share * others / (1.0 - share);
    }
}

struct Scrolling {
    config: Config,
    columns: Vec<Column>,
    active: usize,
    /// Насколько лента сдвинута влево.
    offset: i32,
    /// Колонку поставили в середину командой `center`: её первое окно.
    /// Пока фокус на ней, лента стоит, как поставили.
    centered: Option<WindowId>,
    /// Полоски вкладок с последнего `arrange`.
    bars: Vec<TabBar>,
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
        let id = col.remove(col.active);
        col.active = col.active.min(col.windows.len().saturating_sub(1));
        if col.windows.is_empty() {
            self.columns.remove(self.active);
        }
        self.active -= 1;
        let target = &mut self.columns[self.active];
        target.insert(target.windows.len(), id);
        target.active = target.windows.len() - 1;
    }

    fn expel(&mut self) {
        let col = &mut self.columns[self.active];
        if col.windows.len() < 2 {
            return;
        }
        let id = col.remove(col.active);
        col.active = col.active.min(col.windows.len() - 1);
        self.active += 1;
        let column = self.new_column(id);
        self.columns.insert(self.active, column);
    }

    fn new_column(&self, id: WindowId) -> Column {
        Column::new(
            id,
            self.config.width,
            self.config.column_display == Display::Tabbed,
        )
    }

    /// Следующая высота окна в фокусе из `height-presets`.
    fn cycle_height(&mut self) {
        let presets = &self.config.height_presets;
        let col = &mut self.columns[self.active];
        let now = col.height_share(col.active);
        let next = presets
            .iter()
            .copied()
            .find(|&h| h > now + 0.01)
            .unwrap_or(presets[0]);
        col.set_height_share(col.active, next);
    }

    /// Место под окна колонки по высоте: без зазоров и полоски вкладок.
    fn free_height(&self, col: &Column, area_h: i32) -> i32 {
        let gap = self.config.gap;
        let n = col.windows.len() as i32;
        (area_h - gap * (n + 1)).max(n)
    }

    /// Сверху колонки вкладками — полоска, под ней окно.
    fn tab_top(&self) -> i32 {
        let bar = self.config.tab_bar;
        if bar == 0 {
            0
        } else {
            bar + (self.config.gap / 2).max(2)
        }
    }

    /// Следующая ширина из `presets` после нынешней; после последней —
    /// первая.
    fn cycle_width(&mut self) {
        let presets = &self.config.presets;
        let col = &mut self.columns[self.active];
        let next = presets
            .iter()
            .copied()
            .find(|&w| w > col.width + 0.01)
            .unwrap_or(presets[0]);
        col.set_width(next);
    }

    fn full_width(&mut self) {
        let col = &mut self.columns[self.active];
        match col.restore.take() {
            Some(width) => col.width = width,
            None => {
                col.restore = Some(col.width);
                col.width = 1.0;
            }
        }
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
        let column = self.new_column(window.id);
        self.columns.insert(at, column);
        self.active = at;
    }

    fn remove(&mut self, id: WindowId, _ctx: &Ctx) -> Option<WindowId> {
        let Some((c, w)) = self.find(id) else {
            return self.focused();
        };
        let col = &mut self.columns[c];
        col.remove(w);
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
                        col.swap(col.active, col.active - 1);
                        col.active -= 1;
                    }
                    Direction::Down if col.active + 1 < col.windows.len() => {
                        col.swap(col.active, col.active + 1);
                        col.active += 1;
                    }
                    _ => {}
                }
                Response::Done
            }
            Command::Maximize => match self.config.maximize {
                Maximize::Column => {
                    self.full_width();
                    Response::Done
                }
                Maximize::Window => Response::Ignored,
            },
            Command::Custom { name, args } => match name.as_str() {
                "grow" => {
                    let Some(delta) = args.first().and_then(|a| a.parse::<f32>().ok()) else {
                        return Response::Ignored;
                    };
                    let col = &mut self.columns[self.active];
                    col.set_width(col.width + delta);
                    Response::Done
                }
                "cycle-width" => {
                    self.cycle_width();
                    Response::Done
                }
                "full-width" => {
                    self.full_width();
                    Response::Done
                }
                "center" => {
                    self.centered = self.columns[self.active].windows.first().copied();
                    Response::Done
                }
                "focus-first" => {
                    self.active = 0;
                    self.focused().map_or(Response::Done, Response::Focus)
                }
                "focus-last" => {
                    self.active = last;
                    self.focused().map_or(Response::Done, Response::Focus)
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
                "grow-height" => {
                    let Some(delta) = args.first().and_then(|a| a.parse::<f32>().ok()) else {
                        return Response::Ignored;
                    };
                    let col = &mut self.columns[self.active];
                    let share = col.height_share(col.active);
                    col.set_height_share(col.active, share + delta);
                    Response::Done
                }
                "cycle-height" => {
                    self.cycle_height();
                    Response::Done
                }
                "reset-height" => {
                    let col = &mut self.columns[self.active];
                    col.weights.fill(1.0);
                    Response::Done
                }
                "tabbed" => {
                    let col = &mut self.columns[self.active];
                    col.tabbed = !col.tabbed;
                    Response::Done
                }
                _ => Response::Ignored,
            },
        }
    }

    /// Ширину колонки меняют левый и правый края. Верхний и нижний —
    /// границу с соседом в колонке: сосед уступает, остальные стоят.
    fn resize(&mut self, id: WindowId, edges: Edges, to: Rect, ctx: &Ctx) -> bool {
        let Some((c, w)) = self.find(id) else {
            return false;
        };
        let mut done = false;
        if edges.left || edges.right {
            let width = self.share(ctx.area.w, to.w);
            self.columns[c].set_width(width);
            done = true;
        }
        let free = self.free_height(&self.columns[c], ctx.area.h);
        let col = &mut self.columns[c];
        // Пара окон по обе стороны границы и тянут ли верхнее.
        let pair = match (edges.top, edges.bottom) {
            _ if col.tabbed => None,
            (_, true) if w + 1 < col.windows.len() => Some((w, w + 1, true)),
            (true, _) if w > 0 => Some((w - 1, w, false)),
            _ => None,
        };
        if let Some((a, b, upper)) = pair {
            let heights = col.heights(free);
            let both = heights[a] + heights[b];
            let want =
                to.h.clamp(MIN_SIZE.min(both / 2), (both - MIN_SIZE).max(both / 2));
            let upper_h = if upper { want } else { both - want };
            let weight = col.weights[a] + col.weights[b];
            col.weights[a] = weight * upper_h as f32 / both.max(1) as f32;
            col.weights[b] = weight - col.weights[a];
            done = true;
        }
        done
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
        let column = self.new_column(window.id);
        self.columns.insert(at, column);
        self.active = at;
        true
    }

    fn arrange(&mut self, ctx: &Ctx) -> Vec<Placement> {
        self.sync(ctx.focused);
        let area = ctx.area;
        let gap = self.config.gap;

        let spans = self.spans(area.w);
        let strip = spans.last().map_or(gap, |&(x, w)| x + w + gap);

        let first = self
            .columns
            .get(self.active)
            .and_then(|c| c.windows.first().copied());
        if self.centered.is_some() && self.centered != first {
            // Фокус ушёл с колонки, которую ставили в середину.
            self.centered = None;
        }
        let single = self.columns.len() == 1 && self.config.center_single;
        if let Some(&(x, w)) = spans.get(self.active) {
            if self.config.center || single || self.centered.is_some() {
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
        let mut bars = Vec::new();
        for (col, &(x, w)) in self.columns.iter().zip(&spans) {
            let x = area.x + x - self.offset;
            if col.tabbed {
                let id = col.windows[col.active];
                let top = self.tab_top();
                let h = (area.h - 2 * gap - top).max(1);
                out.push(Placement::tiled(id, Rect::new(x, area.y + gap + top, w, h)));
                if self.config.tab_bar > 0 {
                    bars.push(TabBar {
                        window: id,
                        rect: Rect::new(x, area.y + gap, w, self.config.tab_bar),
                        tabs: col.windows.clone(),
                        color: self.config.tab_color,
                        active_color: self.config.tab_active_color,
                    });
                }
                continue;
            }
            let mut y = gap;
            for (&id, h) in col
                .windows
                .iter()
                .zip(col.heights(self.free_height(col, area.h)))
            {
                out.push(Placement::tiled(id, Rect::new(x, area.y + y, w, h)));
                y += h + gap;
            }
        }
        self.bars = bars;
        out
    }

    fn tab_bars(&self) -> Vec<TabBar> {
        self.bars.clone()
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
    fn preset_widths_full_width_and_center() {
        let mut l = layout(2);
        // 0.5 → следующая ⅔ → 1 → снова ⅓.
        l.command(&custom("cycle-width", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2).w, 653);
        l.command(&custom("cycle-width", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2).w, 984);
        l.command(&custom("cycle-width", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2).w, 323);
        // На весь экран и обратно к прежней ширине.
        l.command(&custom("full-width", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2).w, 984);
        l.command(&custom("full-width", &[]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2).w, 323);
        // Первую колонку — в середину, хоть слева и останется пусто.
        l.command(&Command::Focus(Direction::Left), &ctx(Some(2)));
        l.command(&custom("center", &[]), &ctx(Some(1)));
        let r = rect(&mut l, 1, 1);
        assert_eq!(r.x + r.w / 2, 500);
        // Фокус ушёл — лента снова держит колонку в фокусе у края.
        l.command(&custom("focus-last", &[]), &ctx(Some(1)));
        assert_eq!(rect(&mut l, 2, 1).x, 8);
    }

    #[test]
    fn maximized_column_stays_wide_when_a_window_opens() {
        let mut l = layout(1);
        assert_eq!(l.command(&Command::Maximize, &ctx(Some(1))), Response::Done);
        assert_eq!(rect(&mut l, 1, 1).w, 984);
        // Новое окно — справа, лента сдвигается, первая колонка не сужается.
        l.add(&WindowInfo::new(WindowId(2)), &ctx(Some(1)));
        assert_eq!(rect(&mut l, 2, 1).w, 984);
        // Лента сдвинулась ровно настолько, чтобы новое окно встало у
        // правого края.
        assert_eq!(rect(&mut l, 2, 2).x, 504);
        // Ещё раз — прежняя ширина.
        l.command(&Command::Focus(Direction::Left), &ctx(Some(2)));
        l.command(&Command::Maximize, &ctx(Some(1)));
        assert_eq!(rect(&mut l, 1, 1).w, 488);
        // maximize = "window": разворачивает ядро.
        let settings = Settings::new(toml::from_str("maximize = \"window\"").unwrap());
        let mut l = (PLUGIN.layout().unwrap())(&settings).unwrap();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        assert_eq!(
            l.command(&Command::Maximize, &ctx(Some(1))),
            Response::Ignored
        );
    }

    #[test]
    fn single_column_in_the_middle() {
        let settings = Settings::new(toml::from_str("center-single = true").unwrap());
        let mut l = (PLUGIN.layout().unwrap())(&settings).unwrap();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        let r = rect(&mut l, 1, 1);
        assert_eq!(r.x + r.w / 2, 500);
        l.add(&WindowInfo::new(WindowId(2)), &ctx(Some(1)));
        assert_eq!(rect(&mut l, 2, 1).x, 8);
    }

    #[test]
    fn bad_presets_are_rejected() {
        for bad in ["presets = []", "presets = [0.5, 0.3]", "presets = [0.05]"] {
            let settings = Settings::new(toml::from_str(bad).unwrap());
            assert!((PLUGIN.layout().unwrap())(&settings).is_err(), "{bad}");
        }
    }

    #[test]
    fn grow_and_move() {
        let mut l = layout(2);
        l.command(&custom("grow", &["+0.5"]), &ctx(Some(2)));
        assert_eq!(rect(&mut l, 2, 2), Rect::new(8, 8, 984, 584));
        l.command(&Command::Move(Direction::Left), &ctx(Some(2)));
        assert_eq!(l.windows(), vec![WindowId(2), WindowId(1)]);
    }

    /// Окна 1, 2, 3 — в одной колонке сверху вниз, фокус на 3.
    fn column3() -> Box<dyn Layout> {
        let mut l = layout(3);
        l.command(&custom("consume", &[]), &ctx(Some(2)));
        l.command(&custom("consume", &[]), &ctx(Some(3)));
        assert_eq!(l.arrange(&ctx(Some(3))).len(), 3);
        l
    }

    fn heights(l: &mut Box<dyn Layout>, focused: u64) -> Vec<i32> {
        (1..=3).map(|id| rect(l, focused, id).h).collect()
    }

    #[test]
    fn window_heights_in_a_column() {
        let mut l = column3();
        // 600 − 4 зазора по 8 = 568 поровну.
        assert_eq!(heights(&mut l, 3), vec![189, 190, 189]);
        let r2 = rect(&mut l, 3, 2);
        assert_eq!(r2.y, 8 + 189 + 8);

        l.command(&custom("grow-height", &["0.1"]), &ctx(Some(3)));
        let h = heights(&mut l, 3);
        assert_eq!(h.iter().sum::<i32>(), 568);
        assert_eq!(h[2], 246);
        assert_eq!(h[0], h[1]);

        // 0.28 → следующая из пресетов — треть.
        l.command(&custom("cycle-height", &[]), &ctx(Some(1)));
        assert!((rect(&mut l, 1, 1).h - 189).abs() <= 1);
        l.command(&custom("cycle-height", &[]), &ctx(Some(1)));
        assert_eq!(rect(&mut l, 1, 1).h, 284);

        l.command(&custom("reset-height", &[]), &ctx(Some(1)));
        assert_eq!(heights(&mut l, 1), vec![189, 190, 189]);
    }

    #[test]
    fn mouse_moves_the_border_between_windows() {
        let mut l = column3();
        let c = ctx(Some(1));
        let bottom = Edges {
            bottom: true,
            ..Edges::default()
        };
        let from = rect(&mut l, 1, 1);
        assert!(l.resize(
            WindowId(1),
            bottom,
            bottom.apply(from, Point::new(0, 50)),
            &c
        ));
        assert_eq!(heights(&mut l, 1), vec![239, 140, 189]);

        let top = Edges {
            top: true,
            ..Edges::default()
        };
        let from = rect(&mut l, 1, 3);
        assert!(l.resize(WindowId(3), top, top.apply(from, Point::new(0, -30)), &c));
        assert_eq!(heights(&mut l, 1), vec![239, 110, 219]);
        // Сосед меньше MIN_SIZE не становится.
        let from = rect(&mut l, 1, 1);
        l.resize(
            WindowId(1),
            bottom,
            bottom.apply(from, Point::new(0, 500)),
            &c,
        );
        assert_eq!(rect(&mut l, 1, 2).h, MIN_SIZE);
        // Верхний край первого окна — граница колонки, а не окон.
        assert!(!l.resize(WindowId(1), top, from, &c));
    }

    #[test]
    fn tabbed_column_shows_one_window_and_a_bar() {
        let mut l = column3();
        l.command(&custom("tabbed", &[]), &ctx(Some(3)));
        let shown = l.arrange(&ctx(Some(3)));
        assert_eq!(shown.len(), 1);
        // Полоска 6 и отступ 4 под ней.
        assert_eq!(rect(&mut l, 3, 3), Rect::new(8, 18, 488, 574));
        let bars = l.tab_bars();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].window, WindowId(3));
        assert_eq!(bars[0].rect, Rect::new(8, 8, 488, 6));
        assert_eq!(bars[0].tabs, vec![WindowId(1), WindowId(2), WindowId(3)]);

        // Вверх — предыдущая вкладка.
        assert_eq!(
            l.command(&Command::Focus(Direction::Up), &ctx(Some(3))),
            Response::Focus(WindowId(2))
        );
        let shown = l.arrange(&ctx(Some(2)));
        assert_eq!(
            shown.iter().map(|p| p.id).collect::<Vec<_>>(),
            [WindowId(2)]
        );
        assert_eq!(l.tab_bars()[0].window, WindowId(2));
        // Высоту вкладки мышью не меняют.
        let top = Edges {
            top: true,
            ..Edges::default()
        };
        assert!(!l.resize(WindowId(2), top, Rect::new(8, 0, 492, 600), &ctx(Some(2))));

        l.command(&custom("tabbed", &[]), &ctx(Some(2)));
        assert_eq!(l.arrange(&ctx(Some(2))).len(), 3);
        assert!(l.tab_bars().is_empty());
    }

    #[test]
    fn new_columns_can_be_tabbed_without_a_bar() {
        let settings =
            Settings::new(toml::from_str("column-display = \"tabbed\"\ntab-bar = 0").unwrap());
        let mut l = (PLUGIN.layout().unwrap())(&settings).unwrap();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        assert_eq!(rect(&mut l, 1, 1), Rect::new(8, 8, 488, 584));
        assert!(l.tab_bars().is_empty());
        let bad = Settings::new(toml::from_str("height-presets = [0.5, 0.95]").unwrap());
        assert!((PLUGIN.layout().unwrap())(&bad).is_err());
        let bad = Settings::new(toml::from_str("tab-color = \"red\"").unwrap());
        assert!((PLUGIN.layout().unwrap())(&bad).is_err());
    }
}
