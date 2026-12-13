//! Обработчики протоколов Wayland. По мотивам smallvil из Smithay (MIT).

mod compositor;
mod xdg_shell;

use smithay::{
    delegate_data_device, delegate_output, delegate_seat,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::{
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
        },
    },
};

use crate::state::Alchemist;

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
