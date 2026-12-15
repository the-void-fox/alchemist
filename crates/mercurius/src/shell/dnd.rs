//! Перетаскивание и буфер обмена — оба по протоколу Wayland
//! (wl_data_device): отдать, что тащим из панели или скопировали в ней, и
//! принять брошенное или вставленное — из неё же или из другой программы.
//!
//! Данные идут по трубе. Свою трубу пишем в отдельном потоке, чужую читаем
//! в цикле событий понемногу: иначе перетаскивание внутри одной программы
//! заперло бы её саму — она ждала бы данных, которые сама же и не отправила.

use std::{io::Read, io::Write, os::fd::OwnedFd};

use smithay_client_toolkit::{
    data_device_manager::{
        ReadPipe, WritePipe,
        data_device::DataDeviceHandler,
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler, DragSource},
    },
    reexports::{
        calloop::PostAction,
        client::{
            Connection, Proxy, QueueHandle,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_shm, wl_surface::WlSurface,
            },
        },
    },
};
use tracing::{debug, warn};
use vello_cpu::kurbo::Point;

use super::{Shell, SurfaceId};
use crate::{
    dnd::{Drag, TEXT_MIMES},
    widget::{DropTarget, PasteTarget},
};

/// Больше не примем: брошенное и вставленное — текст, а не образ диска.
const MAX_DATA: usize = 4 << 20;

#[derive(Default)]
pub struct State {
    /// Что тащат из панели.
    out: Option<Outgoing>,
    /// Какой тип возьмёт виджет под тем, что тащат над панелью.
    accepted: Option<String>,
    /// Что панель положила в буфер обмена: отдаём, пока его не заменят.
    copied: Option<(CopyPasteSource, Drag)>,
    /// Над какой нашей поверхностью держат то, что тащат.
    over: Option<SurfaceId>,
}

struct Outgoing {
    source: DragSource,
    drag: Drag,
    icon: WlSurface,
}

impl Shell {
    /// Виджет попросил: начать перетаскивание со значком у курсора.
    pub(super) fn start_drag(&mut self, qh: &QueueHandle<Self>, id: SurfaceId, drag: Drag) {
        let now = self.now();
        let (Some(manager), Some(device)) = (&self.data_devices, &self.data_device) else {
            return;
        };
        let Some(view) = self.views.iter_mut().find(|v| v.id == id) else {
            return;
        };
        let source = manager.create_drag_and_drop_source(qh, drag.mimes.iter(), DndAction::Copy);
        let icon = self.compositor.create_surface(qh);
        let (w, h) = view.ui.drag_icon_size(&drag, now);
        let scale = view.scale;
        let (bw, bh) = (w.ceil() as i32 * scale, h.ceil() as i32 * scale);
        // Свой рисовальщик: у поверхности он под её размер.
        let mut painter = crate::paint::Painter::new();
        match self.pool.create_buffer(bw, bh, bw * 4, self.format) {
            Ok((buffer, canvas)) => {
                painter.begin(bw as u16, bh as u16, f64::from(scale));
                view.ui.paint_drag_icon(&mut painter, &drag, now);
                painter.finish(canvas);
                if self.format == wl_shm::Format::Argb8888 {
                    for px in canvas.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
                icon.set_buffer_scale(scale);
                if let Err(e) = buffer.attach_to(&icon) {
                    warn!("значок перетаскивания: {e}");
                }
                icon.damage_buffer(0, 0, bw, bh);
                // Значок — чуть ниже и правее острия курсора, чтобы не
                // закрывать, куда бросаешь.
                if icon.version() >= 5 {
                    icon.offset(6, 6);
                }
            }
            Err(e) => warn!("значок перетаскивания {bw}×{bh}: {e}"),
        }
        icon.commit();
        source.start_drag(
            device,
            view.surface.wl_surface(),
            Some(&icon),
            self.press_serial,
        );
        debug!(label = drag.label, "перетаскивание началось");
        self.dnd.out = Some(Outgoing { source, drag, icon });
    }

    /// Наше перетаскивание кончилось: бросили, отменили или не приняли.
    fn end_drag(&mut self, source: &WlDataSource) {
        if self
            .dnd
            .out
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
            && let Some(out) = self.dnd.out.take()
        {
            out.icon.destroy();
        }
    }

    fn drag_offer(&self) -> Option<DragOffer> {
        self.data_device.as_ref()?.data().drag_offer()
    }

    /// Над панелью тащат: сказать отдающему, возьмём ли и в каком виде.
    fn drag_moved(&mut self, x: f64, y: f64, entered: bool) {
        let Some(offer) = self.drag_offer() else {
            return;
        };
        let over = self.view_of(&offer.surface);
        self.dnd.over = over;
        let mimes = offer.with_mime_types(<[String]>::to_vec);
        let now = self.now();
        let accepted = over.and_then(|id| self.view_mut(id)).and_then(|view| {
            view.dirty = true;
            view.ui.drag_motion(Point::new(x, y), &mimes, now)
        });
        if entered || accepted != self.dnd.accepted {
            let action = if accepted.is_some() {
                DndAction::Copy
            } else {
                DndAction::empty()
            };
            offer.accept_mime_type(offer.serial, accepted.clone());
            offer.set_actions(action, action);
            self.dnd.accepted = accepted;
        }
    }

    /// Положить текст в буфер обмена.
    pub(super) fn copy(&mut self, text: String) {
        let (Some(manager), Some(device)) = (&self.data_devices, &self.data_device) else {
            return;
        };
        let source = manager.create_copy_paste_source(&self.qh, TEXT_MIMES);
        source.set_selection(device, self.key_serial);
        debug!(chars = text.chars().count(), "скопировано");
        self.dnd.copied = Some((source, Drag::text(&text)));
    }

    /// Буфер обмена всё ещё наш: никто не положил туда другое.
    pub fn owns_clipboard(&self) -> bool {
        self.dnd.copied.is_some()
    }

    /// Взять текст из буфера обмена — для виджета `target` поверхности `id`.
    pub(super) fn paste(&mut self, id: SurfaceId, target: PasteTarget) {
        let Some(offer) = self
            .data_device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
        else {
            debug!("буфер обмена пуст");
            return;
        };
        let mime = offer.with_mime_types(|mimes| {
            TEXT_MIMES
                .into_iter()
                .find(|want| mimes.iter().any(|m| m == want))
        });
        let Some(mime) = mime else {
            debug!("в буфере обмена не текст");
            return;
        };
        let pipe = match offer.receive(mime.into()) {
            Ok(pipe) => pipe,
            Err(e) => {
                warn!("буфер обмена не прочитать: {e}");
                return;
            }
        };
        self.read_pipe(pipe, move |shell, data| {
            let Some(data) = data else { return };
            let text = String::from_utf8_lossy(&data);
            let now = shell.now();
            let Some(view) = shell.view_mut(id) else {
                return;
            };
            let responses: Vec<_> = view.ui.paste(target, &text, now).into_iter().collect();
            view.access_stale = true;
            view.dirty = true;
            shell.handle(id, responses);
        });
    }

    /// Прочитать чужую трубу понемногу в цикле событий — и отдать всё
    /// прочитанное `done` (`None` — не вышло или слишком много).
    fn read_pipe(&self, pipe: ReadPipe, done: impl FnOnce(&mut Shell, Option<Vec<u8>>) + 'static) {
        let mut data = Vec::new();
        let mut done = Some(done);
        let inserted = self.loop_handle.insert_source(pipe, move |_, file, shell| {
            let mut chunk = [0; 16 * 1024];
            let end = match (&**file).read(&mut chunk) {
                Ok(0) => Some(Some(std::mem::take(&mut data))),
                Ok(n) if data.len() + n > MAX_DATA => {
                    warn!("данные больше {MAX_DATA} байт — не берём");
                    Some(None)
                }
                Ok(n) => {
                    data.extend_from_slice(&chunk[..n]);
                    None
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    None
                }
                Err(e) => {
                    warn!("данные не прочитать: {e}");
                    Some(None)
                }
            };
            match end {
                None => PostAction::Continue,
                Some(data) => {
                    if let Some(done) = done.take() {
                        done(shell, data);
                    }
                    PostAction::Remove
                }
            }
        });
        if let Err(e) = inserted {
            warn!("данные не прочитать: {e}");
        }
    }

    /// Данные брошенного на поверхность `id` дошли целиком.
    fn dropped(&mut self, id: SurfaceId, target: DropTarget, mime: &str, data: &[u8]) {
        let now = self.now();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        let responses: Vec<_> = view
            .ui
            .drop_data(target, mime, data, now)
            .into_iter()
            .collect();
        view.dirty = true;
        self.handle(id, responses);
    }
}

impl DataDeviceHandler for Shell {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        x: f64,
        y: f64,
        _: &WlSurface,
    ) {
        self.dnd.accepted = None;
        self.drag_moved(x, y, true);
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let now = self.now();
        if let Some(view) = self.dnd.over.take().and_then(|id| self.view_mut(id)) {
            view.ui.drag_leave(now);
            view.dirty = true;
        }
        self.dnd.accepted = None;
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, x: f64, y: f64) {
        self.drag_moved(x, y, false);
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let Some(offer) = self.drag_offer() else {
            return;
        };
        let now = self.now();
        let over = self.dnd.over.take();
        let target = over.and_then(|id| self.view_mut(id)).and_then(|view| {
            view.dirty = true;
            view.ui.drop_target(now)
        });
        let (Some(id), Some(target), Some(mime)) = (over, target, self.dnd.accepted.take()) else {
            offer.destroy();
            return;
        };
        let pipe = match offer.receive(mime.clone()) {
            Ok(pipe) => pipe,
            Err(e) => {
                warn!("брошенное не прочитать: {e}");
                offer.destroy();
                return;
            }
        };
        self.read_pipe(pipe, move |shell, data| {
            if data.is_some() {
                offer.finish();
            }
            offer.destroy();
            if let Some(data) = data {
                shell.dropped(id, target, &mime, &data);
            }
        });
    }
}

impl DataOfferHandler for Shell {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl DataSourceHandler for Shell {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    /// Принимающий просит данные: пишем в отдельном потоке, он может читать
    /// медленно — или это мы сами.
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        let dragged = self
            .dnd
            .out
            .as_ref()
            .filter(|o| o.source.inner() == source)
            .map(|o| &o.drag);
        let copied = self
            .dnd
            .copied
            .as_ref()
            .filter(|(s, _)| s.inner() == source)
            .map(|(_, d)| d);
        let Some(data) = dragged
            .or(copied)
            .and_then(|d| d.data_as(&mime))
            .map(<[u8]>::to_vec)
        else {
            return;
        };
        let mut file = std::fs::File::from(OwnedFd::from(pipe));
        std::thread::spawn(move || {
            if let Err(e) = file.write_all(&data) {
                debug!("перетаскиваемое не отдано: {e}");
            }
        });
    }

    /// Перетаскивание отменили — или в буфер обмена положили другое.
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.end_drag(source);
        if self
            .dnd
            .copied
            .as_ref()
            .is_some_and(|(s, _)| s.inner() == source)
        {
            self.dnd.copied = None;
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.end_drag(source);
    }

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}
