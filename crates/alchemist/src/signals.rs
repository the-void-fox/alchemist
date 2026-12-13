//! SIGTERM, SIGINT, SIGHUP — выйти так же, как по quit: убрать сокет X11,
//! вернуть мониторы и консоль. Без этого `kill` или выход из сеанса
//! оставляли бы за собой мусор в /tmp.
//!
//! Сигналы блокируются в самом начале, пока потоков нет (новые наследуют
//! маску), и приходят в цикл событий через signalfd. Запущенным программам
//! маска не достаётся: std сбрасывает её перед exec.

use std::{
    io,
    os::fd::{FromRawFd, OwnedFd},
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
