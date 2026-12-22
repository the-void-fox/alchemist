//! Обработчики протоколов Wayland. По мотивам smallvil из Smithay (MIT).

#[cfg(feature = "xdg-activation")]
mod activation;
mod compositor;
#[cfg(feature = "idle-protocol")]
mod idle_protocol;
#[cfg(not(feature = "idle-protocol"))]
#[path = "idle_protocol_off.rs"]
mod idle_protocol;
mod layer_shell;
mod pointer;
#[cfg(feature = "primary-selection")]
mod primary_selection;
#[cfg(feature = "session-lock")]
pub mod session_lock;
#[cfg(not(feature = "session-lock"))]
#[path = "session_lock_off.rs"]
pub mod session_lock;
#[cfg(feature = "shortcuts-inhibit")]
mod shortcuts_inhibit;
#[cfg(not(feature = "shortcuts-inhibit"))]
#[path = "shortcuts_inhibit_off.rs"]
mod shortcuts_inhibit;
pub mod xdg_shell;

#[cfg(feature = "viewporter")]
use smithay::delegate_viewporter;
use smithay::{
    delegate_cursor_shape, delegate_data_control, delegate_data_device, delegate_ext_data_control,
    delegate_output, delegate_seat, delegate_xdg_decoration,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_server::{
            Resource,
            protocol::{wl_data_source::WlDataSource, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point},
    wayland::{
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            ext_data_control, wlr_data_control,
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
        set_data_device_focus(dh, seat, client.clone());
        #[cfg(feature = "primary-selection")]
        smithay::wayland::selection::primary_selection::set_primary_focus(dh, seat, client);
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

// Буфер обмена без фокуса (data-control): менеджеры истории, wl-copy и
// wl-paste. Кому из программ глобал виден — решает [permissions] clipboard
// (permissions.rs). Новый вариант протокола и старый, wlr: программы знают
// кто какой.
impl wlr_data_control::DataControlHandler for Alchemist {
    fn data_control_state(&self) -> &wlr_data_control::DataControlState {
        &self.wlr_data_control_state
    }
}

delegate_data_control!(Alchemist);

impl ext_data_control::DataControlHandler for Alchemist {
    fn data_control_state(&self) -> &ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}

delegate_ext_data_control!(Alchemist);

// Обрезка и масштаб буфера (wp_viewporter): нужен satellite и видеоплеерам.
#[cfg(feature = "viewporter")]
delegate_viewporter!(Alchemist);

/// Значок, который программа тащит под курсором.
pub struct DndIcon {
    pub surface: WlSurface,
    /// Сдвиг от курсора. Программа двигает значок вместе с буфером (attach с
    /// dx, dy или wl_surface.offset), сдвиги копятся.
    pub offset: Point<i32, Logical>,
}

/// Перетаскивание, начатое программой: пока кнопка не отпущена, рядом с
/// курсором — её значок.
impl ClientDndGrabHandler for Alchemist {
    fn started(&mut self, _: Option<WlDataSource>, icon: Option<WlSurface>, _: Seat<Self>) {
        self.dnd_icon = icon.map(|surface| DndIcon {
            surface,
            offset: Point::default(),
        });
        self.queue_redraw();
    }

    fn dropped(&mut self, _: Option<WlSurface>, _: bool, _: Seat<Self>) {
        self.dnd_icon = None;
        self.queue_redraw();
    }
}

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
