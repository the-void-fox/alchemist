use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::{
        Client,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            get_parent, is_sync_subsurface, with_states,
        },
        shm::{ShmHandler, ShmState},
    },
};

use crate::state::{Alchemist, ClientState};

impl CompositorHandler for Alchemist {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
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
    }

    /// Исчезла поверхность (меню, курсор, подповерхность): её место на экране
    /// надо перерисовать.
    fn destroyed(&mut self, _surface: &WlSurface) {
        self.queue_redraw();
    }
}

impl Alchemist {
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

delegate_compositor!(Alchemist);
delegate_shm!(Alchemist);
