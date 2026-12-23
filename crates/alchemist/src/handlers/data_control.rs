//! Буфер обмена без фокуса (data-control): менеджеры истории, wl-copy и
//! wl-paste. Кому из программ глобал виден — решает `[permissions] clipboard`
//! (permissions.rs). Новый вариант протокола и старый, wlr: программы знают
//! кто какой.

use smithay::{
    delegate_data_control, delegate_ext_data_control,
    wayland::selection::{ext_data_control, wlr_data_control},
};

use crate::state::Alchemist;

impl wlr_data_control::DataControlHandler for Alchemist {
    fn data_control_state(&self) -> &wlr_data_control::DataControlState {
        &self.wlr_data_control_state
    }
}

delegate_data_control!(Alchemist);

impl ext_data_control::DataControlHandler for Alchemist {
    fn data_control_state(&self) -> &ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}

delegate_ext_data_control!(Alchemist);
