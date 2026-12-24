//! Снимки экрана (wlr-screencopy): скриншоты (grim) и трансляция экрана в
//! браузере, OBS и звонках через xdg-desktop-portal-wlr.
//!
//! Клиент просит монитор или его часть, получает размер и формат буфера,
//! присылает буфер — Alchemist рисует в него тот же кадр, что и на монитор
//! (под блокировкой — только блокировщик). `copy` — сразу; `copy_with_damage`
//! — со следующим кадром монитора: на неподвижном экране трансляция не
//! тратит ни видеокарту, ни процессор.
//!
//! Кому можно — `[permissions] screencopy`. Программы нет в списке — её снимок
//! ждёт, пока дополнение (плагин `ask`) спросит человека.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use alchemist_api::{Permission, PermissionRequest};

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
        calloop::timer::{TimeoutAction, Timer},
        rustix::time::{ClockId, clock_gettime},
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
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

use crate::{
    backend::BACKGROUND,
    permissions::{self, Access},
    state::{Alchemist, ClientState},
};

/// Разрешили — ждём, пока окно с вопросом уйдёт с экрана: на снимке ему не
/// место. Проверяем через столько и не дольше `SETTLE_CHECKS` раз.
const SETTLE: Duration = Duration::from_millis(50);
const SETTLE_CHECKS: u32 = 40;

/// Формат буфера в памяти: так glReadPixels отдаёт пиксели на любой
/// видеокарте, без перестановки каналов.
const SHM_FORMAT: wl_shm::Format = wl_shm::Format::Xbgr8888;
const DMABUF_FORMAT: Fourcc = Fourcc::Xrgb8888;

#[derive(Default)]
pub struct Screencopy {
    /// Ждут следующего кадра своего монитора.
    pending: Vec<Copy>,
    /// Ждут ответа, можно ли.
    asked: Vec<Asked>,
    last_ask: u64,
}

/// Программа, о которой спрашивают, и её снимки.
struct Asked {
    id: u64,
    client: Client,
    copies: Vec<Copy>,
    /// Дополнение, которое взялось ответить. `None` — ещё решает.
    plugin: Option<&'static str>,
    /// Разрешено, ждём чистого экрана.
    allowed: bool,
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
        client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            // Уборка — в `destroyed`.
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
        state.admit(client, copy);
    }

    /// Кадр больше не нужен или программа отключилась.
    fn destroyed(state: &mut Self, _: ClientId, frame: &ZwlrScreencopyFrameV1, _: &FrameData) {
        state.screencopy.pending.retain(|c| &c.frame != frame);
        let Some(i) = (state.screencopy.asked.iter())
            .position(|a| a.copies.iter().any(|c| &c.frame == frame))
        else {
            return;
        };
        let asked = &mut state.screencopy.asked[i];
        asked.copies.retain(|c| &c.frame != frame);
        if asked.copies.is_empty() {
            let gone = state.screencopy.asked.remove(i);
            if let Some(plugin) = gone.plugin.filter(|_| !gone.allowed) {
                state.one(plugin, |e, core| e.permission_withdrawn(gone.id, core));
            }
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
    /// Можно — снять, нельзя — отказать, неизвестно — спросить.
    fn admit(&mut self, client: &Client, copy: Copy) {
        let data = client.get_data::<ClientState>();
        let program = data.and_then(|d| d.identity.executable());
        let (allowed, never) = (self.permissions.read()).map_or((false, true), |p| {
            let never = p.screencopy == Access::All(false);
            (p.screencopy.allows(program), never)
        });
        if never {
            return copy.frame.failed();
        }
        let asked = &mut self.screencopy.asked;
        if let Some(asked) = asked.iter_mut().find(|a| &a.client == client) {
            return asked.copies.push(copy);
        }
        if allowed || data.is_some_and(|d| d.screen_granted.load(Ordering::Relaxed)) {
            return self.start_copy(copy);
        }
        let program = program.map(str::to_owned);
        self.screencopy.last_ask += 1;
        let id = self.screencopy.last_ask;
        self.screencopy.asked.push(Asked {
            id,
            client: client.clone(),
            copies: vec![copy],
            plugin: None,
            allowed: false,
        });
        let request = PermissionRequest {
            id,
            what: Permission::Screen,
            program,
        };
        let plugin = self.ask(|e, core| {
            let plugin = core.calling;
            e.permission_asked(&request, core)
                .then_some(plugin)
                .flatten()
        });
        if plugin.is_none() {
            let program = request.program.as_deref().unwrap_or("?");
            warn!("{program}: снимать экран не дано ([permissions] screencopy), спросить некому");
            return self.answer_screen(id, false);
        }
        // Могли ответить сразу: тогда вопроса уже нет.
        if let Some(asked) = self.screencopy.asked.iter_mut().find(|a| a.id == id) {
            asked.plugin = plugin;
        }
    }

    fn start_copy(&mut self, copy: Copy) {
        if copy.damage {
            self.screencopy.pending.push(copy);
        } else {
            self.capture(copy);
        }
    }

    /// Ответ на вопрос `id`. Ответили сразу, без окна — снимаем сразу.
    pub fn answer_screen(&mut self, id: u64, allow: bool) {
        let asked = &mut self.screencopy.asked;
        let Some(i) = asked.iter().position(|a| a.id == id && !a.allowed) else {
            return;
        };
        if !allow {
            for copy in asked.remove(i).copies {
                copy.frame.failed();
            }
            return;
        }
        if let Some(data) = asked[i].client.get_data::<ClientState>() {
            data.screen_granted.store(true, Ordering::Relaxed);
        }
        asked[i].allowed = true;
        if asked[i].plugin.is_none() {
            return self.settled(id);
        }
        let mut checks = 0;
        let timer = Timer::from_duration(SETTLE);
        let added = self.loop_handle.insert_source(timer, move |_, _, state| {
            checks += 1;
            if checks < SETTLE_CHECKS && state.layers_leaving() {
                return TimeoutAction::ToDuration(SETTLE);
            }
            state.settled(id);
            TimeoutAction::Drop
        });
        if let Err(e) = added {
            warn!("таймер снимка: {e}");
            self.settled(id);
        }
    }

    /// Вопрос с экрана ушёл: снять всё, что ждало.
    fn settled(&mut self, id: u64) {
        let asked = &mut self.screencopy.asked;
        if let Some(i) = asked.iter().position(|a| a.id == id) {
            for copy in asked.remove(i).copies {
                self.start_copy(copy);
            }
            self.queue_redraw();
        }
    }

    /// Плагин выключили: на его вопросы отвечать некому.
    pub fn screen_asker_gone(&mut self, plugin: &str) {
        let ids: Vec<u64> = (self.screencopy.asked.iter())
            .filter(|a| a.plugin == Some(plugin) && !a.allowed)
            .map(|a| a.id)
            .collect();
        for id in ids {
            self.answer_screen(id, false);
        }
    }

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
