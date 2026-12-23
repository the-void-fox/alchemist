//! Что сейчас движется.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use alchemist_api::WindowId;
use smithay::{
    desktop::Window,
    utils::{Logical, Point},
};

use super::{Animation, AnimationConfig, Closing, Layers, Motion, Slide, Snapshot, Switch, Veil};

/// Окно едет на новое место: рисуется со сдвигом `from`, сдвиг тает до нуля.
#[derive(Clone, Copy, Debug)]
struct Move {
    from: (f64, f64),
    anim: Animation,
}

/// Окно меняет размер: рисуется растянутым от прежнего размера к новому,
/// от своего левого верхнего угла, пока программа не догонит.
#[derive(Clone, Copy, Debug)]
struct Resize {
    from: (f64, f64),
    to: (f64, f64),
    anim: Animation,
}

impl Resize {
    fn size(&self, now: Duration) -> (f64, f64) {
        let p = self.anim.progress(now);
        (
            self.from.0 + (self.to.0 - self.from.0) * p,
            self.from.1 + (self.to.1 - self.from.1) * p,
        )
    }
}

/// Где макет поставил окно и какого размера (если размер решает макет).
type Placed = ((f64, f64), Option<(f64, f64)>);

#[derive(Default)]
pub struct Animator {
    pub config: AnimationConfig,
    /// Слои окон из `[[rules]]`.
    windows: HashMap<WindowId, Layers>,
    moves: HashMap<WindowId, Move>,
    resizes: HashMap<WindowId, Resize>,
    /// Где макет поставил окно в прошлый раз и какого размера (если размер
    /// решает макет).
    placed: HashMap<WindowId, Placed>,
    opening: HashMap<WindowId, Animation>,
    closing: Vec<Closing>,
    /// По имени монитора.
    switches: HashMap<String, Switch>,
    /// Столы поверх, которые появляются или прячутся, по имени монитора.
    veils: HashMap<String, Veil>,
    /// Снимки окон, которые убрали картинку, но ещё не закрылись.
    pub snapshots: HashMap<WindowId, Snapshot>,
}

impl Animator {
    pub fn new(config: AnimationConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn motion(&self, kind: &str, id: Option<WindowId>) -> Motion {
        let window = id.and_then(|id| self.windows.get(&id));
        self.config.motion(kind, window)
    }

    /// Слои окна из правил: с ними оно появится, поедет и закроется.
    pub fn set_window(&mut self, id: WindowId, layers: Layers) {
        if layers.is_empty() {
            self.windows.remove(&id);
        } else {
            self.windows.insert(id, layers);
        }
    }

    /// Макет поставил окно в `to` размером `size`. Окно было на экране и
    /// стояло в другом месте — оно туда поедет; было другого размера —
    /// плавно его поменяет.
    pub fn place(
        &mut self,
        id: WindowId,
        to: (f64, f64),
        size: Option<(f64, f64)>,
        shown: bool,
        now: Duration,
    ) {
        let was = self.placed.insert(id, (to, size));
        if !shown {
            self.moves.remove(&id);
            self.resizes.remove(&id);
            return;
        }
        let Some((from, old)) = was else { return };
        if from != to {
            self.moved(id, from, to, now);
        }
        if let (Some(old), Some(new)) = (old, size)
            && old != new
        {
            self.resized(id, old, new, now);
        }
    }

    /// Окну назначили новый размер. Если оно ещё менялось, новая анимация
    /// начинается с того размера, каким его видно сейчас.
    pub fn resized(&mut self, id: WindowId, old: (f64, f64), new: (f64, f64), now: Duration) {
        let from = self.resizes.get(&id).map_or(old, |r| r.size(now));
        match self.motion("resize", Some(id)).start(now) {
            Some(anim) if (from.0 - new.0).abs() >= 1.0 || (from.1 - new.1).abs() >= 1.0 => {
                self.resizes.insert(
                    id,
                    Resize {
                        from,
                        to: new,
                        anim,
                    },
                );
            }
            _ => {
                self.resizes.remove(&id);
            }
        }
    }

    /// Каким окно видно сейчас, пока меняет размер: во сколько раз
    /// растянуть по ширине и высоте его нынешнюю картинку размером
    /// `actual`. `None` — рисовать как есть.
    pub fn stretch(&self, id: WindowId, actual: (f64, f64), now: Duration) -> Option<(f64, f64)> {
        let r = self.resizes.get(&id)?;
        if actual.0 < 1.0 || actual.1 < 1.0 {
            return None;
        }
        let (w, h) = r.size(now);
        let s = (w / actual.0, h / actual.1);
        ((s.0 - 1.0).abs() > 1e-3 || (s.1 - 1.0).abs() > 1e-3).then_some(s)
    }

    /// Окно переставили с `old` на `new`. Если оно ещё ехало, новая анимация
    /// начинается оттуда, где его видно сейчас, — без рывка.
    pub fn moved(&mut self, id: WindowId, old: (f64, f64), new: (f64, f64), now: Duration) {
        let (dx, dy) = self.offset(id, now);
        let from = (old.0 + dx - new.0, old.1 + dy - new.1);
        match self.motion("move", Some(id)).start(now) {
            Some(anim) if from.0.abs() >= 0.5 || from.1.abs() >= 0.5 => {
                self.moves.insert(id, Move { from, anim });
            }
            _ => {
                self.moves.remove(&id);
            }
        }
    }

    /// Окно поставить сразу, без анимации: его тащат мышью или тянут за
    /// край.
    pub fn stop_move(&mut self, id: WindowId) {
        self.moves.remove(&id);
        self.resizes.remove(&id);
    }

    /// Забыть, где окно стояло: следующее место — сразу.
    pub fn settle(&mut self, id: WindowId) {
        self.stop_move(id);
        self.placed.remove(&id);
    }

    /// Размер, который окну назначил макет.
    pub fn placed_size(&self, id: WindowId) -> Option<(f64, f64)> {
        self.placed.get(&id)?.1
    }

    /// Насколько окно сейчас сдвинуто от своего места.
    pub fn offset(&self, id: WindowId, now: Duration) -> (f64, f64) {
        self.moves.get(&id).map_or((0.0, 0.0), |m| {
            let left = 1.0 - m.anim.progress(now);
            (m.from.0 * left, m.from.1 * left)
        })
    }

    pub fn opened(&mut self, id: WindowId, now: Duration) {
        if let Some(anim) = self.motion("open", Some(id)).start(now) {
            self.opening.insert(id, anim);
        }
    }

    /// Окно появляется: доля пути, `None` — уже на месте.
    pub fn opening(&self, id: WindowId, now: Duration) -> Option<f64> {
        self.opening.get(&id).map(|a| a.progress(now))
    }

    /// Снимки окон стола `ws`, которые ещё тают.
    pub fn closing(&self, ws: usize) -> impl Iterator<Item = &Closing> {
        self.closing.iter().filter(move |c| c.workspace == ws)
    }

    /// Монитор сменяет стол.
    pub fn switch(&self, monitor: &str) -> Option<&Switch> {
        self.switches.get(monitor)
    }

    /// На мониторе появляется или прячется стол поверх.
    pub fn veil(&self, monitor: &str) -> Option<&Veil> {
        self.veils.get(monitor)
    }

    /// Нужен ли снимок окна, чтобы оно растаяло при закрытии.
    pub fn wants_close(&self, id: WindowId) -> bool {
        !self.motion("close", Some(id)).length().is_zero()
    }

    pub fn closed(&mut self, id: WindowId, snapshot: Snapshot, workspace: usize, now: Duration) {
        if let Some(anim) = self.motion("close", Some(id)).start(now) {
            self.closing.push(Closing {
                snapshot,
                workspace,
                anim,
            });
        }
    }

    pub fn switched(
        &mut self,
        monitor: &str,
        leaving: Vec<(Window, Point<i32, Logical>)>,
        still: HashSet<WindowId>,
        direction: f64,
        now: Duration,
    ) {
        match self.motion("workspace", None).start(now) {
            Some(anim) => {
                let vertical = self.config.workspace_slide == Slide::Vertical;
                self.switches.insert(
                    monitor.to_owned(),
                    Switch {
                        leaving,
                        still,
                        direction,
                        vertical,
                        anim,
                    },
                );
            }
            None => {
                self.switches.remove(monitor);
            }
        }
    }

    /// Монитор показал стол поверх (`leaving` пусто) или спрятал.
    pub fn veiled(
        &mut self,
        monitor: &str,
        workspace: usize,
        showing: bool,
        leaving: Vec<(Window, Point<i32, Logical>)>,
        now: Duration,
    ) {
        match self.motion("overlay", None).start(now) {
            Some(anim) => {
                self.veils.insert(
                    monitor.to_owned(),
                    Veil {
                        workspace,
                        leaving,
                        showing,
                        anim,
                    },
                );
            }
            None => {
                self.veils.remove(monitor);
            }
        }
    }

    /// Окна больше нет: всё, что о нём помнили, — не нужно.
    pub fn forget(&mut self, id: WindowId) {
        self.windows.remove(&id);
        self.moves.remove(&id);
        self.resizes.remove(&id);
        self.placed.remove(&id);
        self.opening.remove(&id);
        self.snapshots.remove(&id);
    }

    /// Убрать закончившиеся анимации.
    pub fn prune(&mut self, now: Duration) {
        self.moves.retain(|_, m| !m.anim.done(now));
        self.resizes.retain(|_, r| !r.anim.done(now));
        self.opening.retain(|_, a| !a.done(now));
        self.closing.retain(|c| !c.anim.done(now));
        self.switches.retain(|_, s| !s.anim.done(now));
        self.veils.retain(|_, v| !v.anim.done(now));
    }

    /// Что-то ещё движется: нужен следующий кадр.
    pub fn active(&self) -> bool {
        !(self.moves.is_empty()
            && self.resizes.is_empty()
            && self.opening.is_empty()
            && self.closing.is_empty()
            && self.switches.is_empty()
            && self.veils.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn config(toml: &str) -> AnimationConfig {
        let config: AnimationConfig = toml::from_str(toml).unwrap();
        config.check().unwrap();
        config
    }

    #[test]
    fn move_fades_to_target_and_retargets_without_jump() {
        let mut a = Animator::new(config(
            "[default]\ncurve = \"linear\"\n[move]\nduration = 100\n",
        ));
        let id = WindowId(1);
        a.moved(id, (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        assert_eq!(a.offset(id, Duration::ZERO), (100.0, 0.0));
        assert_eq!(a.offset(id, 50 * MS), (50.0, 0.0));
        // На полпути окно отправили дальше: на экране оно там же, где было.
        a.moved(id, (0.0, 0.0), (-200.0, 0.0), 50 * MS);
        assert_eq!(a.offset(id, 50 * MS), (250.0, 0.0));
        a.prune(150 * MS);
        assert!(!a.active());
        assert_eq!(a.offset(id, 150 * MS), (0.0, 0.0));
    }

    #[test]
    fn resize_stretches_from_old_size_and_stops_on_drag() {
        let mut a = Animator::new(config(
            "[default]\ncurve = \"linear\"\n[resize]\nduration = 100\n",
        ));
        let id = WindowId(1);
        a.place(id, (0.0, 0.0), Some((400.0, 300.0)), true, Duration::ZERO);
        assert!(!a.active(), "первая раскладка — без анимации");
        a.place(id, (0.0, 0.0), Some((800.0, 300.0)), true, Duration::ZERO);
        // Программа ещё не перерисовалась: старую картинку тянем.
        assert_eq!(a.stretch(id, (400.0, 300.0), Duration::ZERO), None);
        assert_eq!(a.stretch(id, (400.0, 300.0), 50 * MS), Some((1.5, 1.0)));
        // Перерисовалась в новом размере — сжимаем её к видимому.
        assert_eq!(a.stretch(id, (800.0, 300.0), 50 * MS), Some((0.75, 1.0)));
        a.stop_move(id);
        assert_eq!(a.stretch(id, (800.0, 300.0), 60 * MS), None);
    }

    #[test]
    fn only_shown_windows_that_moved_are_animated() {
        let mut a = Animator::new(AnimationConfig::default());
        let id = WindowId(1);
        // Первая раскладка и окно, которого не было на экране, — сразу на месте.
        a.place(id, (0.0, 0.0), None, false, Duration::ZERO);
        a.place(id, (100.0, 0.0), None, false, Duration::ZERO);
        assert!(!a.active());
        // Макет не двигал окно — анимации нет.
        a.place(id, (100.0, 0.0), None, true, Duration::ZERO);
        assert!(!a.active());
        a.place(id, (300.0, 0.0), None, true, Duration::ZERO);
        assert_eq!(a.offset(id, Duration::ZERO), (-200.0, 0.0));
    }

    #[test]
    fn settled_window_does_not_come_from_its_old_place() {
        let mut a = Animator::new(AnimationConfig::default());
        let id = WindowId(1);
        a.place(id, (0.0, 0.0), None, true, MS);
        a.place(id, (500.0, 0.0), None, true, MS);
        assert_eq!(a.offset(id, MS), (-500.0, 0.0));
        a.settle(id);
        a.place(id, (900.0, 0.0), None, true, MS);
        assert_eq!(a.offset(id, MS), (0.0, 0.0));
        assert!(!a.active());
    }

    #[test]
    fn disabled_or_zero_means_instant() {
        let mut a = Animator::new(config("[default]\nenabled = false\n"));
        a.moved(WindowId(1), (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        a.opened(WindowId(1), Duration::ZERO);
        assert!(!a.active());
        assert!(!a.wants_close(WindowId(1)));

        let mut a = Animator::new(config("[default]\nslowdown = 2.0\n[open]\nduration = 0\n"));
        a.opened(WindowId(1), Duration::ZERO);
        assert!(!a.active());
        a.moved(WindowId(1), (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        // slowdown = 2: 320 мс идут 640.
        a.prune(600 * MS);
        assert!(a.active());
        a.prune(640 * MS);
        assert!(!a.active());
    }

    #[test]
    fn layers_go_down_to_one_window() {
        let mut a = Animator::new(config(
            "workspace-slide = \"vertical\"\n[default]\nduration = 100\n[close]\nduration = 50\n",
        ));
        assert_eq!(a.config.workspace_slide, Slide::Vertical);
        let (plain, quiet) = (WindowId(1), WindowId(2));
        // У одного окна своё: не появляется плавно, закрывается дольше.
        let own: Layers =
            toml::from_str("[open]\nenabled = false\n[default]\nduration = 400\n").unwrap();
        a.set_window(quiet, own);
        assert_eq!(a.motion("close", Some(plain)).duration, 50 * MS);
        assert_eq!(a.motion("close", Some(quiet)).duration, 400 * MS);
        a.opened(quiet, Duration::ZERO);
        assert!(!a.active());
        a.opened(plain, Duration::ZERO);
        assert!(a.active());
        // Окна нет — его слоёв тоже.
        a.forget(quiet);
        assert_eq!(a.motion("close", Some(quiet)).duration, 50 * MS);
        // Своя таблица без длительностей — у видов свои, из кода.
        let a = Animator::new(config("[default]\ncurve = \"linear\"\n"));
        assert_eq!(a.motion("workspace", None).duration, 380 * MS);
        assert_eq!(a.motion("move", None).duration, 320 * MS);
        assert_eq!(a.motion("resize", None).duration, 320 * MS);
    }
}
