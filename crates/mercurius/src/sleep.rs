//! Запереть сеанс перед сном: `mercurius sleep-lock`. Крышка, лаунчер,
//! `systemctl suspend` — любой сон идёт через logind. Служба держит у него
//! отсрочку (delay inhibitor): перед сном logind сообщает о нём и ждёт, пока
//! её отпустят, но не дольше `InhibitDelayMaxSec` (обычно 5 секунд).
//! Заперлось — отпускаем.
//!
//! Окон нет; в покое — только ожидание сигнала на системной шине.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use mercurius::config::Layers;
use tracing::{info, warn};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::OwnedFd,
};

use crate::lock;

/// Сколько ждать блокировку: чуть меньше, чем ждёт logind.
const PATIENCE: Duration = Duration::from_secs(4);

/// Чем кончилась попытка запереть.
#[derive(Debug, PartialEq, Eq)]
enum Locked {
    Yes,
    /// Программа вышла, не заперев: сеанс уже заперт или ошибка (она в
    /// журнале).
    Refused,
    Late,
}

pub fn main(args: &[String], _: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("блокировка перед сном: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let layers = Layers::new("lock.toml", lock::BUILTIN);
    let bus = Connection::system().context("системная шина")?;
    let logind = Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    // Сначала слушать, потом просить отсрочку: иначе сон между ними прошёл
    // бы незамеченным.
    let signals = logind.receive_signal("PrepareForSleep")?;
    let mut hold = Some(inhibit(&logind)?);
    info!("блокировка перед сном: слежу за logind");
    for signal in signals {
        let falling: bool = signal.body().deserialize()?;
        if !falling {
            // Проснулись: отсрочка нужна к следующему разу.
            if hold.is_none() {
                hold = Some(inhibit(&logind)?);
            }
            continue;
        }
        if wanted(&layers) {
            match lock_now() {
                Ok(Locked::Yes) => info!("блокировка перед сном: заперто"),
                Ok(Locked::Refused) => {
                    warn!("блокировка перед сном: не запер — уже заперто или ошибка выше");
                }
                Ok(Locked::Late) => warn!("блокировка перед сном: не успел за {PATIENCE:?}"),
                Err(e) => warn!("блокировка перед сном: {e:#}"),
            }
        }
        // Отпустить: можно спать.
        hold = None;
    }
    // Код ошибки — чтобы systemd поднял службу снова.
    bail!("блокировка перед сном: системная шина закрылась")
}

fn inhibit(logind: &Proxy<'_>) -> Result<OwnedFd> {
    let why = ("sleep", "Mercurius", "запереть сеанс перед сном", "delay");
    logind
        .call("Inhibit", &why)
        .context("logind не дал отсрочку сна")
}

/// Включено ли сейчас: настройки могли поменяться, пока компьютер не спал.
/// Файл сломан — запираем: молча открытый сеанс хуже.
fn wanted(layers: &Layers) -> bool {
    match layers.load::<lock::Config>() {
        Ok(config) => config.before_sleep,
        Err(e) => {
            warn!("блокировка перед сном: настройки не прочитать: {e:#}");
            true
        }
    }
}

fn lock_now() -> Result<Locked> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["lock", lock::READY]);
    wait_ready(command, PATIENCE)
}

/// Запустить блокировку и дождаться её строчки «заперто». Сама программа
/// живёт дальше — до верного пароля.
fn wait_ready(mut command: Command, patience: Duration) -> Result<Locked> {
    let mut child = (command.stdin(Stdio::null()).stdout(Stdio::piped()))
        .spawn()
        .context("не запустить mercurius lock")?;
    let stdout = child.stdout.take().context("нет stdout")?;
    let (sender, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("sleep-lock".into())
        .spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(stdout).read_line(&mut line);
            let _ = sender.send(read.is_ok_and(|n| n > 0));
            // Дождаться конца, иначе останется зомби.
            let _ = child.wait();
        })?;
    Ok(match answer.recv_timeout(patience) {
        Ok(true) => Locked::Yes,
        Ok(false) => Locked::Refused,
        Err(_) => Locked::Late,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, patience: u64) -> Locked {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        wait_ready(command, Duration::from_millis(patience)).unwrap()
    }

    #[test]
    fn waits_for_the_line_not_for_the_end() {
        assert_eq!(sh("echo заперто; exec sleep 1", 900), Locked::Yes);
        assert_eq!(sh("exit 1", 5000), Locked::Refused);
        assert_eq!(sh("exec sleep 1", 50), Locked::Late);
    }

    #[test]
    fn on_by_default_and_a_choice_turns_it_off() {
        let none = Layers::with_user(lock::BUILTIN, PathBuf::from("/nonexistent"));
        assert!(wanted(&none));
        let user = std::env::temp_dir().join(format!("mercurius-sleep-{}", std::process::id()));
        std::fs::write(&user, "before-sleep = false\n").unwrap();
        let off = wanted(&Layers::with_user(lock::BUILTIN, user.clone()));
        std::fs::remove_file(&user).unwrap();
        assert!(!off);
    }
}
