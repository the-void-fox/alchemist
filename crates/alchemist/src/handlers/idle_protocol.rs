//! ext-idle-notify и idle-inhibit — cargo-фича `idle-protocol`.

use smithay::{
    delegate_idle_inhibit, delegate_idle_notify,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
    },
};

use crate::state::Alchemist;

// Бездействие для внешнего swayidle (ext-idle-notify).
impl IdleNotifierHandler for Alchemist {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

delegate_idle_notify!(Alchemist);

// Видео и звонки просят не гасить экран (idle-inhibit).
impl IdleInhibitHandler for Alchemist {
    fn inhibit(&mut self, surface: WlSurface) {
        self.inhibitors.insert(surface);
        self.update_inhibit();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.remove(&surface);
        self.update_inhibit();
    }
}

delegate_idle_inhibit!(Alchemist);

impl Alchemist {
    /// Ввод от человека — ждущим бездействия (swayidle).
    pub fn notify_activity(&mut self) {
        let seat = self.seat.clone();
        self.idle_notifier_state.notify_activity(&seat);
    }

    /// Кто-то просит не засыпать. Закрытые программы не в счёт.
    pub fn idle_inhibited(&self) -> bool {
        self.inhibitors.iter().any(|s| s.is_alive())
    }

    fn update_inhibit(&mut self) {
        self.inhibitors.retain(|s| s.is_alive());
        let inhibited = !self.inhibitors.is_empty();
        // Видео кончилось: бездействие считаем с этой минуты, а не с
        // последнего движения мыши час назад.
        self.last_input = std::time::Instant::now();
        self.idle_notifier_state.set_is_inhibited(inhibited);
        self.ext_input(true);
    }
}
