//! Диктор и другие помощники: дерево виджетов отдаёт им AccessKit по D-Bus
//! (AT-SPI). Пока никто не слушает, дерево не строится.

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
use anyhow::Result;
use smithay_client_toolkit::reexports::calloop::{LoopHandle, channel};

use super::{Shell, SurfaceId};

pub enum Request {
    Activate,
    Action(ActionRequest),
}

pub type Requests = channel::Sender<(SurfaceId, Request)>;

/// Просьбы диктора — в цикл программы.
pub fn listen(handle: &LoopHandle<'static, Shell>) -> Result<Requests> {
    let (sender, requests) = channel::channel::<(SurfaceId, Request)>();
    handle
        .insert_source(requests, |event, _, shell| {
            if let channel::Event::Msg((id, message)) = event {
                shell.on_access(id, message);
            }
        })
        .map_err(|e| anyhow::anyhow!("цикл событий: {e}"))?;
    Ok(sender)
}

/// Одна поверхность для диктора.
pub struct Access(accesskit_unix::Adapter);

impl Access {
    pub fn new(requests: &Requests, id: SurfaceId) -> Self {
        Self(accesskit_unix::Adapter::new(
            Activation(requests.clone(), id),
            Actions(requests.clone(), id),
            Deactivation,
        ))
    }

    pub fn update(&mut self, tree: impl FnOnce() -> TreeUpdate) {
        self.0.update_if_active(tree);
    }
}

impl Shell {
    fn on_access(&mut self, id: SurfaceId, message: Request) {
        let now = self.now();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        match message {
            Request::Activate => view.access_stale = true,
            Request::Action(request) => {
                let responses: Vec<_> = view.ui.access_action(&request, now).into_iter().collect();
                view.dirty = true;
                self.handle(id, responses);
            }
        }
    }
}

// Дерево доступности строится в потоке программы: AccessKit зовёт эти
// обработчики из своего, они только передают просьбу.
struct Activation(Requests, SurfaceId);
struct Actions(Requests, SurfaceId);
struct Deactivation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send((self.1, Request::Activate));
        None
    }
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send((self.1, Request::Action(request)));
    }
}

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}
