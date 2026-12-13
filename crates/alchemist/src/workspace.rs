//! Рабочий стол: его окна и его макеты.
//!
//! Макет раскладывает окна стола, кроме двух случаев, которые ядро ведёт само,
//! одинаково для любого макета: плавающие окна (поверх макета, макет о них
//! не знает) и окно, закрывшее собой стол (полноэкранное или развёрнутое):
//! пока оно есть, окна макета спрятаны.

use std::collections::HashMap;

use alchemist_api::{
    Command, Ctx, Direction, Layout, Placement, Point, Rect, Response, Size, WindowId, WindowInfo,
    neighbor,
};

/// То, что макету нужно знать о мониторе и окнах.
pub struct Env<'a> {
    /// Свободная часть монитора; от её угла считаются места окон.
    pub area: Rect,
    /// Весь монитор, в тех же координатах (панели — за краем `area`).
    pub full: Rect,
    pub sizes: &'a dyn Fn(WindowId) -> Size,
}

impl Env<'_> {
    fn ctx(&self, focused: Option<WindowId>) -> Ctx<'_> {
        Ctx::new(self.area, focused, self.sizes)
    }
}

/// Окно закрывает собой стол.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    /// Весь монитор, поверх панелей.
    Fullscreen,
    /// Всё место, кроме панелей.
    Maximized,
}

/// Как окно стоит на столе. Переезжает на другой стол таким же.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    pub floating: bool,
    pub cover: Option<Cover>,
}

/// Шаг, на который команда move двигает плавающее окно: доля монитора.
const NUDGE: i32 = 20;

pub struct Workspace {
    /// Имя текущего макета.
    pub layout: String,
    /// Макеты, в которых стол уже побывал: вернёшься в макет — окна в нём
    /// стоят как стояли.
    layouts: HashMap<String, Box<dyn Layout>>,
    /// Окна стола в порядке появления.
    pub windows: Vec<WindowId>,
    pub focused: Option<WindowId>,
    /// Последнее окно макета в фокусе: с ним работают команды макета, пока
    /// фокус на плавающем, и к нему возвращается фокус.
    tiled_focus: Option<WindowId>,
    /// Плавающие окна, снизу вверх. Место — от угла свободной части
    /// монитора; `None` — посередине, пока окно не сдвинули.
    floating: Vec<(WindowId, Option<Point>)>,
    /// Окно, закрывшее собой стол.
    pub cover: Option<(WindowId, Cover)>,
}

impl Workspace {
    pub fn new(name: &str, layout: Box<dyn Layout>) -> Self {
        Self {
            layout: name.to_string(),
            layouts: HashMap::from([(name.to_string(), layout)]),
            windows: Vec::new(),
            focused: None,
            tiled_focus: None,
            floating: Vec::new(),
            cover: None,
        }
    }

    fn current(&mut self) -> &mut dyn Layout {
        self.layouts
            .get_mut(&self.layout)
            .expect("текущий макет всегда создан")
            .as_mut()
    }

    pub fn has_layout(&self, name: &str) -> bool {
        self.layouts.contains_key(name)
    }

    pub fn is_floating(&self, id: WindowId) -> bool {
        self.floating.iter().any(|(f, _)| *f == id)
    }

    pub fn kind(&self, id: WindowId) -> Kind {
        Kind {
            floating: self.is_floating(id),
            cover: self.cover.filter(|(c, _)| *c == id).map(|(_, c)| c),
        }
    }

    /// Новое окно; фокус — ему. Окно в макете открывает стол, закрытый
    /// другим окном: иначе его не было бы видно.
    pub fn add(&mut self, info: &WindowInfo, env: &Env, kind: Kind) {
        self.windows.push(info.id);
        if kind.floating {
            self.floating.push((info.id, None));
        } else {
            let ctx = env.ctx(self.tiled_focus);
            self.current().add(info, &ctx);
        }
        self.focus(info.id);
        if let Some(cover) = kind.cover {
            self.cover = Some((info.id, cover));
        }
    }

    /// Окно закрылось или уходит. Возвращает, как оно стояло.
    pub fn remove(&mut self, id: WindowId, env: &Env) -> Kind {
        let kind = self.kind(id);
        self.windows.retain(|&w| w != id);
        if kind.cover.is_some() {
            self.cover = None;
        }
        if kind.floating {
            self.floating.retain(|(f, _)| *f != id);
        } else {
            let ctx = env.ctx(self.tiled_focus);
            let next = self.current().remove(id, &ctx);
            if self.tiled_focus == Some(id) {
                self.tiled_focus = next
                    .filter(|n| self.windows.contains(n) && !self.is_floating(*n))
                    .or_else(|| self.tiled().last().copied());
                if let Some(next) = self.tiled_focus {
                    self.current().focus(next);
                }
            }
        }
        if self.focused == Some(id) {
            // Ушло плавающее — фокус следующему плавающему, иначе — окну макета.
            let top = self.floating.last().map(|(f, _)| *f);
            self.focused = if kind.floating {
                top.or(self.tiled_focus)
            } else {
                self.tiled_focus.or(top)
            };
            if let Some(next) = self.focused {
                self.focus(next);
            }
        }
        kind
    }

    fn tiled(&self) -> Vec<WindowId> {
        self.windows
            .iter()
            .copied()
            .filter(|&id| !self.is_floating(id))
            .collect()
    }

    /// Фокус окну: плавающее всплывает наверх, окно макета открывает стол,
    /// закрытый другим окном.
    pub fn focus(&mut self, id: WindowId) {
        self.focused = Some(id);
        if let Some(i) = self.floating.iter().position(|(f, _)| *f == id) {
            let window = self.floating.remove(i);
            self.floating.push(window);
            return;
        }
        self.tiled_focus = Some(id);
        self.current().focus(id);
        if self.cover.is_some_and(|(c, _)| c != id) {
            self.cover = None;
        }
    }

    /// Фокус от наведения курсора: окна не всплывают и не двигаются.
    pub fn hover(&mut self, id: WindowId) {
        self.focused = Some(id);
        if !self.is_floating(id) {
            self.tiled_focus = Some(id);
        }
    }

    /// Закрыть стол окном `id` или открыть обратно (`None`).
    pub fn set_cover(&mut self, id: WindowId, cover: Option<Cover>) {
        match cover {
            Some(cover) => self.cover = Some((id, cover)),
            None if self.cover.is_some_and(|(c, _)| c == id) => self.cover = None,
            None => {}
        }
    }

    /// Окно из макета — плавать, плавающее — обратно в макет.
    pub fn toggle_floating(&mut self, info: &WindowInfo, env: &Env) {
        let id = info.id;
        if self.is_floating(id) {
            self.floating.retain(|(f, _)| *f != id);
            let ctx = env.ctx(self.tiled_focus);
            self.current().add(info, &ctx);
        } else if self.windows.contains(&id) {
            let ctx = env.ctx(self.tiled_focus);
            self.current().remove(id, &ctx);
            if self.tiled_focus == Some(id) {
                self.tiled_focus = self.tiled().last().copied();
            }
            self.floating.push((id, None));
        }
        self.focus(id);
    }

    pub fn command(&mut self, command: &Command, env: &Env) -> Response {
        if let Some(id) = self.focused
            && self.is_floating(id)
        {
            return self.floating_command(id, command, env);
        }
        let ctx = env.ctx(self.focused);
        let mut response = self.current().command(command, &ctx);
        // Макет дальше идти не может — может, там плавающее окно.
        if let (Response::Ignored, Command::Focus(dir), Some(id)) =
            (response, command, self.focused)
            && let Some(next) = self.nearest(id, *dir, env, true)
        {
            response = Response::Focus(next);
        }
        if let Response::Focus(id) = response
            && self.windows.contains(&id)
        {
            self.focus(id);
        }
        response
    }

    /// Команды плавающему окну ведёт ядро: фокус — к ближайшему окну на
    /// экране, move — сдвиг, center — в середину.
    fn floating_command(&mut self, id: WindowId, command: &Command, env: &Env) -> Response {
        match command {
            Command::Focus(dir) => match self.nearest(id, *dir, env, false) {
                Some(next) => {
                    self.focus(next);
                    Response::Focus(next)
                }
                None => Response::Ignored,
            },
            Command::Move(dir) => {
                let size = (env.sizes)(id);
                let step = dir.delta();
                let from = self.floating_loc(id, env, size);
                let to = Point::new(
                    from.x + step.x * env.area.w / NUDGE,
                    from.y + step.y * env.area.h / NUDGE,
                );
                self.set_floating_loc(id, Some(to));
                Response::Done
            }
            Command::Custom { name, .. } if name == "center" => {
                self.set_floating_loc(id, None);
                Response::Done
            }
            _ => Response::Ignored,
        }
    }

    /// Ближайшее видимое окно в сторону `dir`. `only_floating` — макет уже
    /// искал среди своих.
    fn nearest(
        &mut self,
        from: WindowId,
        dir: Direction,
        env: &Env,
        only_floating: bool,
    ) -> Option<WindowId> {
        let rects: Vec<(WindowId, Rect)> = self
            .arrange(env)
            .into_iter()
            .filter(|p| p.id == from || !only_floating || self.is_floating(p.id))
            .map(|p| {
                let size = p.size.unwrap_or_else(|| (env.sizes)(p.id));
                (p.id, Rect::new(p.loc.x, p.loc.y, size.w, size.h))
            })
            .collect();
        neighbor(&rects, from, dir)
    }

    fn floating_loc(&self, id: WindowId, env: &Env, size: Size) -> Point {
        self.floating
            .iter()
            .find(|(f, _)| *f == id)
            .and_then(|(_, loc)| *loc)
            .unwrap_or_else(|| centered(env.area, size))
    }

    fn set_floating_loc(&mut self, id: WindowId, loc: Option<Point>) {
        if let Some((_, at)) = self.floating.iter_mut().find(|(f, _)| *f == id) {
            *at = loc;
        }
    }

    pub fn drag(&mut self, id: WindowId, to: Point, env: &Env) -> bool {
        if self.is_floating(id) {
            self.set_floating_loc(id, Some(to));
            return true;
        }
        let ctx = env.ctx(self.focused);
        self.current().drag(id, to, &ctx)
    }

    /// Где стоят окна, снизу вверх: макет, над ним плавающие, а окно,
    /// закрывшее стол, — вместо макета (или над всеми, если само плавало).
    pub fn arrange(&mut self, env: &Env) -> Vec<Placement> {
        let cover = self.cover.map(|(id, cover)| {
            let rect = match cover {
                Cover::Fullscreen => env.full,
                Cover::Maximized => env.area,
            };
            (id, Placement::tiled(id, rect))
        });
        let mut placements = match cover {
            Some((id, placement)) if !self.is_floating(id) => vec![placement],
            Some(_) => Vec::new(),
            None => {
                let ctx = env.ctx(self.tiled_focus);
                self.current().arrange(&ctx)
            }
        };
        for &(id, loc) in &self.floating {
            if cover.is_some_and(|(c, _)| c == id) {
                continue;
            }
            let size = (env.sizes)(id);
            let loc = loc.unwrap_or_else(|| centered(env.area, size));
            placements.push(Placement::floating(id, loc));
        }
        if let Some((id, placement)) = cover
            && self.is_floating(id)
        {
            placements.push(placement);
        }
        placements
    }

    /// Переключить стол на макет `name`. `fresh` — его новый экземпляр,
    /// если на этом столе такого макета ещё не было.
    pub fn switch(
        &mut self,
        name: &str,
        fresh: Option<Box<dyn Layout>>,
        info: &dyn Fn(WindowId) -> WindowInfo,
        env: &Env,
    ) {
        if name == self.layout {
            return;
        }
        // Порядок окон в старом макете — его получит новый.
        let order = self.current().windows();
        if let Some(fresh) = fresh {
            self.layouts.entry(name.to_string()).or_insert(fresh);
        }
        self.layout = name.to_string();

        // Плавающих макет не знает.
        let windows = self.tiled();
        let focused = self.tiled_focus;
        let layout = self.current();
        let known = layout.windows();
        // Пока стол был в другом макете, окна открывались и закрывались.
        for &id in &known {
            if !windows.contains(&id) {
                layout.remove(id, &env.ctx(focused));
            }
        }
        // Новые окна — по одному, каждое рядом с предыдущим: так сохраняется
        // порядок, а не всё лепится к окну в фокусе.
        let mut previous = None;
        for id in order
            .into_iter()
            .filter(|id| !known.contains(id) && windows.contains(id))
        {
            layout.add(&info(id), &env.ctx(previous));
            previous = Some(id);
        }
        if let Some(id) = focused {
            layout.focus(id);
        }
    }
}

/// Окно размера `size` посередине `area`.
fn centered(area: Rect, size: Size) -> Point {
    Point::new(
        area.x + (area.w - size.w) / 2,
        area.y + (area.h - size.h) / 2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::Settings;

    fn size(_: WindowId) -> Size {
        Size::new(100, 100)
    }

    fn env() -> Env<'static> {
        Env {
            area: Rect::new(0, 0, 1000, 600),
            full: Rect::new(0, -30, 1000, 630),
            sizes: &size,
        }
    }

    fn layout(plugin: &alchemist_api::Plugin) -> Box<dyn Layout> {
        (plugin.layout().unwrap())(&Settings::default()).unwrap()
    }

    #[test]
    fn switching_keeps_order_focus_and_old_arrangement() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        for id in 1..=3 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.focus(WindowId(1));
        let tiled = ws.arrange(&env());

        let info = |id| WindowInfo::new(id);
        ws.switch(
            "scrolling",
            Some(layout(&alchemist_scrolling::PLUGIN)),
            &info,
            &env(),
        );
        assert_eq!(
            ws.current().windows(),
            vec![WindowId(1), WindowId(2), WindowId(3)]
        );
        assert_eq!(ws.focused, Some(WindowId(1)));

        // Окно закрылось, пока стол был в другом макете.
        ws.remove(WindowId(3), &env());
        ws.switch("tiling", None, &info, &env());
        assert_eq!(ws.current().windows(), vec![WindowId(1), WindowId(2)]);
        assert_eq!(ws.arrange(&env())[0], tiled[0]);
    }

    #[test]
    fn closing_focused_window_moves_focus() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        for id in 1..=2 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.remove(WindowId(2), &env());
        assert_eq!(ws.focused, Some(WindowId(1)));
        ws.remove(WindowId(1), &env());
        assert_eq!(ws.focused, None);
    }

    fn ids(placements: &[Placement]) -> Vec<u64> {
        placements.iter().map(|p| p.id.0).collect()
    }

    #[test]
    fn floating_windows_sit_above_the_layout_and_outside_it() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        ws.add(&WindowInfo::new(WindowId(1)), &env(), Kind::default());
        let dialog = Kind {
            floating: true,
            cover: None,
        };
        ws.add(&WindowInfo::new(WindowId(2)), &env(), dialog);
        ws.add(&WindowInfo::new(WindowId(3)), &env(), Kind::default());
        let placements = ws.arrange(&env());
        assert_eq!(ids(&placements), vec![1, 3, 2]);
        // Плавающее — посередине, размер выбирает само.
        let floating = placements[2];
        assert_eq!(floating.loc, Point::new(450, 250));
        assert_eq!(floating.size, None);
        assert!(!ws.current().windows().contains(&WindowId(2)));

        // Ушло плавающее в фокусе — фокус окну макета.
        ws.focus(WindowId(2));
        assert_eq!(ws.remove(WindowId(2), &env()), dialog);
        assert_eq!(ws.focused, Some(WindowId(3)));

        // Туда и обратно.
        ws.toggle_floating(&WindowInfo::new(WindowId(3)), &env());
        assert!(ws.is_floating(WindowId(3)));
        assert_eq!(ws.current().windows(), vec![WindowId(1)]);
        ws.toggle_floating(&WindowInfo::new(WindowId(3)), &env());
        assert!(!ws.is_floating(WindowId(3)));
        assert_eq!(ws.current().windows().len(), 2);
    }

    #[test]
    fn floating_commands_and_drag() {
        let mut ws = Workspace::new("scrolling", layout(&alchemist_scrolling::PLUGIN));
        let floating = Kind {
            floating: true,
            cover: None,
        };
        ws.add(&WindowInfo::new(WindowId(1)), &env(), floating);
        let moved = ws.command(&Command::Move(Direction::Right), &env());
        assert_eq!(moved, Response::Done);
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(500, 250));
        assert!(ws.drag(WindowId(1), Point::new(10, 20), &env()));
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(10, 20));
        let center = Command::Custom {
            name: "center".into(),
            args: vec![],
        };
        ws.command(&center, &env());
        assert_eq!(ws.arrange(&env())[0].loc, Point::new(450, 250));
    }

    #[test]
    fn cover_hides_the_layout_until_another_window_takes_focus() {
        let mut ws = Workspace::new("tiling", layout(&alchemist_tiling::PLUGIN));
        for id in 1..=2 {
            ws.add(&WindowInfo::new(WindowId(id)), &env(), Kind::default());
        }
        ws.set_cover(WindowId(1), Some(Cover::Fullscreen));
        let placements = ws.arrange(&env());
        assert_eq!(placements, vec![Placement::tiled(WindowId(1), env().full)]);

        ws.set_cover(WindowId(1), Some(Cover::Maximized));
        assert_eq!(ws.arrange(&env())[0].size, Some(Size::new(1000, 600)));

        // Плавающий диалог — поверх, стол остаётся закрытым.
        let dialog = Kind {
            floating: true,
            cover: None,
        };
        ws.add(&WindowInfo::new(WindowId(3)), &env(), dialog);
        assert_eq!(ids(&ws.arrange(&env())), vec![1, 3]);

        // Фокус другому окну макета — стол открыт.
        ws.focus(WindowId(2));
        assert_eq!(ws.cover, None);
        assert_eq!(ids(&ws.arrange(&env())), vec![1, 2, 3]);

        // Переезжает таким же.
        ws.set_cover(WindowId(2), Some(Cover::Fullscreen));
        let kind = ws.remove(WindowId(2), &env());
        assert_eq!(kind.cover, Some(Cover::Fullscreen));
        assert_eq!(ws.cover, None);
    }
}
