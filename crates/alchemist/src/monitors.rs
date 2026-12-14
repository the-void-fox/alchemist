//! Мониторы и их столы. У каждого монитора свои столы 1–9, как в hyprstack:
//! Mod+N открывает стол N того монитора, что в фокусе (под курсором). Сами
//! окна между мониторами не переезжают — только когда их переносят.

use alchemist_api::{Direction, Overlay, Rect, WindowId, neighbor};

use crate::binds::Target;

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Имя разъёма (DP-3, HDMI-A-1) или «winit».
    pub name: String,
    /// Место монитора среди остальных, в логических пикселях.
    pub area: Rect,
    /// Место для окон: `area` без краёв, занятых панелями.
    pub work: Rect,
    /// Его столы по номерам: индексы в общем списке столов ядра.
    pub workspaces: Vec<usize>,
    /// Номер открытого стола, с нуля.
    pub current: usize,
    /// Номер стола, открытого до него.
    pub previous: Option<usize>,
    /// Стол поверх открытого (спецстол): его просит дополнение.
    pub overlay: Option<Overlay>,
}

impl Monitor {
    /// Стол, который он показывает.
    pub fn workspace(&self) -> usize {
        self.workspaces[self.current]
    }

    /// Стол поверх открытого, индекс в общем списке столов ядра.
    pub fn over(&self) -> Option<usize> {
        self.overlay.map(|o| o.workspace.0)
    }

    /// Верхний стол: стол поверх, если показан, иначе открытый. С ним
    /// работают фокус и мышь.
    pub fn top(&self) -> usize {
        self.over().unwrap_or_else(|| self.workspace())
    }

    /// Номер его стола `ws`, с нуля.
    pub fn number_of(&self, ws: usize) -> Option<usize> {
        self.workspaces.iter().position(|&w| w == ws)
    }

    /// Номер стола `target`, с нуля; `None` — такого нет или это открытый.
    /// `wrap` — за последним идёт первый; `occupied(ws)` — есть ли на столе
    /// окна (для `next-occupied` и `prev-occupied`).
    pub fn resolve(
        &self,
        target: Target,
        wrap: bool,
        occupied: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let count = self.workspaces.len();
        match target {
            Target::Number(n) => (n < count && n != self.current).then_some(n),
            Target::Back => self.previous.filter(|&n| n < count && n != self.current),
            Target::Step {
                step,
                occupied: skip_empty,
            } => {
                let mut n = self.current;
                for _ in 1..count {
                    n = match n.checked_add_signed(step) {
                        Some(next) if next < count => next,
                        _ if wrap && step > 0 => 0,
                        _ if wrap => count - 1,
                        _ => return None,
                    };
                    if !skip_empty || occupied(self.workspaces[n]) {
                        return Some(n);
                    }
                }
                None
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Monitors {
    list: Vec<Monitor>,
    focused: usize,
}

impl Monitors {
    /// Новый монитор со своими столами; показывает первый.
    pub fn add(&mut self, name: &str, area: Rect, workspaces: Vec<usize>) {
        assert!(
            !workspaces.is_empty(),
            "у монитора должен быть хоть один стол"
        );
        self.remove(name);
        self.list.push(Monitor {
            name: name.to_string(),
            area,
            work: area,
            workspaces,
            current: 0,
            previous: None,
            overlay: None,
        });
    }

    /// Монитор отключили. Возвращает его: окна с его столов надо куда-то
    /// деть.
    pub fn remove(&mut self, name: &str) -> Option<Monitor> {
        let index = self.list.iter().position(|m| m.name == name)?;
        let monitor = self.list.remove(index);
        if self.focused > index || self.focused >= self.list.len() {
            self.focused = self.focused.saturating_sub(1);
        }
        Some(monitor)
    }

    /// Монитор сменил режим или место. Края под панели пересчитает тот,
    /// кто их знает (`set_work`).
    pub fn set_area(&mut self, name: &str, area: Rect) {
        if let Some(monitor) = self.list.iter_mut().find(|m| m.name == name) {
            monitor.area = area;
            monitor.work = area;
        }
    }

    /// Вернувшийся монитор снова показывает стол, открытый до отключения.
    pub fn reopen(&mut self, name: &str, current: usize) {
        if let Some(monitor) = self.list.iter_mut().find(|m| m.name == name)
            && current < monitor.workspaces.len()
        {
            monitor.current = current;
        }
    }

    pub fn set_work(&mut self, name: &str, work: Rect) {
        if let Some(monitor) = self.list.iter_mut().find(|m| m.name == name) {
            monitor.work = work;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Monitor> {
        self.list.iter()
    }

    pub fn get(&self, index: usize) -> Option<&Monitor> {
        self.list.get(index)
    }

    pub fn by_name(&self, name: &str) -> Option<&Monitor> {
        self.list.iter().find(|m| m.name == name)
    }

    /// Монитор в фокусе: на нём открываются новые окна и действуют Mod+N.
    pub fn focused(&self) -> Option<&Monitor> {
        self.list.get(self.focused)
    }

    pub fn focused_index(&self) -> Option<usize> {
        (self.focused < self.list.len()).then_some(self.focused)
    }

    pub fn focus(&mut self, index: usize) {
        if index < self.list.len() {
            self.focused = index;
        }
    }

    /// Монитор, который показывает стол `ws` — открытым или поверх.
    pub fn of_workspace(&self, ws: usize) -> Option<usize> {
        self.list
            .iter()
            .position(|m| m.workspace() == ws || m.over() == Some(ws))
    }

    /// Монитор, чей это стол, — виден стол сейчас или нет. Стол поверх
    /// ничей, пока его не показали.
    pub fn owner(&self, ws: usize) -> Option<usize> {
        self.list
            .iter()
            .position(|m| m.workspaces.contains(&ws) || m.over() == Some(ws))
    }

    /// Показать на мониторе `index` стол поверх открытого (или убрать:
    /// `None`). Возвращает тот, что был там до этого.
    pub fn set_overlay(&mut self, index: usize, overlay: Option<Overlay>) -> Option<Overlay> {
        let monitor = self.list.get_mut(index)?;
        std::mem::replace(&mut monitor.overlay, overlay)
    }

    /// Монитор под точкой.
    pub fn at(&self, x: f64, y: f64) -> Option<usize> {
        self.list.iter().position(|m| {
            let a = m.area;
            x >= a.x as f64 && y >= a.y as f64 && x < (a.x + a.w) as f64 && y < (a.y + a.h) as f64
        })
    }

    /// Открыть на мониторе в фокусе его стол номер `number` (с нуля).
    /// Возвращает стол, который был, и стол, который стал; `None` — ничего
    /// не сменилось.
    pub fn show(&mut self, number: usize) -> Option<(usize, usize)> {
        let monitor = self.list.get_mut(self.focused)?;
        if number >= monitor.workspaces.len() || number == monitor.current {
            return None;
        }
        let from = monitor.workspace();
        monitor.previous = Some(monitor.current);
        monitor.current = number;
        Some((from, monitor.workspace()))
    }

    /// Ближайший монитор в сторону `dir` от монитора в фокусе.
    pub fn neighbor(&self, dir: Direction) -> Option<usize> {
        let rects: Vec<(WindowId, Rect)> = self
            .list
            .iter()
            .enumerate()
            .map(|(i, m)| (WindowId(i as u64), m.area))
            .collect();
        neighbor(&rects, WindowId(self.focused as u64), dir).map(|id| id.0 as usize)
    }
}

#[cfg(test)]
mod tests {
    use alchemist_api::WorkspaceId;

    use super::*;

    /// Широкий монитор в начале координат со столами 0–8, второй слева со
    /// столами 9–17.
    fn two() -> Monitors {
        let mut m = Monitors::default();
        m.add("DP-1", Rect::new(0, 0, 2560, 1440), (0..9).collect());
        m.add(
            "HDMI-A-1",
            Rect::new(-1920, 0, 1920, 1080),
            (9..18).collect(),
        );
        m
    }

    #[test]
    fn each_monitor_shows_its_own_workspace() {
        let m = two();
        assert_eq!(m.focused().unwrap().name, "DP-1");
        assert_eq!(m.of_workspace(0), Some(0));
        assert_eq!(m.of_workspace(9), Some(1));
        assert_eq!(m.of_workspace(10), None);
        assert_eq!(m.owner(10), Some(1));
        assert_eq!(m.at(-10.0, 500.0), Some(1));
        assert_eq!(m.at(10.0, 500.0), Some(0));
        assert_eq!(m.at(-10.0, 1200.0), None);
    }

    #[test]
    fn show_switches_only_the_focused_monitor() {
        let mut m = two();
        // Стол 2 монитора в фокусе; второй монитор не трогается.
        assert_eq!(m.show(1), Some((0, 1)));
        assert_eq!(m.of_workspace(1), Some(0));
        assert_eq!(m.of_workspace(9), Some(1));
        // Тот же стол ещё раз — ничего.
        assert_eq!(m.show(1), None);
        m.focus(1);
        assert_eq!(m.show(1), Some((9, 10)));
        assert_eq!(m.get(0).unwrap().workspace(), 1);
        assert_eq!(m.get(1).unwrap().number_of(10), Some(1));
        assert_eq!(m.show(42), None);
    }

    #[test]
    fn overlay_lies_on_top() {
        let mut m = two();
        let over = |ws| Overlay {
            workspace: WorkspaceId(ws),
            margin: 0,
            dim: 0.0,
        };
        assert_eq!(m.set_overlay(1, Some(over(20))), None);
        let monitor = m.get(1).unwrap();
        assert_eq!(monitor.top(), 20);
        assert_eq!(monitor.workspace(), 9);
        assert_eq!(m.of_workspace(20), Some(1));
        assert_eq!(m.owner(20), Some(1));
        assert_eq!(m.owner(21), None);
        assert_eq!(m.set_overlay(1, None), Some(over(20)));
        assert_eq!(m.of_workspace(20), None);
        assert_eq!(m.get(1).unwrap().top(), 9);
    }

    #[test]
    fn relative_workspaces() {
        let mut m = two();
        let focused = |m: &Monitors| m.focused().unwrap().clone();
        let step = |step, occupied| Target::Step { step, occupied };
        let none = |_| false;
        assert_eq!(focused(&m).resolve(step(1, false), false, none), Some(1));
        // Перед первым — ничего, или последний, если по кругу.
        assert_eq!(focused(&m).resolve(step(-1, false), false, none), None);
        assert_eq!(focused(&m).resolve(step(-1, false), true, none), Some(8));
        // Пустые пропускаются: окна только на столах 1 и 5.
        let busy = |ws| ws == 0 || ws == 4;
        assert_eq!(focused(&m).resolve(step(1, true), false, busy), Some(4));
        assert_eq!(focused(&m).resolve(step(-1, true), false, busy), None);
        assert_eq!(focused(&m).resolve(step(-1, true), true, busy), Some(4));
        // Открытый стол — не цель; прошлого пока нет.
        assert_eq!(focused(&m).resolve(Target::Number(0), false, none), None);
        assert_eq!(focused(&m).resolve(Target::Back, false, none), None);
        m.show(4);
        m.show(2);
        assert_eq!(focused(&m).resolve(Target::Back, false, none), Some(4));
    }

    #[test]
    fn neighbors_and_unplugging() {
        let mut m = two();
        assert_eq!(m.neighbor(Direction::Left), Some(1));
        assert_eq!(m.neighbor(Direction::Right), None);
        m.focus(1);
        let gone = m.remove("HDMI-A-1").unwrap();
        assert_eq!(gone.workspaces, (9..18).collect::<Vec<_>>());
        assert_eq!(m.focused().unwrap().name, "DP-1");
        assert_eq!(m.owner(9), None);
    }
}
