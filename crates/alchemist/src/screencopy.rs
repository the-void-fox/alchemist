//! Снимки экрана (wlr-screencopy): скриншоты (grim) и трансляция экрана в
//! браузере, OBS и звонках через xdg-desktop-portal-wlr.
//!
//! Клиент просит монитор или его часть, получает размер и формат буфера,
//! присылает буфер — Alchemist рисует в него тот же кадр, что и на монитор
//! (под блокировкой — только блокировщик). `copy` — сразу; `copy_with_damage`
//! — со следующим кадром монитора: на неподвижном экране трансляция не
//! тратит ни видеокарту, ни процессор.

use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use smithay::{
    backend::{
        allocator::{Buffer as _, Fourcc},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            element::RenderElement,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::Output,
    reexports::{
        rustix::time::{ClockId, clock_gettime},
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_shm},
        },
    },
    utils::{Buffer, Logical, Rectangle, Size},
    wayland::{
        dmabuf::get_dmabuf,
        shm::{with_buffer_contents, with_buffer_contents_mut},
    },
};
use tracing::warn;

use crate::{backend::BACKGROUND, permissions, state::Alchemist};

/// Формат буфера в памяти: так glReadPixels отдаёт пиксели на любой
/// видеокарте, без перестановки каналов.
const SHM_FORMAT: wl_shm::Format = wl_shm::Format::Xbgr8888;
const DMABUF_FORMAT: Fourcc = Fourcc::Xrgb8888;

#[derive(Default)]
pub struct Screencopy {
    /// Ждут следующего кадра своего монитора.
    pending: Vec<Copy>,
}

impl Screencopy {
    /// Кому глобал виден — решает `[permissions] screencopy`.
    pub fn new(dh: &DisplayHandle, permissions: permissions::Shared) -> Self {
        let filter = Box::new(permissions::screencopy_filter(permissions));
        dh.create_global::<Alchemist, ZwlrScreencopyManagerV1, Filter>(3, filter);
        Self::default()
    }
}

/// Видит ли программа глобал.
type Filter = Box<dyn Fn(&Client) -> bool + Send + Sync>;

/// Что снимать: монитор и часть его буфера.
#[derive(Clone)]
struct Target {
    output: Output,
    region: Rectangle<i32, Buffer>,
    /// Весь монитор: такой снимок можно рисовать прямо в dmabuf клиента.
    full: bool,
}

pub struct FrameData {
    target: Option<Target>,
    cursor: bool,
    used: AtomicBool,
}

struct Copy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    target: Target,
    cursor: bool,
    damage: bool,
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, Filter> for Alchemist {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &Filter,
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, allowed: &Filter) -> bool {
        allowed(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Alchemist {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (
                frame,
                overlay_cursor,
                output,
                Some(Rectangle::<i32, Logical>::new(
                    (x, y).into(),
                    (width, height).into(),
                )),
            ),
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        let target = target(&output, region);
        let frame = data_init.init(
            frame,
            FrameData {
                target: target.clone(),
                cursor: cursor != 0,
                used: AtomicBool::new(false),
            },
        );
        let Some(target) = target else {
            frame.failed();
            return;
        };
        let size = target.region.size;
        frame.buffer(SHM_FORMAT, size.w as u32, size.h as u32, size.w as u32 * 4);
        if frame.version() >= 3 {
            if target.full {
                frame.linux_dmabuf(DMABUF_FORMAT as u32, size.w as u32, size.h as u32);
            }
            frame.buffer_done();
        }
    }
}

/// Часть буфера монитора, которую просят снять. Буфер — в том положении,
/// в каком его получает монитор; повернуть картинку клиент умеет сам.
fn target(output: &WlOutput, region: Option<Rectangle<i32, Logical>>) -> Option<Target> {
    let output = Output::from_resource(output)?;
    let mode = output.current_mode()?;
    let full = Rectangle::<i32, Buffer>::from_size(Size::from((mode.size.w, mode.size.h)));
    let Some(region) = region else {
        return Some(Target {
            output,
            region: full,
            full: true,
        });
    };
    // Область задана на экране, как его видит человек: в буфер — обратным
    // поворотом.
    let transform = output.current_transform();
    let scale = output.current_scale().fractional_scale();
    let screen = transform.transform_size(mode.size);
    let physical = region
        .to_f64()
        .to_physical(scale)
        .to_i32_round::<i32>()
        .intersection(Rectangle::from_size(screen))?;
    let rect = transform.invert().transform_rect_in(physical, &screen);
    let region = Rectangle::<i32, Buffer>::new(
        (rect.loc.x, rect.loc.y).into(),
        (rect.size.w, rect.size.h).into(),
    )
    .intersection(full)?;
    (!region.is_empty()).then_some(Target {
        output,
        full: region == full,
        region,
    })
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Alchemist {
    fn request(
        state: &mut Self,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            zwlr_screencopy_frame_v1::Request::Destroy => {
                state.screencopy.pending.retain(|c| &c.frame != frame);
                return;
            }
            _ => return,
        };
        if data.used.swap(true, Ordering::Relaxed) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "кадр уже снят",
            );
            return;
        }
        let Some(target) = data.target.clone() else {
            frame.failed();
            return;
        };
        if let Err(e) = check_buffer(&buffer, &target) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                e.to_string(),
            );
            return;
        }
        let copy = Copy {
            frame: frame.clone(),
            buffer,
            target,
            cursor: data.cursor,
            damage,
        };
        if damage {
            state.screencopy.pending.push(copy);
        } else {
            state.capture(copy);
        }
    }
}

/// Буфер клиента подходит: тот размер и формат, что ему назвали.
fn check_buffer(buffer: &WlBuffer, target: &Target) -> Result<()> {
    let size = target.region.size;
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        if !target.full {
            bail!("dmabuf — только для монитора целиком");
        }
        let got = dmabuf.size();
        if (got.w, got.h) != (size.w, size.h) {
            bail!("dmabuf {}×{}, нужен {}×{}", got.w, got.h, size.w, size.h);
        }
        return Ok(());
    }
    with_buffer_contents(buffer, |_, len, data| {
        if data.format != SHM_FORMAT && data.format != wl_shm::Format::Abgr8888 {
            bail!("формат {:?}, нужен {:?}", data.format, SHM_FORMAT);
        }
        if (data.width, data.height) != (size.w, size.h) || data.stride < size.w * 4 {
            bail!(
                "буфер {}×{}, нужен {}×{}",
                data.width,
                data.height,
                size.w,
                size.h
            );
        }
        let end = data.offset as usize + data.stride as usize * size.h as usize;
        if end > len {
            bail!("буфер короче своего размера");
        }
        Ok(())
    })
    .map_err(|_| anyhow!("ни shm, ни dmabuf"))?
}

impl Alchemist {
    /// Монитор нарисовал новый кадр: снять его для тех, кто ждал.
    pub fn serve_screencopy(&mut self, output: &Output) {
        if !self
            .screencopy
            .pending
            .iter()
            .any(|c| &c.target.output == output)
        {
            return;
        }
        let (now, later) = std::mem::take(&mut self.screencopy.pending)
            .into_iter()
            .partition(|c| &c.target.output == output);
        self.screencopy.pending = later;
        for copy in now {
            self.capture(copy);
        }
    }

    /// Монитор отключён: кадра, которого ждали, не будет.
    pub fn screencopy_output_gone(&mut self, output: &Output) {
        self.screencopy.pending.retain(|copy| {
            let gone = &copy.target.output == output;
            if gone {
                copy.frame.failed();
            }
            !gone
        });
    }

    fn capture(&mut self, copy: Copy) {
        if !copy.frame.is_alive() {
            return;
        }
        let Copy {
            frame,
            buffer,
            target,
            cursor,
            damage,
        } = copy;
        let known = self.space.outputs().any(|o| o == &target.output);
        let result = if known {
            self.render_capture(&target.output, cursor, target.region, &buffer)
        } else {
            Err(anyhow!("монитор отключён"))
        };
        match result {
            Ok(()) => {
                frame.flags(Flags::empty());
                if damage {
                    let size = target.region.size;
                    frame.damage(0, 0, size.w as u32, size.h as u32);
                }
                let time = clock_gettime(ClockId::Monotonic);
                let seconds = time.tv_sec as u64;
                frame.ready((seconds >> 32) as u32, seconds as u32, time.tv_nsec as u32);
            }
            Err(e) => {
                warn!("снимок экрана: {e:#}");
                frame.failed();
            }
        }
    }
}

/// Нарисовать кадр монитора в буфер клиента.
///
/// Строки — сверху вниз, как их получает монитор: Smithay рисует в текстуру
/// так же, как на экран, и Y_INVERT не нужен, хоть `flipped()` у прочитанного
/// кадра и говорит обратное (он не знает, как кадр рисовали).
pub fn render<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    output: &Output,
    elements: &[E],
    region: Rectangle<i32, Buffer>,
    buffer: &WlBuffer,
) -> Result<()> {
    let mode = output.current_mode().context("монитор без режима")?;
    let scale = output.current_scale().fractional_scale();
    let mut tracker = OutputDamageTracker::new(mode.size, scale, output.current_transform());

    // Трансляция: сразу в память видеокарты клиента, без копий.
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        let mut dmabuf = dmabuf.clone();
        let mut framebuffer = renderer.bind(&mut dmabuf)?;
        let rendered = tracker
            .render_output(renderer, &mut framebuffer, 0, elements, BACKGROUND)
            .map_err(|e| anyhow!("{e:?}"))?;
        rendered
            .sync
            .wait()
            .map_err(|e| anyhow!("ожидание кадра: {e:?}"))?;
        return Ok(());
    }

    // Скриншот: нарисовать у себя и прочитать в память клиента.
    let size = Size::<i32, Buffer>::from((mode.size.w, mode.size.h));
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, size)?;
    let mut framebuffer = renderer.bind(&mut texture)?;
    tracker
        .render_output(renderer, &mut framebuffer, 0, elements, BACKGROUND)
        .map_err(|e| anyhow!("{e:?}"))?;
    let mapping = renderer.copy_framebuffer(&framebuffer, region, Fourcc::Abgr8888)?;
    let pixels = renderer.map_texture(&mapping)?;
    let row = region.size.w as usize * 4;
    let rows = region.size.h as usize;
    if pixels.len() < row * rows {
        bail!("видеокарта отдала меньше, чем просили");
    }
    with_buffer_contents_mut(buffer, |ptr, len, data| {
        let stride = data.stride as usize;
        let offset = data.offset as usize;
        if offset + stride * rows > len {
            return Err(anyhow!("буфер короче своего размера"));
        }
        for y in 0..rows {
            let source = &pixels[y * row..(y + 1) * row];
            // SAFETY: границы проверены выше; пиксели — свой буфер видеокарты,
            // с памятью клиента он не пересекается.
            unsafe {
                std::ptr::copy_nonoverlapping(source.as_ptr(), ptr.add(offset + y * stride), row);
            }
        }
        Ok(())
    })
    .map_err(|e| anyhow!("буфер клиента: {e:?}"))??;
    Ok(())
}
