use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_drm_syncobj, delegate_presentation, delegate_shm,
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    reexports::{
        calloop::{EventSource, Interest},
        wayland_server::{
            Client, Resource,
            protocol::{wl_buffer, wl_surface::WlSurface},
        },
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, add_blocker, add_pre_commit_hook, get_parent, is_sync_subsurface,
            with_states,
        },
        dmabuf::get_dmabuf,
        drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState},
        shm::{ShmHandler, ShmState},
    },
};
use tracing::debug;

use crate::state::{Alchemist, ClientState};

impl CompositorHandler for Alchemist {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _, surface| state.wait_for_buffer(surface));
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.pointer_image_commit(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some((id, window)) = self.window_by_surface(&root) {
                window.on_commit();
                self.toplevel_commit(id, &window);
            } else {
                self.layer_commit(&root);
            }
        }
        self.popup_commit(surface);
        self.queue_redraw();
        // Коммит мог попросить кадр у невидимой поверхности: показанным его
        // даст монитор, остальным — редкий таймер.
        self.hidden_frames_soon();
    }

    /// Исчезла поверхность (меню, курсор, подповерхность): её место на экране
    /// надо перерисовать.
    fn destroyed(&mut self, surface: &WlSurface) {
        // Программа вышла, не закрыв окна: поверхность пропадает раньше него.
        // Последний случай снять картинку — иначе растаяла бы пустая рамка.
        if let Some((id, _)) = self.window_by_surface(surface)
            && self.animator.wants_close(id)
            && !self.animator.snapshots.contains_key(&id)
            && let Some(snapshot) = self.snapshot(id)
        {
            self.animator.snapshots.insert(id, snapshot);
        }
        self.queue_redraw();
    }
}

impl Alchemist {
    /// Новый кадр программы применяется, только когда видеокарта его
    /// дорисовала. Иначе композитор ждал бы её сам, посреди своего кадра, и
    /// пропускал кадры монитора, или выводил бы на экран недорисованный буфер
    /// — а в нём ещё картинка из прошлых кадров. Готовность говорит точка
    /// acquire (явная синхронизация, linux-drm-syncobj), а без неё — сам
    /// dmabuf. Буферы в памяти (shm) готовы сразу.
    fn wait_for_buffer(&mut self, surface: &WlSurface) {
        let (dmabuf, acquire) = with_states(surface, |states| {
            let acquire = states
                .cached_state
                .get::<DrmSyncobjCachedState>()
                .pending()
                .acquire_point
                .clone();
            let dmabuf = match &states
                .cached_state
                .get::<SurfaceAttributes>()
                .pending()
                .buffer
            {
                Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            };
            (dmabuf, acquire)
        });
        let (Some(dmabuf), Some(client)) = (dmabuf, surface.client()) else {
            return;
        };
        if let Some(acquire) = acquire {
            match acquire.generate_blocker() {
                Ok((blocker, source)) => {
                    if self.unblock_on(source, client) {
                        add_blocker(surface, blocker);
                    }
                    return;
                }
                Err(e) => debug!("точка acquire: {e}; ждём сам буфер"),
            }
        }
        // Уже готов — ждать нечего.
        if let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ)
            && self.unblock_on(source, client)
        {
            add_blocker(surface, blocker);
        }
    }

    /// Когда `source` сработает, применить отложенные кадры программы.
    /// `false` — источник не встал в цикл событий: тогда кадр не ждёт.
    fn unblock_on<S, M>(&self, source: S, client: Client) -> bool
    where
        S: EventSource<Event = (), Metadata = M, Ret = std::io::Result<()>> + 'static,
    {
        self.loop_handle
            .insert_source(source, move |_, _, state| {
                let dh = state.display_handle.clone();
                state
                    .client_compositor_state(&client)
                    .blocker_cleared(state, &dh);
                Ok(())
            })
            .is_ok()
    }

    /// Картинку курсора и значок перетаскивания программа сдвигает вместе с
    /// буфером (attach с dx, dy или wl_surface.offset): горячая точка курсора
    /// и место значка едут на этот сдвиг.
    fn pointer_image_commit(&mut self, surface: &WlSurface) {
        let cursor = matches!(&self.cursor_status, CursorImageStatus::Surface(s) if s == surface);
        let icon = self.dnd_icon.as_mut().filter(|i| &i.surface == surface);
        if !cursor && icon.is_none() {
            return;
        }
        let delta = with_states(surface, |states| {
            let delta = states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .buffer_delta
                .take()?;
            if let Some(data) = states.data_map.get::<CursorImageSurfaceData>() {
                data.lock().unwrap().hotspot -= delta;
            }
            Some(delta)
        });
        if let (Some(icon), Some(delta)) = (icon, delta) {
            icon.offset += delta;
        }
    }
}

impl BufferHandler for Alchemist {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Alchemist {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

/// Явная синхронизация: программа сама говорит, когда видеокарта дорисовала
/// кадр и когда композитор его отпустил. Нужна Vulkan-играм и Xwayland;
/// есть только на мониторах (udev) и если драйвер умеет syncobj eventfd.
impl DrmSyncobjHandler for Alchemist {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj_state.as_mut()
    }
}

delegate_compositor!(Alchemist);
delegate_drm_syncobj!(Alchemist);
delegate_presentation!(Alchemist);
delegate_shm!(Alchemist);
