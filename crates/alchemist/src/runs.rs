//! Команды, ответа которых ждут дополнения (`Core::run`): своя группа
//! процессов, stdout — дополнению, когда команда закончит.

use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};

use smithay::reexports::calloop::channel::{self, Event};
use tracing::warn;

use crate::state::Alchemist;

/// Больше команде говорить незачем: ответ — слово или строка.
const LIMIT: u64 = 64 * 1024;

#[derive(Default)]
pub struct Runs(Vec<Run>);

struct Run {
    plugin: &'static str,
    token: u64,
    /// Номер запуска: у нового с тем же `token` он другой.
    serial: u64,
    /// `None` — не запустилась.
    child: Option<Arc<Mutex<Child>>>,
}

impl Runs {
    pub fn stop(&mut self, plugin: &str, token: u64) {
        self.kill(|run| run.plugin == plugin && run.token == token);
    }

    pub fn stop_all(&mut self, plugin: &str) {
        self.kill(|run| run.plugin == plugin);
    }

    fn kill(&mut self, which: impl Fn(&Run) -> bool) {
        self.0.retain(|run| {
            if !which(run) {
                return true;
            }
            // Замок занят — команда уже заканчивает сама. Свободен — процесс
            // ещё не дождались, и его номер никто другой занять не мог.
            if let Some(child) = &run.child
                && let Ok(mut child) = child.try_lock()
                && matches!(child.try_wait(), Ok(None))
            {
                // SAFETY: своя группа процессов, заведённая в `run_for`.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGTERM) };
            }
            false
        });
    }

    /// Забыть запуск `serial`. `false` — его уже оборвали.
    fn end(&mut self, serial: u64) -> bool {
        let before = self.0.len();
        self.0.retain(|run| run.serial != serial);
        self.0.len() != before
    }
}

impl Alchemist {
    pub fn run_for(
        &mut self,
        plugin: &'static str,
        generation: u64,
        command: &str,
        args: &[&str],
        token: u64,
    ) {
        // Слова — параметрами оболочки, а не текстом: разбирать их она не станет.
        let mut process = Command::new("sh");
        process
            .arg("-c")
            .arg(format!("{command} \"$@\""))
            .arg("sh")
            .args(args);
        self.prepare(&mut process);
        process.stdout(Stdio::piped()).process_group(0);
        let (sender, receiver) = channel::channel::<Option<String>>();
        self.last_run += 1;
        let serial = self.last_run;
        let added = (self.loop_handle).insert_source(receiver, move |event, _, state| {
            if let Event::Msg(output) = event
                && state.runs.end(serial)
            {
                state.one_of(plugin, Some(generation), |e, core| {
                    e.finished(token, output.as_deref(), core)
                });
            }
        });
        if let Err(e) = added {
            return warn!("[{plugin}] «{command}» не запустить: {e}");
        }
        let (child, stdout) = match process.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                (Some(Arc::new(Mutex::new(child))), stdout)
            }
            Err(e) => {
                warn!("[{plugin}] «{command}» не запустить: {e}");
                (None, None)
            }
        };
        self.runs.0.push(Run {
            plugin,
            token,
            serial,
            child: child.clone(),
        });
        let Some(child) = child else {
            // Не запустилась — тоже ответ, но не изнутри самой просьбы.
            let _ = sender.send(None);
            return;
        };
        std::thread::spawn(move || {
            let mut said = Vec::new();
            let read = stdout.map(|out| out.take(LIMIT).read_to_end(&mut said));
            let ended = child.lock().ok().and_then(|mut child| child.wait().ok());
            let good = matches!(read, Some(Ok(_))) && ended.is_some_and(|status| status.success());
            let _ = sender.send(good.then(|| String::from_utf8_lossy(&said).into_owned()));
        });
    }
}
