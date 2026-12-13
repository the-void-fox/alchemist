//! X11-программы через xwayland-satellite: он запускает Xwayland и
//! показывает его окна как обычные окна Wayland, так что макетам, фокусу и
//! анимациям X11 не видно.
//!
//! Сокет X-дисплея (`/tmp/.X11-unix/XN` и такой же абстрактный) держит
//! Alchemist, а satellite запускается, только когда к нему постучится первая
//! X-программа: без них Xwayland не занимает память. Упал — следующая
//! X-программа запустит его снова; дисплей и DISPLAY у программ те же.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::{
        fd::{AsRawFd, BorrowedFd},
        linux::net::SocketAddrExt,
        unix::{
            net::{SocketAddr, UnixListener},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Deserialize;
use smithay::reexports::{
    calloop::{
        Interest, LoopHandle, Mode, PostAction, RegistrationToken,
        channel::{self, Event, Sender},
        generic::Generic,
        timer::{TimeoutAction, Timer},
    },
    rustix::io::{FdFlags, fcntl_setfd},
};
use tracing::{info, warn};

use crate::state::Alchemist;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct XwaylandConfig {
    pub enable: bool,
    /// Программа satellite: имя в PATH или путь.
    pub command: String,
}

/// Пакет Nix зашивает сюда путь к satellite; без него — поиск в PATH.
const SATELLITE: &str = match option_env!("ALCHEMIST_SATELLITE") {
    Some(path) => path,
    None => "xwayland-satellite",
};

impl Default for XwaylandConfig {
    fn default() -> Self {
        Self {
            enable: true,
            command: SATELLITE.into(),
        }
    }
}

/// Где X-дисплеи держат сокеты и замки.
const SOCKET_DIR: &str = "/tmp/.X11-unix";
/// Сколько дисплеев перебрать в поисках свободного.
const DISPLAYS: u32 = 64;
/// Упал быстрее — следующий запуск не сразу.
const QUICK_EXIT: Duration = Duration::from_secs(5);

pub struct Xwayland {
    /// `:N` — для DISPLAY у программ.
    pub display: String,
    command: PathBuf,
    lock: PathBuf,
    socket: PathBuf,
    /// Сокет в файловой системе и абстрактный: Xlib пробует оба.
    listeners: [UnixListener; 2],
    /// Слушаем, не стучится ли X-программа. Пока satellite работает —
    /// выключены: сокеты принимает он.
    watches: Vec<RegistrationToken>,
    exits: Sender<ExitStatus>,
    started: Option<Instant>,
    /// Сколько раз подряд падал сразу после запуска.
    quick_exits: u32,
}

impl Xwayland {
    /// Занять свободный X-дисплей. `None` — X11 не будет: выключен в
    /// конфиге или satellite не найден.
    pub fn setup(config: &XwaylandConfig, handle: &LoopHandle<'static, Alchemist>) -> Option<Self> {
        if !config.enable {
            return None;
        }
        let Some(command) = find_program(&config.command) else {
            info!("{} не найден — X11-программы не запустятся", config.command);
            return None;
        };
        match Self::bind(command, handle) {
            Ok(xwayland) => {
                info!("X11: DISPLAY={}", xwayland.display);
                Some(xwayland)
            }
            Err(e) => {
                warn!("X11: {e:#}");
                None
            }
        }
    }

    fn bind(command: PathBuf, handle: &LoopHandle<'static, Alchemist>) -> Result<Self> {
        let (number, lock, socket, listeners) = (0..DISPLAYS)
            .find_map(|n| {
                claim(n)
                    .transpose()
                    .map(|r| r.map(|(l, s, ls)| (n, l, s, ls)))
            })
            .context("нет свободного X-дисплея")??;

        let (exits, channel) = channel::channel();
        handle
            .insert_source(channel, |event, _, state| {
                if let Event::Msg(status) = event {
                    state.satellite_exited(status);
                }
            })
            .map_err(|e| anyhow::anyhow!("канал satellite: {e}"))?;

        let mut xwayland = Self {
            display: format!(":{number}"),
            command,
            lock,
            socket,
            listeners,
            watches: Vec::new(),
            exits,
            started: None,
            quick_exits: 0,
        };
        for (index, listener) in xwayland.listeners.iter().enumerate() {
            // Своя копия дескриптора: сам сокет нужен, чтобы отдать его
            // satellite.
            let watch = listener.try_clone().context("копия сокета")?;
            let token = handle
                .insert_source(
                    Generic::new(watch, Interest::READ, Mode::Level),
                    move |_, _, state| {
                        state.start_satellite(index);
                        // Свой источник выключаем ответом: через handle из
                        // своего же обработчика calloop этого не даст.
                        Ok(PostAction::Disable)
                    },
                )
                .map_err(|e| anyhow::anyhow!("сокет X11: {e}"))?;
            xwayland.watches.push(token);
        }
        Ok(xwayland)
    }

    /// Слушать сокеты или нет. `except` — источник, который сейчас
    /// обрабатывается: его выключит сам ответ обработчика.
    fn watch(&self, handle: &LoopHandle<'static, Alchemist>, on: bool, except: Option<usize>) {
        for (index, token) in self.watches.iter().enumerate() {
            if Some(index) == except {
                continue;
            }
            let result = if on {
                handle.enable(token)
            } else {
                handle.disable(token)
            };
            if let Err(e) = result {
                warn!("X11: сокет: {e}");
            }
        }
    }
}

impl Drop for Xwayland {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.lock);
    }
}

type Claimed = (PathBuf, PathBuf, [UnixListener; 2]);

/// Занять дисплей `n`: замок `/tmp/.XN-lock` и оба сокета. `Ok(None)` —
/// занят кем-то другим.
fn claim(n: u32) -> Result<Option<Claimed>> {
    let lock = PathBuf::from(format!("/tmp/.X{n}-lock"));
    let socket = PathBuf::from(format!("{SOCKET_DIR}/X{n}"));
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&lock) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            // Замок от умершего X-сервера: забираем.
            if lock_owner_alive(&lock) {
                return Ok(None);
            }
            let _ = fs::remove_file(&lock);
            match OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(file) => file,
                Err(_) => return Ok(None),
            }
        }
        Err(e) => return Err(e).with_context(|| format!("{}", lock.display())),
    };
    // Как у X-серверов: pid в 10 знаков и перевод строки.
    writeln!(file, "{:>10}", std::process::id())?;

    let release = |e: anyhow::Error| {
        let _ = fs::remove_file(&lock);
        e
    };
    let name = format!("{SOCKET_DIR}/X{n}");
    let abstract_socket = match SocketAddr::from_abstract_name(name.as_bytes())
        .and_then(|addr| UnixListener::bind_addr(&addr))
    {
        Ok(listener) => listener,
        // Абстрактный занят — дисплей чужой, хоть замка и не было.
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            let _ = fs::remove_file(&lock);
            return Ok(None);
        }
        Err(e) => return Err(release(e.into())),
    };
    fs::create_dir_all(SOCKET_DIR).map_err(|e| release(e.into()))?;
    // Замок наш — старый файл сокета ничей.
    let _ = fs::remove_file(&socket);
    let path_socket = UnixListener::bind(&socket)
        .with_context(|| format!("{}", socket.display()))
        .map_err(release)?;
    Ok(Some((lock, socket, [path_socket, abstract_socket])))
}

fn lock_owner_alive(lock: &Path) -> bool {
    let Ok(text) = fs::read_to_string(lock) else {
        // Не прочитать — не трогаем.
        return true;
    };
    match text.trim().parse::<u32>() {
        Ok(pid) => Path::new("/proc").join(pid.to_string()).exists(),
        Err(_) => true,
    }
}

/// Найти программу как это сделала бы оболочка.
fn find_program(command: &str) -> Option<PathBuf> {
    if command.contains('/') {
        return Path::new(command).is_file().then(|| command.into());
    }
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join(command))
        .find(|path| path.is_file())
}

impl Alchemist {
    /// X-программа стучится в сокет `source`: запустить satellite и отдать
    /// сокеты ему.
    fn start_satellite(&mut self, source: usize) {
        let Some(xwayland) = &mut self.xwayland else {
            return;
        };
        xwayland.watch(&self.loop_handle, false, Some(source));
        let fds = xwayland.listeners.each_ref().map(|l| l.as_raw_fd());
        let mut process = Command::new(&xwayland.command);
        process
            .arg(&xwayland.display)
            .args(["-listenfd", &fds[0].to_string()])
            .args(["-listenfd", &fds[1].to_string()])
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env_remove("DISPLAY")
            .stdin(Stdio::null());
        crate::signals::unblock_on_exec(&mut process);
        // SAFETY: между fork и exec — только fcntl, он async-signal-safe.
        // Сокеты открыты с CLOEXEC; satellite должен их унаследовать.
        unsafe {
            process.pre_exec(move || {
                for fd in fds {
                    fcntl_setfd(BorrowedFd::borrow_raw(fd), FdFlags::empty())?;
                }
                Ok(())
            });
        }
        match process.spawn() {
            Ok(mut child) => {
                info!("X11: запущен satellite");
                xwayland.started = Some(Instant::now());
                let exits = xwayland.exits.clone();
                std::thread::spawn(move || {
                    if let Ok(status) = child.wait() {
                        let _ = exits.send(status);
                    }
                });
            }
            Err(e) => {
                // Программа пропала после запуска Alchemist: X11 больше не
                // будет, а стучащиеся пусть получат отказ, а не ждут вечно.
                warn!("X11: не запустить {}: {e}", xwayland.command.display());
                self.stop_xwayland(Some(source));
            }
        }
    }

    fn satellite_exited(&mut self, status: ExitStatus) {
        let Some(xwayland) = &mut self.xwayland else {
            return;
        };
        let quick = xwayland
            .started
            .take()
            .is_some_and(|t| t.elapsed() < QUICK_EXIT);
        xwayland.quick_exits = if quick { xwayland.quick_exits + 1 } else { 0 };
        if xwayland.quick_exits == 0 {
            info!("X11: satellite завершился ({status}); запустится снова по требованию");
            xwayland.watch(&self.loop_handle, true, None);
            return;
        }
        // Падает сразу: ждём всё дольше, чтобы не крутиться впустую.
        let delay = Duration::from_secs(1 << xwayland.quick_exits.min(5));
        warn!(
            "X11: satellite упал сразу после запуска ({status}); снова — через {} с",
            delay.as_secs()
        );
        let timer = Timer::from_duration(delay);
        let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
            if let Some(xwayland) = &state.xwayland {
                xwayland.watch(&state.loop_handle, true, None);
            }
            TimeoutAction::Drop
        });
        if let Err(e) = inserted {
            warn!("X11: таймер: {e}");
        }
    }

    /// Закрыть X-дисплей насовсем. Источник `except` занят своим
    /// обработчиком: его не удалить, пока тот не вернётся.
    fn stop_xwayland(&mut self, except: Option<usize>) {
        if let Some(xwayland) = self.xwayland.take() {
            for (index, &token) in xwayland.watches.iter().enumerate() {
                if Some(index) == except {
                    // Удалим на следующем витке: в нём копия сокета, а
                    // абстрактный сокет живёт, пока открыт хоть один.
                    self.loop_handle
                        .insert_idle(move |state| state.loop_handle.remove(token));
                } else {
                    self.loop_handle.remove(token);
                }
            }
        }
    }

    /// DISPLAY для запускаемых программ.
    pub fn x_display(&self) -> Option<&str> {
        self.xwayland.as_ref().map(|x| x.display.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_programs_like_a_shell() {
        assert!(find_program("sh").is_some());
        assert!(find_program("no-such-program-anywhere").is_none());
        assert!(find_program("/no/such/path").is_none());
    }
}
