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
    shell::WaylandSurface,
};
use tracing::{debug, warn};
use vello_cpu::kurbo::Point;

use super::Panel;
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
}

struct Outgoing {
    source: DragSource,
    drag: Drag,
    icon: WlSurface,
}

impl Panel {
    /// Виджет попросил: начать перетаскивание со значком у курсора.
    pub(super) fn start_drag(&mut self, qh: &QueueHandle<Self>, drag: Drag) {
        let (Some(manager), Some(device)) = (&self.data_devices, &self.data_device) else {
            return;
        };
        let source = manager.create_drag_and_drop_source(qh, drag.mimes.iter(), DndAction::Copy);
        let icon = self.compositor.create_surface(qh);
        let now = self.now();
        let (w, h) = self.ui.drag_icon_size(&drag, now);
        let scale = self.scale;
        let (bw, bh) = (w.ceil() as i32 * scale, h.ceil() as i32 * scale);
        match self.pool.create_buffer(bw, bh, bw * 4, self.format) {
            Ok((buffer, canvas)) => {
                self.painter.begin(bw as u16, bh as u16, f64::from(scale));
                self.ui.paint_drag_icon(&mut self.painter, &drag, now);
                self.painter.finish(canvas);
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
            self.layer.wl_surface(),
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
        let ours = &offer.surface == self.layer.wl_surface();
        let mimes = offer.with_mime_types(<[String]>::to_vec);
        let now = self.now();
        let accepted = if ours {
            self.ui.drag_motion(Point::new(x, y), &mimes, now)
        } else {
            None
        };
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
        self.dirty = true;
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

    /// Взять текст из буфера обмена — для виджета `target`.
    pub(super) fn paste(&mut self, target: PasteTarget) {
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
        self.read_pipe(pipe, move |panel, data| {
            let Some(data) = data else { return };
            let text = String::from_utf8_lossy(&data);
            let now = panel.now();
            let responses: Vec<_> = panel.ui.paste(target, &text, now).into_iter().collect();
            panel.handle(responses);
            panel.update_access();
            panel.dirty = true;
        });
    }

    /// Прочитать чужую трубу понемногу в цикле событий — и отдать всё
    /// прочитанное `done` (`None` — не вышло или слишком много).
    fn read_pipe(&self, pipe: ReadPipe, done: impl FnOnce(&mut Panel, Option<Vec<u8>>) + 'static) {
        let mut data = Vec::new();
        let mut done = Some(done);
        let inserted = self.loop_handle.insert_source(pipe, move |_, file, panel| {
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
                        done(panel, data);
                    }
                    PostAction::Remove
                }
            }
        });
        if let Err(e) = inserted {
            warn!("данные не прочитать: {e}");
        }
    }

    /// Данные брошенного дошли целиком.
    fn dropped(&mut self, target: DropTarget, mime: &str, data: &[u8]) {
        let now = self.now();
        let responses: Vec<_> = self
            .ui
            .drop_data(target, mime, data, now)
            .into_iter()
            .collect();
        self.handle(responses);
        self.dirty = true;
    }
}

impl DataDeviceHandler for Panel {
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
        self.ui.drag_leave(now);
        self.dnd.accepted = None;
        self.dirty = true;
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
        let target = self.ui.drop_target(now);
        self.dirty = true;
        let (Some(target), Some(mime)) = (target, self.dnd.accepted.take()) else {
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
        self.read_pipe(pipe, move |panel, data| {
            if data.is_some() {
                offer.finish();
            }
            offer.destroy();
            if let Some(data) = data {
                panel.dropped(target, &mime, &data);
            }
        });
    }
}

impl DataOfferHandler for Panel {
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

impl DataSourceHandler for Panel {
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
