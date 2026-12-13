//! Вложенный режим: Alchemist — окно внутри другого композитора. Для
//! разработки: падение не роняет рабочий стол. Курсор рисует внешний
//! композитор.

use anyhow::{Result, anyhow};
use smithay::{
    backend::{
        renderer::{
            damage::OutputDamageTracker, element::surface::WaylandSurfaceRenderElement,
            gles::GlesRenderer,
        },
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    desktop::space::render_output,
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Transform},
    wayland::dmabuf::DmabufGlobal,
};
use tracing::warn;

use super::{BACKGROUND, Backend};
use crate::state::Alchemist;

pub struct Winit {
    graphics: WinitGraphicsBackend<GlesRenderer>,
    output: Output,
    damage_tracker: OutputDamageTracker,
    _dmabuf_global: DmabufGlobal,
}

impl Winit {
    pub fn renderer(&mut self) -> &mut GlesRenderer {
        self.graphics.renderer()
    }

    /// Окно перерисуется, когда внешний композитор будет готов.
    pub fn queue_redraw(&mut self) {
        self.graphics.window().request_redraw();
    }
}

pub fn init(event_loop: &mut EventLoop<'static, Alchemist>, state: &mut Alchemist) -> Result<()> {
    let (mut graphics, winit) =
        winit::init::<GlesRenderer>().map_err(|e| anyhow!("окно для вложенного режима: {e}"))?;

    let mode = Mode {
        size: graphics.window_size(),
        refresh: 60_000,
    };
    let output = Output::new(
        "winit".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Alchemist".into(),
            model: "Winit".into(),
        },
    );
    output.create_global::<Alchemist>(&state.display_handle);
    // В winit картинка OpenGL перевёрнута.
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));

    let dmabuf_global = super::dmabuf_global(graphics.renderer(), state);
    state.backend = Some(Backend::Winit(Box::new(Winit {
        graphics,
        damage_tracker: OutputDamageTracker::from_output(&output),
        output,
        _dmabuf_global: dmabuf_global,
    })));

    event_loop
        .handle()
        .insert_source(winit, |event, _, state| match event {
            WinitEvent::Resized { size, .. } => {
                if let Some(Backend::Winit(winit)) = &state.backend {
                    winit.output.change_current_state(
                        Some(Mode {
                            size,
                            refresh: 60_000,
                        }),
                        None,
                        None,
                        None,
                    );
                }
                state.relayout();
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => state.redraw_winit(),
            WinitEvent::CloseRequested => state.loop_signal.stop(),
            _ => {}
        })
        .map_err(|e| anyhow!("цикл событий winit: {e}"))?;
    state.queue_redraw();
    Ok(())
}

impl Alchemist {
    fn redraw_winit(&mut self) {
        let Some(Backend::Winit(winit)) = self.backend.as_mut() else {
            return;
        };
        let size = winit.graphics.window_size();
        match winit.graphics.bind() {
            Ok((renderer, mut framebuffer)) => {
                let result = render_output::<_, WaylandSurfaceRenderElement<GlesRenderer>, _, _>(
                    &winit.output,
                    renderer,
                    &mut framebuffer,
                    1.0,
                    0,
                    [&self.space],
                    &[],
                    &mut winit.damage_tracker,
                    BACKGROUND,
                );
                if let Err(e) = result {
                    warn!("кадр не нарисован: {e:?}");
                }
            }
            Err(e) => warn!("кадр не нарисован: {e:?}"),
        }
        if let Err(e) = winit.graphics.submit(Some(&[Rectangle::from_size(size)])) {
            warn!("кадр не показан: {e:?}");
        }
        let output = winit.output.clone();
        self.send_frames(&output);
    }
}
