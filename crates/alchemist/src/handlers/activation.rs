//! xdg-activation — cargo-фича `xdg-activation`.

use smithay::{
    delegate_xdg_activation,
    input::Seat,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};

use crate::state::Alchemist;

/// Сколько живёт разрешение на фокус: лаунчер выдал, программа запустилась.
const ACTIVATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

// Программа просит фокус своему окну (xdg-activation): лаунчер запустил её,
// щелчок по уведомлению, ссылка из другой программы. Разрешение годно, если
// выдано по свежему нажатию — так окна не крадут фокус сами по себе.
impl XdgActivationHandler for Alchemist {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let Some((serial, seat)) = data.serial else {
            return false;
        };
        let keyboard = self.seat.get_keyboard().unwrap();
        Seat::from_resource(&seat).is_some_and(|s| s == self.seat)
            && keyboard
                .last_enter()
                .is_some_and(|enter| serial.is_no_older_than(&enter))
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.xdg_activation_state.remove_token(&token);
        if data.timestamp.elapsed() > ACTIVATION_TIMEOUT {
            return;
        }
        if let Some((id, _)) = self.window_by_surface(&surface) {
            self.activate_window(id);
        }
    }
}

delegate_xdg_activation!(Alchemist);
