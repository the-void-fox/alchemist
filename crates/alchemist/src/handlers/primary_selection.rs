//! primary selection (вставка средней кнопкой) — cargo-фича
//! `primary-selection`.

use smithay::{
    delegate_primary_selection,
    wayland::selection::primary_selection::{PrimarySelectionHandler, PrimarySelectionState},
};

use crate::state::Alchemist;

impl PrimarySelectionHandler for Alchemist {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

delegate_primary_selection!(Alchemist);
