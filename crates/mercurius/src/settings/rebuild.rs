//! «Пересобрать» в разделе «Система»: зовёт `rebuild --window` (путь — в
//! `/etc/sal/rebuild`, его пишет Nix), показывает шаг и конец журнала.
//! Сборка идёт сама по себе: окно закрыли и открыли — журнал с начала.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use mercurius::{
    layout::{Align, Group},
    shell::Shell,
    text::TextStyle,
    ui::Ui,
    widgets::{Button, Label},
};

use super::{SYNC, SYNC_DELAY, Settings, Snapshot, knobs};

/// Сколько строк журнала помнить и сколько показывать.
const KEEP: usize = 2000;
const SHOW: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Build,
    Password,
    Apply,
    Done,
    Stopped,
    Failed,
}

impl Step {
    fn text(self) -> &'static str {
        match self {
            Self::Build => "Собираю: окно можно закрыть, сборка не прервётся",
            Self::Password => "Собрано. Ждёт пароль",
            Self::Apply => "Применяю",
            Self::Done => "Готово: новая система работает",
            Self::Stopped => "Остановлено, система прежняя",
            Self::Failed => "Не вышло. Причина — в конце журнала",
        }
    }

    fn over(self) -> bool {
        matches!(self, Self::Done | Self::Stopped | Self::Failed)
    }
}

/// Идущая или только что законченная сборка.
struct Run {
    step: Step,
    /// Только спросили, идёт ли сборка: пока не ответили, её не видно.
    asking: bool,
    log: VecDeque<String>,
    /// Печатает журнал; сама сборка от него не зависит.
    reader: Child,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.reader.kill();
        let _ = self.reader.wait();
    }
}

#[derive(Default)]
pub(super) struct State {
    command: Option<PathBuf>,
    run: Option<Run>,
    /// Номер сборки: строки прошлой не попадут в новую.
    number: u64,
}

/// Строка журнала (`None` — конец) сборки с этим номером.
pub(super) struct Reply(u64, Option<String>);

/// Чем пересобирать; `None` — кнопки нет.
fn command() -> Option<PathBuf> {
    let dir = std::env::var_os("SAL_LOCKS_DIR").unwrap_or_else(|| "/etc/sal".into());
    let text = std::fs::read_to_string(Path::new(&dir).join("rebuild")).ok()?;
    let path = PathBuf::from(text.trim());
    path.is_absolute().then_some(path)
}

/// Без цветов и прочих управляющих последовательностей терминала.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if c == '\t' {
            out.push(' ');
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out.trim_end().to_owned()
}

/// Шаг из служебной строки журнала.
fn step(line: &str) -> Option<Step> {
    match line.strip_prefix("::")? {
        "phase build" => Some(Step::Build),
        "phase password" => Some(Step::Password),
        "phase apply" => Some(Step::Apply),
        "exit 0" => Some(Step::Done),
        "exit 143" => Some(Step::Stopped),
        other => other.starts_with("exit ").then_some(Step::Failed),
    }
}

impl Run {
    /// Очередная строка; `None` — журнал кончился.
    fn read(&mut self, line: Option<&str>) {
        let Some(line) = line else {
            // Без «::exit» — сборку убили.
            if !self.step.over() {
                self.step = Step::Failed;
            }
            return;
        };
        self.asking = false;
        let line = plain(line);
        if let Some(step) = step(&line) {
            self.step = step;
        } else if !line.trim().is_empty() {
            self.log.push_back(line);
            if self.log.len() > KEEP {
                self.log.pop_front();
            }
        }
    }
}

impl State {
    pub fn new() -> Self {
        Self {
            command: command(),
            ..Self::default()
        }
    }

    /// Запустить `rebuild АРГУМЕНТЫ` и читать, что печатает.
    fn read(&mut self, shell: &Shell, args: &[&str]) -> Result<(), String> {
        let Some(command) = &self.command else {
            return Err("нет /etc/sal/rebuild".into());
        };
        let mut reader = Command::new(command)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = reader.stdout.take().ok_or("нет вывода")?;
        self.number += 1;
        let (number, sender) = (self.number, shell.sender());
        self.run = Some(Run {
            step: Step::Build,
            asking: args == ["--follow"],
            log: VecDeque::new(),
            reader,
        });
        std::thread::Builder::new()
            .name("settings-rebuild".into())
            .spawn(move || {
                let mut out = BufReader::new(out);
                let mut line = Vec::new();
                while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                    let text = String::from_utf8_lossy(&line).into_owned();
                    if sender.send(Box::new(Reply(number, Some(text)))).is_err() {
                        return;
                    }
                    line.clear();
                }
                let _ = sender.send(Box::new(Reply(number, None)));
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn shown(&self) -> Option<&Run> {
        self.run.as_ref().filter(|run| !run.asking)
    }

    fn busy(&self) -> bool {
        self.shown().is_some_and(|run| !run.step.over())
    }
}

impl Settings {
    /// Открыли «Систему»: сборка могла идти и без окна.
    pub(super) fn rebuild_attach(&mut self, shell: &Shell) {
        if self.rebuild.command.is_some()
            && self.rebuild.run.is_none()
            && let Err(e) = self.rebuild.read(shell, &["--follow"])
        {
            tracing::warn!("журнал сборки: {e}");
        }
    }

    pub(super) fn rebuild_reply(&mut self, shell: &mut Shell, reply: Reply) {
        let Reply(number, line) = reply;
        if number != self.rebuild.number {
            return;
        }
        let Some(run) = &mut self.rebuild.run else {
            return;
        };
        run.read(line.as_deref());
        if line.is_none() {
            if run.asking {
                // `--follow`, а сборка не идёт: показывать нечего.
                self.rebuild.run = None;
            } else if run.step == Step::Done {
                self.system_knobs = knobs::system();
            }
        }
        // Строк бывает много разом: окно — не чаще, чем при правке Соли.
        if !self.sync_pending {
            self.sync_pending = true;
            shell.after(SYNC_DELAY.max(Duration::from_millis(100)), SYNC);
        }
    }

    /// Щелчок по кнопке раздела. `true` — перестроить окно.
    pub(super) fn rebuild_click(&mut self, shell: &mut Shell, id: &str) -> bool {
        match id {
            "rebuild:start" if !self.rebuild.busy() => {
                self.status = match self.rebuild.read(shell, &["--window", "switch"]) {
                    Ok(()) => String::new(),
                    Err(e) => format!("не пересобрать: {e}"),
                };
            }
            "rebuild:stop" => {
                if let Some(command) = self.rebuild.command.clone() {
                    std::thread::spawn(move || {
                        let _ = Command::new(command)
                            .arg("--stop")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    });
                }
            }
            "rebuild:copy" => {
                if let Some(run) = &self.rebuild.run {
                    let log: Vec<&str> = run.log.iter().map(String::as_str).collect();
                    shell.copy_text(log.join("\n"));
                }
            }
            "rebuild:hide" if !self.rebuild.busy() => self.rebuild.run = None,
            _ => return false,
        }
        true
    }

    pub(super) fn rebuild_view(&self, ui: &mut Ui, snap: &Snapshot) {
        if self.rebuild.command.is_none() {
            return;
        }
        let run = self.rebuild.shown();
        let text = match (run, self.waiting_knobs(snap)) {
            (Some(run), _) => run.step.text().to_owned(),
            (None, 0) => "Всё выбранное уже в системе".into(),
            (None, n) => format!("Ждёт сборки: {n}"),
        };
        let line = Group::row().shrinkable().gap(12.0).align(Align::Center);
        ui.group(line, |ui| {
            ui.push(Label::new("rebuild:text", &text).shrink()).spacer();
            let mut button = |id: &str, text: &str| {
                ui.push(Button::new(id, text).label_style());
            };
            match run.map(|run| run.step) {
                None => button("rebuild:start", "Пересобрать"),
                Some(Step::Build) => button("rebuild:stop", "Остановить"),
                Some(Step::Password | Step::Apply) => {}
                Some(step) => {
                    button("rebuild:copy", "Журнал");
                    button("rebuild:hide", "Скрыть");
                    if step != Step::Done {
                        button("rebuild:start", "Ещё раз");
                    }
                }
            }
        });
        let Some(run) = run.filter(|run| !run.log.is_empty()) else {
            return;
        };
        let card = Group::column().shrinkable().gap(2.0).padding(12.0).card();
        ui.group(card, |ui| {
            for (i, line) in (run.log.iter())
                .skip(run.log.len().saturating_sub(SHOW))
                .enumerate()
            {
                let label = Label::new(&format!("rebuild:log:{i}"), line.trim_start());
                ui.push(label.style(TextStyle::MONO.scale(0.85)).muted().shrink());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Run {
        Run {
            step: Step::Build,
            asking: false,
            log: VecDeque::new(),
            reader: Command::new("true").spawn().expect("true"),
        }
    }

    #[test]
    fn colors_are_dropped() {
        assert_eq!(plain("\u{1b}[38;5;117m  Собираю\u{1b}[0m\r\n"), "  Собираю");
        assert_eq!(plain("\u{1b}[Kа\tб\u{1b}"), "а б");
    }

    #[test]
    fn steps_come_from_the_log() {
        let mut r = run();
        for line in [
            "::phase build\r\n",
            "building\n",
            "\r\n",
            "::phase apply\r\n",
        ] {
            r.read(Some(line));
        }
        assert_eq!((r.step, r.log.len()), (Step::Apply, 1));
        r.read(Some("::exit 0\n"));
        r.read(None);
        assert_eq!(r.step, Step::Done);
        for (code, step) in [("143", Step::Stopped), ("1", Step::Failed)] {
            let mut r = run();
            r.read(Some(&format!("::exit {code}\n")));
            assert_eq!(r.step, step);
        }
        // Оборвалось без ответа — не «готово».
        let mut r = run();
        r.read(Some("building\n"));
        r.read(None);
        assert_eq!(r.step, Step::Failed);
    }

    #[test]
    fn log_does_not_grow_forever() {
        let mut r = run();
        for i in 0..KEEP + 5 {
            r.read(Some(&format!("{i}\n")));
        }
        assert_eq!(r.log.len(), KEEP);
        assert_eq!(r.log.front().map(String::as_str), Some("5"));
    }
}
