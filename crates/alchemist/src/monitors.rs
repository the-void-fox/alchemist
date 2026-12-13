//! Мониторы и столы. Столы общие и нумерованные (Mod+1…9), каждый монитор
//! показывает один из них. Стол, уже открытый на другом мониторе, не
//! переезжает: Mod+N просто переводит туда фокус. Как в i3 и sway.

use alchemist_api::{Direction, Rect, WindowId, neighbor};

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Имя разъёма (DP-3, HDMI-A-1) или «winit».
    pub name: String,
    /// Место монитора среди остальных, в логических пикселях.
    pub area: Rect,
    /// Стол, который он показывает.
    pub workspace: usize,
}

#[derive(Debug, Default)]
pub struct Monitors {
    list: Vec<Monitor>,
    focused: usize,
}

impl Monitors {
    /// Новый монитор показывает первый стол, которого не видно на других.
    /// `None` — свободных столов нет, монитор останется пустым.
    pub fn add(&mut self, name: &str, area: Rect, workspaces: usize) -> Option<usize> {
        self.remove(name);
        let workspace = (0..workspaces).find(|&ws| self.of_workspace(ws).is_none())?;
        self.list.push(Monitor {
            name: name.to_string(),
            area,
            workspace,
        });
        Some(workspace)
    }

    /// Монитор отключили. Возвращает стол, который он показывал: тот
    /// теперь не виден, пока его не откроют на другом мониторе.
    pub fn remove(&mut self, name: &str) -> Option<usize> {
        let index = self.list.iter().position(|m| m.name == name)?;
        let monitor = self.list.remove(index);
        if self.focused > index || self.focused >= self.list.len() {
            self.focused = self.focused.saturating_sub(1);
        }
        Some(monitor.workspace)
    }

    pub fn set_area(&mut self, name: &str, area: Rect) {
        if let Some(monitor) = self.list.iter_mut().find(|m| m.name == name) {
            monitor.area = area;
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

    /// Монитор в фокусе: на нём открываются новые окна и столы.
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

    /// Монитор, который показывает стол `ws`.
    pub fn of_workspace(&self, ws: usize) -> Option<usize> {
        self.list.iter().position(|m| m.workspace == ws)
    }

    /// Монитор под точкой.
    pub fn at(&self, x: f64, y: f64) -> Option<usize> {
        self.list.iter().position(|m| {
            let a = m.area;
            x >= a.x as f64 && y >= a.y as f64 && x < (a.x + a.w) as f64 && y < (a.y + a.h) as f64
        })
    }

    /// Открыть стол `ws`. Виден на каком-то мониторе — фокус туда; нет —
    /// показать на мониторе в фокусе. Возвращает стол, который при этом
    /// перестал быть виден.
    pub fn show(&mut self, ws: usize) -> Option<usize> {
        if let Some(index) = self.of_workspace(ws) {
            self.focused = index;
            return None;
        }
        let monitor = self.list.get_mut(self.focused)?;
        Some(std::mem::replace(&mut monitor.workspace, ws))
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
    use super::*;

    /// Широкий монитор в начале координат, второй слева.
    fn two() -> Monitors {
        let mut m = Monitors::default();
        assert_eq!(m.add("DP-1", Rect::new(0, 0, 2560, 1440), 9), Some(0));
        assert_eq!(
            m.add("HDMI-A-1", Rect::new(-1920, 0, 1920, 1080), 9),
            Some(1)
        );
        m
    }

    #[test]
    fn each_monitor_shows_its_own_workspace() {
        let m = two();
        assert_eq!(m.focused().unwrap().name, "DP-1");
        assert_eq!(m.of_workspace(1), Some(1));
        assert_eq!(m.at(-10.0, 500.0), Some(1));
        assert_eq!(m.at(10.0, 500.0), Some(0));
        assert_eq!(m.at(-10.0, 1200.0), None);
    }

    #[test]
    fn show_focuses_visible_workspace_or_replaces_focused() {
        let mut m = two();
        // Стол 2 уже на HDMI: фокус туда, ничего не прячется.
        assert_eq!(m.show(1), None);
        assert_eq!(m.focused().unwrap().name, "HDMI-A-1");
        // Стол 5 нигде не виден: он заменяет стол 2 на HDMI.
        assert_eq!(m.show(4), Some(1));
        assert_eq!(m.of_workspace(4), Some(1));
        assert_eq!(m.of_workspace(1), None);
    }

    #[test]
    fn neighbors_and_unplugging() {
        let mut m = two();
        assert_eq!(m.neighbor(Direction::Left), Some(1));
        assert_eq!(m.neighbor(Direction::Right), None);
        m.focus(1);
        assert_eq!(m.remove("HDMI-A-1"), Some(1));
        assert_eq!(m.focused().unwrap().name, "DP-1");
        // Вернули — снова первый свободный стол.
        assert_eq!(
            m.add("HDMI-A-1", Rect::new(-1920, 0, 1920, 1080), 9),
            Some(1)
        );
        let mut full = Monitors::default();
        assert_eq!(full.add("A", Rect::new(0, 0, 10, 10), 1), Some(0));
        assert_eq!(full.add("B", Rect::new(10, 0, 10, 10), 1), None);
    }
}
