//! Вложенный режим: Alchemist — окно внутри другого композитора. Для
//! разработки: падение не роняет рабочий стол. Курсор рисует внешний
//! композитор.
//!
//! Кадр рисуется, когда внешний композитор разрешит. Спрятанному окну и
//! на погасших мониторах он не разрешает вовсе — тогда программы внутри
//! всё равно получают сигнал рисовать дальше, без отрисовки: иначе они
//! замерли бы до первого кадра, и вложенный Alchemist нельзя было бы
//! проверять скриптами, пока экран спит.

use std::time::Duration;

use anyhow::{Result, anyhow};
use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as Presented,
    },
    utils::{Clock, Monotonic, Rectangle, Transform},
    wayland::{dmabuf::DmabufGlobal, presentation::Refresh},
};
use tracing::{trace, warn};

use super::{BACKGROUND, Backend};
use crate::state::Alchemist;

/// Сколько ждать кадра от внешнего композитора, прежде чем дать программам
/// рисовать дальше без него.
const HOST_SILENT: Duration = Duration::from_millis(100);

pub struct Winit {
    graphics: WinitGraphicsBackend<GlesRenderer>,
    output: Output,
    _dmabuf_global: DmabufGlobal,
    /// Сколько кадров нарисовано: таймер сверяет, был ли кадр после заказа.
    frames: u64,
    /// Таймер «внешний композитор молчит» уже стоит.
    waiting: bool,
}

impl Winit {
    pub fn output(&self) -> &Output {
        &self.output
    }

    pub fn renderer(&mut self) -> &mut GlesRenderer {
        self.graphics.renderer()
    }

    /// Окно перерисуется, когда внешний композитор будет готов. Не будет
    /// готов за `HOST_SILENT` — программы получат сигнал рисовать дальше.
    pub fn queue_redraw(&mut self, handle: &LoopHandle<'static, Alchemist>) {
        self.graphics.window().request_redraw();
        if self.waiting {
            return;
        }
        self.waiting = true;
        let frames = self.frames;
        let _ = handle.insert_source(Timer::from_duration(HOST_SILENT), move |_, _, state| {
            let output = match &mut state.backend {
                Some(Backend::Winit(winit)) => {
                    winit.waiting = false;
                    (winit.frames == frames).then(|| winit.output.clone())
                }
                _ => None,
            };
            if let Some(output) = output {
                trace!("внешний композитор не даёт кадр: программам — без него");
                state.send_frames(&output);
            }
            TimeoutAction::Drop
        });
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
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));
    state.monitor_added(&output);

    let dmabuf_global = super::dmabuf_global(graphics.renderer(), state);
    state.backend = Some(Backend::Winit(Box::new(Winit {
        graphics,
        output,
        _dmabuf_global: dmabuf_global,
        frames: 0,
        waiting: false,
    })));

    event_loop
        .handle()
        .insert_source(winit, |event, _, state| match event {
            WinitEvent::Resized { size, .. } => {
                if let Some(Backend::Winit(winit)) = &state.backend {
                    let output = winit.output.clone();
                    output.change_current_state(
                        Some(Mode {
                            size,
                            refresh: 60_000,
                        }),
                        None,
                        None,
                        None,
                    );
                    state.monitor_changed(&output);
                }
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

/// Рисует в окно. Картинка OpenGL в окне перевёрнута — переворачиваем при
/// выводе, а программам (и снимкам экрана) монитор виден обычным. Кадр
/// рисуется целиком, так что хранить его между кадрами незачем: размер и
/// масштаб всегда свежие.
fn window_tracker(output: &Output) -> OutputDamageTracker {
    let size = output.current_mode().map(|m| m.size).unwrap_or_default();
    let scale = output.current_scale().fractional_scale();
    // Трекер сам берёт обратный поворот, как для видеокарты; картинка окна
    // вверх ногами — и поворачивает она в другую сторону.
    let turned = output.current_transform() + Transform::Flipped180;
    OutputDamageTracker::new(size, scale, turned.invert())
}

impl Alchemist {
    fn redraw_winit(&mut self) {
        // Бэкенд на время кадра — отдельно от состояния: отрисовке нужны и
        // окно, и окна программ.
        self.update_views();
        self.update_decorations();
        self.update_effects();
        let Some(mut backend) = self.backend.take() else {
            return;
        };
        let output = match &mut backend {
            Backend::Winit(winit) => {
                self.draw(winit);
                winit.frames += 1;
                Some(winit.output.clone())
            }
            Backend::Udev(_) => None,
        };
        self.backend = Some(backend);
        if let Some(output) = output {
            self.lock_frame_shown(&output.name());
            self.serve_screencopy(&output);
            self.send_frames(&output);
        }
        if self.animations_continue() {
            self.queue_redraw();
        }
    }

    fn draw(&self, winit: &mut Winit) {
        let size = winit.graphics.window_size();
        // Курсор рисует внешний композитор, значок перетаскивания — мы.
        let mut elements = self.dnd_icon_elements(winit.graphics.renderer(), &winit.output);
        elements.extend(self.scene_elements(winit.graphics.renderer(), &winit.output, self.now()));
        let mut feedback = None;
        match winit.graphics.bind() {
            Ok((renderer, mut framebuffer)) => {
                let mut tracker = window_tracker(&winit.output);
                match tracker.render_output(renderer, &mut framebuffer, 0, &elements, BACKGROUND) {
                    Ok(result) => {
                        feedback = Some(self.presentation_feedback(&winit.output, &result.states))
                    }
                    Err(e) => warn!("кадр не нарисован: {e:?}"),
                }
            }
            Err(e) => warn!("кадр не нарисован: {e:?}"),
        }
        if let Err(e) = winit.graphics.submit(Some(&[Rectangle::from_size(size)])) {
            warn!("кадр не показан: {e:?}");
            return;
        }
        // Когда внешний композитор покажет кадр, не узнать: считаем, что
        // сейчас.
        if let Some(mut feedback) = feedback {
            let refresh = winit
                .output
                .current_mode()
                .map_or(Refresh::Unknown, |mode| {
                    Refresh::fixed(Duration::from_nanos(
                        1_000_000_000_000 / mode.refresh.max(1_000) as u64,
                    ))
                });
            feedback.presented(
                Clock::<Monotonic>::new().now(),
                refresh,
                winit.frames,
                Presented::empty(),
            );
        }
    }
}
