//! Куда композитор выводит картинку и откуда берёт ввод. Два способа:
//!
//! - `udev` — сам, на мониторы: DRM/KMS, ввод через libinput, права на
//!   устройства у сессии libseat. Так запускается с TTY;
//! - `winit` — окном внутри другого композитора, для разработки.
//!
//! Рисуют оба по требованию: что-то изменилось — `queue_redraw`, и кадр
//! будет нарисован. Ничего не меняется — композитор ничего не рисует.

mod cursor;
pub mod udev;
pub mod winit;

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        egl::EGLDevice,
        renderer::{ImportDma, gles::GlesRenderer},
    },
    delegate_dmabuf,
    desktop::utils::send_frames_surface_tree,
    input::pointer::CursorImageStatus,
    output::Output,
    wayland::dmabuf::{
        DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
    },
};
use tracing::warn;

use crate::state::Alchemist;

/// Фон там, где нет окон.
pub const BACKGROUND: [f32; 4] = [0.06, 0.06, 0.07, 1.0];

pub enum Backend {
    Winit(Box<winit::Winit>),
    Udev(Box<udev::Udev>),
}

impl Backend {
    fn renderer(&mut self) -> &mut GlesRenderer {
        match self {
            Self::Winit(winit) => winit.renderer(),
            Self::Udev(udev) => udev.renderer(),
        }
    }
}

impl Alchemist {
    /// На экране что-то изменилось: нарисовать новый кадр, когда монитор будет
    /// готов его показать.
    pub fn queue_redraw(&mut self) {
        match &mut self.backend {
            Some(Backend::Winit(winit)) => winit.queue_redraw(),
            Some(Backend::Udev(udev)) => udev.queue_redraw(&self.loop_handle),
            None => {}
        }
    }

    /// Переключиться на другую виртуальную консоль (Ctrl+Alt+F1…F12).
    /// Внутри другого композитора консоли не наши — ничего не делаем.
    pub fn change_vt(&mut self, vt: i32) {
        if let Some(Backend::Udev(udev)) = &mut self.backend {
            udev.change_vt(vt);
        }
    }

    /// Кадр показан: окнам на этом мониторе пора рисовать следующий. Окна
    /// вне экрана (другой стол, край ленты) кадров не получают и не
    /// перерисовываются впустую.
    pub fn send_frames(&self, output: &Output) {
        let time = self.start_time.elapsed();
        let primary = |_: &_, _: &_| Some(output.clone());
        for window in self.space.elements_for_output(output) {
            window.send_frame(output, time, None, primary);
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor_status {
            send_frames_surface_tree(surface, output, time, None, primary);
        }
    }
}

/// Глобал linux-dmabuf: через него программы с OpenGL и Vulkan отдают кадры
/// прямо в видеопамяти. Mesa ищет видеокарту по обратной связи dmabuf v4;
/// без неё (v3) такие программы на Mesa не запустятся.
fn dmabuf_global(renderer: &GlesRenderer, state: &mut Alchemist) -> DmabufGlobal {
    let formats = renderer.dmabuf_formats();
    let node = EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.try_get_render_node());
    match node {
        Ok(Some(node)) => {
            match DmabufFeedbackBuilder::new(node.dev_id(), formats.clone()).build() {
                Ok(feedback) => {
                    return state
                        .dmabuf_state
                        .create_global_with_default_feedback::<Alchemist>(
                            &state.display_handle,
                            &feedback,
                        );
                }
                Err(e) => warn!("dmabuf v4: {e:?}; остаётся v3"),
            }
        }
        Ok(None) => {
            warn!("у EGL нет render node; dmabuf v3, OpenGL-программы на Mesa могут не запуститься")
        }
        Err(e) => {
            warn!("EGL-устройство: {e:?}; dmabuf v3, OpenGL-программы на Mesa могут не запуститься")
        }
    }
    state
        .dmabuf_state
        .create_global::<Alchemist>(&state.display_handle, formats)
}

impl DmabufHandler for Alchemist {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// Клиент принёс буфер: берём, только если видеокарта его откроет.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let imported = self
            .backend
            .as_mut()
            .is_some_and(|b| b.renderer().import_dmabuf(&dmabuf, None).is_ok());
        if imported {
            let _ = notifier.successful::<Alchemist>();
        } else {
            notifier.failed();
        }
    }
}

delegate_dmabuf!(Alchemist);
