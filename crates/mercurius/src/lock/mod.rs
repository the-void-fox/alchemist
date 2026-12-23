//! Экран блокировки: `mercurius lock`. Запирает сеанс через
//! ext-session-lock (композитор прячет окна, ввод — только нам), рисует
//! на каждом мониторе круг обоев со знаком планеты дня и часами, на
//! мониторе с курсором — поле пароля, плеер, питание и число пропущенных
//! уведомлений. Пароль проверяет PAM (служба `mercurius-lock`) в своём
//! потоке; верный — экран гаснет и сеанс отпирается.
//!
//! Упала программа — сеанс остаётся запертым (так ведёт себя композитор):
//! новый `mercurius lock` подхватывает его.
//!
//! Кадры — только по вводу и раз в минуту (часы), с `seconds = true` —
//! раз в секунду. Настройки — `lock.toml` слоями и раздел `lock` в Соли;
//! где круг — из настроек обоев (`wallpaper.toml`), чтобы он стоял там же.

mod auth;
mod build;
mod day;
mod field;
#[cfg(not(feature = "lock-fake-auth"))]
mod pam;
mod screen;

use std::{
    cell::RefCell, collections::HashMap, io::Write, path::PathBuf, process::Command, rc::Rc,
    time::Duration,
};

use anyhow::{Result, bail};
use mercurius::{
    config::Layers,
    layout::Group,
    shell::{LockSpec, Program, Shell, Spec, SurfaceId, run, short_layout},
    theme::ThemeSource,
    ui::Ui,
    widget::{Key, KeyName, Response},
};
use serde::Deserialize;
use tracing::{info, warn};

use self::{
    auth::{Authenticator, Checker, Verdict},
    field::{FAILED_FOR, Phase},
    screen::{Hit, Place, Screen, State},
};
use crate::{
    clock,
    sign::{Look, SignPlace},
};

pub const BUILTIN: &str = include_str!("../../lock.toml");
/// Сказать в stdout строчкой, когда сеанс заперт: её ждёт `sleep-lock`.
pub const READY: &str = "--ready";
const WALLPAPER: &str = include_str!("../../wallpaper.toml");

const CONFIG: u64 = 1;
const WALL: u64 = 2;
const NOTES: u64 = 3;
const LEAVE: u64 = 4;
/// Ошибка гаснет: `EXPIRE | поколение`.
const EXPIRE: u64 = 1 << 32;
/// Нажатая раз кнопка питания остывает: `DISARM | поколение`.
const DISARM: u64 = 2 << 32;
/// Часы: `TICK | поколение` (сменили `seconds` — новая очередь).
const TICK: u64 = 3 << 32;
/// Сколько кнопка питания ждёт второго нажатия.
const ARMED_FOR: Duration = Duration::from_secs(4);

/// Вид экрана.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum LockLayout {
    /// Круг по центру, внутри — знак дня, часы, дата и поле (вариант B).
    Center,
    /// Круг на месте обоев, знак дня в его середине, часы и поле — колонкой
    /// слева (вариант A).
    Side,
}

/// Что сказать о пропущенных уведомлениях.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Notifications {
    /// Только число: «3 уведомления · текст скрыт до входа».
    Count,
    None,
}

/// Кнопка питания вверху справа.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Power {
    Suspend,
    Reboot,
    Poweroff,
}

impl Power {
    pub fn label(self) -> &'static str {
        match self {
            Self::Suspend => "сон",
            Self::Reboot => "перезагрузка",
            Self::Poweroff => "выключение",
        }
    }

    /// Команда `systemctl`.
    fn verb(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::Reboot => "reboot",
            Self::Poweroff => "poweroff",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub layout: LockLayout,
    pub day_sign: bool,
    pub seconds: bool,
    pub media: bool,
    pub notifications: Notifications,
    pub power: Vec<Power>,
    pub shake: bool,
    /// Читает `mercurius sleep-lock`.
    #[cfg_attr(not(feature = "lock-sleep"), allow(dead_code))]
    pub before_sleep: bool,
}

/// Из настроек обоев — только где круг и какие у него части; прочие ключи
/// не нужны (и не проверяются: это дело обоев).
#[derive(Clone, Debug, Deserialize)]
struct Wallpaper {
    art: WallArt,
    #[serde(default)]
    parts: Look,
    #[serde(default)]
    outputs: HashMap<String, WallOutput>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct WallArt {
    position: f64,
    size: f64,
    motto: bool,
    construction: bool,
    grain: bool,
    margin_note: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct WallOutput {
    position: Option<f64>,
    size: Option<f64>,
    motto: Option<bool>,
    construction: Option<bool>,
    grain: Option<bool>,
    margin_note: Option<bool>,
}

impl Wallpaper {
    fn place(&self, output: &str) -> Place {
        let o = self.outputs.get(output).cloned().unwrap_or_default();
        let a = &self.art;
        Place {
            position: o.position.unwrap_or(a.position),
            size: o.size.unwrap_or(a.size),
            motto: o.motto.unwrap_or(a.motto),
            construction: o.construction.unwrap_or(a.construction),
            grain: o.grain.unwrap_or(a.grain),
            margin_note: o.margin_note.unwrap_or(a.margin_note),
            // Знак в середине — свой, дня: он остаётся на месте.
            look: Look {
                sign: SignPlace::default(),
                ..self.parts.clone()
            },
        }
    }
}

/// Ответ потока проверки.
struct Checked(Verdict);

/// Кто проверяет пароль: PAM или, в сборке для проверки, подставной.
#[cfg(not(feature = "lock-fake-auth"))]
fn authenticator() -> Result<Box<dyn Authenticator>> {
    Ok(Box::new(pam::Pam::new()?))
}

#[cfg(feature = "lock-fake-auth")]
fn authenticator() -> Result<Box<dyn Authenticator>> {
    warn!(
        "блокировка: сборка для проверки — пароль подставной («{}»), PAM не спрашивается",
        auth::FAKE_PASSWORD
    );
    Ok(Box::new(auth::Fake {
        delay: Duration::from_millis(800),
    }))
}

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let ready = args.iter().any(|a| a == READY);
    if let Some(other) = args.iter().find(|a| *a != READY) {
        bail!("блокировка: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let layers = Layers::new("lock.toml", BUILTIN);
    let config: Config = layers.load()?;
    let wall = Layers::new("wallpaper.toml", WALLPAPER);
    let wallpaper: Wallpaper = wall.load()?;
    // Проверить, что пароль вообще есть чем проверить, — до того как
    // запирать.
    let auth = authenticator()?;
    let outcome = Rc::new(RefCell::new(None::<String>));
    let state = State::new(config.clone(), clock::now(), session_title());
    let lock = Locker {
        config,
        layers,
        wall,
        wallpaper,
        state: Rc::new(RefCell::new(state)),
        surfaces: Vec::new(),
        auth: Some(auth),
        checker: None,
        #[cfg(feature = "lock-media")]
        media: None,
        locked: false,
        ready,
        leaving: false,
        expire: 0,
        disarm: 0,
        ticks: 0,
        outcome: outcome.clone(),
    };
    run(lock, theme, Some(source))?;
    if let Some(e) = outcome.take() {
        bail!(e);
    }
    Ok(())
}

/// Имя сеанса для угла: первое из `XDG_CURRENT_DESKTOP`.
fn session_title() -> String {
    std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .and_then(|d| d.split(':').next().map(str::to_string))
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "alchemist".into())
}

/// Файл состояния сервера уведомлений: вторая строка — сколько пропущено
/// (пишет `mercurius notify`, когда в notify.toml `center.badge = true`).
fn notify_state() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Some(PathBuf::from(dir).join(format!("mercurius-notify.{display}.dnd")))
}

fn missed_in(text: &str) -> usize {
    (text.lines().nth(1))
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or(0)
}

struct Locker {
    config: Config,
    layers: Layers,
    wall: Layers,
    wallpaper: Wallpaper,
    state: Rc<RefCell<State>>,
    surfaces: Vec<(String, SurfaceId)>,
    /// До запуска потока проверки.
    auth: Option<Box<dyn Authenticator>>,
    checker: Option<Checker>,
    #[cfg(feature = "lock-media")]
    media: Option<std::sync::mpsc::Sender<crate::media::Ask>>,
    /// Композитор подтвердил: сеанс заперт.
    locked: bool,
    /// Сказать об этом в stdout.
    ready: bool,
    /// Пароль верный, экран гаснет.
    leaving: bool,
    expire: u64,
    disarm: u64,
    /// Номер очереди часов: сменили `seconds` — старая гаснет.
    ticks: u64,
    outcome: Rc<RefCell<Option<String>>>,
}

impl Locker {
    fn fail(&mut self, shell: &mut Shell, why: String) {
        warn!("блокировка: {why}");
        self.outcome.replace(Some(why));
        shell.exit();
    }

    fn redraw(&self, shell: &mut Shell) {
        for (_, id) in &self.surfaces {
            shell.ui(*id);
        }
    }

    fn output_of(&self, surface: SurfaceId) -> Option<&str> {
        (self.surfaces.iter())
            .find(|(_, id)| *id == surface)
            .map(|(name, _)| name.as_str())
    }

    /// Поверхность на каждом мониторе; поле — там, где курсор.
    fn sync(&mut self, shell: &mut Shell) {
        if self.leaving || self.checker.is_none() {
            return;
        }
        let outputs: Vec<String> = shell.outputs().into_iter().map(|o| o.name).collect();
        self.surfaces.retain(|(name, id)| {
            let keep = outputs.contains(name);
            if !keep {
                shell.close(*id);
            }
            keep
        });
        for name in outputs {
            if self.surfaces.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let screen = Screen::new(&name, self.state.clone(), self.wallpaper.place(&name));
            let mut ui = Ui::new(shell.theme().clone(), "Экран блокировки")
                .root(Group::column().padding(0.0).gap(0.0));
            ui.push(screen);
            let spec = Spec::Lock(LockSpec {
                output: name.clone(),
            });
            match shell.open(spec, ui) {
                Ok(id) => self.surfaces.push((name, id)),
                Err(e) => warn!("блокировка на {name}: {e:#}"),
            }
        }
        let names: Vec<&String> = self.surfaces.iter().map(|(n, _)| n).collect();
        let mut st = self.state.borrow_mut();
        if st.primary.as_ref().is_none_or(|p| !names.contains(&p)) {
            let by_input = (shell.pointer_surface())
                .or(shell.keyboard_surface())
                .and_then(|id| self.output_of(id));
            st.primary = by_input
                .map(str::to_string)
                .or_else(|| names.first().map(|n| n.to_string()));
        }
    }

    fn tick(&self, shell: &mut Shell) {
        let next = clock::until_next(self.config.seconds);
        shell.after(next, TICK | self.ticks);
    }

    fn read_missed(&self) {
        let missed = (notify_state())
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or(0, |t| missed_in(&t));
        self.state.borrow_mut().missed = missed;
    }

    fn keyboard(&self, shell: &Shell) {
        let mut st = self.state.borrow_mut();
        st.field.caps_lock = shell.caps_lock();
        st.field.layout = (shell.keyboard_layout()).map(|name| short_layout(name, &HashMap::new()));
    }

    #[cfg(feature = "lock-media")]
    fn start_media(&mut self, shell: &mut Shell) {
        if self.config.media && self.media.is_none() {
            self.media = Some(crate::media::start(shell.sender()));
        }
    }

    #[cfg(not(feature = "lock-media"))]
    fn start_media(&mut self, _: &mut Shell) {}

    /// Пароль верный: всё, кроме круга, гаснет, потом сеанс отпирается.
    fn leave(&mut self, shell: &mut Shell) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        info!("блокировка: пароль верный, отпираю");
        let now = shell.now();
        let motion = shell.theme().motion("lock", "leave", "screen");
        let length = motion.length();
        self.state.borrow_mut().shown.go(0.0, &motion, now);
        self.redraw(shell);
        if length.is_zero() {
            self.open_session(shell);
        } else {
            shell.after(length + Duration::from_millis(16), LEAVE);
        }
    }

    fn open_session(&mut self, shell: &mut Shell) {
        shell.unlock_session();
        self.surfaces.clear();
        shell.exit();
    }

    fn power(&mut self, shell: &mut Shell, index: usize) {
        let Some(&what) = self.config.power.get(index) else {
            return;
        };
        let mut st = self.state.borrow_mut();
        if st.armed != Some(index) {
            // Первое нажатие — переспросить.
            st.armed = Some(index);
            drop(st);
            self.disarm += 1;
            shell.after(ARMED_FOR, DISARM | self.disarm);
            return;
        }
        st.armed = None;
        drop(st);
        info!("блокировка: {}", what.verb());
        match Command::new("systemctl").arg(what.verb()).spawn() {
            // Дождаться в стороне: не оставлять зомби.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => warn!("блокировка: systemctl {}: {e}", what.verb()),
        }
    }

    fn key_field(&mut self, shell: &mut Shell, key: &Key) {
        let now = shell.now();
        let mut st = self.state.borrow_mut();
        match key.name {
            KeyName::Escape => {
                if st.armed.take().is_none() {
                    st.field.clear();
                }
            }
            KeyName::Enter => {
                if let Some(secret) = st.field.submit() {
                    st.checking_since = now;
                    let sent = self.checker.as_ref().is_some_and(|c| c.check(secret));
                    if !sent {
                        let verdict = Verdict::Broken("проверка не запустилась".into());
                        st.field.checked(&verdict, now);
                    }
                }
            }
            KeyName::Backspace => {
                st.field.backspace();
            }
            _ => {
                if let Some(text) = key.typed()
                    && st.field.type_text(text, now) > 0
                {
                    // Шкала — на деление за каждый знак.
                    let motion = shell.theme().motion("lock", "turn", "screen");
                    let to = st.field.turns() as f64;
                    st.turn.go(to, &motion, now);
                }
            }
        }
    }

    fn checked(&mut self, shell: &mut Shell, verdict: Verdict) {
        let now = shell.now();
        let mut st = self.state.borrow_mut();
        st.field.checked(&verdict, now);
        match st.field.phase() {
            Phase::Open => {
                drop(st);
                self.leave(shell);
            }
            Phase::Failed => {
                let motion = shell.theme().motion("lock", "shake", "screen");
                st.shake = transmutatio::Tween::new(0.0);
                st.shake.go(1.0, &motion, now);
                drop(st);
                self.expire += 1;
                shell.after(FAILED_FOR + Duration::from_millis(20), EXPIRE | self.expire);
                self.redraw(shell);
            }
            _ => {}
        }
    }
}

impl Program for Locker {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        for watch in self.wall.watch() {
            shell.watch(watch, WALL);
        }
        if let Some(path) = notify_state() {
            match sal::Watch::file(&path) {
                Ok(watch) => shell.watch(watch, NOTES),
                Err(e) => warn!("блокировка: {}: {e}", path.display()),
            }
        }
        self.read_missed();
        if let Err(e) = shell.lock_session() {
            return self.fail(shell, format!("{e:#}"));
        }
        let sender = shell.sender();
        if let Some(auth) = self.auth.take() {
            self.checker = Some(Checker::start(auth, move |verdict| {
                let _ = sender.send(Box::new(Checked(verdict)));
            }));
        }
        self.keyboard(shell);
        self.start_media(shell);
        self.tick(shell);
        self.sync(shell);
    }

    fn locked(&mut self, shell: &mut Shell) {
        info!("блокировка: сеанс заперт");
        self.locked = true;
        if std::mem::take(&mut self.ready) {
            // Не println!: читателя могло уже не быть, и это не беда.
            let _ = writeln!(std::io::stdout(), "заперто");
        }
        self.sync(shell);
    }

    fn lock_finished(&mut self, shell: &mut Shell) {
        self.surfaces.clear();
        if self.leaving {
            return shell.exit();
        }
        if self.locked {
            warn!("блокировка: композитор снял блокировку сам");
            return shell.exit();
        }
        self.fail(
            shell,
            "композитор не дал запереть сеанс: уже работает другой блокировщик?".into(),
        );
    }

    fn outputs_changed(&mut self, shell: &mut Shell) {
        self.sync(shell);
        self.redraw(shell);
    }

    fn closed(&mut self, _: &mut Shell, _: SurfaceId) {
        // Поверхности блокировки закрывает только сама программа.
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        // Вся клавиатура — полю: виджетам и сочетаниям ничего.
        if self.leaving {
            return true;
        }
        self.state.borrow_mut().build.hurry(shell.now());
        self.key_field(shell, key);
        self.redraw(shell);
        true
    }

    fn pointer_entered(&mut self, shell: &mut Shell, surface: SurfaceId) {
        let Some(name) = self.output_of(surface).map(str::to_string) else {
            return;
        };
        let mut st = self.state.borrow_mut();
        if st.primary.as_deref() != Some(name.as_str()) {
            // Поле переезжает вместе с набранным.
            st.primary = Some(name);
            drop(st);
            self.redraw(shell);
        }
    }

    fn keyboard_changed(&mut self, shell: &mut Shell) {
        self.keyboard(shell);
        self.redraw(shell);
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, _: &str, response: Response) {
        if self.leaving {
            return;
        }
        let Response::Activated(code) = response else {
            return;
        };
        match Hit::from_code(code) {
            Some(Hit::Power(i)) => self.power(shell, i),
            #[cfg(feature = "lock-media")]
            Some(hit) => {
                use crate::media::Ask;
                let ask = match hit {
                    Hit::Previous => Ask::Previous,
                    Hit::Next => Ask::Next,
                    _ => Ask::PlayPause,
                };
                if let Some(media) = &self.media {
                    let _ = media.send(ask);
                }
            }
            _ => {}
        }
        self.redraw(shell);
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        let message = match message.downcast::<Checked>() {
            Ok(checked) => return self.checked(shell, checked.0),
            Err(other) => other,
        };
        #[cfg(feature = "lock-media")]
        if let Ok(playing) = message.downcast::<crate::media::Playing>() {
            let shown = playing.players.iter().find(|p| p.shown);
            let track = playing.now.as_ref().map(|now| screen::Track {
                title: now.title.clone(),
                artist: now.artist.clone(),
                label: shown.map(|p| p.label.clone()).unwrap_or_default(),
                playing: now.playing,
                length: now.length,
                position: now.position,
            });
            self.state.borrow_mut().track = track;
            self.redraw(shell);
        }
        #[cfg(not(feature = "lock-media"))]
        drop(message);
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        let now = shell.now();
        if token == TICK | self.ticks {
            self.state.borrow_mut().time = clock::now();
            self.redraw(shell);
            self.tick(shell);
        } else if token == EXPIRE | self.expire {
            if self.state.borrow_mut().field.expire(now) {
                self.redraw(shell);
            }
        } else if token == DISARM | self.disarm {
            self.state.borrow_mut().armed = None;
            self.redraw(shell);
        } else if token == LEAVE {
            self.open_session(shell);
        }
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        match token {
            CONFIG => match self.layers.reload::<Config>() {
                Ok(None) => {}
                Ok(Some(config)) => {
                    info!("блокировка: настройки перечитаны");
                    let seconds = config.seconds != self.config.seconds;
                    self.config = config.clone();
                    self.state.borrow_mut().config = config;
                    if seconds {
                        self.ticks += 1;
                        self.tick(shell);
                    }
                    self.start_media(shell);
                    self.redraw(shell);
                }
                Err(e) => warn!("блокировка: настройки не перечитать: {e:#}"),
            },
            WALL => match self.wall.reload::<Wallpaper>() {
                Ok(None) => {}
                Ok(Some(wallpaper)) => {
                    self.wallpaper = wallpaper;
                    for (name, id) in &self.surfaces {
                        let place = self.wallpaper.place(name);
                        if let Some(screen) =
                            shell.ui(*id).and_then(|ui| ui.get_mut::<Screen>("screen"))
                        {
                            screen.set_place(place);
                        }
                    }
                }
                Err(e) => warn!("блокировка: настройки обоев не перечитать: {e:#}"),
            },
            NOTES => {
                self.read_missed();
                self.redraw(shell);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_parses() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        assert_eq!(config.layout, LockLayout::Center);
        assert!(config.day_sign && config.media && config.shake);
        assert!(!config.seconds, "секунд нет: кадр раз в минуту");
        assert_eq!(config.notifications, Notifications::Count);
        assert_eq!(
            config.power,
            [Power::Suspend, Power::Reboot, Power::Poweroff]
        );
    }

    #[test]
    fn user_layer_and_unknown_keys() {
        let user = std::env::temp_dir().join(format!("mercurius-lock-{}.toml", std::process::id()));
        std::fs::write(
            &user,
            "layout = \"side\"\npower = []\nnotifications = \"none\"\n",
        )
        .unwrap();
        let config: Config = Layers::with_user(BUILTIN, user.clone()).load().unwrap();
        assert_eq!(config.layout, LockLayout::Side);
        assert!(config.power.is_empty());
        assert_eq!(config.notifications, Notifications::None);
        // Опечатка в своём файле — слой пропускается, остаются встроенные.
        std::fs::write(&user, "layot = \"side\"\n").unwrap();
        let config: Config = Layers::with_user(BUILTIN, user.clone()).load().unwrap();
        std::fs::remove_file(&user).unwrap();
        assert_eq!(config.layout, LockLayout::Center);
    }

    #[test]
    fn circle_where_the_wallpaper_has_it() {
        let user =
            std::env::temp_dir().join(format!("mercurius-lockw-{}.toml", std::process::id()));
        std::fs::write(
            &user,
            "kind = \"art\"\n[art]\nposition = 0.3\n[outputs.DP-2]\nsize = 0.5\ngrain = false\n",
        )
        .unwrap();
        let wallpaper: Wallpaper = Layers::with_user(WALLPAPER, user.clone()).load().unwrap();
        std::fs::remove_file(&user).unwrap();
        let p = wallpaper.place("DP-1");
        assert_eq!((p.position, p.size), (0.3, 0.8));
        assert!(p.grain && p.motto);
        let p = wallpaper.place("DP-2");
        assert_eq!((p.position, p.size), (0.3, 0.5));
        assert!(!p.grain);
    }

    #[test]
    fn missed_count_from_state_file() {
        assert_eq!(missed_in("off\n3\n"), 3);
        assert_eq!(missed_in("on\n"), 0);
        assert_eq!(missed_in(""), 0);
        assert_eq!(missed_in("off\nмусор\n"), 0);
    }
}
