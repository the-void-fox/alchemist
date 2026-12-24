//! Программа, которая сама пишет новости о звуке в свой вывод (`pw-cat`,
//! `pw-dump --monitor`): поток читает их, пока слушателя не отпустят.

use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

/// PipeWire перезапустили или его нет — попробовать ещё раз.
const RETRY: Duration = Duration::from_secs(10);

/// Поток с программой. Отпустили — оба кончились.
pub struct Listener(Arc<Mutex<Run>>);

#[derive(Default)]
struct Run {
    child: Option<Child>,
    stop: bool,
}

impl Listener {
    /// `heard` получает вывод каждого запуска и читает его до конца; не
    /// запустилось или кончилось само — причину. Отпустили — ничего.
    pub fn start(
        name: &str,
        command: impl Fn() -> Command + Send + 'static,
        heard: impl FnMut(Result<ChildStdout, io::Error>) + Send + 'static,
    ) -> Self {
        let run = Arc::new(Mutex::new(Run::default()));
        let shared = run.clone();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || listen(command, heard, &shared));
        if let Err(e) = spawned {
            tracing::warn!("{name}: {e}");
        }
        Self(run)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let Ok(mut run) = self.0.lock() else { return };
        run.stop = true;
        if let Some(child) = &mut run.child {
            let _ = child.kill();
        }
    }
}

/// Команда, чей вывод читаем мы, а живёт она не дольше нас.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Нас убили — программа в тишине этого не заметила бы (писать ей
    // нечего) и осталась бы жить: службу останавливают без её детей.
    // SAFETY: между fork и exec — один системный вызов, без памяти и замков.
    unsafe {
        command.pre_exec(|| {
            match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        });
    }
    command
}

fn listen(
    command: impl Fn() -> Command,
    mut heard: impl FnMut(Result<ChildStdout, io::Error>),
    run: &Mutex<Run>,
) {
    loop {
        let out = {
            let Ok(mut run) = run.lock() else { return };
            if run.stop {
                return;
            }
            command().spawn().map(|mut child| {
                let out = child.stdout.take();
                run.child = Some(child);
                out
            })
        };
        let failed = match out {
            Ok(out) => {
                if let Some(out) = out {
                    heard(Ok(out));
                }
                io::Error::other("программа завершилась")
            }
            Err(e) => e,
        };
        let child = match run.lock() {
            Ok(mut run) => run.child.take(),
            Err(_) => return,
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        if run.lock().map_or(true, |run| run.stop) {
            return;
        }
        heard(Err(failed));
        std::thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Read, sync::mpsc};

    use super::*;

    fn started(command: fn() -> Command) -> (Listener, mpsc::Receiver<Result<String, String>>) {
        let (sender, heard) = mpsc::channel();
        let listener = Listener::start("test", command, move |out| {
            let told = out.map_err(|e| e.to_string()).map(|mut out| {
                let mut byte = [0];
                let n = out.read(&mut byte).unwrap_or(0);
                let _ = sender.send(Ok(format!("{n}")));
                let _ = out.read_to_end(&mut Vec::new());
                "конец".to_owned()
            });
            let _ = sender.send(told);
        });
        (listener, heard)
    }

    const LONG: Duration = Duration::from_secs(5);

    #[test]
    fn ended_program_is_told_but_a_released_one_is_not() {
        let (_kept, heard) = started(|| command("true"));
        assert_eq!(heard.recv_timeout(LONG), Ok(Ok("0".into())));
        assert_eq!(heard.recv_timeout(LONG), Ok(Ok("конец".into())));
        assert!(matches!(heard.recv_timeout(LONG), Ok(Err(_))));

        let (listener, heard) = started(|| {
            let mut command = command("sh");
            command.args(["-c", "echo; exec sleep 60"]);
            command
        });
        assert_eq!(heard.recv_timeout(LONG), Ok(Ok("1".into())));
        drop(listener);
        assert_eq!(heard.recv_timeout(LONG), Ok(Ok("конец".into())));
        assert!(heard.recv_timeout(LONG).is_err(), "поток кончился молча");
    }
}
