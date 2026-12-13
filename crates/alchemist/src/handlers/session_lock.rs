//! Экран блокировки (ext-session-lock): swaylock, hyprlock, gtklock.
//!
//! Пока сеанс заблокирован, на мониторах только поверхности блокировщика,
//! ввод — только им, сочетания не работают (кроме Ctrl+Alt+F1…F12). Упал
//! блокировщик — сеанс остаётся заблокированным, экраны чёрные: запусти
//! блокировщик заново, хоть с другой консоли
//! (`WAYLAND_DISPLAY=wayland-1 swaylock`).

use std::collections::{HashMap, HashSet};

use smithay::{
    delegate_session_lock,
    output::Output,
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
        wayland_server::{
            Resource,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point as LogicalPoint},
    wayland::session_lock::{
        LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
    },
};
use tracing::info;

use crate::state::Alchemist;

pub enum Lock {
    /// Блокировщик попросил, а экраны ещё показывают окна: подтвердим, когда
    /// на каждом мониторе нарисуется кадр без них.
    Locking {
        locker: SessionLocker,
        shown: HashSet<String>,
    },
    Locked {
        /// Объект блокировки у клиента: умер — можно заблокировать заново.
        lock: ExtSessionLockV1,
    },
}

impl SessionLockHandler for Alchemist {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // Сеанс уже заблокирован живым блокировщиком — второму отказ.
        if let Some(Lock::Locked { lock }) = &self.lock
            && lock.is_alive()
        {
            return;
        }
        if matches!(self.lock, Some(Lock::Locking { .. })) {
            return;
        }
        info!("сеанс блокируется");
        self.lock = Some(Lock::Locking {
            locker: confirmation,
            shown: HashSet::new(),
        });
        // Клавиатуру ни окну, ни панели.
        self.set_keyboard(None);
        if self.monitors_off() {
            // Экраны и так тёмные: подтверждаем сразу.
            let names: Vec<String> = self.monitors.iter().map(|m| m.name.clone()).collect();
            for name in names {
                self.lock_frame_shown(&name);
            }
        }
        self.queue_redraw();
    }

    fn unlock(&mut self) {
        info!("сеанс разблокирован");
        self.end_lock();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else {
            return;
        };
        let Some(geometry) = self.space.output_geometry(&output) else {
            return;
        };
        surface.with_pending_state(|state| {
            state.size = Some((geometry.size.w as u32, geometry.size.h as u32).into());
        });
        surface.send_configure();
        // Клавиатура — блокировщику на мониторе в фокусе (или любому).
        let focused = self.monitors.focused().map(|m| m.name.clone());
        if focused.as_deref() == Some(&output.name()) || self.lock_surfaces.is_empty() {
            self.set_keyboard(Some(surface.wl_surface().clone()));
        }
        self.lock_surfaces.insert(output.name(), surface);
        self.queue_redraw();
    }
}

delegate_session_lock!(Alchemist);

/// Поверхности блокировщика по имени монитора.
pub type LockSurfaces = HashMap<String, LockSurface>;

impl Alchemist {
    pub fn is_locked(&self) -> bool {
        self.lock.is_some()
    }

    /// Вернуть клавиатуру и окна после блокировки.
    fn end_lock(&mut self) {
        self.lock = None;
        self.lock_surfaces.clear();
        self.exclusive_layer = None;
        self.update_layer_focus();
        if self.exclusive_layer.is_none() {
            self.focus_window(self.workspaces[self.active].focused);
        }
        self.queue_redraw();
    }

    /// Живая поверхность блокировщика на мониторе `name`. Упавший
    /// блокировщик оставляет мёртвую — такой монитор просто чёрный.
    pub fn lock_surface(&self, name: &str) -> Option<&LockSurface> {
        self.lock_surfaces
            .get(name)
            .filter(|s| s.wl_surface().is_alive())
    }

    /// На мониторе `name` нарисован кадр без окон. Когда так на всех —
    /// блокировщику подтверждаем: можно показывать пароль.
    pub fn lock_frame_shown(&mut self, name: &str) {
        let Some(Lock::Locking { locker, shown }) = &mut self.lock else {
            return;
        };
        // Блокировщик закрылся, не дождавшись подтверждения: сеанс так и не
        // был заблокирован, возвращаем всё как было.
        if !locker.ext_session_lock().is_alive() {
            info!("блокировщик закрылся до блокировки");
            self.end_lock();
            return;
        }
        shown.insert(name.to_owned());
        let all = self.monitors.iter().all(|m| shown.contains(&m.name));
        if !all {
            return;
        }
        if let Some(Lock::Locking { locker, .. }) = self.lock.take() {
            let lock = locker.ext_session_lock().clone();
            locker.lock();
            info!("сеанс заблокирован");
            self.lock = Some(Lock::Locked { lock });
        }
    }

    /// Поверхность блокировщика под точкой.
    pub fn lock_surface_under(
        &self,
        pos: LogicalPoint<f64, Logical>,
    ) -> Option<(WlSurface, LogicalPoint<f64, Logical>)> {
        let monitor = self.monitors.get(self.monitors.at(pos.x, pos.y)?)?;
        let surface = self.lock_surface(&monitor.name)?;
        let origin = (monitor.area.x as f64, monitor.area.y as f64).into();
        Some((surface.wl_surface().clone(), origin))
    }
}
