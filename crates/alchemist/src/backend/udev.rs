//! Свой вывод на мониторы: картинка через DRM/KMS, ввод через libinput.
//! Видеокарту и устройства ввода открывает сессия libseat (logind или
//! seatd), поэтому root не нужен. По мотивам anvil из Smithay (MIT);
//! упрощено до одной видеокарты.
//!
//! Кадр рисуется, только когда что-то изменилось (`queue_redraw`), и не
//! чаще, чем монитор их показывает: следующий — после VBlank предыдущего.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    backend::{
        allocator::{
            Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmError, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode,
            VrrSupport,
            compositor::{FrameError, FrameFlags, RenderFrameError},
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDevice, EGLDisplay, context::ContextPriority},
        input::InputEvent,
        input::KeyState,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            ImportMemWl,
            element::{
                Kind,
                memory::MemoryRenderBufferRenderElement,
                render_elements,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            gles::GlesRenderer,
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, primary_gpu},
    },
    desktop::utils::OutputPresentationFeedback,
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    output::{Mode as WlMode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            EventLoop, InsertError, LoopHandle, RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device as ControlDevice, Mode as DrmMode, ModeTypeFlags, connector, crtc},
        input::{self, Libinput},
        rustix::fs::OFlags,
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as Presented,
        wayland_server::{backend::GlobalId, protocol::wl_buffer::WlBuffer},
    },
    utils::{Buffer, Clock, DeviceFd, IsAlive, Monotonic, Point, Rectangle, Scale, Size},
    wayland::{
        compositor::with_states,
        dmabuf::DmabufGlobal,
        drm_syncobj::{DrmSyncobjState, supports_syncobj_eventfd},
        presentation::Refresh,
    },
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};
use tracing::{debug, info, warn};

use super::{BACKGROUND, Backend, WindowElement, cursor::Cursors};
use crate::{
    config::{AccelProfile, ModeSpec, OutputConfig},
    outputs::{self, Placed},
    state::Alchemist,
};

/// Насколько далеко от монитора может быть точка курсора, чтобы его
/// картинка ещё заходила на монитор, в логических пикселях.
const CURSOR_REACH: f64 = 128.0;

/// Форматы кадра: 8 бит на канал, их умеет любая видеокарта.
const COLOR_FORMATS: [Fourcc; 4] = [
    Fourcc::Xrgb8888,
    Fourcc::Xbgr8888,
    Fourcc::Argb8888,
    Fourcc::Abgr8888,
];

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
/// Что едет с кадром до VBlank: кому сказать, что он показан.
type Feedback = Option<OutputPresentationFeedback>;

render_elements! {
    OutputElement<=GlesRenderer>;
    Window = WindowElement,
    // Картинка курсора от программы.
    Surface = WaylandSurfaceRenderElement<GlesRenderer>,
    Cursor = MemoryRenderBufferRenderElement<GlesRenderer>,
}

pub struct Udev {
    session: LibSeatSession,
    libinput: Libinput,
    /// Подключённые мыши и клавиатуры: им настройки `[input]` на ходу.
    devices: Vec<input::Device>,
    manager: DrmOutputManager<Allocator, Exporter, Feedback, DrmDeviceFd>,
    scanner: DrmScanner,
    renderer: GlesRenderer,
    surfaces: HashMap<crtc::Handle, Surface>,
    /// Подключены, но выключены в `[outputs]`.
    dark: HashMap<crtc::Handle, Dark>,
    cursors: Cursors,
    /// Отрисовка уже стоит в цикле событий.
    render_scheduled: bool,
    /// Мониторы погашены (бездействие или screen-off): не рисуем.
    powered_off: bool,
    _dmabuf_global: DmabufGlobal,
}

/// Выключенный монитор: чем его включить.
#[derive(Clone)]
struct Dark {
    connector: connector::Info,
    make: String,
    model: String,
}

impl Dark {
    fn name(&self) -> String {
        connector_name(&self.connector)
    }

    /// Под этим именем он может быть в `[outputs]`.
    fn joined(&self) -> String {
        outputs::joined(&self.make, &self.model)
    }
}

/// Включённый монитор.
struct Surface {
    output: Output,
    /// Он же, если выключат.
    dark: Dark,
    /// Переменная частота: `None` — монитор не умеет.
    vrr: Option<bool>,
    global: GlobalId,
    /// Разъём: по нему мониторы без места в конфиге стоят в одном порядке.
    connector: connector::Handle,
    modes: Vec<DrmMode>,
    drm: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>,
    redraw: Redraw,
    /// Кадр вышел пустым, VBlank не будет, а окна ждут сигнала рисовать
    /// дальше: этот таймер подаёт его через время одного кадра.
    frame_timer: Option<RegistrationToken>,
}

/// Чем кончилась отрисовка монитора.
enum Rendered {
    /// Кадр ушёл на экран.
    Shown,
    /// Показывать нечего: ничего не изменилось или кадр не вышел.
    Empty,
    /// Видеокарта не приняла кадр; попробовать ещё раз через кадр.
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Redraw {
    /// Рисовать нечего.
    Idle,
    /// Кадр нарисуется на ближайшем витке цикла событий.
    Queued,
    /// Кадр отдан монитору, ждём VBlank. `again` — пока ждали, что-то
    /// изменилось: сразу после VBlank нужен следующий.
    Waiting { again: bool },
}

impl Udev {
    pub fn renderer(&mut self) -> &mut GlesRenderer {
        &mut self.renderer
    }

    pub fn queue_redraw(&mut self, handle: &LoopHandle<'static, Alchemist>) {
        if self.powered_off {
            return;
        }
        let mut queued = false;
        for surface in self.surfaces.values_mut() {
            surface.redraw = match surface.redraw {
                Redraw::Idle | Redraw::Queued => {
                    queued = true;
                    Redraw::Queued
                }
                Redraw::Waiting { .. } => Redraw::Waiting { again: true },
            };
        }
        // И уже стоявшие в очереди: кадр, запрошенный на паузе (другая
        // консоль), не рисовался и ждёт до сих пор.
        if queued {
            self.schedule(handle);
        }
    }

    fn schedule(&mut self, handle: &LoopHandle<'static, Alchemist>) {
        if !self.render_scheduled {
            self.render_scheduled = true;
            handle.insert_idle(|state| state.render_queued());
        }
    }

    pub fn powered_off(&self) -> bool {
        self.powered_off
    }

    /// Погасить мониторы (DPMS off) или зажечь. Зажжённые рисуются заново
    /// целиком: что было на экране до погашения, видеокарта уже забыла.
    pub fn set_power(&mut self, on: bool, handle: &LoopHandle<'static, Alchemist>) {
        if self.powered_off != on {
            return;
        }
        self.powered_off = !on;
        for surface in self.surfaces.values_mut() {
            if let Some(token) = surface.frame_timer.take() {
                handle.remove(token);
            }
            surface.redraw = Redraw::Idle;
            if on {
                surface.drm.reset_buffers();
            } else if let Err(e) = surface.drm.with_compositor(|c| c.clear()) {
                warn!("{}: не погас: {e}", surface.output.name());
            }
        }
    }

    /// Режимы монитора, как их записать в конфиг, без повторов.
    pub fn modes(&self, output: &Output) -> Vec<String> {
        let surface = self.surfaces.values().find(|s| s.output == *output);
        surface.map_or_else(Vec::new, |s| written(&s.modes))
    }

    pub fn vrr(&self, output: &Output) -> Option<bool> {
        self.surfaces.values().find(|s| s.output == *output)?.vrr
    }

    /// Выключенные: разъём, модель и режимы.
    pub fn dark(&self) -> Vec<(String, String, Vec<String>)> {
        let mut dark: Vec<_> = (self.dark.values())
            .map(|d| (d.name(), d.joined(), written(d.connector.modes())))
            .collect();
        dark.sort();
        dark
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Err(e) = self.session.change_vt(vt) {
            warn!("консоль {vt}: {e}");
        }
    }
}

/// Режимы, как их записать в конфиг, без повторов.
fn written(modes: &[DrmMode]) -> Vec<String> {
    let mut out = Vec::new();
    for mode in modes {
        let mode = outputs::spec(WlMode::from(*mode)).to_string();
        if !out.contains(&mode) {
            out.push(mode);
        }
    }
    out
}

fn connector_name(connector: &connector::Info) -> String {
    let kind = connector.interface().as_str();
    format!("{kind}-{}", connector.interface_id())
}

/// EDID монитора: свойство разъёма, которое заполняет ядро.
fn edid(device: &impl ControlDevice, connector: connector::Handle) -> Option<Vec<u8>> {
    let props = device.get_properties(connector).ok()?;
    let (info, value) = (props.into_iter())
        .filter_map(|(handle, value)| Some((device.get_property(handle).ok()?, value)))
        .find(|(info, _)| info.name().to_bytes() == b"EDID")?;
    let blob = info.value_type().convert_value(value).as_blob()?;
    device.get_property_blob(blob).ok()
}

pub fn init(event_loop: &mut EventLoop<'static, Alchemist>, state: &mut Alchemist) -> Result<()> {
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| {
        anyhow!(
            "сессия libseat: {e}. Запускать с текстовой консоли (TTY), где есть сеанс logind или seatd"
        )
    })?;
    let seat = session.seat();

    // Видеокарта: та, что вывела картинку при загрузке.
    let udev = UdevBackend::new(&seat).context("udev")?;
    let path = match primary_gpu(&seat).context("поиск видеокарты")? {
        Some(path) => path,
        None => udev
            .device_list()
            .next()
            .map(|(_, path)| path.to_owned())
            .context("видеокарта не найдена")?,
    };
    let node = DrmNode::from_path(&path).with_context(|| path.display().to_string())?;
    let fd = session
        .open(
            &path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, drm_events) = DrmDevice::new(fd.clone(), true).context("DRM")?;
    let syncobj_fd = fd.clone();
    let gbm = GbmDevice::new(fd).context("GBM")?;

    // SAFETY: EGLDisplay создаётся только здесь, сторонний код дисплеи EGL
    // не открывает и не закрывает.
    let display = unsafe { EGLDisplay::new(gbm.clone()) }.context("EGL")?;
    let render_node = match EGLDevice::device_for_display(&display) {
        Ok(device) => {
            if device.is_software() {
                warn!("EGL рисует процессором (llvmpipe): будет медленно");
            }
            device.try_get_render_node().ok().flatten()
        }
        Err(e) => {
            warn!("EGL-устройство: {e}");
            None
        }
    };
    let context = EGLContext::new_with_priority(&display, ContextPriority::High).context("EGL")?;
    // SAFETY: контекст новый и ни в каком другом потоке не активен.
    let renderer = unsafe { GlesRenderer::new(context) }.context("OpenGL ES")?;
    info!(
        "видеокарта {} (render node {})",
        path.display(),
        render_node.map_or("нет".into(), |n| n.to_string())
    );

    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();
    let manager = DrmOutputManager::new(
        drm,
        GbmAllocator::new(
            gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        ),
        // Буферы программ с этой же видеокарты монитор может показывать
        // напрямую, без копирования в кадр.
        GbmFramebufferExporter::new(gbm.clone(), render_node),
        Some(gbm),
        COLOR_FORMATS,
        render_formats,
    );

    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| anyhow!("libinput: место {seat}"))?;

    state.shm_state.update_formats(renderer.shm_formats());
    let dmabuf_global = super::dmabuf_global(&renderer, state);
    state.backend = Some(Backend::Udev(Box::new(Udev {
        session,
        libinput: libinput.clone(),
        devices: Vec::new(),
        manager,
        scanner: DrmScanner::new(),
        renderer,
        surfaces: HashMap::new(),
        dark: HashMap::new(),
        cursors: Cursors::load(),
        render_scheduled: false,
        powered_off: false,
        _dmabuf_global: dmabuf_global,
    })));
    if !state.render.explicit_sync {
        info!("явная синхронизация выключена: [render] explicit-sync = false");
    } else if supports_syncobj_eventfd(&syncobj_fd) {
        state.syncobj_state = Some(DrmSyncobjState::new::<Alchemist>(
            &state.display_handle,
            syncobj_fd,
        ));
        info!("явная синхронизация (linux-drm-syncobj) включена");
    } else {
        info!("явной синхронизации нет: драйвер не умеет syncobj eventfd");
    }

    let handle = event_loop.handle();
    handle
        .insert_source(drm_events, |event, meta, state| match event {
            DrmEvent::VBlank(crtc) => state.vblank(crtc, meta.take()),
            DrmEvent::Error(e) => warn!("DRM: {e}"),
        })
        .map_err(source)?;
    handle
        .insert_source(
            LibinputInputBackend::new(libinput),
            |mut event, _, state| {
                match &mut event {
                    InputEvent::DeviceAdded { device } => {
                        state.configure_device(device);
                        if let Some(Backend::Udev(udev)) = &mut state.backend {
                            udev.devices.push(device.clone());
                        }
                    }
                    InputEvent::DeviceRemoved { device } => {
                        if let Some(Backend::Udev(udev)) = &mut state.backend {
                            udev.devices.retain(|d| d != device);
                        }
                    }
                    _ => {}
                }
                state.process_input_event(event)
            },
        )
        .map_err(source)?;
    handle
        .insert_source(notifier, |event, _, state| match event {
            SessionEvent::PauseSession => state.pause(),
            SessionEvent::ActivateSession => state.resume(),
        })
        .map_err(source)?;
    let card = node.dev_id();
    handle
        .insert_source(udev, move |event, _, state| match event {
            // Монитор подключили или отключили.
            UdevEvent::Changed { device_id } if device_id == card => state.scan_outputs(),
            UdevEvent::Added { path, .. } => {
                info!(
                    "видеокарта {}: пока Alchemist работает с одной",
                    path.display()
                )
            }
            UdevEvent::Removed { device_id } if device_id == card => {
                warn!("видеокарта пропала; мониторы погаснут")
            }
            _ => {}
        })
        .map_err(source)?;

    state.scan_outputs();
    if state.space.outputs().next().is_none() {
        warn!("ни один монитор не включился");
    }
    // Курсор — в середину монитора в фокусе.
    if let Some(a) = state.monitors.focused().map(|m| m.area) {
        let center = (a.x as f64 + a.w as f64 / 2.0, a.y as f64 + a.h as f64 / 2.0);
        state
            .seat
            .get_pointer()
            .unwrap()
            .set_location(center.into());
    }
    Ok(())
}

fn source<T>(e: InsertError<T>) -> anyhow::Error {
    anyhow!("цикл событий: {}", e.error)
}

/// Что нужно знать о режиме монитора, чтобы его выбрать.
#[derive(Clone, Copy, Debug)]
struct ModeInfo {
    size: (u16, u16),
    /// В миллигерцах.
    refresh: i32,
    preferred: bool,
}

impl From<&DrmMode> for ModeInfo {
    fn from(mode: &DrmMode) -> Self {
        Self {
            size: mode.size(),
            refresh: WlMode::from(*mode).refresh,
            preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
        }
    }
}

/// Номер режима монитора: из конфига или предпочтительного. С частотой из
/// конфига — ближайшей к ней, без частоты — самой высокой.
fn pick_mode(modes: &[ModeInfo], want: Option<ModeSpec>, name: &str) -> Option<usize> {
    if let Some(want) = want {
        let fits = || {
            modes
                .iter()
                .enumerate()
                .filter(|(_, m)| m.size == (want.width, want.height))
        };
        let found = match want.refresh {
            Some(hz) => fits().min_by_key(|(_, m)| (m.refresh - hz).abs()),
            None => fits().max_by_key(|(_, m)| m.refresh),
        };
        match found {
            Some((i, mode)) => {
                if let Some(hz) = want.refresh
                    && (mode.refresh - hz).abs() > 500
                {
                    warn!(
                        "{name}: частоты {want} нет, беру {:.3} Гц",
                        mode.refresh as f64 / 1000.0
                    );
                }
                return Some(i);
            }
            None => warn!("{name}: режима {want} нет; беру предпочтительный"),
        }
    }
    let preferred = modes.iter().position(|m| m.preferred);
    preferred.or((!modes.is_empty()).then_some(0))
}

impl Alchemist {
    /// Найти мониторы: новые включить, отключённые убрать.
    pub fn scan_outputs(&mut self) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let scan = match udev.scanner.scan_connectors(udev.manager.device()) {
            Ok(scan) => scan,
            Err(e) => {
                warn!("разъёмы видеокарты: {e}");
                return;
            }
        };
        for event in scan {
            match event {
                DrmScanEvent::Connected {
                    connector,
                    crtc: Some(crtc),
                } => self.connector_found(connector, crtc),
                DrmScanEvent::Connected {
                    connector,
                    crtc: None,
                } => warn!(
                    "{}-{}: у видеокарты не хватает CRTC на ещё один монитор",
                    connector.interface().as_str(),
                    connector.interface_id()
                ),
                DrmScanEvent::Disconnected {
                    crtc: Some(crtc), ..
                } => {
                    if let Some(Backend::Udev(udev)) = &mut self.backend {
                        udev.dark.remove(&crtc);
                    }
                    self.connector_disconnected(crtc);
                }
                DrmScanEvent::Disconnected { .. } => {}
            }
        }
        // Пока мониторы были погашены или не наши, конфиг мог поменяться.
        self.apply_outputs();
        self.relayout();
        self.queue_redraw();
    }

    /// `[outputs]` поменялись: применить на ходу.
    pub fn configure_outputs(&mut self, config: BTreeMap<String, OutputConfig>) {
        self.outputs = config;
        self.apply_outputs();
    }

    /// Вложенный режим: режим и место окна решает внешний композитор.
    fn apply_window(&mut self, output: Output) {
        let own = outputs::config_for(&self.outputs, &output.name(), &outputs::model(&output));
        let transform = outputs::transform(own.transform);
        if output.current_scale().fractional_scale() != own.scale
            || output.current_transform() != transform
        {
            let scale = outputs::scale(own.scale);
            output.change_current_state(None, Some(transform), Some(scale), None);
            self.monitor_changed(&output);
        }
    }

    /// Привести мониторы к `[outputs]`. Погашенные и на чужой консоли не
    /// трогает: их черёд — когда зажгутся или вернутся.
    pub fn apply_outputs(&mut self) {
        let udev = match &mut self.backend {
            Some(Backend::Udev(udev)) => udev,
            Some(Backend::Winit(winit)) => {
                let output = winit.output().clone();
                return self.apply_window(output);
            }
            None => return,
        };
        if udev.powered_off || !udev.session.is_active() {
            return;
        }
        self.switch_outputs();
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let Udev {
            surfaces, renderer, ..
        } = &mut **udev;
        let config = &self.outputs;
        let mut changed: Vec<Output> = Vec::new();
        let mut switched = false;
        let mut paced = false;
        for surface in surfaces.values_mut() {
            let output = &surface.output;
            let name = output.name();
            let config = outputs::config_for(config, &name, &surface.dark.joined());
            let infos: Vec<ModeInfo> = surface.modes.iter().map(ModeInfo::from).collect();
            let mode = pick_mode(&infos, config.mode, &name).map(|i| surface.modes[i]);
            if let Some(mode) = mode.filter(|m| Some(WlMode::from(*m)) != output.current_mode()) {
                let elements = DrmOutputRenderElements::<_, OutputElement>::default();
                match surface.drm.use_mode(mode, renderer, &elements) {
                    Ok(()) => {
                        let mode = WlMode::from(mode);
                        info!("{name}: режим {}", outputs::spec(mode));
                        output.change_current_state(Some(mode), None, None, None);
                        changed.push(output.clone());
                        switched = true;
                    }
                    Err(e) => warn!("{name}: режим не сменить, остаётся прежний: {e}"),
                }
            }
            let transform = outputs::transform(config.transform);
            if output.current_scale().fractional_scale() != config.scale
                || output.current_transform() != transform
            {
                let scale = outputs::scale(config.scale);
                output.change_current_state(None, Some(transform), Some(scale), None);
                changed.push(output.clone());
            }
            if surface.vrr.is_some_and(|on| on != config.vrr) {
                match (surface.drm).with_compositor(|c| c.use_vrr(config.vrr)) {
                    Ok(()) => {
                        let how = if config.vrr {
                            "переменная"
                        } else {
                            "постоянная"
                        };
                        info!("{name}: частота {how}");
                        surface.vrr = Some(config.vrr);
                        // Уйдёт вместе с кадром, а он может быть и пустым.
                        surface.drm.reset_buffers();
                        paced = true;
                    }
                    Err(e) => warn!("{name}: vrr не переключить: {e}"),
                }
            }
        }
        if switched {
            // Смена режима могла перерисовать и соседей: ждать прежних
            // VBlank нельзя, их может не быть.
            for surface in surfaces.values_mut() {
                if let Some(timer) = surface.frame_timer.take() {
                    self.loop_handle.remove(timer);
                }
                surface.redraw = Redraw::Idle;
                surface.drm.reset_buffers();
            }
        }

        let mut row: Vec<&Surface> = surfaces.values().collect();
        row.sort_by_key(|s| u32::from(s.connector));
        let (row, wanted): (Vec<Output>, Vec<Placed>) = (row.into_iter())
            .map(|s| {
                let own = outputs::config_for(config, &s.output.name(), &s.dark.joined());
                let at = own.position;
                let placed = Placed {
                    size: logical_size(&s.output),
                    at: at.map(|[x, y]| (x, y)),
                };
                (s.output.clone(), placed)
            })
            .unzip();
        for (output, at) in row.into_iter().zip(outputs::place(&wanted)) {
            if output.current_location() != at.into() {
                output.change_current_state(None, None, None, Some(at.into()));
                self.space.map_output(&output, at);
                changed.push(output);
            }
        }
        let mut told: Vec<Output> = Vec::new();
        for output in changed {
            if !told.contains(&output) {
                self.monitor_changed(&output);
                told.push(output);
            }
        }
        if paced {
            self.queue_redraw();
        }
    }

    /// Включить и выключить мониторы по `enabled`. Сначала включить: совсем
    /// без мониторов окнам некуда деться.
    fn switch_outputs(&mut self) {
        let Some(Backend::Udev(udev)) = &self.backend else {
            return;
        };
        let mut all: Vec<(crtc::Handle, Dark, bool)> = (udev.surfaces.iter())
            .map(|(crtc, s)| (*crtc, s.dark.clone(), true))
            .chain((udev.dark.iter()).map(|(crtc, d)| (*crtc, d.clone(), false)))
            .collect();
        all.sort_by_key(|(_, dark, _)| u32::from(dark.connector.handle()));
        let wanted: Vec<(bool, bool)> = (all.iter())
            .map(|(_, dark, on)| {
                let config = outputs::config_for(&self.outputs, &dark.name(), &dark.joined());
                (config.enabled, *on)
            })
            .collect();
        let lit = outputs::lit(&wanted);
        for ((crtc, dark, on), lit) in all.iter().zip(&lit) {
            if *lit && !on {
                self.connector_connected(dark.clone(), *crtc);
                // Не включился — попробуем в другой раз.
                if let Some(Backend::Udev(udev)) = &mut self.backend
                    && udev.surfaces.contains_key(crtc)
                {
                    udev.dark.remove(crtc);
                }
            }
        }
        for ((crtc, dark, on), lit) in all.into_iter().zip(lit) {
            if on && !lit {
                self.connector_disconnected(crtc);
                if let Some(Backend::Udev(udev)) = &mut self.backend {
                    udev.dark.insert(crtc, dark);
                }
            }
        }
    }

    /// Монитор подключили: узнать его и включить, если он не выключен.
    fn connector_found(&mut self, connector: connector::Info, crtc: crtc::Handle) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let (make, model) = edid(udev.manager.device(), connector.handle())
            .and_then(|edid| outputs::identity(&edid))
            .unwrap_or_default();
        let dark = Dark {
            connector,
            make,
            model,
        };
        let (name, model) = (dark.name(), dark.joined());
        info!(
            "{name}: {}",
            if model.is_empty() {
                "без имени"
            } else {
                &model
            }
        );
        if outputs::config_for(&self.outputs, &name, &model).enabled {
            self.connector_connected(dark, crtc);
        } else {
            info!("монитор {name} выключен в [outputs]");
            udev.dark.insert(crtc, dark);
        }
    }

    fn connector_connected(&mut self, dark: Dark, crtc: crtc::Handle) {
        let name = dark.name();
        let connector = &dark.connector;
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let config = outputs::config_for(&self.outputs, &name, &dark.joined());
        let modes: Vec<ModeInfo> = connector.modes().iter().map(ModeInfo::from).collect();
        let Some(mode) = pick_mode(&modes, config.mode, &name).map(|i| connector.modes()[i]) else {
            warn!("{name}: монитор не назвал ни одного режима");
            return;
        };
        let wl_mode = WlMode::from(mode);
        let (width_mm, height_mm) = connector.size().unwrap_or((0, 0));
        let output = Output::new(
            name.clone(),
            PhysicalProperties {
                size: (width_mm as i32, height_mm as i32).into(),
                subpixel: connector.subpixel().into(),
                make: dark.make.clone(),
                model: dark.model.clone(),
            },
        );
        let scale = outputs::scale(config.scale);
        // Без позиции в конфиге — пока справа от остальных мониторов;
        // окончательно — в `place_outputs`, когда известны все.
        let position = match config.position {
            Some([x, y]) => (x, y).into(),
            None => {
                let right = self
                    .space
                    .outputs()
                    .filter_map(|o| self.space.output_geometry(o))
                    .map(|g| g.loc.x + g.size.w)
                    .max()
                    .unwrap_or(0);
                (right, 0).into()
            }
        };
        output.set_preferred(wl_mode);
        let transform = outputs::transform(config.transform);
        output.change_current_state(Some(wl_mode), Some(transform), Some(scale), Some(position));

        let drm = match udev.manager.initialize_output::<_, OutputElement>(
            crtc,
            mode,
            &[connector.handle()],
            &output,
            None,
            &mut udev.renderer,
            &DrmOutputRenderElements::default(),
        ) {
            Ok(drm) => drm,
            Err(e) => {
                warn!("{name}: не включить: {e}");
                return;
            }
        };
        // Включит `apply_outputs`, как и на ходу.
        let vrr = drm.with_compositor(|c| c.vrr_supported(connector.handle()));
        let vrr = matches!(vrr, Ok(VrrSupport::Supported | VrrSupport::RequiresModeset));
        let global = output.create_global::<Alchemist>(&self.display_handle);
        udev.surfaces.insert(
            crtc,
            Surface {
                output: output.clone(),
                global,
                connector: connector.handle(),
                modes: connector.modes().to_vec(),
                dark: dark.clone(),
                vrr: vrr.then_some(false),
                drm,
                redraw: Redraw::Idle,
                frame_timer: None,
            },
        );
        self.space.map_output(&output, position);
        self.monitor_added(&output);
        info!(
            "монитор {name}: {}x{}@{:.3}, позиция {},{}, масштаб {}",
            wl_mode.size.w,
            wl_mode.size.h,
            wl_mode.refresh as f64 / 1000.0,
            position.x,
            position.y,
            config.scale,
        );
    }

    fn connector_disconnected(&mut self, crtc: crtc::Handle) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let Some(surface) = udev.surfaces.remove(&crtc) else {
            return;
        };
        if let Some(timer) = surface.frame_timer {
            self.loop_handle.remove(timer);
        }
        self.space.unmap_output(&surface.output);
        self.monitor_removed(&surface.output);
        self.display_handle
            .remove_global::<Alchemist>(surface.global);
        info!("монитор {} отключён", surface.output.name());
    }

    // ── Кадры ───────────────────────────────────────────────────────────

    fn render_queued(&mut self) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        udev.render_scheduled = false;
        if !udev.session.is_active() || udev.powered_off {
            return;
        }
        let queued: Vec<crtc::Handle> = udev
            .surfaces
            .iter()
            .filter(|(_, s)| s.redraw == Redraw::Queued)
            .map(|(crtc, _)| *crtc)
            .collect();
        if !queued.is_empty() {
            self.update_views();
            self.update_decorations();
            self.update_effects();
        }
        for crtc in queued {
            self.render(crtc);
        }
    }

    fn render(&mut self, crtc: crtc::Handle) {
        // Бэкенд на время кадра — отдельно от состояния: отрисовке нужны и
        // видеокарта, и окна.
        let Some(mut backend) = self.backend.take() else {
            return;
        };
        let rendered = match &mut backend {
            Backend::Udev(udev) => self.render_surface(udev, crtc),
            Backend::Winit(_) => None,
        };
        self.backend = Some(backend);
        if self.animations_continue() {
            self.queue_redraw();
        }
        if let Some((output, Rendered::Shown | Rendered::Empty)) = &rendered {
            self.lock_frame_shown(&output.name());
        }
        if let Some((output, Rendered::Shown)) = &rendered {
            self.serve_screencopy(output);
        }
        match rendered {
            Some((output, Rendered::Shown)) => self.send_frames(&output),
            Some((_, Rendered::Empty)) => self.frames_later(crtc),
            Some((output, Rendered::Retry)) => self.retry_later(&output),
            None => {}
        }
    }

    /// Курсор на мониторе `output`, если он там: картинка программы или из
    /// темы по имени, и под ним значок перетаскивания.
    fn cursor_elements(
        &self,
        renderer: &mut GlesRenderer,
        cursors: &mut Cursors,
        output: &Output,
    ) -> Vec<OutputElement> {
        let mut elements = Vec::new();
        let Some(geometry) = self.space.output_geometry(output) else {
            return elements;
        };
        let scale = Scale::from(output.current_scale().fractional_scale());
        let pointer = self.seat.get_pointer().unwrap().current_location();
        // Курсор у границы мониторов виден на обоих: картинка выходит за
        // точку, где он стоит, а лишнее монитор обрежет сам.
        let near = geometry.to_f64();
        let near = Rectangle::new(
            near.loc - Point::from((CURSOR_REACH, CURSOR_REACH)),
            near.size + Size::from((2.0 * CURSOR_REACH, 2.0 * CURSOR_REACH)),
        );
        if !near.contains(pointer) {
            return elements;
        }
        let at = pointer - geometry.loc.to_f64();
        match &self.cursor_status {
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Surface(surface) if surface.alive() => {
                let hotspot = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<CursorImageSurfaceData>()
                        .map(|data| data.lock().unwrap().hotspot)
                        .unwrap_or_default()
                });
                let at = (at - hotspot.to_f64()).to_physical(scale).to_i32_round();
                elements.extend(render_elements_from_surface_tree(
                    renderer,
                    surface,
                    at,
                    scale,
                    1.0,
                    Kind::Cursor,
                ));
            }
            // Курсор из темы по имени. Картинка уже закрытой программы —
            // стрелка.
            status => {
                let icon = match status {
                    CursorImageStatus::Named(icon) => *icon,
                    _ => CursorIcon::Default,
                };
                let cursor = cursors.get(icon);
                let at = (at - cursor.hotspot.to_f64()).to_physical(scale);
                match MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    at,
                    &cursor.buffer,
                    None,
                    None,
                    None,
                    Kind::Cursor,
                ) {
                    Ok(element) => elements.push(element.into()),
                    Err(e) => warn!("курсор: {e}"),
                }
            }
        }
        // Под стрелкой — значок перетаскивания.
        elements.extend(
            self.dnd_icon_elements(renderer, output)
                .into_iter()
                .map(OutputElement::from),
        );
        elements
    }

    /// Снимок экрана: тот же кадр, что монитору, — в буфер клиента.
    pub(super) fn capture_udev(
        &self,
        udev: &mut Udev,
        output: &Output,
        cursor: bool,
        region: Rectangle<i32, Buffer>,
        buffer: &WlBuffer,
    ) -> anyhow::Result<()> {
        let renderer = &mut udev.renderer;
        let mut elements = if cursor {
            self.cursor_elements(renderer, &mut udev.cursors, output)
        } else {
            Vec::new()
        };
        elements.extend(
            self.scene_elements(renderer, output, self.now())
                .into_iter()
                .map(OutputElement::from),
        );
        crate::screencopy::render(renderer, output, &elements, region, buffer)
    }

    fn render_surface(&self, udev: &mut Udev, crtc: crtc::Handle) -> Option<(Output, Rendered)> {
        let surface = udev.surfaces.get_mut(&crtc)?;
        let output = surface.output.clone();
        let renderer = &mut udev.renderer;

        // Элементы — сверху вниз: курсор, потом панели, окна, фон.
        let mut elements = self.cursor_elements(renderer, &mut udev.cursors, &output);
        elements.extend(
            self.scene_elements(renderer, &output, self.now())
                .into_iter()
                .map(OutputElement::from),
        );

        // Без прямого вывода на отдельные плоскости монитора идёт только
        // курсор.
        let flags = if self.render.direct_scanout {
            FrameFlags::DEFAULT
        } else {
            FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT
        };
        let result = surface
            .drm
            .render_frame(renderer, &elements, BACKGROUND, flags)
            .map(|frame| {
                (!frame.is_empty).then(|| self.presentation_feedback(&output, &frame.states))
            });
        let rendered = match result {
            Ok(Some(feedback)) => match surface.drm.queue_frame(Some(feedback)) {
                Ok(()) => {
                    surface.redraw = Redraw::Waiting { again: false };
                    Rendered::Shown
                }
                Err(e) => {
                    warn!("{}: кадр не показан: {e}", output.name());
                    surface.redraw = Redraw::Idle;
                    Rendered::Empty
                }
            },
            // Ничего не изменилось.
            Ok(None) => {
                surface.redraw = Redraw::Idle;
                Rendered::Empty
            }
            Err(RenderFrameError::PrepareFrame(FrameError::DrmError(DrmError::DeviceInactive))) => {
                surface.redraw = Redraw::Idle;
                return None;
            }
            Err(RenderFrameError::PrepareFrame(FrameError::DrmError(DrmError::TestFailed(_)))) => {
                // Обычно после возврата с другой консоли: тамошний композитор
                // переставил CRTC и разъёмы. Сбрасываем и пробуем снова.
                warn!("{}: видеокарта не приняла кадр; сброс DRM", output.name());
                surface.redraw = Redraw::Idle;
                if let Err(e) = udev.manager.device_mut().reset_state() {
                    warn!("сброс DRM: {e}");
                }
                Rendered::Retry
            }
            Err(e) => {
                warn!("{}: кадр не нарисован: {e}", output.name());
                surface.redraw = Redraw::Idle;
                Rendered::Empty
            }
        };
        Some((output, rendered))
    }

    fn vblank(&mut self, crtc: crtc::Handle, meta: Option<DrmEventMetadata>) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let Some(surface) = udev.surfaces.get_mut(&crtc) else {
            return;
        };
        match surface.drm.frame_submitted() {
            Ok(Some(Some(mut feedback))) => {
                let vrr = surface.vrr == Some(true);
                presented(&mut feedback, &surface.output, vrr, meta);
            }
            Ok(_) => {}
            Err(e) => warn!("{}: {e}", surface.output.name()),
        }
        match surface.redraw {
            Redraw::Waiting { again: true } => {
                surface.redraw = Redraw::Queued;
                udev.schedule(&self.loop_handle);
            }
            Redraw::Waiting { again: false } => surface.redraw = Redraw::Idle,
            Redraw::Idle | Redraw::Queued => {}
        }
    }

    /// Пустой кадр: окна получат сигнал рисовать дальше через время кадра,
    /// как будто был VBlank. Иначе программа, приславшая кадр без изменений,
    /// ждала бы вечно, а сразу — крутилась бы вхолостую.
    fn frames_later(&mut self, crtc: crtc::Handle) {
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        let Some(surface) = udev.surfaces.get_mut(&crtc) else {
            return;
        };
        if surface.frame_timer.is_some() {
            return;
        }
        let timer = Timer::from_duration(frame_duration(&surface.output));
        let token = self.loop_handle.insert_source(timer, move |_, _, state| {
            if let Some(Backend::Udev(udev)) = &mut state.backend
                && let Some(surface) = udev.surfaces.get_mut(&crtc)
            {
                surface.frame_timer = None;
                let output = surface.output.clone();
                state.send_frames(&output);
            }
            TimeoutAction::Drop
        });
        surface.frame_timer = token.ok();
    }

    /// Попробовать нарисовать монитор ещё раз через кадр.
    fn retry_later(&mut self, output: &Output) {
        let timer = Timer::from_duration(frame_duration(output));
        let _ = self.loop_handle.insert_source(timer, |_, _, state| {
            state.queue_redraw();
            TimeoutAction::Drop
        });
    }

    // ── Сессия ──────────────────────────────────────────────────────────

    /// Переключились на другую консоль: видеокарта и ввод больше не наши.
    fn pause(&mut self) {
        info!("сессия на паузе: открыта другая консоль");
        // Клавиши, зажатые при переключении (Ctrl+Alt+F3), отпустятся уже на
        // другой консоли. Отпускаем их сами, иначе по возвращении Ctrl и Alt
        // будут считаться нажатыми.
        let keyboard = self.seat.get_keyboard().unwrap();
        let time = self.start_time.elapsed().as_millis() as u32;
        for key in keyboard.pressed_keys() {
            self.on_key(key, KeyState::Released, time);
        }
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        udev.libinput.suspend();
        udev.manager.pause();
        for surface in udev.surfaces.values_mut() {
            surface.redraw = Redraw::Idle;
            if let Some(timer) = surface.frame_timer.take() {
                self.loop_handle.remove(timer);
            }
        }
    }

    fn resume(&mut self) {
        info!("сессия снова наша");
        let Some(Backend::Udev(udev)) = &mut self.backend else {
            return;
        };
        if udev.libinput.resume().is_err() {
            warn!("libinput не вернулся после паузы: клавиатура и мышь могут не работать");
        }
        if let Err(e) = udev.manager.activate(false) {
            warn!("DRM после паузы: {e}");
        }
        // Пока нас не было, мониторы могли подключить или отключить.
        self.scan_outputs();
        debug!("мониторы после паузы: {}", self.space.outputs().count());
    }
}

/// Размер монитора в логических пикселях.
fn logical_size(output: &Output) -> (i32, i32) {
    let scale = output.current_scale().fractional_scale();
    let size = output.current_mode().map(|m| m.size).unwrap_or_default();
    let size = output.current_transform().transform_size(size);
    let size = size.to_f64().to_logical(scale).to_i32_ceil::<i32>();
    (size.w, size.h)
}

/// Сколько длится один кадр монитора.
fn frame_duration(output: &Output) -> Duration {
    let refresh = output
        .current_mode()
        .map_or(60_000, |mode| mode.refresh)
        .max(1_000);
    Duration::from_nanos(1_000_000_000_000 / refresh as u64)
}

/// Кадр на экране: сказать программам, когда это случилось. Время и номер
/// VBlank — от видеокарты; если она их не дала — время сейчас.
fn presented(
    feedback: &mut OutputPresentationFeedback,
    output: &Output,
    vrr: bool,
    meta: Option<DrmEventMetadata>,
) {
    let frame = frame_duration(output);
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
                Presented::Vsync | Presented::HwClock | Presented::HwCompletion,
            ),
        _ => feedback.presented(
            Clock::<Monotonic>::new().now(),
            refresh,
            seq,
            Presented::Vsync,
        ),
    }
}

impl Alchemist {
    /// `[input.mouse]` или `[input.touchpad]` поменялись: всем, кто подключён.
    /// Во вложенном режиме устройств нет.
    pub fn configure_devices(&mut self) {
        let Some(Backend::Udev(udev)) = &self.backend else {
            return;
        };
        for mut device in udev.devices.clone() {
            self.configure_device(&mut device);
        }
    }

    /// Подключили мышь или тачпад: настройки из [input.mouse] или
    /// [input.touchpad]. Чего устройство не умеет — пропускаем.
    fn configure_device(&self, device: &mut input::Device) {
        if !device.has_capability(input::DeviceCapability::Pointer) {
            return;
        }
        let touchpad = device.config_tap_finger_count() > 0;
        let config = if touchpad {
            &self.touchpad
        } else {
            &self.mouse
        };
        let name = device.name().to_owned();
        let check = |what: &str, result: Result<(), input::DeviceConfigError>| {
            if let Err(e) = result {
                debug!("{name}: {what}: {e:?}");
            }
        };
        // Чего нет в конфиге — как у libinput: иначе убранный на ходу выбор
        // остался бы в силе.
        let profile = match config.accel_profile {
            Some(AccelProfile::Adaptive) => Some(input::AccelProfile::Adaptive),
            Some(AccelProfile::Flat) => Some(input::AccelProfile::Flat),
            None => device.config_accel_default_profile(),
        };
        if let Some(profile) = profile {
            check("accel-profile", device.config_accel_set_profile(profile));
        }
        let speed = (config.accel_speed).unwrap_or_else(|| device.config_accel_default_speed());
        check("accel-speed", device.config_accel_set_speed(speed));
        let on = (config.natural_scroll)
            .unwrap_or_else(|| device.config_scroll_default_natural_scroll_enabled());
        check(
            "natural-scroll",
            device.config_scroll_set_natural_scroll_enabled(on),
        );
        let on = (config.left_handed).unwrap_or_else(|| device.config_left_handed_default());
        check("left-handed", device.config_left_handed_set(on));
        let on = (config.middle_emulation)
            .unwrap_or_else(|| device.config_middle_emulation_default_enabled());
        check(
            "middle-emulation",
            device.config_middle_emulation_set_enabled(on),
        );
        if touchpad {
            let on = (config.tap).unwrap_or_else(|| device.config_tap_default_enabled());
            check("tap", device.config_tap_set_enabled(on));
            let on = (config.disable_while_typing)
                .unwrap_or_else(|| device.config_dwt_default_enabled());
            check("disable-while-typing", device.config_dwt_set_enabled(on));
        }
        info!("{}: {name}", if touchpad { "тачпад" } else { "мышь" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: u16, h: u16, refresh: i32, preferred: bool) -> ModeInfo {
        ModeInfo {
            size: (w, h),
            refresh,
            preferred,
        }
    }

    #[test]
    fn picks_mode() {
        let modes = [
            mode(2560, 1440, 59_951, true),
            mode(2560, 1440, 164_956, false),
            mode(2560, 1440, 119_998, false),
            mode(1920, 1080, 60_000, false),
        ];
        let spec = |s: &str| Some(s.parse::<ModeSpec>().unwrap());
        assert_eq!(pick_mode(&modes, None, "t"), Some(0));
        assert_eq!(pick_mode(&modes, spec("2560x1440@165"), "t"), Some(1));
        assert_eq!(pick_mode(&modes, spec("2560x1440@120"), "t"), Some(2));
        assert_eq!(pick_mode(&modes, spec("2560x1440"), "t"), Some(1));
        assert_eq!(pick_mode(&modes, spec("1920x1080@75"), "t"), Some(3));
        assert_eq!(pick_mode(&modes, spec("800x600"), "t"), Some(0));
        assert_eq!(pick_mode(&[], None, "t"), None);
        // Монитор не назвал предпочтительного — первый.
        assert_eq!(pick_mode(&modes[1..], None, "t"), Some(0));
    }

    #[test]
    fn frame_duration_follows_refresh() {
        let output = Output::new(
            "test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
            },
        );
        assert_eq!(frame_duration(&output), Duration::from_nanos(16_666_666));
        output.change_current_state(
            Some(WlMode {
                size: (2560, 1440).into(),
                refresh: 164_956,
            }),
            None,
            None,
            None,
        );
        assert_eq!(frame_duration(&output), Duration::from_nanos(6_062_222));
    }
}
