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
//! Колонка — ячейки одна под другой; ячейка — окно или группа вкладок (видно
//! одно окно, над ним полоска с отрезком на каждое). Высота ячеек:
//! `grow-height ±доля`, `cycle-height` — следующая из `height-presets`,
//! `reset-height` — всем поровну; мышью — за верхний или нижний край окна.
//! `tabbed` — ячейку в фокусе во вкладки с соседней (вся колонка — одна
//! группа — снова окна друг под другом); `ungroup` — окно из группы в свою
//! ячейку; в группе осталось одно окно — группы и полоски больше нет (кроме
//! `column-display = "tabbed"`). focus up и down идут по окнам колонки,
//! вкладки — по порядку.
//! Мышью: окно, брошенное на середину окна или на полоску, — вкладка в его
//! группе; на край окна — ячейка над или под ним; на край колонки — новая
//! колонка.

use alchemist_api::{
    Color, Command, Ctx, Direction, Edges, Hint, Knob, Layout, MIN_SIZE, Placement, Plugin, Point,
    Rect, Response, Settings, TabBar, WindowId, WindowInfo,
};
use serde::{Deserialize, Serialize};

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
        "ungroup",
    ])
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::number(
        "gap",
        "Зазор",
        "Между колонками, окнами и краем",
        (0.0, 64.0, 1.0),
        "px",
    ),
    Knob::number(
        "width",
        "Ширина",
        "Новой колонки, доля экрана",
        (0.1, 1.0, 0.05),
        "",
    ),
    Knob::toggle("center", "По центру", "Колонка в фокусе — посередине"),
    Knob::toggle(
        "center-single",
        "Одна — по центру",
        "Единственная колонка стола",
    ),
    Knob::choice(
        "maximize",
        "Развернуть",
        "Что растёт: колонка или окно поверх ленты",
        &[("колонка", "column"), ("окно", "window")],
    ),
    Knob::choice(
        "column-display",
        "Окна в колонке",
        "Друг под другом или вкладками",
        &[("рядом", "normal"), ("вкладки", "tabbed")],
    )
    .group("вкладки"),
    Knob::number(
        "tab-bar",
        "Полоска",
        "Толщина; 0 — без неё",
        (0.0, 24.0, 1.0),
        "px",
    )
    .group("вкладки"),
    Knob::color("tab-color", "Вкладка", "").group("вкладки"),
    Knob::color("tab-active-color", "Открытая вкладка", "").group("вкладки"),
    Knob::color(
        "hint-color",
        "Подсказка",
        "Куда встанет окно, которое тащат",
    ),
];

#[derive(Deserialize, Serialize)]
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
    /// Подсказка, куда встанет окно, которое тащат мышью.
    hint_color: Color,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Display {
    #[default]
    Normal,
    Tabbed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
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
            hint_color: Color::rgba(0xc8cad450),
        }
    }
}

/// Таблица плагина, проверенная.
fn config(settings: &Settings) -> Result<Config, String> {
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
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Layout>, String> {
    Ok(Box::new(Scrolling {
        config: config(settings)?,
        columns: Vec::new(),
        active: 0,
        offset: 0,
        centered: None,
        bars: Vec::new(),
    }))
}

/// Доля колонки у одной ячейки: не меньше и не больше.
const MIN_SHARE: f32 = 0.1;
const MAX_SHARE: f32 = 0.9;
/// Толщина подсказки «встанет между» колонками или ячейками.
const HINT: i32 = 8;

/// Ячейка колонки: одно окно или группа вкладок.
struct Cell {
    windows: Vec<WindowId>,
    /// Видное окно группы.
    active: usize,
    /// Вес высоты: высоты ячеек колонки — пропорционально.
    weight: f32,
    /// Вкладками: видно окно `active`, над ним полоска. Не вкладками — в
    /// ячейке ровно одно окно.
    tabbed: bool,
}

impl Cell {
    fn new(id: WindowId, weight: f32, tabbed: bool) -> Self {
        Self {
            windows: vec![id],
            active: 0,
            weight,
            tabbed,
        }
    }

    /// Вынуть окно `i`. Из группы осталось одно окно — группы больше нет и
    /// полоски над ним тоже, если не `keep` (`column-display = "tabbed"`).
    fn take(&mut self, i: usize, keep: bool) -> WindowId {
        let id = self.windows.remove(i);
        if !self.windows.is_empty() && (i < self.active || self.active == self.windows.len()) {
            self.active -= 1;
        }
        if self.windows.len() == 1 && !keep {
            self.tabbed = false;
        }
        id
    }
}

struct Column {
    /// Сверху вниз.
    cells: Vec<Cell>,
    /// Ячейка в фокусе.
    active: usize,
    /// Доля экрана.
    width: f32,
    /// Ширина до `full-width`: колонка сейчас на весь экран.
    restore: Option<f32>,
}

impl Column {
    fn new(id: WindowId, width: f32, tabbed: bool) -> Self {
        Self {
            cells: vec![Cell::new(id, 1.0, tabbed)],
            active: 0,
            width,
            restore: None,
        }
    }

    /// Ширину задали заново: `full-width` больше нечего возвращать.
    fn set_width(&mut self, width: f32) {
        self.width = width.clamp(0.1, 1.0);
        self.restore = None;
    }

    /// Окна сверху вниз, вкладки — по порядку.
    fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.cells.iter().flat_map(|c| c.windows.iter().copied())
    }

    fn find(&self, id: WindowId) -> Option<(usize, usize)> {
        self.cells
            .iter()
            .enumerate()
            .find_map(|(k, c)| c.windows.iter().position(|&w| w == id).map(|i| (k, i)))
    }

    fn focused(&self) -> WindowId {
        let cell = &self.cells[self.active];
        cell.windows[cell.active]
    }

    /// Фокус окну `id` этой колонки.
    fn focus(&mut self, id: WindowId) {
        if let Some((k, i)) = self.find(id) {
            self.active = k;
            self.cells[k].active = i;
        }
    }

    /// Новая ячейка на место `at`, высотой как в среднем у соседей.
    fn insert_cell(&mut self, at: usize, id: WindowId) {
        let n = self.cells.len().max(1) as f32;
        let weight = self.cells.iter().map(|c| c.weight).sum::<f32>() / n;
        let weight = if weight > 0.0 { weight } else { 1.0 };
        self.cells.insert(at, Cell::new(id, weight, false));
    }

    /// Убрать окно. Пустая ячейка уходит; фокус — соседу. `true` — колонка
    /// опустела. `keep` — см. `Cell::take`.
    fn remove(&mut self, id: WindowId, keep: bool) -> bool {
        let Some((k, i)) = self.find(id) else {
            return false;
        };
        let cell = &mut self.cells[k];
        cell.take(i, keep);
        if !cell.windows.is_empty() {
            return false;
        }
        self.cells.remove(k);
        if self.cells.is_empty() {
            return true;
        }
        if k < self.active || self.active == self.cells.len() {
            self.active -= 1;
        }
        false
    }

    /// Высоты ячеек, вместе ровно `free` пикселей.
    fn heights(&self, free: i32) -> Vec<i32> {
        let total: f32 = self.cells.iter().map(|c| c.weight).sum();
        let mut sum = 0.0;
        let mut top = 0;
        self.cells
            .iter()
            .map(|c| {
                sum += c.weight;
                let bottom = (free as f32 * sum / total).round() as i32;
                let h = (bottom - top).max(1);
                top = bottom;
                h
            })
            .collect()
    }

    /// Какая доля колонки у ячейки `k`.
    fn height_share(&self, k: usize) -> f32 {
        self.cells[k].weight / self.cells.iter().map(|c| c.weight).sum::<f32>()
    }

    /// Ячейке `k` — долю `share`, остальным — остаток в прежней пропорции.
    fn set_height_share(&mut self, k: usize, share: f32) {
        let others: f32 = self.cells.iter().map(|c| c.weight).sum::<f32>() - self.cells[k].weight;
        if others <= 0.0 {
            return;
        }
        let share = share.clamp(MIN_SHARE, MAX_SHARE);
        self.cells[k].weight = share * others / (1.0 - share);
    }

    /// `tabbed`: ячейку в фокусе — во вкладки с соседней снизу (нет снизу —
    /// сверху). Вся колонка уже одна группа — снова окно под окном. Одно
    /// окно — полоска над ним появляется или пропадает.
    fn toggle_tabs(&mut self) {
        let focused = self.focused();
        if self.cells.len() == 1 {
            let cell = &mut self.cells[0];
            if cell.windows.len() == 1 {
                cell.tabbed = !cell.tabbed;
                return;
            }
            let cell = self.cells.remove(0);
            self.cells = cell
                .windows
                .into_iter()
                .map(|id| Cell::new(id, 1.0, false))
                .collect();
            self.focus(focused);
            return;
        }
        let k = self.active;
        let other = if k + 1 < self.cells.len() {
            k + 1
        } else {
            k - 1
        };
        let (upper, lower) = (k.min(other), k.max(other));
        let lower = self.cells.remove(lower);
        let cell = &mut self.cells[upper];
        cell.windows.extend(lower.windows);
        cell.weight += lower.weight;
        cell.tabbed = true;
        self.focus(focused);
    }

    /// Окно в фокусе — из группы в свою ячейку под ней.
    fn ungroup(&mut self, keep: bool) {
        let k = self.active;
        let cell = &mut self.cells[k];
        if cell.windows.len() == 1 {
            cell.tabbed = false;
            return;
        }
        let focused = cell.take(cell.active, keep);
        self.insert_cell(k + 1, focused);
        self.active = k + 1;
    }

    /// Окно в фокусе — выше или ниже. В группе — вкладкой левее или
    /// правее, с края группы — из неё в свою ячейку. Ячейка с одним окном
    /// меняется местами с соседней.
    fn move_vertical(&mut self, up: bool, keep: bool) {
        let k = self.active;
        let cell = &mut self.cells[k];
        if cell.windows.len() > 1 {
            let i = cell.active;
            if up && i > 0 {
                cell.windows.swap(i, i - 1);
                cell.active -= 1;
            } else if !up && i + 1 < cell.windows.len() {
                cell.windows.swap(i, i + 1);
                cell.active += 1;
            } else {
                let id = cell.take(i, keep);
                let at = if up { k } else { k + 1 };
                self.insert_cell(at, id);
                self.active = at;
            }
        } else if up && k > 0 {
            self.cells.swap(k, k - 1);
            self.active -= 1;
        } else if !up && k + 1 < self.cells.len() {
            self.cells.swap(k, k + 1);
            self.active += 1;
        }
    }
}

/// Куда встанет брошенное окно.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop {
    /// Новой колонкой на место `.0`.
    Column(usize),
    /// Новой ячейкой в колонку `col` на место `at`.
    Cell { col: usize, at: usize },
    /// Вкладкой в ячейку `cell` колонки `col`.
    Tab { col: usize, cell: usize },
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
    fn find(&self, id: WindowId) -> Option<usize> {
        self.columns.iter().position(|c| c.find(id).is_some())
    }

    fn focused(&self) -> Option<WindowId> {
        self.columns.get(self.active).map(Column::focused)
    }

    /// Фокус мог уйти мимо макета (клик мышью), сверяемся с ядром.
    fn sync(&mut self, focused: Option<WindowId>) {
        if let Some(id) = focused
            && let Some(c) = self.find(id)
        {
            self.active = c;
            self.columns[c].focus(id);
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

    /// Ячейки колонки по высоте: верх и высота, от верха стола.
    fn rows(&self, col: &Column, area_h: i32) -> Vec<(i32, i32)> {
        let gap = self.config.gap;
        let mut y = gap;
        col.heights(self.free_height(col, area_h))
            .into_iter()
            .map(|h| {
                let row = (y, h);
                y += h + gap;
                row
            })
            .collect()
    }

    /// Окно в фокусе — из его ячейки. Колонка опустела — её нет.
    fn take_focused(&mut self) -> WindowId {
        let keep = self.keep_tabs();
        let col = &mut self.columns[self.active];
        let id = col.focused();
        if col.remove(id, keep) {
            self.columns.remove(self.active);
        }
        id
    }

    /// Группа из одного окна остаётся группой: так велит
    /// `column-display = "tabbed"`.
    fn keep_tabs(&self) -> bool {
        self.config.column_display == Display::Tabbed
    }

    fn consume(&mut self) {
        if self.active == 0 {
            return;
        }
        // Колонка слева — на active - 1, опустела эта или нет.
        let id = self.take_focused();
        self.active -= 1;
        let target = &mut self.columns[self.active];
        // Колонка — одна группа вкладок: окно — ещё одной вкладкой.
        if let [cell] = target.cells.as_mut_slice()
            && cell.tabbed
        {
            cell.windows.push(id);
            cell.active = cell.windows.len() - 1;
            return;
        }
        let at = target.cells.len();
        target.insert_cell(at, id);
        target.active = at;
    }

    fn expel(&mut self) {
        if self.columns[self.active].windows().count() < 2 {
            return;
        }
        let id = self.take_focused();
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

    /// Следующая высота ячейки в фокусе из `height-presets`.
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

    /// Место под ячейки колонки по высоте: без зазоров.
    fn free_height(&self, col: &Column, area_h: i32) -> i32 {
        let gap = self.config.gap;
        let n = col.cells.len() as i32;
        (area_h - gap * (n + 1)).max(n)
    }

    /// Сверху ячейки вкладками — полоска, под ней окно.
    fn tab_top(&self) -> i32 {
        let bar = self.config.tab_bar;
        if bar == 0 {
            0
        } else {
            bar + (self.config.gap / 2).max(2)
        }
    }

    /// Окно бросили в `at` (координаты `area`). Край колонки (пятая часть
    /// ширины) — новая колонка рядом. Середина колонки: край ячейки
    /// (четверть высоты) — новая ячейка над или под ней, середина ячейки
    /// или её полоска — вкладкой в неё.
    fn drop_at(&self, at: Point, area: Rect) -> Drop {
        let x = at.x - area.x + self.offset;
        let y = at.y - area.y;
        let spans = self.spans(area.w);
        let Some(c) = spans.iter().position(|&(s, w)| x >= s && x < s + w) else {
            // В зазоре или за краем ленты — между колонками.
            let at = spans
                .iter()
                .position(|&(s, w)| x < s + w / 2)
                .unwrap_or(spans.len());
            return Drop::Column(at);
        };
        let (s, w) = spans[c];
        let rel = (x - s) as f32 / w as f32;
        if rel < 0.2 {
            return Drop::Column(c);
        }
        if rel > 0.8 {
            return Drop::Column(c + 1);
        }
        let col = &self.columns[c];
        let rows = self.rows(col, area.h);
        let Some(k) = rows.iter().position(|&(t, h)| y >= t && y < t + h) else {
            let at = rows.iter().position(|&(t, _)| y < t).unwrap_or(rows.len());
            return Drop::Cell { col: c, at };
        };
        let (t, h) = rows[k];
        let on_bar = col.cells[k].tabbed && y < t + self.tab_top();
        let rel = (y - t) as f32 / h as f32;
        if on_bar || (0.25..=0.75).contains(&rel) {
            Drop::Tab { col: c, cell: k }
        } else if rel < 0.25 {
            Drop::Cell { col: c, at: k }
        } else {
            Drop::Cell { col: c, at: k + 1 }
        }
    }

    /// Где подсказать `drop`: полоска в зазоре или сама ячейка.
    fn hint_rect(&self, drop: Drop, area: Rect) -> Rect {
        let gap = self.config.gap;
        let spans = self.spans(area.w);
        let left = |x: i32| area.x + x - self.offset;
        // Посередине зазора перед `x` (или у края, если зазора нет).
        let between = |edge: i32| edge - (gap + HINT) / 2;
        match drop {
            Drop::Column(i) => {
                let edge = spans
                    .get(i)
                    .map_or_else(|| spans.last().map_or(gap, |&(s, w)| s + w + gap), |s| s.0);
                Rect::new(
                    left(between(edge)),
                    area.y + gap,
                    HINT,
                    (area.h - 2 * gap).max(1),
                )
            }
            Drop::Cell { col, at } => {
                let (s, w) = spans[col];
                let rows = self.rows(&self.columns[col], area.h);
                let edge = rows
                    .get(at)
                    .map_or_else(|| rows.last().map_or(gap, |&(t, h)| t + h + gap), |r| r.0);
                Rect::new(left(s), area.y + between(edge), w, HINT)
            }
            Drop::Tab { col, cell } => {
                let (s, w) = spans[col];
                let (t, h) = self.rows(&self.columns[col], area.h)[cell];
                Rect::new(left(s), area.y + t, w, h)
            }
        }
    }
}

impl Layout for Scrolling {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = config(settings)?;
        Ok(())
    }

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
        let Some(c) = self.find(id) else {
            return self.focused();
        };
        let keep = self.keep_tabs();
        if self.columns[c].remove(id, keep) {
            self.columns.remove(c);
            // Закрыли колонку в фокусе — фокус переходит на соседа слева.
            if c < self.active || (c == self.active && self.active > 0) {
                self.active -= 1;
            }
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
                match dir {
                    Direction::Left => self.active = self.active.saturating_sub(1),
                    Direction::Right => self.active = (self.active + 1).min(last),
                    // Вверх и вниз — по окнам колонки, вкладки по порядку.
                    Direction::Up | Direction::Down => {
                        let col = &mut self.columns[self.active];
                        let order: Vec<WindowId> = col.windows().collect();
                        let now = order.iter().position(|&w| w == col.focused()).unwrap_or(0);
                        let next = if *dir == Direction::Up {
                            now.saturating_sub(1)
                        } else {
                            (now + 1).min(order.len() - 1)
                        };
                        col.focus(order[next]);
                    }
                }
                self.focused().map_or(Response::Done, Response::Focus)
            }
            Command::Move(dir) => {
                match dir {
                    Direction::Left if self.active > 0 => {
                        self.columns.swap(self.active, self.active - 1);
                        self.active -= 1;
                    }
                    Direction::Right if self.active < last => {
                        self.columns.swap(self.active, self.active + 1);
                        self.active += 1;
                    }
                    Direction::Up | Direction::Down => {
                        let keep = self.keep_tabs();
                        self.columns[self.active].move_vertical(*dir == Direction::Up, keep);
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
                    self.centered = self.columns[self.active].windows().next();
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
                    for cell in &mut self.columns[self.active].cells {
                        cell.weight = 1.0;
                    }
                    Response::Done
                }
                "tabbed" => {
                    self.columns[self.active].toggle_tabs();
                    Response::Done
                }
                "ungroup" => {
                    let keep = self.keep_tabs();
                    self.columns[self.active].ungroup(keep);
                    Response::Done
                }
                _ => Response::Ignored,
            },
        }
    }

    /// Ширину колонки меняют левый и правый края. Верхний и нижний —
    /// границу с соседней ячейкой: соседка уступает, остальные стоят.
    fn resize(&mut self, id: WindowId, edges: Edges, to: Rect, ctx: &Ctx) -> bool {
        let Some(c) = self.find(id) else {
            return false;
        };
        let mut done = false;
        if edges.left || edges.right {
            let width = self.share(ctx.area.w, to.w);
            self.columns[c].set_width(width);
            done = true;
        }
        let free = self.free_height(&self.columns[c], ctx.area.h);
        let top = self.tab_top();
        let col = &mut self.columns[c];
        let Some((k, _)) = col.find(id) else {
            return done;
        };
        // Окно вкладкой ниже своей ячейки на полоску.
        let bar = if col.cells[k].tabbed { top } else { 0 };
        // Пара ячеек по обе стороны границы и тянут ли верхнюю.
        let pair = match (edges.top, edges.bottom) {
            (_, true) if k + 1 < col.cells.len() => Some((k, k + 1, true)),
            (true, _) if k > 0 => Some((k - 1, k, false)),
            _ => None,
        };
        if let Some((a, b, upper)) = pair {
            let heights = col.heights(free);
            let both = heights[a] + heights[b];
            let want = (to.h + bar).clamp(MIN_SIZE.min(both / 2), (both - MIN_SIZE).max(both / 2));
            let upper_h = if upper { want } else { both - want };
            let weight = col.cells[a].weight + col.cells[b].weight;
            col.cells[a].weight = weight * upper_h as f32 / both.max(1) as f32;
            col.cells[b].weight = weight - col.cells[a].weight;
            done = true;
        }
        done
    }

    fn insert_at(&mut self, window: &WindowInfo, at: Point, ctx: &Ctx) -> bool {
        let id = window.id;
        match self.drop_at(at, ctx.area) {
            Drop::Column(i) => {
                let column = self.new_column(id);
                self.columns.insert(i, column);
                self.active = i;
            }
            Drop::Cell { col, at } => {
                let column = &mut self.columns[col];
                column.insert_cell(at, id);
                column.active = at;
                self.active = col;
            }
            Drop::Tab { col, cell } => {
                let column = &mut self.columns[col];
                let target = &mut column.cells[cell];
                target.windows.push(id);
                target.active = target.windows.len() - 1;
                target.tabbed = true;
                column.active = cell;
                self.active = col;
            }
        }
        true
    }

    fn drop_hint(&mut self, at: Point, ctx: &Ctx) -> Option<Hint> {
        let drop = self.drop_at(at, ctx.area);
        Some(Hint {
            rect: self.hint_rect(drop, ctx.area),
            color: self.config.hint_color,
        })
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
            .and_then(|c| c.windows().next());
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
        let top = self.tab_top();
        for (col, &(x, w)) in self.columns.iter().zip(&spans) {
            let x = area.x + x - self.offset;
            for (cell, (y, h)) in col.cells.iter().zip(self.rows(col, area.h)) {
                let y = area.y + y;
                if !cell.tabbed {
                    out.push(Placement::tiled(cell.windows[0], Rect::new(x, y, w, h)));
                    continue;
                }
                let id = cell.windows[cell.active];
                out.push(Placement::tiled(
                    id,
                    Rect::new(x, y + top, w, (h - top).max(1)),
                ));
                if self.config.tab_bar > 0 {
                    bars.push(TabBar {
                        window: id,
                        rect: Rect::new(x, y, w, self.config.tab_bar),
                        tabs: cell.windows.clone(),
                        color: self.config.tab_color,
                        active_color: self.config.tab_active_color,
                    });
                }
            }
        }
        self.bars = bars;
        out
    }

    fn tab_bars(&self) -> Vec<TabBar> {
        self.bars.clone()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.columns.iter().flat_map(Column::windows).collect()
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
        l.insert_at(&WindowInfo::new(WindowId(3)), Point::new(520, 100), &c);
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

    fn ids(l: &mut Box<dyn Layout>, focused: u64) -> Vec<u64> {
        l.arrange(&ctx(Some(focused)))
            .iter()
            .map(|p| p.id.0)
            .collect()
    }

    #[test]
    fn tabs_and_cells_mix_in_a_column() {
        // [1][2][3] → Mod+W на 3 (снизу никого) — вкладкой к 2: [1][2 3].
        let mut l = column3();
        l.command(&custom("tabbed", &[]), &ctx(Some(3)));
        assert_eq!(ids(&mut l, 3), [1, 3]);
        // 600 − 3 зазора = 576; у группы вес двух окон.
        assert_eq!(rect(&mut l, 3, 1), Rect::new(8, 8, 488, 192));
        // Полоска 6 и отступ 4 под ней.
        assert_eq!(rect(&mut l, 3, 3), Rect::new(8, 218, 488, 374));
        let bars = l.tab_bars();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].window, WindowId(3));
        assert_eq!(bars[0].rect, Rect::new(8, 208, 488, 6));
        assert_eq!(bars[0].tabs, vec![WindowId(2), WindowId(3)]);

        // Вверх — по окнам колонки: вкладка 2, потом окно 1.
        let up = Command::Focus(Direction::Up);
        assert_eq!(l.command(&up, &ctx(Some(3))), Response::Focus(WindowId(2)));
        assert_eq!(ids(&mut l, 2), [1, 2]);
        assert_eq!(l.command(&up, &ctx(Some(2))), Response::Focus(WindowId(1)));

        // Группа внизу — ещё раз Mod+W: вся колонка вкладками.
        l.command(&custom("tabbed", &[]), &ctx(Some(2)));
        assert_eq!(ids(&mut l, 2), [2]);
        assert_eq!(rect(&mut l, 2, 2), Rect::new(8, 18, 488, 574));
        assert_eq!(l.tab_bars()[0].tabs.len(), 3);
        // И ещё раз — снова окно под окном, поровну.
        l.command(&custom("tabbed", &[]), &ctx(Some(2)));
        assert_eq!(heights(&mut l, 2), vec![189, 190, 189]);
        assert!(l.tab_bars().is_empty());
    }

    #[test]
    fn ungroup_and_move_out_of_a_group() {
        let mut l = column3();
        // Mod+W на 1 — вкладкой с соседом снизу: [1 2][3].
        l.command(&custom("tabbed", &[]), &ctx(Some(1)));
        assert_eq!(ids(&mut l, 1), [1, 3]);
        // 1 — из группы в свою ячейку под ней: [2][1][3].
        l.command(&custom("ungroup", &[]), &ctx(Some(1)));
        assert_eq!(l.windows(), [2, 1, 3].map(WindowId));
        // Окно-ячейка меняется местами с соседней.
        l.command(&Command::Move(Direction::Up), &ctx(Some(1)));
        assert_eq!(l.windows(), [1, 2, 3].map(WindowId));
        // В группе — вкладкой левее; с края группы — из неё вверх.
        l.command(&custom("tabbed", &[]), &ctx(Some(3)));
        assert_eq!(l.windows(), [1, 2, 3].map(WindowId));
        l.command(&Command::Move(Direction::Up), &ctx(Some(3)));
        assert_eq!(ids(&mut l, 3), [1, 3]);
        assert_eq!(l.tab_bars()[0].tabs, [3, 2].map(WindowId));
        l.command(&Command::Move(Direction::Up), &ctx(Some(3)));
        assert_eq!(ids(&mut l, 3), [1, 3, 2]);
        // В группе осталось одно окно — полоски нет, окна заполняют колонку
        // без отступа под полоску.
        assert!(l.tab_bars().is_empty());
        assert_eq!(heights(&mut l, 3).iter().sum::<i32>(), 568);
    }

    #[test]
    fn last_window_of_a_group_loses_the_bar() {
        // [1][2 3]; 3 унесли мышью (ядро вынимает его из макета).
        let mut l = column3();
        l.command(&custom("tabbed", &[]), &ctx(Some(3)));
        l.remove(WindowId(3), &ctx(Some(3)));
        assert_eq!(ids(&mut l, 2), [1, 2]);
        assert!(l.tab_bars().is_empty());
        assert_eq!(rect(&mut l, 2, 2).y, 8 + 192 + 8);
        // Вернули на середину 2 — снова группа.
        l.insert_at(
            &WindowInfo::new(WindowId(3)),
            Point::new(250, 400),
            &ctx(Some(2)),
        );
        assert_eq!(ids(&mut l, 3), [1, 3]);
        assert_eq!(l.tab_bars()[0].tabs, [2, 3].map(WindowId));

        // С column-display = "tabbed" группа из одного окна остаётся.
        let settings = Settings::new(toml::from_str("column-display = \"tabbed\"").unwrap());
        let mut l = (PLUGIN.layout().unwrap())(&settings).unwrap();
        l.add(&WindowInfo::new(WindowId(1)), &ctx(None));
        l.add(&WindowInfo::new(WindowId(2)), &ctx(Some(1)));
        l.command(&custom("consume", &[]), &ctx(Some(2)));
        assert_eq!(ids(&mut l, 2), [2]);
        l.remove(WindowId(2), &ctx(Some(2)));
        assert_eq!(ids(&mut l, 1), [1]);
        assert_eq!(l.tab_bars()[0].tabs, [WindowId(1)]);
    }

    #[test]
    fn mouse_moves_a_group_border_and_tab_height_is_its_cell() {
        let mut l = column3();
        l.command(&custom("tabbed", &[]), &ctx(Some(3)));
        let top = Edges {
            top: true,
            ..Edges::default()
        };
        let from = rect(&mut l, 3, 3);
        assert!(l.resize(
            WindowId(3),
            top,
            top.apply(from, Point::new(0, -30)),
            &ctx(Some(3))
        ));
        assert_eq!(rect(&mut l, 3, 1).h, 162);
        assert_eq!(rect(&mut l, 3, 3), Rect::new(8, 188, 488, 404));
    }

    #[test]
    fn dropped_window_joins_a_group_a_column_or_a_new_column() {
        let mut l = layout(2);
        let c = ctx(Some(2));
        // У левого края второй колонки — новая колонка между: подсказка в
        // зазоре.
        let hint = l.drop_hint(Point::new(520, 100), &c).unwrap();
        assert_eq!(hint.rect, Rect::new(496, 8, 8, 584));
        // Середина окна 2 — вкладкой к нему; подсказка — вся его ячейка.
        let hint = l.drop_hint(Point::new(750, 300), &c).unwrap();
        assert_eq!(hint.rect, Rect::new(504, 8, 488, 584));
        l.insert_at(&WindowInfo::new(WindowId(3)), Point::new(750, 300), &c);
        assert_eq!(ids(&mut l, 3), [1, 3]);
        assert_eq!(l.tab_bars()[0].tabs, [2, 3].map(WindowId));
        // Верх ячейки (не полоска) — новая ячейка над ней.
        l.insert_at(&WindowInfo::new(WindowId(4)), Point::new(750, 20), &c);
        assert_eq!(l.windows(), [1, 4, 2, 3].map(WindowId));
        // Низ окна 1 — ячейка под ним.
        l.insert_at(&WindowInfo::new(WindowId(5)), Point::new(250, 590), &c);
        assert_eq!(l.windows(), [1, 5, 4, 2, 3].map(WindowId));
        // На полоску группы — ещё одна вкладка.
        ids(&mut l, 5);
        let bar = l.tab_bars()[0].rect;
        let on_bar = Point::new(bar.x + 200, bar.y + 2);
        l.insert_at(&WindowInfo::new(WindowId(6)), on_bar, &ctx(Some(5)));
        ids(&mut l, 6);
        assert_eq!(l.tab_bars()[0].tabs, [2, 3, 6].map(WindowId));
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
