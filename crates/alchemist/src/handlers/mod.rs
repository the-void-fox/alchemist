//! Обработчики протоколов Wayland. По мотивам smallvil из Smithay (MIT).

mod compositor;
mod layer_shell;
mod pointer;
pub mod session_lock;
pub mod xdg_shell;

use smithay::{
    delegate_cursor_shape, delegate_data_control, delegate_data_device, delegate_ext_data_control,
    delegate_idle_inhibit, delegate_idle_notify, delegate_keyboard_shortcuts_inhibit,
    delegate_output, delegate_primary_selection, delegate_seat, delegate_viewporter,
    delegate_xdg_activation, delegate_xdg_decoration,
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
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        keyboard_shortcuts_inhibit::{
            KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState,
            KeyboardShortcutsInhibitor,
        },
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            ext_data_control,
            primary_selection::{
                PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
            },
            wlr_data_control,
        },
        shell::xdg::{ToplevelSurface, decoration::XdgDecorationHandler},
        tablet_manager::TabletSeatHandler,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};

use tracing::info;

use crate::{
    config::Decorations,
    state::{Alchemist, ClientState},
};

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
        set_primary_focus(dh, seat, client);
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

// Выделенное — вставка средней кнопкой.
impl PrimarySelectionHandler for Alchemist {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

delegate_primary_selection!(Alchemist);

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

// Обрезка и масштаб буфера (wp_viewporter): нужен satellite и видеоплеерам.
delegate_viewporter!(Alchemist);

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
