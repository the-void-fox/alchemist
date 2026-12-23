//! layer-shell: панели, обои, лаунчеры и уведомления. Они живут не на
//! столах, а на мониторе, в одном из четырёх слоёв: фон и нижний — под
//! окнами, верхний и оверлей — над ними. Панель может занять край монитора
//! (исключительная зона): тогда окнам раскладывают оставшееся место.

use smithay::{
    delegate_layer_shell,
    desktop::{LayerSurface, WindowSurfaceType, layer_map_for_output},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point as LogicalPoint},
    wayland::{
        compositor::with_states,
        shell::{
            wlr_layer::{
                KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData,
                WlrLayerShellHandler, WlrLayerShellState,
            },
            xdg::PopupSurface,
        },
    },
};
use tracing::{debug, warn};

use crate::state::Alchemist;

impl WlrLayerShellHandler for Alchemist {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    /// Новая панель или лаунчер. Монитор не назван — тот, что в фокусе.
    /// Назван, но его уже нет (отключили, пока программа о том не
    /// узнала), — слой закрывается: на чужом мониторе он вышел бы лишним,
    /// вторая панель или обои под обоями.
    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let output = match &output {
            Some(named) => {
                Output::from_resource(named).filter(|o| self.space.outputs().any(|live| live == o))
            }
            None => self.focused_output(),
        };
        let Some(output) = output else {
            debug!("слой «{namespace}»: монитора нет — закрыт");
            surface.send_close();
            return;
        };
        debug!("{}: слой «{namespace}»", output.name());
        let layer = LayerSurface::new(surface, namespace);
        if let Err(e) = layer_map_for_output(&output).map_layer(&layer) {
            warn!("слой «{}»: {e}", layer.namespace());
        }
    }

    /// Меню панели (xdg_popup от слоя): родитель известен только теперь —
    /// тут и не дать ему вылезти за монитор.
    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        self.effect_surface_gone(surface.wl_surface());
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in outputs {
            let found = {
                let mut map = layer_map_for_output(&output);
                let layer = map
                    .layers()
                    .find(|l| l.layer_surface() == &surface)
                    .cloned();
                if let Some(layer) = &layer {
                    map.unmap_layer(layer);
                }
                layer.is_some()
            };
            if found {
                self.update_work_area(&output);
            }
        }
        self.update_layer_focus();
        self.queue_redraw();
    }
}

delegate_layer_shell!(Alchemist);

impl Alchemist {
    /// Монитор в фокусе как `Output`.
    pub fn focused_output(&self) -> Option<Output> {
        let name = &self.monitors.focused()?.name;
        self.space.outputs().find(|o| &o.name() == name).cloned()
    }

    /// Коммит поверхности слоя: расставить слои монитора заново и, если
    /// это первый коммит, ответить configure с размером.
    pub fn layer_commit(&mut self, surface: &WlSurface) -> bool {
        let Some(output) = self
            .space
            .outputs()
            .find(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned()
        else {
            return false;
        };
        let initial_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .is_some_and(|data| data.lock().unwrap().initial_configure_sent)
        });
        let layer = {
            let mut map = layer_map_for_output(&output);
            map.arrange();
            map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .cloned()
        };
        if let Some(layer) = layer
            && !initial_sent
        {
            layer.layer_surface().send_configure();
        }
        self.update_work_area(&output);
        self.update_layer_focus();
        true
    }

    /// Место для окон на мониторе — без краёв, занятых панелями.
    pub fn update_work_area(&mut self, output: &Output) {
        let zone = layer_map_for_output(output).non_exclusive_zone();
        let Some(monitor) = self.monitors.by_name(&output.name()) else {
            return;
        };
        let area = monitor.area;
        let work = alchemist_api::Rect::new(
            area.x + zone.loc.x,
            area.y + zone.loc.y,
            zone.size.w,
            zone.size.h,
        );
        if monitor.work != work {
            self.monitors.set_work(&output.name(), work);
            self.relayout();
        }
    }

    /// Слой, который хочет клавиатуру целиком (лаунчер, меню выключения):
    /// пока он на экране, клавиатура у него. Ушёл — возвращается окну.
    pub fn update_layer_focus(&mut self) {
        // Под блокировкой клавиатура только у блокировщика.
        if self.is_locked() {
            return;
        }
        let mut exclusive = None;
        for output in self.space.outputs() {
            let map = layer_map_for_output(output);
            for layer in [Layer::Overlay, Layer::Top] {
                if let Some(l) = map.layers_on(layer).rev().find(|l| {
                    l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                        && !l.bbox().is_empty()
                }) {
                    exclusive.get_or_insert_with(|| l.wl_surface().clone());
                }
            }
        }
        if exclusive == self.exclusive_layer {
            return;
        }
        self.exclusive_layer = exclusive.clone();
        match exclusive {
            Some(surface) => self.set_keyboard(Some(surface)),
            None => self.focus_window(self.workspaces[self.active].focused),
        }
    }

    /// Поверхность слоя из `layers` под точкой `pos` и её начало.
    pub fn layer_surface_under(
        &self,
        pos: LogicalPoint<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(WlSurface, LogicalPoint<f64, Logical>, LayerSurface)> {
        let monitor = self.monitors.get(self.monitors.at(pos.x, pos.y)?)?;
        let output = self.space.outputs().find(|o| o.name() == monitor.name)?;
        let origin =
            LogicalPoint::<f64, Logical>::from((monitor.area.x as f64, monitor.area.y as f64));
        let map = layer_map_for_output(output);
        let local = pos - origin;
        layers.iter().find_map(|&layer| {
            let l = map.layer_under(layer, local)?;
            let geometry = map.layer_geometry(l)?;
            let (surface, at) =
                l.surface_under(local - geometry.loc.to_f64(), WindowSurfaceType::ALL)?;
            Some((surface, (at + geometry.loc).to_f64() + origin, l.clone()))
        })
    }

    /// Щелчок по слою: если он принимает клавиатуру, она — ему.
    pub fn click_layer(&mut self, layer: &LayerSurface) {
        if self.exclusive_layer.is_none() && !self.is_locked() && layer.can_receive_keyboard_focus()
        {
            self.set_keyboard(Some(layer.wl_surface().clone()));
        }
    }

    /// Клавиатура — следующей панели монитора в фокусе, которая берёт её по
    /// требованию (сверху вниз, слева направо); после последней — обратно
    /// окну. Так до панелей доходят без мыши.
    pub fn focus_next_panel(&mut self) {
        if self.exclusive_layer.is_some() || self.is_locked() {
            return;
        }
        let Some(output) = self.focused_output() else {
            return;
        };
        let mut panels: Vec<((i32, i32), WlSurface)> = {
            let map = layer_map_for_output(&output);
            map.layers()
                .filter(|l| l.can_receive_keyboard_focus() && !l.bbox().is_empty())
                .filter_map(|l| {
                    let at = map.layer_geometry(l)?.loc;
                    Some(((at.y, at.x), l.wl_surface().clone()))
                })
                .collect()
        };
        panels.sort_by_key(|(at, _)| *at);
        let current = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let next = match current.and_then(|c| panels.iter().position(|(_, p)| *p == c)) {
            Some(i) => panels.get(i + 1),
            None => panels.first(),
        };
        match next.map(|(_, p)| p.clone()) {
            Some(surface) => self.set_keyboard(Some(surface)),
            None => self.focus_window(self.workspaces[self.active].focused),
        }
    }

    /// Монитор отключили: его панели закрываются, клиенты откроют их заново.
    pub fn close_layers(&mut self, output: &Output) {
        let layers: Vec<LayerSurface> = layer_map_for_output(output).layers().cloned().collect();
        let mut map = layer_map_for_output(output);
        for layer in layers {
            layer.layer_surface().send_close();
            map.unmap_layer(&layer);
        }
    }
}
