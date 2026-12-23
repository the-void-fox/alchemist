//! Раздел «Питание и сон»: что делать по бездействию — ручки плагина `idle`
//! Alchemist, в Соль, — и режим питания. Режим помнит сама служба
//! (power-profiles-daemon), в Соль он не пишется.

use mercurius::{
    layout::Group,
    text::TextStyle,
    ui::Ui,
    widgets::{Button, Label},
};
#[cfg(feature = "settings-power")]
use mercurius::{shell::Shell, widget::Response, widgets::Choice};

use super::{Plugins, Settings, Snapshot, animations::Store};
#[cfg(feature = "settings-power")]
use super::{
    Section,
    animations::{Line, line_view, set_choice},
};
#[cfg(feature = "settings-power")]
use crate::power::{Daemon, Profiles, profile_name};

/// Плагин Alchemist, чьи ручки здесь показаны.
pub const PLUGIN: &str = "idle";
/// Выбор режима питания.
#[cfg(feature = "settings-power")]
pub const PROFILE: &str = "power:profile";

/// Ответ службы: какие режимы есть; `None` — службы нет.
#[cfg(feature = "settings-power")]
pub struct Reply(Option<Profiles>);

/// `None` — ещё не спрашивали или ждём.
#[cfg(feature = "settings-power")]
#[derive(Default)]
pub struct State(Option<Option<Profiles>>);

impl Settings {
    pub(super) fn power_view(&self, ui: &mut Ui, snap: &Snapshot) {
        #[cfg(feature = "settings-power")]
        self.profile_view(ui);
        let list = match &self.plugins {
            Plugins::Ready(list) => list,
            Plugins::Down(why) => {
                ui.push(Label::new("power-wait", "Alchemist не отвечает").faint());
                let why = Label::new("power-why", why).style(TextStyle::LABEL);
                ui.push(why.faint().shrink());
                ui.push(Button::new("plugins:refresh", "Обновить").label_style());
                return;
            }
            _ => {
                ui.push(Label::new("power-wait", "Спрашиваю Alchemist…").faint());
                return;
            }
        };
        ui.group(Group::column().shrinkable().gap(0.0), |ui| {
            let title = Label::new("power-idle", "без мыши и клавиатуры");
            ui.push(title.style(TextStyle::LABEL).muted());
            match list.iter().find(|p| p.name == PLUGIN) {
                Some(p) if p.enabled => self.knobs_view(ui, snap, PLUGIN, &p.knobs),
                _ => {
                    let text = "Плагин idle выключен: включить — в «Плагинах»";
                    ui.push(Label::new("power-off", text).faint().shrink());
                }
            }
        });
    }

    pub(super) fn forget_power(&mut self) {
        self.knob_last = None;
        self.forget(&sal::key(&["lock"]));
        let failed = std::mem::take(&mut self.status);
        self.forget_in(Store::Alchemist, PLUGIN);
        if self.status.is_empty() {
            self.status = failed;
        }
    }
}

#[cfg(feature = "settings-power")]
impl Settings {
    fn profile_view(&self, ui: &mut Ui) {
        // Службы нет — и строки нет: выбирать не из чего.
        let Some(Some(profiles)) = &self.power.0 else {
            return;
        };
        let names: Vec<&str> = profiles.names.iter().map(|n| profile_name(n)).collect();
        let at = (profiles.names.iter())
            .position(|n| *n == profiles.active)
            .unwrap_or(0);
        let line = Line {
            id: "power-profile",
            name: "Режим питания",
            help: "Тише и дольше от батареи или быстрее",
            salted: false,
            lock: None,
        };
        line_view(ui, self.narrow, line, |ui, _| {
            ui.push_kept(Choice::new(PROFILE, "Режим питания", &names, at).quiet());
            set_choice(ui, PROFILE, at);
        });
    }

    /// Спросить службу в своём потоке; `set` — сначала выбрать режим.
    fn ask_power(&self, shell: &Shell, set: Option<String>) {
        let sender = shell.sender();
        let spawned = std::thread::Builder::new()
            .name("settings-power".into())
            .spawn(move || {
                let daemon = Daemon::find();
                if let (Some(daemon), Some(profile)) = (&daemon, &set) {
                    daemon.set(profile);
                }
                let _ = sender.send(Box::new(Reply(daemon.and_then(|d| d.read()))));
            });
        if let Err(e) = spawned {
            tracing::warn!("режим питания: {e}");
        }
    }

    /// Раздел открыли.
    pub(super) fn power_opened(&self, shell: &Shell) {
        if self.section == Section::Power {
            self.ask_power(shell, None);
        }
    }

    pub(super) fn power_reply(&mut self, reply: Reply) {
        self.power.0 = Some(reply.0);
    }

    /// `true` — перестроить сразу.
    pub(super) fn power_response(&mut self, shell: &Shell, response: &Response) -> bool {
        let (Response::Selected(at), Some(Some(profiles))) = (response, &mut self.power.0) else {
            return false;
        };
        let Some(name) = profiles.names.get(*at).cloned() else {
            return false;
        };
        profiles.active.clone_from(&name);
        self.ask_power(shell, Some(name));
        true
    }
}

#[cfg(all(test, feature = "settings-power"))]
pub mod tests {
    use super::*;

    pub fn sample() -> State {
        let names = ["power-saver", "balanced", "performance"];
        State(Some(Some(Profiles {
            names: names.map(str::to_owned).to_vec(),
            active: "balanced".into(),
        })))
    }
}
