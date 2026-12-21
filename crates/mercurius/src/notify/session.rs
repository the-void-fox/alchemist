//! Центр уведомлений в сервере: история пропущенного, расписание «не
//! беспокоить» и поверхность самого центра. Собирается фичей
//! `notify-center`; выключатели — `history.enable`, `center.enable`,
//! `quiet.enable` в notify.toml. В журнал уходят только числа и коды —
//! содержимое уведомлений туда не попадает.

use std::{sync::atomic::Ordering, time::Duration};

use mercurius::{
    layout::Group as Column,
    shell::{Edges, KeyboardMode, LayerSpec, Level, Shell, Spec, SurfaceId},
    ui::Ui,
    widget::{Key, KeyName},
};
use tracing::{info, warn};
use vello_cpu::kurbo::Point;

use super::{
    Config, Notify, Reason,
    card::Note,
    center::{Center, Event},
    history::{self, Entry, Fate, History},
    quiet::{Moment, Quiet},
};
use crate::clock;

/// Закрыть поверхность центра после ухода: `CENTER_GONE | поколение`.
pub const CENTER_GONE: u64 = 3 << 40;
/// Пересчитать «не беспокоить»: `QUIET | поколение`.
pub const QUIET: u64 = 4 << 40;
/// Записать историю на диск (не чаще раза в пару секунд).
pub const SAVE: u64 = 5 << 40;
const KIND: u64 = !0xffff_ffff;
const SAVE_DELAY: Duration = Duration::from_secs(2);
/// Центр выезжает снизу на столько точек.
const RISE: f64 = 12.0;
const WHEEL: f64 = 56.0;

pub struct Open {
    surface: SurfaceId,
    closing: bool,
}

pub struct Extra {
    pub history: History,
    quiet: Quiet,
    center: Option<Open>,
    /// Куда писать историю (`persist = true`).
    persist: Option<std::path::PathBuf>,
    dirty: bool,
    save_armed: bool,
    quiet_generation: u64,
    center_generation: u64,
}

impl Extra {
    pub fn new(config: &Config) -> Self {
        let mut history = History::new(config.history.limit, &config.history.ignore);
        let persist = config.history.persist.then(history::path).flatten();
        if let Some(path) = &persist {
            history.load(path);
        }
        let quiet = Quiet::new(&config.quiet, config.do_not_disturb).unwrap_or_else(|e| {
            warn!("уведомления: расписание «не беспокоить»: {e}");
            Quiet::without_schedule(config.do_not_disturb)
        });
        Self {
            history,
            quiet,
            center: None,
            persist,
            dirty: false,
            save_armed: false,
            quiet_generation: 0,
            center_generation: 0,
        }
    }

    /// Выше всех номеров из записанного: новые не совпадут со старыми.
    pub fn next_id(&self) -> u32 {
        self.history.max_id().saturating_add(1)
    }

    fn save(&mut self) {
        self.dirty = false;
        if let Some(path) = &self.persist
            && let Err(e) = self.history.save(path)
        {
            warn!(
                "уведомления: история не записалась: {}: {e}",
                path.display()
            );
        }
    }
}

impl Drop for Extra {
    fn drop(&mut self) {
        if self.dirty {
            self.save();
        }
    }
}

fn today() -> String {
    let t = clock::now();
    format!("{:02}.{:02}", t.day, t.month)
}

fn name_alive(bus: &zbus::blocking::Connection, name: &str) -> bool {
    bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(name,),
    )
    .ok()
    .and_then(|r| r.body().deserialize::<bool>().ok())
    .unwrap_or(false)
}

impl Notify {
    pub fn missed_count(&self) -> usize {
        self.extra.history.missed()
    }

    fn center_enabled(&self) -> bool {
        self.config.center.enable && self.config.history.enable
    }

    /// Пришло уведомление. Записать в историю; `true` — карточку не
    /// показывать (тишина или открыт центр: там оно и появится).
    pub fn arrive(&mut self, shell: &mut Shell, note: &Note) -> bool {
        let held = self.dnd.load(Ordering::Relaxed) && !note.critical;
        let in_center = self.extra.center.as_ref().is_some_and(|c| !c.closing);
        if self.config.history.enable {
            if note.transient {
                // Подсказка программы: не хранить, и прежнюю запись — тоже.
                self.extra.history.remove(note.id);
            } else {
                let t = clock::now();
                let fate = if held {
                    Fate::Missed
                } else if in_center {
                    Fate::Handled
                } else {
                    Fate::Open
                };
                self.extra.history.record(Entry {
                    id: note.id,
                    app: note.app.clone(),
                    icon: note.icon.clone(),
                    summary: note.summary.clone(),
                    body: note.body.clone(),
                    time: note.time.clone(),
                    date: format!("{:02}.{:02}", t.day, t.month),
                    stamp: Moment::now().unix,
                    critical: note.critical,
                    fate,
                    noticed: in_center,
                    actions: note.actions.clone(),
                    default_action: note.default_action,
                    sender: note.sender.clone(),
                });
            }
            self.changed(shell);
        }
        held || (in_center && self.center_enabled())
    }

    /// Карточка ушла: что с ней стало.
    pub fn left(&mut self, shell: &mut Shell, id: u32, reason: Reason) {
        let fate = match reason {
            // Само по времени или вытеснено другими — пропущено.
            Reason::Expired => Fate::Missed,
            Reason::Dismissed | Reason::Closed => Fate::Handled,
        };
        if self.extra.history.get(id).is_some_and(|e| e.fate != fate) {
            self.extra.history.set_fate(id, fate);
            self.changed(shell);
        }
    }

    /// Программа сама отозвала уведомление, даже ушедшее с экрана.
    pub fn withdrawn(&mut self, shell: &mut Shell, id: u32) {
        self.left(shell, id, Reason::Closed);
    }

    /// История поменялась: центр, значок на панели, диск.
    fn changed(&mut self, shell: &mut Shell) {
        self.refresh_center(shell);
        self.publish();
        if self.extra.persist.is_some() {
            self.extra.dirty = true;
            if !self.extra.save_armed {
                self.extra.save_armed = true;
                shell.after(SAVE_DELAY, SAVE);
            }
        }
    }

    // ── Расписание ──────────────────────────────────────────────────────

    /// Пересчитать «не беспокоить» по ручному выбору и расписанию и
    /// поставить таймер до следующей границы.
    pub fn apply_quiet(&mut self, shell: &mut Shell) {
        let now = Moment::now();
        let on = self.extra.quiet.effective(&now);
        if on != self.dnd.swap(on, Ordering::Relaxed) {
            info!(
                "уведомления: не беспокоить — {}",
                if on { "да" } else { "нет" }
            );
        }
        self.publish();
        self.refresh_center(shell);
        self.extra.quiet_generation += 1;
        if let Some(wait) = self.extra.quiet.wait(&now) {
            shell.after(wait, QUIET | self.extra.quiet_generation);
        }
    }

    /// «Не беспокоить» переключили вручную (командой, щелчком по ☽ или
    /// в центре): держится до границы расписания.
    pub fn quiet_manual(&mut self, shell: &mut Shell, on: bool) {
        self.extra.quiet.set_manual(on, &Moment::now());
        self.apply_quiet(shell);
    }

    pub fn quiet_reload(&mut self, shell: &mut Shell, old: &Config) {
        let config = &self.config;
        if let Err(e) = self
            .extra
            .quiet
            .reconfigure(&config.quiet, config.do_not_disturb)
        {
            warn!("уведомления: расписание «не беспокоить»: {e}");
        }
        self.extra
            .history
            .configure(config.history.limit, &config.history.ignore);
        match (old.history.persist, config.history.persist) {
            (false, true) => {
                self.extra.persist = history::path();
                self.extra.dirty = true;
                self.changed(shell);
            }
            (true, false) => {
                // Передумали хранить — файла не оставляем.
                if let Some(path) = self.extra.persist.take() {
                    let _ = std::fs::remove_file(path);
                }
                self.extra.dirty = false;
            }
            _ => {}
        }
        self.apply_quiet(shell);
        self.refresh_center(shell);
    }

    // ── Центр ───────────────────────────────────────────────────────────

    fn open_surface(&self) -> Option<SurfaceId> {
        self.extra.center.as_ref().map(|c| c.surface)
    }

    pub fn is_center(&self, surface: SurfaceId) -> bool {
        self.open_surface() == Some(surface)
    }

    /// Команда `center`: `Some(true)` — открыть, `Some(false)` — закрыть,
    /// `None` — переключить.
    pub fn center_command(&mut self, shell: &mut Shell, want: Option<bool>) {
        if !self.center_enabled() {
            // Центра нет — значок ☽ хотя бы переключает «не беспокоить».
            if want.is_none() {
                let on = !self.dnd.load(Ordering::Relaxed);
                self.quiet_manual(shell, on);
            }
            return;
        }
        let shown = self.extra.center.as_ref().is_some_and(|c| !c.closing);
        match want.unwrap_or(!shown) {
            true => self.open_center(shell),
            false => self.close_center(shell),
        }
    }

    fn open_center(&mut self, shell: &mut Shell) {
        let now = shell.now();
        let motion = shell.theme().motion("center", "open", "center");
        if let Some(c) = &mut self.extra.center {
            // Прячется — вернуть.
            if c.closing {
                c.closing = false;
                self.extra.center_generation += 1;
                let surface = c.surface;
                if let Some(ui) = shell.ui(surface) {
                    ui.reveal(1.0, RISE, &motion, now);
                }
            }
            return;
        }
        let mut ui = Ui::new(shell.theme().clone(), "Уведомления")
            .root(Column::column().padding(0.0).gap(0.0))
            .transparent();
        ui.push(Center::new(
            "center",
            self.config.center.width,
            self.config.center.margin,
        ));
        ui.set_revealed(0.0);
        ui.reveal(1.0, RISE, &motion, now);
        let spec = LayerSpec {
            namespace: "mercurius-center".into(),
            level: Level::Overlay,
            edges: Edges::ALL,
            width: 0,
            height: 0,
            exclusive: 0,
            margin: [0; 4],
            keyboard: KeyboardMode::Exclusive,
            output: None,
        };
        match shell.open(Spec::Layer(spec), ui) {
            Ok(surface) => {
                info!("уведомления: центр открыт");
                self.extra.center = Some(Open {
                    surface,
                    closing: false,
                });
            }
            Err(e) => {
                warn!("центр уведомлений не открыть: {e:#}");
                return;
            }
        }
        // Карточки на экране — в центр: они там и так есть.
        let ids: Vec<u32> = self.shown.iter().map(|s| s.id).collect();
        for id in ids {
            self.close(shell, id, Reason::Dismissed);
        }
        // Пропущенное теперь видели: на панели его не считаем.
        self.extra.history.notice_all();
        self.changed(shell);
    }

    fn close_center(&mut self, shell: &mut Shell) {
        let now = shell.now();
        let Some(c) = &mut self.extra.center else {
            return;
        };
        if c.closing {
            return;
        }
        c.closing = true;
        let surface = c.surface;
        self.extra.center_generation += 1;
        let motion = shell.theme().motion("center", "close", "center");
        if let Some(ui) = shell.ui(surface) {
            ui.reveal(0.0, RISE, &motion, now);
        }
        // `length` — с замедлением: иначе закроется на полпути.
        shell.after(
            motion.length() + Duration::from_millis(16),
            CENTER_GONE | self.extra.center_generation,
        );
    }

    /// Кому из программ ещё можно ответить: узнаём у шины один раз, когда
    /// центр открывают, а не на каждом кадре.
    fn alive_senders(&self) -> Vec<String> {
        let Some(bus) = &self.bus else {
            return Vec::new();
        };
        let mut seen: Vec<String> = Vec::new();
        for g in self.extra.history.groups() {
            for e in g.entries {
                if let Some(s) = e.sender
                    && (!e.actions.is_empty() || e.default_action)
                    && !seen.contains(&s)
                {
                    seen.push(s);
                }
            }
        }
        seen.retain(|s| name_alive(bus, s));
        seen
    }

    /// Показать центру свежие данные.
    pub fn refresh_center(&mut self, shell: &mut Shell) {
        let Some(surface) = self.open_surface() else {
            return;
        };
        let alive = self.alive_senders();
        let groups = self.extra.history.groups();
        let on = self.dnd.load(Ordering::Relaxed);
        let caption = self.extra.quiet.caption(&Moment::now());
        if let Some(center) = shell
            .ui(surface)
            .and_then(|ui| ui.get_mut::<Center>("center"))
        {
            center.set_model(groups, on, caption, today(), alive);
        }
    }

    pub fn center_response(&mut self, shell: &mut Shell, surface: SurfaceId) {
        let event = shell
            .ui(surface)
            .and_then(|ui| ui.get_mut::<Center>("center"))
            .and_then(Center::take_event);
        match event {
            None => {}
            Some(Event::Close) => self.close_center(shell),
            Some(Event::ToggleDnd) => {
                let on = !self.dnd.load(Ordering::Relaxed);
                self.quiet_manual(shell, on);
            }
            Some(Event::Clear) => {
                self.extra.history.clear();
                self.changed(shell);
            }
            Some(Event::Open(id)) => {
                if let Some(e) = self.extra.history.get(id).cloned() {
                    if e.default_action && self.sender_alive(&e) {
                        self.signal("ActionInvoked", &(id, "default"));
                    }
                    self.extra.history.remove(id);
                    self.changed(shell);
                }
            }
            Some(Event::Action(id, i)) => {
                if let Some(e) = self.extra.history.get(id).cloned() {
                    if let Some((key, _)) = e.actions.get(i)
                        && self.sender_alive(&e)
                    {
                        self.signal("ActionInvoked", &(id, key.as_str()));
                    }
                    self.extra.history.remove(id);
                    self.changed(shell);
                }
            }
        }
    }

    fn sender_alive(&self, e: &Entry) -> bool {
        match (&self.bus, &e.sender) {
            (Some(bus), Some(s)) => name_alive(bus, s),
            _ => false,
        }
    }

    /// Правый щелчок в центре: убрать запись.
    pub fn center_click(&mut self, shell: &mut Shell, surface: SurfaceId, at: Point) {
        let id = shell
            .peek(surface)
            .and_then(|ui| ui.get_mut::<Center>("center"))
            .and_then(|c| c.entry_at(at));
        if let Some(id) = id {
            self.extra.history.remove(id);
            self.changed(shell);
        }
    }

    pub fn center_key(&mut self, shell: &mut Shell, surface: SurfaceId, key: &Key) -> bool {
        let now = shell.now();
        let motion = shell.theme().motion("center", "scroll", "center");
        if key.name == KeyName::Escape {
            self.close_center(shell);
            return true;
        }
        let Some(center) = shell
            .ui(surface)
            .and_then(|ui| ui.get_mut::<Center>("center"))
        else {
            return false;
        };
        let page = (center.page() * 0.9).max(WHEEL);
        match key.name {
            KeyName::Down => center.scroll_by(WHEEL, &motion, now),
            KeyName::Up => center.scroll_by(-WHEEL, &motion, now),
            KeyName::PageDown | KeyName::Space => center.scroll_by(page, &motion, now),
            KeyName::PageUp => center.scroll_by(-page, &motion, now),
            KeyName::Home => center.scroll_to_end(false, &motion, now),
            KeyName::End => center.scroll_to_end(true, &motion, now),
            _ => return false,
        }
        true
    }

    /// Компоситор закрыл поверхность центра.
    pub fn center_closed(&mut self, surface: SurfaceId) -> bool {
        if self.is_center(surface) {
            self.extra.center = None;
            return true;
        }
        false
    }

    /// Таймеры центра, расписания и записи на диск. `true` — токен был
    /// наш.
    pub fn session_timer(&mut self, shell: &mut Shell, token: u64) -> bool {
        let generation = token & 0xffff_ffff;
        match token & KIND {
            CENTER_GONE => {
                if generation == self.extra.center_generation
                    && self.extra.center.as_ref().is_some_and(|c| c.closing)
                    && let Some(c) = self.extra.center.take()
                {
                    shell.close(c.surface);
                }
            }
            QUIET => {
                if generation == self.extra.quiet_generation {
                    self.apply_quiet(shell);
                }
            }
            SAVE => {
                self.extra.save_armed = false;
                if self.extra.dirty {
                    self.extra.save();
                }
            }
            _ => return false,
        }
        true
    }

    pub fn start_session(&mut self, shell: &mut Shell) {
        self.next.fetch_max(self.extra.next_id(), Ordering::Relaxed);
        self.apply_quiet(shell);
    }
}
