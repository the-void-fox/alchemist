//! keyboard-shortcuts-inhibit — cargo-фича `shortcuts-inhibit`.

use smithay::{
    delegate_keyboard_shortcuts_inhibit,
    reexports::wayland_server::Resource,
    wayland::keyboard_shortcuts_inhibit::{
        KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
        KeyboardShortcutsInhibitorSeat,
    },
};
use tracing::info;

use crate::state::{Alchemist, ClientState};

// Программа забирает сочетания себе, пока её окно в фокусе: виртуальные
// машины, удалённый рабочий стол. Кому можно — [permissions]
// inhibit-shortcuts; вернуть сочетания — действие shortcuts-inhibit.
impl KeyboardShortcutsInhibitHandler for Alchemist {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.keyboard_shortcuts_inhibit_state
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        let client = inhibitor.wl_surface().client();
        let executable = client
            .as_ref()
            .and_then(|c| c.get_data::<ClientState>())
            .and_then(|state| state.identity.executable());
        let allowed = self
            .permissions
            .read()
            .is_ok_and(|p| p.inhibit_shortcuts.allows(executable));
        if allowed {
            info!(
                ?executable,
                "программа забрала сочетания себе, пока она в фокусе"
            );
            inhibitor.activate();
        } else {
            info!(
                ?executable,
                "забрать сочетания не дано: [permissions] inhibit-shortcuts"
            );
        }
    }
}

delegate_keyboard_shortcuts_inhibit!(Alchemist);

impl Alchemist {
    /// Программа в фокусе забрала сочетания себе.
    pub fn shortcuts_inhibited(&self) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface))
            .is_some_and(|inhibitor| inhibitor.is_active())
    }

    /// Вернуть сочетания себе у программы в фокусе или снова отдать ей.
    pub fn toggle_shortcuts_inhibit(&mut self) {
        let inhibitor = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface));
        match inhibitor {
            None => info!("программа в фокусе сочетаний себе не просила"),
            Some(inhibitor) if inhibitor.is_active() => {
                inhibitor.inactivate();
                info!("сочетания снова работают у программы в фокусе");
            }
            Some(inhibitor) => {
                inhibitor.activate();
                info!("сочетания отданы программе в фокусе");
            }
        }
    }
}
