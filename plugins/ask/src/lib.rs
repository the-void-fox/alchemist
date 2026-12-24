//! Вопрос о доступе: программа хочет видеть экран, а в `[permissions]` её нет —
//! показать окно «разрешить, всегда, отказать» и ответить ядру.
//!
//! Само окно — отдельная программа (`mercurius permission`): её зовут со
//! словами «на что» и «кто», ответ — слово в stdout. Ответить за человека
//! через сокет Alchemist нельзя: плагин слушает только то окно, которое открыл.
//!
//! «Всегда» — ключ `always` в Соли: переживает перезагрузку, отзывается в
//! настройках или `sal forget alchemist ask.always`.

use std::{collections::VecDeque, time::Duration};

use alchemist_api::{Core, Extension, Knob, Permission, PermissionRequest, Plugin, Settings};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

pub static PLUGIN: Plugin = Plugin::new("ask", "Спросить, если программа хочет видеть экран")
    .with_extension(new)
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

const KNOBS: &[Knob] = &[
    Knob::text(
        "always",
        "Разрешено всегда",
        "Программы через запятую; применить — Enter",
    ),
    Knob::number(
        "pause",
        "После отказа не спрашивать",
        "О той же программе; 0 — спросить сразу",
        (0.0, 60.0, 1.0),
        "с",
    ),
    Knob::text("command", "Чем спрашивать", "Команда; применить — Enter"),
];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Кому можно без вопроса: имена через запятую. Сюда пишет «Всегда».
    always: String,
    /// Секунды тишины после отказа: трансляция просит кадр за кадром.
    pause: u64,
    /// Чем спрашивать (через sh -c). Допишутся слова `screen ИМЯ`; ответ — в
    /// stdout: once, always, остальное — отказ.
    command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            always: String::new(),
            pause: 5,
            command: "mercurius permission".into(),
        }
    }
}

impl Config {
    fn always(&self, program: Option<&str>) -> bool {
        program.is_some_and(|p| self.names().any(|name| name == p))
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.always
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
    }

    fn add(&mut self, program: &str) {
        if !self.always(Some(program)) {
            let mut names: Vec<&str> = self.names().collect();
            names.push(program);
            self.always = names.join(", ");
        }
    }
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Ask::new(settings.parse()?)))
}

struct Ask {
    config: Config,
    /// Первый — на экране, остальные ждут: окна — по одному.
    queue: VecDeque<PermissionRequest>,
    /// Кому недавно отказали.
    refused: Vec<Option<String>>,
}

impl Ask {
    fn new(config: Config) -> Self {
        Self {
            config,
            queue: VecDeque::new(),
            refused: Vec::new(),
        }
    }

    fn show(&self, core: &mut dyn Core) {
        if let Some(request) = self.queue.front() {
            let what = match request.what {
                Permission::Screen => "screen",
                _ => "other",
            };
            let mut args = vec![what];
            args.extend(request.program.as_deref());
            core.run(&self.config.command, &args, request.id);
        }
    }

    /// Ответить всем, о ком теперь всё ясно, и показать следующий вопрос.
    fn next(&mut self, core: &mut dyn Core) {
        while let Some(request) = self.queue.front() {
            let Some(allow) = self.known(request.program.as_deref()) else {
                return self.show(core);
            };
            core.answer_permission(request.id, allow);
            self.queue.pop_front();
        }
    }

    fn known(&self, program: Option<&str>) -> Option<bool> {
        if self.config.always(program) {
            return Some(true);
        }
        (self.refused.iter())
            .any(|r| r.as_deref() == program)
            .then_some(false)
    }

    fn remember(&mut self, program: &str, core: &mut dyn Core) {
        self.config.add(program);
        if let Err(e) = core.remember("always", &self.config.always) {
            warn!("{program}: разрешено, но не запомнено: {e}");
        }
    }
}

impl Extension for Ask {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = settings.parse()?;
        Ok(())
    }

    fn action(&mut self, _: &str, _: &str, _: &mut dyn Core) {}

    fn permission_asked(&mut self, request: &PermissionRequest, core: &mut dyn Core) -> bool {
        if let Some(allow) = self.known(request.program.as_deref()) {
            core.answer_permission(request.id, allow);
            return true;
        }
        self.queue.push_back(request.clone());
        if self.queue.len() == 1 {
            self.show(core);
        }
        true
    }

    fn permission_withdrawn(&mut self, id: u64, core: &mut dyn Core) {
        let shown = self.queue.front().is_some_and(|r| r.id == id);
        self.queue.retain(|r| r.id != id);
        if shown {
            core.stop(id);
            self.next(core);
        }
    }

    fn finished(&mut self, token: u64, output: Option<&str>, core: &mut dyn Core) {
        if self.queue.front().is_none_or(|r| r.id != token) {
            return;
        }
        let Some(request) = self.queue.pop_front() else {
            return;
        };
        let program = request.program.as_deref();
        let name = program.unwrap_or("неизвестная программа");
        let answer = output.map(str::trim);
        let allow = matches!(answer, Some("once" | "always"));
        match (answer, program) {
            (Some("always"), Some(program)) => {
                info!("{name}: видеть экран разрешено всегда");
                self.remember(program, core);
            }
            (Some("once" | "always"), _) => info!("{name}: видеть экран разрешено"),
            (Some(_), _) => info!("{name}: в доступе к экрану отказано"),
            (None, _) => warn!(
                "{name}: видеть экран не дано — «{}» не ответила",
                self.config.command
            ),
        }
        if !allow && self.config.pause > 0 {
            self.refused.push(request.program.clone());
            core.timer(Duration::from_secs(self.config.pause), 0);
        }
        core.answer_permission(request.id, allow);
        self.next(core);
    }

    /// Отказы забываются в том же порядке, в каком были.
    fn timer(&mut self, _: u64, _: &mut dyn Core) {
        if !self.refused.is_empty() {
            self.refused.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::{Overlay, WindowId, WorkspaceId};

    #[derive(Default)]
    struct Fake {
        shown: Vec<(Vec<String>, u64)>,
        stopped: Vec<u64>,
        answers: Vec<(u64, bool)>,
        saved: Option<String>,
        timers: usize,
    }

    impl Core for Fake {
        fn focused_monitor(&self) -> Option<String> {
            None
        }
        fn focused_window(&self) -> Option<WindowId> {
            None
        }
        fn shown_workspace(&self, _: &str) -> Option<WorkspaceId> {
            None
        }
        fn overlay(&self, _: &str) -> Option<WorkspaceId> {
            None
        }
        fn overlay_monitor(&self, _: WorkspaceId) -> Option<String> {
            None
        }
        fn windows(&self, _: WorkspaceId) -> Vec<WindowId> {
            Vec::new()
        }
        fn workspace_of(&self, _: WindowId) -> Option<WorkspaceId> {
            None
        }
        fn is_floating(&self, _: WindowId) -> bool {
            false
        }
        fn new_workspace(&mut self, _: &str, _: Option<&str>) -> WorkspaceId {
            WorkspaceId(0)
        }
        fn show_overlay(&mut self, _: &str, _: Overlay) {}
        fn hide_overlay(&mut self, _: &str) {}
        fn move_window(&mut self, _: WindowId, _: WorkspaceId) {}
        fn set_floating(&mut self, _: WindowId, _: bool) {}
        fn mark(&mut self, _: WindowId, _: &str, _: bool) {}
        fn spawn(&mut self, _: &str) {}
        fn timer(&mut self, _: Duration, _: u64) {
            self.timers += 1;
        }
        fn idle_for(&self) -> Duration {
            Duration::ZERO
        }
        fn idle_inhibited(&self) -> bool {
            false
        }
        fn is_locked(&self) -> bool {
            false
        }
        fn screen_off(&mut self) {}

        fn run(&mut self, _: &str, args: &[&str], token: u64) {
            let args = args.iter().map(|a| (*a).to_owned()).collect();
            self.shown.push((args, token));
        }
        fn stop(&mut self, token: u64) {
            self.stopped.push(token);
        }
        fn answer_permission(&mut self, id: u64, allow: bool) {
            self.answers.push((id, allow));
        }
        fn remember(&mut self, key: &str, value: &str) -> Result<(), String> {
            assert_eq!(key, "always");
            self.saved = Some(value.into());
            Ok(())
        }
    }

    fn request(id: u64, program: &str) -> PermissionRequest {
        PermissionRequest {
            id,
            what: Permission::Screen,
            program: (!program.is_empty()).then(|| program.into()),
        }
    }

    #[test]
    fn once_allows_and_remembers_nothing() {
        let (mut ask, mut core) = (Ask::new(Config::default()), Fake::default());
        assert!(ask.permission_asked(&request(1, "grim"), &mut core));
        assert_eq!(core.shown, [(vec!["screen".into(), "grim".into()], 1)]);
        assert!(core.answers.is_empty(), "программа ждёт человека");
        ask.finished(1, Some("once\n"), &mut core);
        assert_eq!(core.answers, [(1, true)]);
        assert_eq!(core.saved, None);
        ask.permission_asked(&request(2, "grim"), &mut core);
        assert_eq!(core.shown.len(), 2, "в следующий раз — снова вопрос");
    }

    #[test]
    fn always_is_saved_and_answers_those_who_wait() {
        let config = Config {
            always: "obs".into(),
            ..Config::default()
        };
        let (mut ask, mut core) = (Ask::new(config), Fake::default());
        ask.permission_asked(&request(1, "obs"), &mut core);
        assert_eq!(core.answers, [(1, true)], "уже разрешено — без окна");
        ask.permission_asked(&request(2, "grim"), &mut core);
        ask.permission_asked(&request(3, "grim"), &mut core);
        ask.permission_asked(&request(4, "wf-recorder"), &mut core);
        assert_eq!(core.shown.len(), 1, "окна — по одному");
        ask.finished(2, Some("always"), &mut core);
        assert_eq!(core.saved.as_deref(), Some("obs, grim"));
        assert_eq!(core.answers, [(1, true), (2, true), (3, true)]);
        assert_eq!(core.shown.last().unwrap().1, 4);
    }

    #[test]
    fn anything_but_a_clear_yes_is_a_refusal() {
        for output in [
            None,
            Some(""),
            Some("deny"),
            Some("Once"),
            Some("once always"),
        ] {
            let (mut ask, mut core) = (Ask::new(Config::default()), Fake::default());
            ask.permission_asked(&request(1, "grim"), &mut core);
            ask.finished(1, output, &mut core);
            assert_eq!(core.answers, [(1, false)], "{output:?}");
        }
    }

    #[test]
    fn refused_program_is_not_asked_about_for_a_while() {
        let (mut ask, mut core) = (Ask::new(Config::default()), Fake::default());
        ask.permission_asked(&request(1, "obs"), &mut core);
        ask.finished(1, Some("deny"), &mut core);
        ask.permission_asked(&request(2, "obs"), &mut core);
        assert_eq!(core.answers, [(1, false), (2, false)]);
        assert_eq!((core.shown.len(), core.timers), (1, 1));
        ask.timer(0, &mut core);
        ask.permission_asked(&request(3, "obs"), &mut core);
        assert_eq!(core.shown.len(), 2);
    }

    /// Имени нет — запомнить нечего: «всегда» значит «сейчас».
    #[test]
    fn nameless_program_is_never_remembered() {
        let (mut ask, mut core) = (Ask::new(Config::default()), Fake::default());
        ask.permission_asked(&request(1, ""), &mut core);
        assert_eq!(core.shown[0].0, ["screen"]);
        ask.finished(1, Some("always"), &mut core);
        assert_eq!((core.answers, core.saved), (vec![(1, true)], None));
    }

    #[test]
    fn withdrawn_question_leaves_the_screen() {
        let (mut ask, mut core) = (Ask::new(Config::default()), Fake::default());
        ask.permission_asked(&request(1, "a"), &mut core);
        ask.permission_asked(&request(2, "b"), &mut core);
        ask.permission_withdrawn(1, &mut core);
        assert_eq!(core.stopped, [1]);
        assert_eq!(core.shown.last().unwrap().1, 2);
        assert!(core.answers.is_empty());
    }

    #[test]
    fn settings_are_checked() {
        let bad = Settings::new(toml::from_str("alway = \"x\"").unwrap());
        assert!(new(&bad).is_err());
    }
}
