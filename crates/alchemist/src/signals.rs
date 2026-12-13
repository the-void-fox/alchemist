//! SIGTERM, SIGINT, SIGHUP — выйти так же, как по quit: убрать сокет X11,
//! вернуть мониторы и консоль. Без этого `kill` или выход из сеанса
//! оставляли бы за собой мусор в /tmp.
//!
//! Сигналы блокируются в самом начале, пока потоков нет (новые наследуют
//! маску), и приходят в цикл событий через signalfd. Запущенным программам
//! маску снимаем сами (`unblock_on_exec`): std её не сбрасывает, и без этого
//! они не завершались бы ни по `kill`, ни по Ctrl+C.

use std::{
    io,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    process::Command,
    ptr,
};

use anyhow::{Result, anyhow};
use smithay::reexports::{
    calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
    rustix,
};
use tracing::info;

use crate::state::Alchemist;

const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// Перехватить сигналы завершения. Звать до первого потока.
pub fn block() -> Result<OwnedFd> {
    // SAFETY: sigset_t заполняется sigemptyset до использования; маска
    // меняется до появления других потоков; signalfd возвращает новый
    // дескриптор, которым больше никто не владеет.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in SIGNALS {
            libc::sigaddset(&mut set, signal);
        }
        let error = libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut());
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error).into());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Программа, которую запускаем, получит чистую маску сигналов, а не нашу.
/// Звать у каждой `Command`, что запускает Alchemist.
pub fn unblock_on_exec(command: &mut Command) -> &mut Command {
    // SAFETY: между fork и exec — только sigemptyset и pthread_sigmask, они
    // async-signal-safe и не выделяют память.
    unsafe {
        command.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            match libc::pthread_sigmask(libc::SIG_SETMASK, &set, ptr::null_mut()) {
                0 => Ok(()),
                error => Err(io::Error::from_raw_os_error(error)),
            }
        })
    }
}

/// Сигнал пришёл — остановить цикл событий.
pub fn listen(fd: OwnedFd, handle: &LoopHandle<'static, Alchemist>) -> Result<()> {
    handle
        .insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            |_, fd, state| {
                // signalfd_siginfo — 128 байт; номер сигнала — первые 4.
                let mut info = [0u8; 128];
                let read = rustix::io::read(&*fd, &mut info[..]);
                if let Ok(128) = read {
                    let signal = u32::from_ne_bytes([info[0], info[1], info[2], info[3]]);
                    info!("сигнал {signal}: выходим");
                }
                state.loop_signal.stop();
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| anyhow!("сигналы: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Маска сигналов процесса по /proc: поле SigBlk, шестнадцатеричное.
    fn blocked(command: &mut Command) -> u64 {
        let out = command.arg("/proc/self/status").output().unwrap();
        let status = String::from_utf8(out.stdout).unwrap();
        let line = status.lines().find(|l| l.starts_with("SigBlk:")).unwrap();
        u64::from_str_radix(line["SigBlk:".len()..].trim(), 16).unwrap()
    }

    #[test]
    fn children_do_not_inherit_blocked_signals() {
        // Поток теста — как главный поток Alchemist: SIGTERM заблокирован.
        // SAFETY: маска только этого потока; sigset_t заполнен sigemptyset.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut());
        }
        let term = 1 << (libc::SIGTERM - 1);
        assert_ne!(
            blocked(&mut Command::new("cat")) & term,
            0,
            "std маску передаёт — потому и нужен unblock_on_exec"
        );
        assert_eq!(blocked(unblock_on_exec(&mut Command::new("cat"))), 0);
    }
}
