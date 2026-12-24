//! Дополнения в ядре: на какие события их звать и что они могут попросить
//! (`alchemist_api::Core`). Здесь же механизм стола поверх стола — им
//! пользуются спецстолы.
//!
//! Пока дополнение работает, список дополнений вынут из ядра: о просьбах
//! дополнений другие не узнают, и ядро не позовёт дополнение изнутри него
//! самого.

use std::{collections::HashSet, path::Path, time::Duration};

use alchemist_api::{
    Core, Decorated, Extension, Input, Key, Modifiers, Opened, Ornament, Overlay, Point, Rect,
    Settings, Size, View, WindowId, WindowInfo, WorkspaceId,
};
use smithay::{
    desktop::layer_map_for_output,
    reexports::calloop::timer::{TimeoutAction, Timer},
    wayland::shell::wlr_layer::Layer,
};
use tracing::{debug, info, warn};

use anyhow::Result;

use crate::{
    binds::Action,
    config::Config,
    plugins::{self, Registry},
    state::Alchemist,
    workspace::Workspace,
};

impl Alchemist {
    /// Позвать дополнения по очереди, пока какое-нибудь не ответит `Some`.
    pub(crate) fn ask<R>(
        &mut self,
        mut f: impl FnMut(&mut dyn Extension, &mut Alchemist) -> Option<R>,
    ) -> Option<R> {
        let mut list = std::mem::take(&mut self.extensions);
        let previous = (self.calling, self.calling_generation);
        let mut answer = None;
        for loaded in &mut list {
            self.calling = Some(loaded.plugin);
            self.calling_generation = loaded.generation;
            answer = f(loaded.extension.as_mut(), self);
            if answer.is_some() {
                break;
            }
        }
        (self.calling, self.calling_generation) = previous;
        // Пока дополнения работали, новых не появилось: список — на место.
        self.extensions = list;
        answer
    }

    /// Позвать дополнение плагина `plugin`. `false` — такого нет.
    pub(crate) fn one(
        &mut self,
        plugin: &str,
        f: impl FnOnce(&mut dyn Extension, &mut Alchemist),
    ) -> bool {
        self.one_of(plugin, None, f)
    }

    /// Как `one`, но только дополнению этого создания (`generation`), если
    /// оно задано: таймер выключенного плагина не попадёт в новое.
    pub(crate) fn one_of(
        &mut self,
        plugin: &str,
        generation: Option<u64>,
        f: impl FnOnce(&mut dyn Extension, &mut Alchemist),
    ) -> bool {
        let mut list = std::mem::take(&mut self.extensions);
        let previous = (self.calling, self.calling_generation);
        let found = list
            .iter_mut()
            .find(|l| l.plugin == plugin && generation.is_none_or(|g| g == l.generation));
        let found = match found {
            Some(loaded) => {
                self.calling = Some(loaded.plugin);
                self.calling_generation = loaded.generation;
                f(loaded.extension.as_mut(), self);
                true
            }
            None => false,
        };
        (self.calling, self.calling_generation) = previous;
        self.extensions = list;
        found
    }

    /// Известить все дополнения.
    fn tell(&mut self, mut f: impl FnMut(&mut dyn Extension, &mut Alchemist)) {
        self.ask::<()>(|e, core| {
            f(e, core);
            None
        });
    }

    /// Вид на мониторе `monitor`: от первого дополнения, у которого он есть.
    pub fn ext_view(&mut self, monitor: &str) -> Option<View> {
        self.ask(|e, core| e.view(monitor, core))
    }

    /// Ввод — дополнению, которое его взяло. Его нет — ввод возвращается.
    /// Изнутри дополнения не зовётся: курсор двинулся от его же просьбы
    /// (фокус окну), а само оно сейчас занято.
    pub fn ext_grabbed(&mut self, input: &Input) {
        let Some(plugin) = self.grab else {
            return;
        };
        if self.calling.is_some() {
            return;
        }
        if !self.one(plugin, |e, core| e.grabbed(input, core)) {
            self.end_grab();
        }
    }

    pub fn plugin_action(&mut self, plugin: &str, name: &str, args: &str) {
        self.one(plugin, |e, core| e.action(name, args, core));
    }

    /// Композитор готов: мониторы есть, цикл событий идёт.
    pub fn ext_started(&mut self) {
        self.tell(|e, core| e.started(core));
        self.refresh_insets();
    }

    /// Человек что-то сделал. Дополнениям — не чаще раза в секунду.
    pub fn ext_input(&mut self, force: bool) {
        if !force && self.told_input.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.told_input = std::time::Instant::now();
        self.tell(|e, core| e.input(core));
    }

    /// Плавающее окно передвинули или сменили ему размер.
    pub fn ext_window_placed(&mut self, id: WindowId) {
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        let Some(place) = self.workspaces[ws].place(id) else {
            return;
        };
        let info = self.info(id);
        self.tell(|e, core| e.window_placed(&info, place, core));
    }

    pub fn ext_window_opened(&mut self, window: &WindowInfo, rules: &toml::Table) -> Opened {
        let rules = Settings::new(rules.clone());
        let mut opened = Opened::default();
        self.tell(|e, core| {
            let answer = e.window_opened(window, &rules, core);
            opened.workspace = answer.workspace.or(opened.workspace);
            opened.floating = answer.floating.or(opened.floating);
            opened.place = answer.place.or(opened.place);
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
        self.one(plugin, |e, core| e.key_taken(&key, core));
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
        // Ошибка — прежние настройки остаются, и перезапуск не поможет:
        // дополнение таблицу всё равно «приняло».
        let found = self.one(plugin, |e, _| {
            if let Err(e) = e.configure(&settings) {
                warn!("[{plugin}] не применено: {e}");
            }
        });
        self.refresh_insets();
        found
    }

    /// Украшения окна: от всех дополнений, снизу вверх.
    pub fn ext_decorate(&mut self, window: &Decorated) -> Vec<Ornament> {
        let mut out = Vec::new();
        self.tell(|e, _| out.extend(e.decorate(window)));
        out
    }

    /// Поменялся файл, за которым следит дополнение этого создания.
    /// `false` — его уже нет.
    pub fn ext_file_changed(&mut self, plugin: &str, generation: u64) -> bool {
        let found = self.one_of(plugin, Some(generation), |e, core| e.file_changed(core));
        if found {
            self.refresh_insets();
        }
        found
    }

    // ── Плагины на ходу ─────────────────────────────────────────────────

    /// `plugins` в конфиге или Соли поменялся: выключить ушедшие, включить
    /// новые, не перезапуская композитор. Ошибка в новом списке (плагин не
    /// собран, плохая таблица настроек, ни одного макета) — не меняется
    /// ничего.
    pub fn apply_plugins(&mut self, config: &Config) -> Result<()> {
        let registry = Registry::load(config)?;
        let layouts = registry.resolve(&config.layout)?;
        let names = |r: &Registry| r.plugins().iter().map(|p| p.name()).collect::<Vec<_>>();
        let (old, new) = (names(&self.registry), names(&registry));
        let (removed, added) = plugins::diff(&old, &new);
        if removed.is_empty() && added.is_empty() {
            return Ok(());
        }
        let gone_layouts: Vec<&str> = self
            .registry
            .layouts()
            .into_iter()
            .filter(|l| !registry.layouts().contains(l))
            .collect();
        for &plugin in &removed {
            self.stop_plugin(plugin);
        }
        self.registry = registry;
        self.default_layout = layouts.default;
        self.cycle = layouts.cycle;
        self.workspace_layouts = layouts.workspaces;
        // Столы в макетах выключенных плагинов — в макет по умолчанию.
        let fallback = self.default_layout.clone();
        for ws in 0..self.workspaces.len() {
            if gone_layouts.contains(&self.workspaces[ws].layout.as_str()) {
                self.set_layout_on(ws, &fallback);
            }
            for name in &gone_layouts {
                self.workspaces[ws].forget_layout(name);
            }
        }
        for &plugin in &added {
            if let Some(loaded) = self.registry.new_extension(plugin)? {
                self.extensions.push(loaded);
                self.one(plugin, |e, core| e.started(core));
            }
        }
        let list = |names: &[&str]| {
            if names.is_empty() {
                "—".to_string()
            } else {
                names.join(", ")
            }
        };
        info!(
            "плагины: выключены {}, включены {}",
            list(&removed),
            list(&added)
        );
        self.refresh_insets();
        self.queue_redraw();
        Ok(())
    }

    /// Выключить дополнение `plugin`: оно убирает своё, ядро снимает его
    /// захват ввода и столы поверх, окна с его столов — на стол в фокусе.
    fn stop_plugin(&mut self, plugin: &'static str) {
        self.one(plugin, |e, core| e.stopping(core));
        self.runs.stop_all(plugin);
        self.screen_asker_gone(plugin);
        if self.grab == Some(plugin) {
            self.end_grab();
        }
        let owned: Vec<usize> = (0..self.workspaces.len())
            .filter(|&ws| self.workspaces[ws].owner == Some(plugin))
            .collect();
        for &ws in &owned {
            let shown: Vec<usize> = (self.monitors.iter().enumerate())
                .filter(|(_, m)| m.over() == Some(ws))
                .map(|(i, _)| i)
                .collect();
            for index in shown {
                self.hide_overlay_at(index);
            }
        }
        // Стол в фокусе после того, как столы дополнения убраны с экрана.
        let target = self.active;
        for &ws in &owned {
            let windows = self.workspaces[ws].windows.clone();
            for id in windows {
                Core::move_window(self, id, WorkspaceId(target));
            }
            self.workspaces[ws].owner = None;
        }
        self.extensions.retain(|l| l.plugin != plugin);
        debug!("плагин {plugin} выключен");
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
        // Стол с таким именем остался от этого же дополнения, выключенного
        // и включённого снова, — он и есть.
        let orphan = self.workspaces.iter().position(|w| {
            w.owner.is_none() && w.name.as_deref() == Some(name) && w.windows.is_empty()
        });
        if let Some(index) = orphan {
            self.workspaces[index].owner = self.calling;
            if let Some(layout) = layout.filter(|l| *l != self.workspaces[index].layout) {
                self.set_layout_on(index, layout);
            }
            return WorkspaceId(index);
        }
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
        workspace.owner = self.calling;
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

    fn run(&mut self, command: &str, args: &[&str], token: u64) {
        let Some(plugin) = self.calling else {
            return;
        };
        self.run_for(plugin, self.calling_generation, command, args, token);
    }

    fn stop(&mut self, token: u64) {
        if let Some(plugin) = self.calling {
            self.runs.stop(plugin, token);
        }
    }

    fn answer_permission(&mut self, id: u64, allow: bool) {
        self.answer_screen(id, allow);
    }

    fn remember(&mut self, key: &str, value: &str) -> Result<(), String> {
        let plugin = self.calling.ok_or("не из дополнения")?;
        sal::Values::open("alchemist")
            .and_then(|values| values.set(&format!("{plugin}.{key}"), value))
            .map_err(|e| e.to_string())
    }

    fn timer(&mut self, after: Duration, token: u64) {
        let Some(plugin) = self.calling else {
            return;
        };
        let generation = self.calling_generation;
        let added =
            self.loop_handle
                .insert_source(Timer::from_duration(after), move |_, _, state| {
                    state.one_of(plugin, Some(generation), |e, core| e.timer(token, core));
                    TimeoutAction::Drop
                });
        if let Err(e) = added {
            warn!("таймер плагина {plugin}: {e}");
        }
    }

    fn watch_file(&mut self, path: &Path) {
        if let Some(plugin) = self.calling {
            self.watch_for(plugin, self.calling_generation, path);
        }
    }

    fn idle_for(&self) -> Duration {
        // Программа просит не засыпать — время бездействия не идёт.
        if self.idle_inhibited() {
            Duration::ZERO
        } else {
            self.last_input.elapsed()
        }
    }

    fn idle_inhibited(&self) -> bool {
        Alchemist::idle_inhibited(self)
    }

    fn is_locked(&self) -> bool {
        Alchemist::is_locked(self)
    }

    fn monitors(&self) -> Vec<String> {
        self.monitors.iter().map(|m| m.name.clone()).collect()
    }

    fn monitor_size(&self, monitor: &str) -> Option<Size> {
        self.monitors
            .by_name(monitor)
            .map(|m| Size::new(m.area.w, m.area.h))
    }

    fn workspaces(&self, monitor: &str) -> Vec<WorkspaceId> {
        self.monitors
            .by_name(monitor)
            .map(|m| m.workspaces.iter().map(|&ws| WorkspaceId(ws)).collect())
            .unwrap_or_default()
    }

    fn workspace_area(&self, ws: WorkspaceId) -> Option<Rect> {
        let area = Alchemist::workspace_area(self, ws.0)?;
        let monitor = self
            .monitors
            .owner(ws.0)
            .and_then(|i| self.monitors.get(i))
            .or(self.monitors.focused())?;
        Some(Rect::new(
            area.x - monitor.area.x,
            area.y - monitor.area.y,
            area.w,
            area.h,
        ))
    }

    fn has_wallpaper(&self, monitor: &str) -> bool {
        (self.space.outputs().find(|o| o.name() == monitor)).is_some_and(|o| {
            (layer_map_for_output(o).layers_on(Layer::Background))
                .next()
                .is_some()
        })
    }

    fn window_rects(&mut self, ws: WorkspaceId) -> Vec<(WindowId, Rect)> {
        if ws.0 < self.workspaces.len() {
            self.window_rects_of(ws.0)
        } else {
            Vec::new()
        }
    }

    fn window_info(&self, id: WindowId) -> Option<WindowInfo> {
        self.windows.contains_key(&id).then(|| self.info(id))
    }

    fn window_size(&self, id: WindowId) -> Option<Size> {
        let g = self.windows.get(&id)?.geometry();
        Some(Size::new(g.size.w, g.size.h))
    }

    fn recent_windows(&self) -> Vec<WindowId> {
        // Окна без фокуса ни разу — в конце, по порядку появления.
        let mut out = self.focus_history.clone();
        let mut rest: Vec<WindowId> = self
            .windows
            .keys()
            .filter(|id| !out.contains(id))
            .copied()
            .collect();
        rest.sort_by_key(|id| id.0);
        out.extend(rest);
        out
    }

    fn tab_bars(&mut self, ws: WorkspaceId) -> Vec<alchemist_api::TabBar> {
        if ws.0 >= self.workspaces.len() {
            return Vec::new();
        }
        let mut bars = self.with_workspace(ws.0, |w, env| {
            w.arrange(env);
            w.tab_bars()
        });
        // Полоска едет со своим окном.
        let now = self.now();
        for bar in &mut bars {
            bar.rect = self.shifted(bar.window, bar.rect, now);
        }
        bars
    }

    fn lift_window(&mut self, id: WindowId) -> bool {
        Alchemist::lift_window(self, id)
    }

    fn unlift_window(&mut self, id: WindowId) {
        Alchemist::unlift_window(self, id);
    }

    fn drop_hint(&mut self, ws: WorkspaceId, at: Point) -> Option<alchemist_api::Hint> {
        if ws.0 >= self.workspaces.len() {
            return None;
        }
        self.with_workspace(ws.0, |w, env| w.drop_hint(at, env))
    }

    fn drop_window(&mut self, id: WindowId, ws: WorkspaceId, at: Point, corner: Point) {
        self.drop_window_at(id, ws.0, at, corner);
    }

    fn activate_window(&mut self, id: WindowId) {
        Alchemist::activate_window(self, id);
    }

    fn show_workspace(&mut self, ws: WorkspaceId) {
        let Some(monitor) = self.monitors.owner(ws.0).and_then(|i| self.monitors.get(i)) else {
            return;
        };
        let (name, number) = (monitor.name.clone(), monitor.number_of(ws.0));
        if let Some(number) = number
            && let Err(e) = self.show_workspace_on(&name, number + 1)
        {
            warn!("стол не открыт: {e:#}");
        }
    }

    fn close_window(&mut self, id: WindowId) {
        if let Some(toplevel) = self.windows.get(&id).and_then(|w| w.toplevel()) {
            toplevel.send_close();
        }
    }

    fn redraw(&mut self) {
        self.queue_redraw();
    }

    fn grab_input(&mut self) {
        if let Some(plugin) = self.calling {
            self.start_grab(plugin);
        }
    }

    fn release_input(&mut self) {
        if self.grab.is_some() && self.grab == self.calling {
            self.end_grab();
        }
    }

    fn modifiers(&self) -> Modifiers {
        self.current_mods().into()
    }

    fn pointer(&self) -> Option<(String, Point)> {
        let location = self.seat.get_pointer()?.current_location();
        self.monitor_point(location)
    }

    fn screen_off(&mut self) {
        self.screen_off_now();
    }
}
