use smithay::{
    delegate_xdg_shell,
    desktop::{
        PopupGrab, PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window,
        WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords,
        layer_map_for_output,
    },
    input::{
        Seat,
        pointer::{Focus, GrabStartData},
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
        wayland_server::{
            Resource,
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial},
    wayland::{
        compositor::{
            BufferAssignment, SurfaceAttributes, add_pre_commit_hook, get_parent, with_states,
        },
        shell::{
            wlr_layer::Layer,
            xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
        },
    },
};
use tracing::{debug, warn};

use alchemist_api::{Edges, Rect};

use crate::{state::Alchemist, workspace::Cover};

impl XdgShellHandler for Alchemist {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn title_changed(&mut self, _: ToplevelSurface) {
        self.ipc_titles_changed();
        // Имя окна может быть на его рамке.
        self.queue_redraw();
    }

    fn app_id_changed(&mut self, _: ToplevelSurface) {
        self.ipc_titles_changed();
        // Имя окна может быть на его рамке.
        self.queue_redraw();
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Многие программы перед закрытием сначала убирают картинку (пустой
        // буфер), и к закрытию снимать уже нечего. Снимаем до того, как
        // пустой буфер примут.
        add_pre_commit_hook::<Self, _>(surface.wl_surface(), |state, _, surface| {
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
                && state.animator.wants_close(id)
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

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.effect_surface_gone(surface.wl_surface());
        self.queue_redraw();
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

    /// Меню просит мышь и клавиатуру себе (xdg_popup.grab): клавиатура —
    /// верхнему меню цепочки, мышь — только поверхностям того же клиента,
    /// щелчок мимо закрывает всю цепочку. Так же у anvil и niri.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Self>::from_resource(&seat) else {
            return;
        };
        let kind = PopupKind::Xdg(surface.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        if !self.may_grab(&root) {
            debug!("захват меню не дан: не от фокуса или экран заблокирован");
            // Напрямую: меню слоя до первого коммита ещё не в дереве
            // PopupManager, и `dismiss_popup` его бы не нашёл — висело бы.
            surface.send_popup_done();
            return;
        }
        let mut grab = match self.popups.grab_popup(root.clone(), kind, &seat, serial) {
            Ok(grab) => grab,
            Err(e) => {
                debug!("захват меню не дан: {e:?}");
                return;
            }
        };
        // Захват честный, только если нажатие, по которому открыли меню,
        // ещё держит мышь и клавиатуру (или это вложенное меню). Проверить
        // обе, прежде чем брать хоть одну.
        let ours =
            |has: &dyn Fn(Serial) -> bool| has(serial) || grab.previous_serial().is_some_and(has);
        let keyboard = seat.get_keyboard();
        let pointer = seat.get_pointer();
        let keyboard_busy =
            (keyboard.as_ref()).is_some_and(|k| k.is_grabbed() && !ours(&|s| k.has_grab(s)));
        let pointer_busy =
            (pointer.as_ref()).is_some_and(|p| p.is_grabbed() && !ours(&|s| p.has_grab(s)));
        if keyboard_busy || pointer_busy {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        if let Some(keyboard) = keyboard {
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = pointer {
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        self.popup_grab = Some(PopupGrabState { root, grab });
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

    /// Не дать меню вылезти: меню окна — за его стол, меню панели — за её
    /// монитор.
    pub fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let Some((area, root_at)) = self.window_frame(&root).or_else(|| self.layer_frame(&root))
        else {
            return;
        };
        // Цель — в координатах родителя меню.
        let mut target = Rectangle::new((area.x, area.y).into(), (area.w, area.h).into());
        target.loc -= get_popup_toplevel_coords(&kind);
        target.loc -= root_at;
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }

    /// Стол окна с поверхностью `root` и угол окна — в общих координатах.
    fn window_frame(&self, root: &WlSurface) -> Option<(Rect, Point<i32, Logical>)> {
        let (id, window) = self.window_by_surface(root)?;
        let area = self.workspace_area(self.workspace_of(id)?)?;
        Some((area, self.window_geometry(&window)?.loc))
    }

    /// Монитор слоя с поверхностью `root` и угол слоя — в общих координатах.
    fn layer_frame(&self, root: &WlSurface) -> Option<(Rect, Point<i32, Logical>)> {
        self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let layer = map.layer_for_surface(root, WindowSurfaceType::TOPLEVEL)?;
            let at = map.layer_geometry(layer)?.loc;
            let area = self.monitors.by_name(&output.name())?.area;
            Some((area, Point::from((area.x + at.x, area.y + at.y))))
        })
    }

    /// Можно ли меню с корнем `root` взять захват.
    fn may_grab(&self, root: &WlSurface) -> bool {
        let kind = if let Some((id, _)) = self.window_by_surface(root) {
            GrabRoot::Window {
                focused: self.workspaces[self.active].focused == Some(id),
            }
        } else if let Some(layer) = self.layer_level(root) {
            GrabRoot::Layer {
                above: matches!(layer, Layer::Top | Layer::Overlay),
            }
        } else {
            GrabRoot::Other
        };
        grab_allowed(
            kind,
            self.is_locked(),
            self.input_grab().is_some(),
            self.exclusive_layer.is_some(),
        )
    }

    /// В каком слое поверхность `surface`, если это слой.
    fn layer_level(&self, surface: &WlSurface) -> Option<Layer> {
        self.space.outputs().find_map(|o| {
            (layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL))
                .map(|l| l.layer())
        })
    }

    /// Окно или слой, к которому относится поверхность: через подповерхности
    /// и цепочку меню — до самого низа.
    fn popup_tree_root(&self, surface: &WlSurface) -> WlSurface {
        let mut top = surface.clone();
        while let Some(parent) = get_parent(&top) {
            top = parent;
        }
        (self.popups.find_popup(&top))
            .and_then(|p| find_popup_root_surface(&p).ok())
            .unwrap_or(top)
    }

    /// Нажатие в точке `at` — мимо меню с захватом (не по цепочке меню и
    /// не по её окну или панели)? Тогда меню закрываются сразу, а нажатие
    /// дальше — обычное: фокус окну под курсором, хоть это второе окно той
    /// же программы.
    pub fn press_outside_popup(&mut self, at: Point<f64, Logical>) {
        let Some(grab) = &self.popup_grab else {
            return;
        };
        let inside = self
            .surface_under(at)
            .is_some_and(|(under, _)| self.popup_tree_root(&under) == grab.root);
        if inside {
            return;
        }
        if let Some(root) = self.drop_popup_grab(true) {
            self.keys_after_grab(&root);
        }
    }

    /// После каждого витка: захват меню кончился (клиент закрыл меню) —
    /// снять его и вернуть клавиатуру.
    pub fn check_popup_grab(&mut self) {
        if self.popup_grab.as_ref().is_some_and(|g| g.grab.has_ended())
            && let Some(root) = self.drop_popup_grab(false)
        {
            self.keys_after_grab(&root);
        }
    }

    /// Снять захват меню с клавиатуры и мыши; `dismiss` — и закрыть всю
    /// цепочку. Клавиатуру — первой: захват мыши, уходя, иначе на миг
    /// отдал бы её корню меню. Куда клавиатуре дальше — решает вызвавший.
    pub fn drop_popup_grab(&mut self, dismiss: bool) -> Option<WlSurface> {
        let PopupGrabState { root, mut grab } = self.popup_grab.take()?;
        if dismiss {
            grab.ungrab(PopupUngrabStrategy::All);
        }
        let ours = |has: &dyn Fn(Serial) -> bool| {
            has(grab.serial()) || grab.previous_serial().is_some_and(has)
        };
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.is_grabbed()
            && ours(&|s| keyboard.has_grab(s))
        {
            keyboard.unset_grab(self);
        }
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.is_grabbed()
            && ours(&|s| pointer.has_grab(s))
        {
            let time = self.now().as_millis() as u32;
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }
        Some(root)
    }

    /// Меню закрылось — клавиатура туда, где ей место: блокировщику, слою,
    /// забравшему её целиком, панели-корню меню, если та её берёт, иначе
    /// окну в фокусе. Окно-корень само по себе не в счёт: оно может быть
    /// уже на скрытом столе.
    fn keys_after_grab(&mut self, root: &WlSurface) {
        let root_takes_keys = self.space.outputs().any(|o| {
            layer_map_for_output(o)
                .layer_for_surface(root, WindowSurfaceType::TOPLEVEL)
                .is_some_and(|l| l.can_receive_keyboard_focus())
        });
        match after_grab(
            self.is_locked(),
            self.exclusive_layer.is_some(),
            root_takes_keys,
        ) {
            AfterGrab::Lock => {
                let lock = self.lock_keyboard_target();
                self.set_keyboard(lock);
            }
            AfterGrab::Exclusive => self.set_keyboard(self.exclusive_layer.clone()),
            AfterGrab::Root => self.set_keyboard(Some(root.clone())),
            AfterGrab::Window => self.focus_window(self.workspaces[self.active].focused),
        }
    }
}

/// Меню с захватом: корень цепочки (окно или слой) и сам захват.
pub struct PopupGrabState {
    pub root: WlSurface,
    grab: PopupGrab<Alchemist>,
}

/// Чьё меню просит захват.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrabRoot {
    /// Окно; `focused` — в фокусе на столе в фокусе.
    Window { focused: bool },
    /// Слой; `above` — над окнами (Top, Overlay).
    Layer { above: bool },
    /// Неизвестно чьё.
    Other,
}

/// Можно ли меню забрать клавиатуру и мышь. Нельзя под блокировкой и пока
/// ввод у дополнения (обзор); окну — только в фокусе и пока клавиатуру
/// целиком не держит слой (лаунчер); слою — только над окнами.
fn grab_allowed(root: GrabRoot, locked: bool, input_grab: bool, exclusive_layer: bool) -> bool {
    if locked || input_grab {
        return false;
    }
    match root {
        GrabRoot::Window { focused } => focused && !exclusive_layer,
        GrabRoot::Layer { above } => above,
        GrabRoot::Other => false,
    }
}

/// Кому клавиатура, когда захват меню кончился.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterGrab {
    Lock,
    Exclusive,
    Root,
    Window,
}

fn after_grab(locked: bool, exclusive_layer: bool, root_takes_keys: bool) -> AfterGrab {
    if locked {
        AfterGrab::Lock
    } else if exclusive_layer {
        AfterGrab::Exclusive
    } else if root_takes_keys {
        AfterGrab::Root
    } else {
        AfterGrab::Window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grab_only_from_focus_and_never_under_lock() {
        let focused = GrabRoot::Window { focused: true };
        let background = GrabRoot::Window { focused: false };
        let panel = GrabRoot::Layer { above: true };
        let wallpaper = GrabRoot::Layer { above: false };
        assert!(grab_allowed(focused, false, false, false));
        assert!(grab_allowed(panel, false, false, false));
        // Окно в фоне или на скрытом столе, окно под лаунчером, слой под
        // окнами — нет.
        assert!(!grab_allowed(background, false, false, false));
        assert!(!grab_allowed(focused, false, false, true));
        assert!(!grab_allowed(wallpaper, false, false, false));
        assert!(!grab_allowed(GrabRoot::Other, false, false, false));
        // Под блокировкой и в обзоре — никому.
        for root in [focused, panel] {
            assert!(!grab_allowed(root, true, false, false));
            assert!(!grab_allowed(root, false, true, false));
        }
    }

    #[test]
    fn keys_after_grab_go_to_lock_first() {
        assert_eq!(after_grab(true, true, true), AfterGrab::Lock);
        assert_eq!(after_grab(false, true, true), AfterGrab::Exclusive);
        assert_eq!(after_grab(false, false, true), AfterGrab::Root);
        assert_eq!(after_grab(false, false, false), AfterGrab::Window);
    }
}
