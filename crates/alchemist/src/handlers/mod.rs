//! Обработчики протоколов Wayland. По мотивам smallvil из Smithay (MIT).

mod compositor;
mod layer_shell;
mod xdg_shell;

use smithay::{
    delegate_cursor_shape, delegate_data_device, delegate_output, delegate_seat,
    delegate_xdg_decoration,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
        },
        shell::xdg::{ToplevelSurface, decoration::XdgDecorationHandler},
        tablet_manager::TabletSeatHandler,
    },
};

use crate::{config::Decorations, state::Alchemist};

impl SeatHandler for Alchemist {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// Программа под курсором поставила свою картинку или спрятала курсор.
    /// Во вложенном режиме курсор рисует внешний композитор, и это не важно.
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
        self.queue_redraw();
    }

    /// Буфер обмена — тому клиенту, у кого фокус клавиатуры.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

delegate_seat!(Alchemist);

impl SelectionHandler for Alchemist {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Alchemist {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Alchemist {}
impl ServerDndGrabHandler for Alchemist {}

delegate_data_device!(Alchemist);

impl OutputHandler for Alchemist {}

delegate_output!(Alchemist);

/// Кто рисует заголовок окна. При `decorations = "none"` программам
/// отвечаем «рисует композитор» — а он не рисует ничего.
impl XdgDecorationHandler for Alchemist {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.set_decoration(&toplevel, Mode::ClientSide);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        self.set_decoration(&toplevel, mode);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.set_decoration(&toplevel, Mode::ClientSide);
    }
}

impl Alchemist {
    /// `wanted` — чего просит программа; решает конфиг.
    fn set_decoration(&self, toplevel: &ToplevelSurface, wanted: Mode) {
        let mode = match self.decorations {
            Decorations::None => Mode::ServerSide,
            Decorations::Client => wanted,
        };
        toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}

delegate_xdg_decoration!(Alchemist);

// Курсоры по имени (cursor-shape): программа просит «текст», «рука»,
// «растянуть», а картинку берём из темы. Протокол требует планшетов.
impl TabletSeatHandler for Alchemist {}

delegate_cursor_shape!(Alchemist);
