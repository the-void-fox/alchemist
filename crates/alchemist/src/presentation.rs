//! Когда кадр программы показан на самом деле (wp_presentation): по этому
//! ровняют свои кадры видео и игры.

use std::time::Duration;

use smithay::{
    backend::{
        drm::{DrmEventMetadata, DrmEventTime},
        renderer::element::RenderElementStates,
    },
    delegate_presentation,
    desktop::{
        layer_map_for_output,
        utils::{
            OutputPresentationFeedback, surface_presentation_feedback_flags_from_states,
            take_presentation_feedback_surface_tree,
        },
    },
    output::Output,
    reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    utils::{Clock, Monotonic},
    wayland::presentation::Refresh,
};

use crate::state::Alchemist;

/// Кто ждёт ответа про кадр.
pub type Feedback = OutputPresentationFeedback;

delegate_presentation!(Alchemist);

impl Alchemist {
    /// Кадр ушёл на монитор: собрать с видного на нём просьбы сказать, когда
    /// кадр окажется на экране (wp_presentation). Ответ — по VBlank, а
    /// вложенно — сразу. По ним игры и видео ровняют свои кадры.
    pub fn presentation_feedback(&self, output: &Output, states: &RenderElementStates) -> Feedback {
        let mut feedback = Feedback::new(output);
        let primary = |_: &_, _: &_| Some(output.clone());
        let flags =
            |surface: &_, _: &_| surface_presentation_feedback_flags_from_states(surface, states);
        if self.is_locked() {
            if let Some(surface) = self.lock_surface(&output.name()) {
                take_presentation_feedback_surface_tree(
                    surface.wl_surface(),
                    &mut feedback,
                    primary,
                    flags,
                );
            }
            return feedback;
        }
        for window in self.windows_on(output) {
            window.take_presentation_feedback(&mut feedback, primary, flags);
        }
        for layer in layer_map_for_output(output).layers() {
            layer.take_presentation_feedback(&mut feedback, primary, flags);
        }
        feedback
    }
}

/// Кадр на экране: сказать программам, когда это случилось. Время и номер
/// VBlank — от видеокарты; если она их не дала — время сейчас.
pub fn on_vblank(
    feedback: &mut Feedback,
    frame: Duration,
    vrr: bool,
    meta: Option<DrmEventMetadata>,
) {
    let refresh = if vrr {
        Refresh::variable(frame)
    } else {
        Refresh::fixed(frame)
    };
    let seq = meta.as_ref().map_or(0, |m| u64::from(m.sequence));
    match meta.map(|m| m.time) {
        Some(DrmEventTime::Monotonic(time)) if !time.is_zero() => feedback
            .presented::<_, Monotonic>(
                time,
                refresh,
                seq,
                Kind::Vsync | Kind::HwClock | Kind::HwCompletion,
            ),
        _ => feedback.presented(Clock::<Monotonic>::new().now(), refresh, seq, Kind::Vsync),
    }
}

/// Вложенно: когда внешний композитор покажет кадр, не узнать — считаем, что
/// сейчас.
pub fn nested(feedback: &mut Feedback, output: &Output, seq: u64) {
    let refresh = output.current_mode().map_or(Refresh::Unknown, |mode| {
        Refresh::fixed(Duration::from_nanos(
            1_000_000_000_000 / mode.refresh.max(1_000) as u64,
        ))
    });
    feedback.presented(Clock::<Monotonic>::new().now(), refresh, seq, Kind::empty());
}
