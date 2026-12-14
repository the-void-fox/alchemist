//! Дополнения в ядре: на какие события их звать и что они могут попросить
//! (`alchemist_api::Core`). Здесь же механизм стола поверх стола — им
//! пользуются спецстолы.
//!
//! Пока дополнение работает, список дополнений вынут из ядра: о просьбах
//! дополнений другие не узнают, и ядро не позовёт дополнение изнутри него
//! самого.

use std::collections::HashSet;

use alchemist_api::{
    Core, Extension, Key, Opened, Overlay, Point, Settings, WindowId, WindowInfo, WorkspaceId,
};
use tracing::{debug, info, warn};

use crate::{binds::Action, state::Alchemist, workspace::Workspace};

impl Alchemist {
    /// Позвать дополнения по очереди, пока какое-нибудь не ответит `Some`.
    fn ask<R>(
        &mut self,
        mut f: impl FnMut(&mut dyn Extension, &mut Alchemist) -> Option<R>,
    ) -> Option<R> {
        let mut list = std::mem::take(&mut self.extensions);
        let mut answer = None;
        for loaded in &mut list {
            answer = f(loaded.extension.as_mut(), self);
            if answer.is_some() {
                break;
            }
        }
        // Пока дополнения работали, новых не появилось: список — на место.
        self.extensions = list;
        answer
    }

    /// Известить все дополнения.
    fn tell(&mut self, mut f: impl FnMut(&mut dyn Extension, &mut Alchemist)) {
        self.ask::<()>(|e, core| {
            f(e, core);
            None
        });
    }

    pub fn plugin_action(&mut self, plugin: &str, name: &str, args: &str) {
        let mut list = std::mem::take(&mut self.extensions);
        if let Some(loaded) = list.iter_mut().find(|l| l.plugin == plugin) {
            loaded.extension.action(name, args, self);
        }
        self.extensions = list;
    }

    pub fn ext_window_opened(&mut self, window: &WindowInfo, rules: &toml::Table) -> Opened {
        let rules = Settings::new(rules.clone());
        let mut opened = Opened::default();
        self.tell(|e, core| {
            let answer = e.window_opened(window, &rules, core);
            opened.workspace = answer.workspace.or(opened.workspace);
            opened.floating = answer.floating.or(opened.floating);
        });
        opened
    }

    pub fn ext_window_left(&mut self, id: WindowId, from: usize, gone: bool) {
        self.tell(|e, core| e.window_left(id, WorkspaceId(from), gone, core));
    }

    pub fn ext_window_floating(&mut self, id: WindowId, floating: bool) {
        self.tell(|e, core| e.window_floating(id, floating, core));
    }

    /// Монитор сменил стол. Окна, которые дополнения перенесли тем временем,
    /// — чтобы они не ехали со столом.
    pub fn ext_workspace_switching(
        &mut self,
        monitor: &str,
        from: usize,
        to: usize,
    ) -> HashSet<WindowId> {
        self.still = Some(HashSet::new());
        self.tell(|e, core| {
            e.workspace_switching(monitor, WorkspaceId(from), WorkspaceId(to), core)
        });
        self.still.take().unwrap_or_default()
    }

    /// Клавиша без сочетания: заберёт ли её дополнение. Зовётся изнутри
    /// клавиатуры Smithay — здесь только спросить, а сделать — потом, в
    /// `Action::KeyTaken`.
    pub fn ext_key(&mut self, name: &str, modifiers: bool) -> Option<Action> {
        let key = Key { name, modifiers };
        let mut list = std::mem::take(&mut self.extensions);
        let taken = list
            .iter_mut()
            .find_map(|l| l.extension.key(&key, &*self).then_some(l.plugin));
        self.extensions = list;
        taken.map(|plugin| Action::KeyTaken {
            plugin,
            key: name.to_owned(),
            modifiers,
        })
    }

    pub fn ext_key_taken(&mut self, plugin: &str, name: &str, modifiers: bool) {
        let key = Key { name, modifiers };
        let mut list = std::mem::take(&mut self.extensions);
        if let Some(loaded) = list.iter_mut().find(|l| l.plugin == plugin) {
            loaded.extension.key_taken(&key, self);
        }
        self.extensions = list;
    }

    /// Щелчок мимо окон. `true` — дополнение его забрало.
    pub fn ext_click(&mut self, monitor: &str, at: Point) -> bool {
        self.ask(|e, core| e.click(monitor, at, core).then_some(()))
            .is_some()
    }

    /// Окно на ничьём спрятанном столе просит внимания.
    pub fn ext_reveal(&mut self, ws: usize) -> bool {
        self.ask(|e, core| e.reveal(WorkspaceId(ws), core).then_some(()))
            .is_some()
    }

    /// Таблица плагина поменялась на ходу. `true` — дополнение её приняло.
    pub fn ext_configure(&mut self, plugin: &str, table: toml::Table) -> bool {
        let settings = Settings::new(table);
        let mut list = std::mem::take(&mut self.extensions);
        let applied = match list.iter_mut().find(|l| l.plugin == plugin) {
            Some(loaded) => match loaded.extension.configure(&settings) {
                Ok(()) => true,
                Err(e) => {
                    warn!("[{plugin}] не применено: {e}");
                    // Применять нечего, но и перезапуск не поможет.
                    true
                }
            },
            None => false,
        };
        self.extensions = list;
        applied
    }

    // ── Стол поверх стола ───────────────────────────────────────────────

    /// Показать стол поверх открытого на мониторе `index`. Прежний стол
    /// поверх прячется, показанный на другом мониторе — переезжает сюда.
    pub fn show_overlay_at(&mut self, index: usize, overlay: Overlay) {
        let ws = overlay.workspace.0;
        if ws >= self.workspaces.len() {
            return;
        }
        if self.monitors.iter().any(|m| m.workspaces.contains(&ws)) {
            warn!(
                "стол {} — свой стол монитора, поверх его не показать",
                ws + 1
            );
            return;
        }
        let other = self.monitors.iter().position(|m| m.over() == Some(ws));
        if let Some(other) = other
            && other != index
        {
            self.hide_overlay_at(other);
        }
        if let Some(previous) = self.monitors.set_overlay(index, Some(overlay))
            && previous.workspace.0 != ws
        {
            self.hide_workspace(previous.workspace.0);
        }
        let Some(monitor) = self.monitors.get(index) else {
            return;
        };
        let name = monitor.name.clone();
        if Some(index) == self.monitors.focused_index() {
            self.active = ws;
        }
        let now = self.now();
        self.animator.veiled(&name, ws, true, Vec::new(), now);
        info!("{name}: поверх — {}", self.workspace_label(ws));
        self.relayout();
        if self.active == ws {
            self.focus_window(self.workspaces[ws].focused);
        }
    }

    /// Спрятать стол поверх на мониторе `index`; фокус — открытому столу.
    pub fn hide_overlay_at(&mut self, index: usize) {
        let Some(overlay) = self.monitors.set_overlay(index, None) else {
            return;
        };
        let ws = overlay.workspace.0;
        let leaving = self
            .shown_windows(ws)
            .filter_map(|w| Some((w.clone(), self.space.element_location(w)?)))
            .collect();
        if let Some(monitor) = self.monitors.get(index) {
            let (monitor, now) = (monitor.name.clone(), self.now());
            self.animator.veiled(&monitor, ws, false, leaving, now);
        }
        self.hide_workspace(ws);
        if self.active == ws {
            if let Some(monitor) = self.monitors.get(index) {
                self.active = monitor.workspace();
            }
            self.focus_window(self.workspaces[self.active].focused);
        }
        self.relayout();
    }

    /// Имя стола для журнала и `alchemist msg`: своё или номер.
    pub fn workspace_label(&self, ws: usize) -> String {
        match &self.workspaces[ws].name {
            Some(name) => name.clone(),
            None => format!("стол {}", ws + 1),
        }
    }
}

impl Core for Alchemist {
    fn focused_monitor(&self) -> Option<String> {
        self.monitors.focused().map(|m| m.name.clone())
    }

    fn focused_window(&self) -> Option<WindowId> {
        self.workspaces[self.active].focused
    }

    fn shown_workspace(&self, monitor: &str) -> Option<WorkspaceId> {
        self.monitors
            .by_name(monitor)
            .map(|m| WorkspaceId(m.workspace()))
    }

    fn overlay(&self, monitor: &str) -> Option<WorkspaceId> {
        self.monitors.by_name(monitor)?.overlay.map(|o| o.workspace)
    }

    fn overlay_monitor(&self, ws: WorkspaceId) -> Option<String> {
        self.monitors
            .iter()
            .find(|m| m.over() == Some(ws.0))
            .map(|m| m.name.clone())
    }

    fn windows(&self, ws: WorkspaceId) -> Vec<WindowId> {
        self.workspaces
            .get(ws.0)
            .map(|w| w.windows.clone())
            .unwrap_or_default()
    }

    fn workspace_of(&self, id: WindowId) -> Option<WorkspaceId> {
        Alchemist::workspace_of(self, id).map(WorkspaceId)
    }

    fn is_floating(&self, id: WindowId) -> bool {
        Alchemist::workspace_of(self, id).is_some_and(|ws| self.workspaces[ws].is_floating(id))
    }

    fn new_workspace(&mut self, name: &str, layout: Option<&str>) -> WorkspaceId {
        let made = layout.and_then(|layout| match self.registry.new_layout(layout) {
            Ok(made) => Some((layout.to_owned(), made)),
            Err(e) => {
                warn!("стол «{name}»: {e:#}; беру макет по умолчанию");
                None
            }
        });
        let (layout, made) = match made {
            Some(found) => found,
            // Макет по умолчанию проверен при запуске.
            None => {
                let layout = self.default_layout.clone();
                let made = self
                    .registry
                    .new_layout(&layout)
                    .expect("макет по умолчанию проверен при запуске");
                (layout, made)
            }
        };
        let mut workspace = Workspace::new(&layout, made);
        workspace.name = Some(name.to_owned());
        self.workspaces.push(workspace);
        debug!("стол «{name}», макет {layout}");
        WorkspaceId(self.workspaces.len() - 1)
    }

    fn show_overlay(&mut self, monitor: &str, overlay: Overlay) {
        let index = self.monitors.iter().position(|m| m.name == monitor);
        if let Some(index) = index {
            self.show_overlay_at(index, overlay);
        }
    }

    fn hide_overlay(&mut self, monitor: &str) {
        let index = self.monitors.iter().position(|m| m.name == monitor);
        if let Some(index) = index {
            self.hide_overlay_at(index);
        }
    }

    fn move_window(&mut self, id: WindowId, to: WorkspaceId) {
        let to = to.0;
        let Some(from) = Alchemist::workspace_of(self, id) else {
            return;
        };
        if from == to || to >= self.workspaces.len() {
            return;
        }
        let info = self.info(id);
        let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| ws.adopt(&info, env, kind));
        if self.monitors.of_workspace(to).is_none()
            && let Some(window) = self.windows.get(&id)
        {
            self.space.unmap_elem(window);
        }
        if let Some(still) = &mut self.still {
            still.insert(id);
        }
        self.focus_window(self.workspaces[self.active].focused);
    }

    fn set_floating(&mut self, id: WindowId, floating: bool) {
        let Some(ws) = Alchemist::workspace_of(self, id) else {
            return;
        };
        if self.workspaces[ws].is_floating(id) != floating {
            let info = self.info(id);
            self.with_workspace(ws, |w, env| w.toggle_floating(&info, env));
            self.relayout();
        }
    }

    fn mark(&mut self, id: WindowId, mark: &str, on: bool) {
        if on {
            self.marks.entry(id).or_default().insert(mark.to_owned());
        } else if let Some(marks) = self.marks.get_mut(&id) {
            marks.remove(mark);
            if marks.is_empty() {
                self.marks.remove(&id);
            }
        }
    }

    fn spawn(&mut self, command: &str) {
        self.spawn_shell(command);
    }
}
