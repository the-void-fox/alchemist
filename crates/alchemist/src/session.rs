//! Сеанс systemd. Порталы (трансляция экрана, выбор файла) и службы
//! пользователя запускает не Alchemist, а systemd и D-Bus: им нужно знать
//! дисплей, а порталам — ещё и поднятый graphical-session.target.
//!
//! На своём железе Alchemist отдаёт им своё окружение и запускает
//! `alchemist-session.target`, который тянет за собой graphical-session.target
//! (в модуле NixOS он есть). При выходе — останавливает: службы сеанса не
//! переживут композитор. Внутри другого композитора не трогает ничего: сеанс
//! там чужой.

use std::process::{Command, Stdio};

use tracing::{debug, warn};

/// Имя рабочего стола в XDG_CURRENT_DESKTOP: по нему портал выбирает
/// `alchemist-portals.conf`.
pub const DESKTOP: &str = "alchemist";
const TARGET: &str = "alchemist-session.target";

/// Сеанс запущен; при выходе из Alchemist — останавливается.
pub struct Session;

impl Session {
    /// Отдать окружение и поднять сеанс. В отдельном потоке: systemd может
    /// запустить службу, которая сразу придёт к Alchemist, — ждать её здесь
    /// нельзя.
    pub fn start(env: Vec<(&'static str, String)>) -> Self {
        let vars: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        std::thread::spawn(move || {
            // Сначала окружение, потом target: иначе службы стартуют без
            // WAYLAND_DISPLAY.
            let mut args = vec!["--systemd"];
            args.extend(vars.iter().map(String::as_str));
            if run("dbus-update-activation-environment", &args) {
                run("systemctl", &["--user", "--no-block", "start", TARGET]);
            }
        });
        Self
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        run("systemctl", &["--user", "--no-block", "stop", TARGET]);
        // Чтобы следующая служба не пошла к закрытому дисплею.
        run(
            "systemctl",
            &[
                "--user",
                "unset-environment",
                "WAYLAND_DISPLAY",
                "DISPLAY",
                crate::ipc::SOCKET_VAR,
            ],
        );
    }
}

fn run(program: &str, args: &[&str]) -> bool {
    debug!(program, ?args, "сеанс");
    let status = crate::signals::unblock_on_exec(&mut Command::new(program))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => true,
        Ok(status) => {
            warn!("{program} {}: {status}", args.join(" "));
            false
        }
        Err(e) => {
            warn!("{program}: {e}");
            false
        }
    }
}
