//! Окно на всех столах своего монитора, как pin в Hyprland и sticky в
//! других оконниках: картинка в картинке, плеер, заметка.
//!
//! Действие `pin` — окно в фокусе закрепить или открепить. Закреплённое
//! плавает и при смене стола переходит на новый, оставаясь на экране, где
//! было. Ключ правил: `pin = true`. Окно открепляется само, если вернулось в
//! макет или его перенесли на другой стол.

use std::collections::HashSet;

use alchemist_api::{Core, Extension, Opened, Plugin, Settings, WindowId, WindowInfo, WorkspaceId};
use serde::Deserialize;

pub static PLUGIN: Plugin = Plugin::new("pin", "Окно на всех столах своего монитора")
    .with_extension(new)
    .with_actions(&["pin"])
    .with_rule_keys(&["pin"]);

/// Метка закреплённого окна в `alchemist msg windows`.
pub const MARK: &str = "pin";

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    // Настроек пока нет, но опечатку в таблице [pin] видно сразу.
    let Empty {} = settings.parse()?;
    Ok(Box::new(Pin::default()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
struct RuleKeys {
    pin: Option<bool>,
}

#[derive(Default)]
struct Pin {
    pinned: HashSet<WindowId>,
}

impl Pin {
    fn unpin(&mut self, id: WindowId, core: &mut dyn Core) {
        if self.pinned.remove(&id) {
            core.mark(id, MARK, false);
        }
    }
}

impl Extension for Pin {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        let Empty {} = settings.parse()?;
        Ok(())
    }

    fn action(&mut self, name: &str, _args: &str, core: &mut dyn Core) {
        if name != "pin" {
            return;
        }
        let Some(id) = core.focused_window() else {
            return;
        };
        if self.pinned.contains(&id) {
            // Открепили — окно остаётся плавать на этом столе.
            self.unpin(id, core);
            return;
        }
        // Закреплённое бывает только плавающим.
        if !core.is_floating(id) {
            core.set_floating(id, true);
        }
        self.pinned.insert(id);
        core.mark(id, MARK, true);
    }

    fn window_opened(
        &mut self,
        window: &WindowInfo,
        rules: &Settings,
        core: &mut dyn Core,
    ) -> Opened {
        match rules.parse() {
            Ok(RuleKeys { pin: Some(true) }) => {
                self.pinned.insert(window.id);
                core.mark(window.id, MARK, true);
                Opened {
                    floating: Some(true),
                    ..Opened::default()
                }
            }
            _ => Opened::default(),
        }
    }

    fn window_left(&mut self, id: WindowId, _from: WorkspaceId, _gone: bool, core: &mut dyn Core) {
        // Закрылось или его перенесли на другой стол: место теперь там.
        self.unpin(id, core);
    }

    fn window_floating(&mut self, id: WindowId, floating: bool, core: &mut dyn Core) {
        if !floating {
            self.unpin(id, core);
        }
    }

    fn workspace_switching(
        &mut self,
        _monitor: &str,
        from: WorkspaceId,
        to: WorkspaceId,
        core: &mut dyn Core,
    ) {
        for id in core.windows(from) {
            if self.pinned.contains(&id) {
                core.move_window(id, to);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use alchemist_api::Overlay;

    use super::*;

    #[derive(Default)]
    struct Fake {
        windows: HashMap<usize, Vec<WindowId>>,
        floating: HashSet<WindowId>,
        focused: Option<WindowId>,
        marks: BTreeSet<u64>,
    }

    impl Core for Fake {
        fn focused_monitor(&self) -> Option<String> {
            Some("M".into())
        }
        fn focused_window(&self) -> Option<WindowId> {
            self.focused
        }
        fn shown_workspace(&self, _: &str) -> Option<WorkspaceId> {
            Some(WorkspaceId(0))
        }
        fn overlay(&self, _: &str) -> Option<WorkspaceId> {
            None
        }
        fn overlay_monitor(&self, _: WorkspaceId) -> Option<String> {
            None
        }
        fn windows(&self, ws: WorkspaceId) -> Vec<WindowId> {
            self.windows.get(&ws.0).cloned().unwrap_or_default()
        }
        fn workspace_of(&self, id: WindowId) -> Option<WorkspaceId> {
            self.windows
                .iter()
                .find(|(_, w)| w.contains(&id))
                .map(|(&ws, _)| WorkspaceId(ws))
        }
        fn is_floating(&self, id: WindowId) -> bool {
            self.floating.contains(&id)
        }
        fn new_workspace(&mut self, _: &str, _: Option<&str>) -> WorkspaceId {
            WorkspaceId(99)
        }
        fn show_overlay(&mut self, _: &str, _: Overlay) {}
        fn hide_overlay(&mut self, _: &str) {}
        fn move_window(&mut self, id: WindowId, to: WorkspaceId) {
            for list in self.windows.values_mut() {
                list.retain(|&w| w != id);
            }
            self.windows.entry(to.0).or_default().push(id);
        }
        fn set_floating(&mut self, id: WindowId, floating: bool) {
            if floating {
                self.floating.insert(id);
            } else {
                self.floating.remove(&id);
            }
        }
        fn mark(&mut self, id: WindowId, _: &str, on: bool) {
            if on {
                self.marks.insert(id.0);
            } else {
                self.marks.remove(&id.0);
            }
        }
        fn spawn(&mut self, _: &str) {}

        fn timer(&mut self, _: std::time::Duration, _: u64) {}
        fn idle_for(&self) -> std::time::Duration {
            std::time::Duration::ZERO
        }
        fn idle_inhibited(&self) -> bool {
            false
        }
        fn is_locked(&self) -> bool {
            false
        }
        fn screen_off(&mut self) {}
    }

    fn pin() -> Box<dyn Extension> {
        new(&Settings::default()).unwrap()
    }

    #[test]
    fn pinned_window_follows_the_monitor() {
        let (mut p, mut core) = (pin(), Fake::default());
        core.windows.insert(0, vec![WindowId(1), WindowId(2)]);
        core.focused = Some(WindowId(1));
        p.action("pin", "", &mut core);
        assert!(core.is_floating(WindowId(1)), "закреплённое плавает");
        assert!(core.marks.contains(&1));
        p.workspace_switching("M", WorkspaceId(0), WorkspaceId(3), &mut core);
        assert_eq!(core.windows(WorkspaceId(3)), [WindowId(1)]);
        assert_eq!(core.windows(WorkspaceId(0)), [WindowId(2)]);
        // Ещё раз — открепить: дальше не ездит, но плавает.
        p.action("pin", "", &mut core);
        p.workspace_switching("M", WorkspaceId(3), WorkspaceId(4), &mut core);
        assert_eq!(core.windows(WorkspaceId(3)), [WindowId(1)]);
        assert!(core.is_floating(WindowId(1)));
        assert!(core.marks.is_empty());
    }

    #[test]
    fn rule_pins_and_leaving_unpins() {
        let (mut p, mut core) = (pin(), Fake::default());
        let rules = Settings::new(toml::from_str("pin = true\nspecial = \"x\"").unwrap());
        let opened = p.window_opened(&WindowInfo::new(WindowId(5)), &rules, &mut core);
        assert_eq!(opened.floating, Some(true));
        assert!(core.marks.contains(&5));
        p.window_floating(WindowId(5), false, &mut core);
        assert!(core.marks.is_empty(), "вернулось в макет — откреплено");
        assert!(new(&Settings::new(toml::from_str("x = 1").unwrap())).is_err());
    }
}
