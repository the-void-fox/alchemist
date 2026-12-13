//! Рабочий стол: его окна и его макеты.

use std::collections::HashMap;

use alchemist_api::{
    Command, Ctx, Layout, Placement, Point, Rect, Response, Size, WindowId, WindowInfo,
};

/// То, что макету нужно знать о мониторе и окнах.
pub struct Env<'a> {
    pub area: Rect,
    pub sizes: &'a dyn Fn(WindowId) -> Size,
}

impl Env<'_> {
    fn ctx(&self, focused: Option<WindowId>) -> Ctx<'_> {
        Ctx::new(self.area, focused, self.sizes)
    }
}

pub struct Workspace {
    /// Имя текущего макета.
    pub layout: String,
    /// Макеты, в которых стол уже побывал: вернёшься в макет — окна в нём
    /// стоят как стояли.
    layouts: HashMap<String, Box<dyn Layout>>,
    /// Окна стола в порядке появления.
    pub windows: Vec<WindowId>,
    pub focused: Option<WindowId>,
}

impl Workspace {
    pub fn new(name: &str, layout: Box<dyn Layout>) -> Self {
        Self {
            layout: name.to_string(),
            layouts: HashMap::from([(name.to_string(), layout)]),
            windows: Vec::new(),
            focused: None,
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

    /// Новое окно; фокус — ему.
    pub fn add(&mut self, info: &WindowInfo, env: &Env) {
        let ctx = env.ctx(self.focused);
        self.windows.push(info.id);
        self.current().add(info, &ctx);
        self.focus(info.id);
    }

    pub fn remove(&mut self, id: WindowId, env: &Env) {
        let ctx = env.ctx(self.focused);
        self.windows.retain(|&w| w != id);
        let next = self.current().remove(id, &ctx);
        if self.focused == Some(id) {
            self.focused = next
                .filter(|n| self.windows.contains(n))
                .or(self.windows.last().copied());
            if let Some(next) = self.focused {
                self.current().focus(next);
            }
        }
    }

    pub fn focus(&mut self, id: WindowId) {
        self.focused = Some(id);
        self.current().focus(id);
    }

    pub fn command(&mut self, command: &Command, env: &Env) -> Response {
        let ctx = env.ctx(self.focused);
        let response = self.current().command(command, &ctx);
        if let Response::Focus(id) = response
            && self.windows.contains(&id)
        {
            self.focus(id);
        }
        response
    }

    pub fn drag(&mut self, id: WindowId, to: Point, env: &Env) -> bool {
        let ctx = env.ctx(self.focused);
        self.current().drag(id, to, &ctx)
    }

    pub fn arrange(&mut self, env: &Env) -> Vec<Placement> {
        let ctx = env.ctx(self.focused);
        self.current().arrange(&ctx)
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

        let windows = self.windows.clone();
        let focused = self.focused;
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
            ws.add(&WindowInfo::new(WindowId(id)), &env());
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
            ws.add(&WindowInfo::new(WindowId(id)), &env());
        }
        ws.remove(WindowId(2), &env());
        assert_eq!(ws.focused, Some(WindowId(1)));
        ws.remove(WindowId(1), &env());
        assert_eq!(ws.focused, None);
    }
}
