use smithay::{
    delegate_xdg_shell,
    desktop::{PopupKind, Window, find_popup_root_surface, get_popup_toplevel_coords},
    input::{Seat, pointer::GrabStartData},
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
        wayland_server::{
            Resource,
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{Rectangle, Serial},
    wayland::{
        compositor::{BufferAssignment, SurfaceAttributes, add_pre_commit_hook, with_states},
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
    },
};
use tracing::{debug, warn};

use crate::{place::Edges, state::Alchemist, workspace::Cover};

impl XdgShellHandler for Alchemist {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn title_changed(&mut self, _: ToplevelSurface) {
        self.ipc_titles_changed();
    }

    fn app_id_changed(&mut self, _: ToplevelSurface) {
        self.ipc_titles_changed();
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Многие программы перед закрытием сначала убирают картинку (пустой
        // буфер), и к закрытию снимать уже нечего. Снимаем до того, как
        // пустой буфер примут.
        add_pre_commit_hook::<Self, _>(surface.wl_surface(), |state, _, surface| {
            if !state.animator.wants_close() {
                return;
            }
            let unmapping = with_states(surface, |states| {
                matches!(
                    states
                        .cached_state
                        .get::<SurfaceAttributes>()
                        .pending()
                        .buffer,
                    Some(BufferAssignment::Removed)
                )
            });
            if unmapping
                && let Some((id, _)) = state.window_by_surface(surface)
                && let Some(snapshot) = state.snapshot(id)
            {
                state.animator.snapshots.insert(id, snapshot);
            }
        });
        self.new_window(Window::new_wayland_window(surface));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some((id, _)) = self.window_by_surface(surface.wl_surface()) {
            self.window_destroyed(id);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(e) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            warn!("всплывающее окно: {e}");
        }
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    /// Окно просит его потащить (за заголовок, который рисует само).
    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        let Some(start) = check_grab(&seat, surface.wl_surface(), serial) else {
            return;
        };
        if let Some((id, _)) = self.window_by_surface(surface.wl_surface()) {
            self.start_move(id, start, serial);
        }
    }

    /// Окно просит потянуть его за край (за свою рамку). Размер меняется у
    /// плавающих окон; окнам макета его задаёт макет.
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: ResizeEdge,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        let Some(start) = check_grab(&seat, surface.wl_surface(), serial) else {
            return;
        };
        let edges = match edges {
            ResizeEdge::Top => (false, false, true, false),
            ResizeEdge::Bottom => (false, false, false, true),
            ResizeEdge::Left => (true, false, false, false),
            ResizeEdge::Right => (false, true, false, false),
            ResizeEdge::TopLeft => (true, false, true, false),
            ResizeEdge::TopRight => (false, true, true, false),
            ResizeEdge::BottomLeft => (true, false, false, true),
            ResizeEdge::BottomRight => (false, true, false, true),
            _ => return,
        };
        let (left, right, top, bottom) = edges;
        let edges = Edges {
            left,
            right,
            top,
            bottom,
        };
        if let Some((id, _)) = self.window_by_surface(surface.wl_surface()) {
            self.start_resize(id, start, serial, edges);
        }
    }

    /// Весь экран: игры, плееры, F11 в браузере. Монитор, который просит
    /// программа, не слушаем: окно остаётся на своём столе.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<wl_output::WlOutput>,
    ) {
        self.cover_request(&surface, Cover::Fullscreen, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.cover_request(&surface, Cover::Fullscreen, false);
    }

    /// Развернуть: кнопка в заголовке, который рисует само окно.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.cover_request(&surface, Cover::Maximized, true);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.cover_request(&surface, Cover::Maximized, false);
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        // Захват мыши всплывающими окнами (меню) — позже.
    }
}

delegate_xdg_shell!(Alchemist);

/// Просьба потащить окно честная, только если кнопка мыши зажата над этим
/// же клиентом.
impl Alchemist {
    fn cover_request(&mut self, surface: &ToplevelSurface, kind: Cover, on: bool) {
        if let Some((id, _)) = self.window_by_surface(surface.wl_surface()) {
            debug!(?id, ?kind, on, "окно просит");
            self.request_cover(id, kind, on);
        }
        // Ответ обязателен, даже если ничего не поменялось. До первого
        // configure отвечать рано: он и будет ответом.
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }
}

fn check_grab(
    seat: &Seat<Alchemist>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<GrabStartData<Alchemist>> {
    let pointer = seat.get_pointer()?;
    if !pointer.has_grab(serial) {
        return None;
    }
    let start = pointer.grab_start_data()?;
    let (focus, _) = start.focus.as_ref()?;
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }
    Some(start)
}

impl Alchemist {
    pub fn popup_commit(&mut self, surface: &WlSurface) {
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface)
            && !popup.is_initial_configure_sent()
        {
            // Первый configure разрешён всегда.
            popup
                .send_configure()
                .expect("первый configure не отклоняется");
        }
    }

    /// Не дать меню вылезти за монитор.
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some((_, window)) = self.window_by_surface(&root) else {
            return;
        };
        let (Some(area), Some(window_geo)) = (
            Self::window_id(&window)
                .and_then(|id| self.workspace_of(id))
                .and_then(|ws| self.workspace_area(ws)),
            self.space.element_geometry(&window),
        ) else {
            return;
        };
        // Монитор окна; цель — в координатах родителя меню.
        let mut target = Rectangle::new((area.x, area.y).into(), (area.w, area.h).into());
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
