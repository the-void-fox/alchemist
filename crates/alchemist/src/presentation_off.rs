//! Сборка без фичи `presentation`: когда показан кадр, программы не узнают.

use std::time::Duration;

use smithay::{
    backend::{drm::DrmEventMetadata, renderer::element::RenderElementStates},
    output::Output,
};

use crate::state::Alchemist;

pub struct Feedback;

impl Alchemist {
    pub fn presentation_feedback(&self, _: &Output, _: &RenderElementStates) -> Feedback {
        Feedback
    }
}

pub fn on_vblank(_: &mut Feedback, _: Duration, _vrr: bool, _: Option<DrmEventMetadata>) {}

pub fn nested(_: &mut Feedback, _: &Output, _seq: u64) {}
