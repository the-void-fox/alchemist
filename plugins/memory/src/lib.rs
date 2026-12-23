//! Память окон: плавающее окно открывается там и такого размера, каким его
//! оставили. Хранится в Соли, в `$XDG_STATE_HOME/alchemist/state.nix`:
//!
//! ```nix
//! windows.firefox."Picture-in-Picture" = { right = 16; bottom = 16; width = 480; height = 270; used = 1765700000; };
//! ```
//!
//! Окно ищется по app_id и заголовку. Такого заголовка в памяти нет (у
//! плеера в нём имя файла) — берётся место последнего окна той же
//! программы, без размера: размер чужого окна ему ни к чему.
//!
//! Пишется в своём потоке: композитор диск не ждёт.
//!
//! Ключ правил: `remember = false` — окно всегда открывается по правилу и
//! не запоминается. `alchemist freeze` печатает запомненное правилами.

use std::{
    collections::{BTreeMap, HashSet},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alchemist_api::{
    Cli, Core, Extension, Fields, Knob, Opened, Place, Plugin, Settings, Size, WindowId,
    WindowInfo, WorkspaceId,
};
use serde::{Deserialize, Serialize};
use tracing::warn;

pub static PLUGIN: Plugin =
    Plugin::new("memory", "Плавающее окно открывается там, где его оставили")
        .with_extension(new)
        .with_rule_keys(&["remember"])
        .with_cli(&[Cli {
            name: "freeze",
            about: "запомненные места окон правилами [[rules]] для конфига",
            run: |_| freeze().map_err(|e| e.to_string()),
        }])
        .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[Knob::number(
    "limit",
    "Сколько окон",
    "Забываются те, что дольше не трогали",
    (0.0, 500.0, 10.0),
    "",
)];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Сколько окон помнить; забываются те, что дольше всех не трогали.
    limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { limit: 100 }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if config.limit == 0 {
        return Err("limit = 0: не помнить ничего — выключите плагин memory".into());
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    let config = parse(settings)?;
    // Нет дома — нет и памяти, но композитор работает.
    let memory = match sal::State::open("alchemist") {
        Ok(state) => Some(Memory::new(state, config.limit)),
        Err(e) => {
            warn!("память окон выключена: {e}");
            None
        }
    };
    Ok(Box::new(Remember {
        memory,
        forgetful: HashSet::new(),
    }))
}

#[derive(Deserialize)]
struct RuleKeys {
    remember: Option<bool>,
}

struct Remember {
    memory: Option<Memory>,
    /// Окна с `remember = false`.
    forgetful: HashSet<WindowId>,
}

impl Extension for Remember {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        let config = parse(settings)?;
        if let Some(memory) = &mut self.memory {
            memory.set_limit(config.limit);
        }
        Ok(())
    }

    fn action(&mut self, _: &str, _: &str, _: &mut dyn Core) {}

    fn window_opened(&mut self, window: &WindowInfo, rules: &Settings, _: &mut dyn Core) -> Opened {
        if let Ok(RuleKeys {
            remember: Some(false),
        }) = rules.parse()
        {
            self.forgetful.insert(window.id);
            return Opened::default();
        }
        let place = match (&self.memory, &window.app_id) {
            (Some(memory), Some(app)) => {
                memory.recall(app, window.title.as_deref().unwrap_or_default())
            }
            _ => None,
        };
        Opened {
            place,
            ..Opened::default()
        }
    }

    fn window_placed(&mut self, window: &WindowInfo, place: Place, _: &mut dyn Core) {
        if self.forgetful.contains(&window.id) {
            return;
        }
        if let (Some(memory), Some(app)) = (&self.memory, &window.app_id) {
            memory.save(app, window.title.as_deref().unwrap_or_default(), place);
        }
    }

    fn window_left(&mut self, id: WindowId, _: WorkspaceId, gone: bool, _: &mut dyn Core) {
        if gone {
            self.forgetful.remove(&id);
        }
    }
}
/// Запись ждёт, пока окно перестанут двигать: клавиша с автоповтором не
/// пишет файл двадцать раз в секунду.
const QUIET: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
struct Entry {
    #[serde(flatten)]
    fields: Fields,
    /// Когда место меняли, секунды Unix.
    #[serde(default)]
    used: u64,
}

type Windows = BTreeMap<String, BTreeMap<String, Entry>>;

enum Job {
    Save {
        app: String,
        title: String,
        place: Place,
    },
    Limit(usize),
}

pub struct Memory {
    state: sal::State,
    tx: Option<mpsc::Sender<Job>>,
    writer: Option<thread::JoinHandle<()>>,
}

impl Memory {
    fn new(state: sal::State, limit: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let for_writer = state.clone();
        let writer = thread::Builder::new()
            .name("alchemist-memory".into())
            .spawn(move || write(&for_writer, &rx, limit))
            .map_err(|e| warn!("память окон не пишется: {e}"))
            .ok();
        Self {
            state,
            tx: writer.is_some().then_some(tx),
            writer,
        }
    }

    /// Место окна из памяти.
    pub fn recall(&self, app: &str, title: &str) -> Option<Place> {
        let entries: BTreeMap<String, Entry> = match self.state.get(&sal::key(&["windows", app])) {
            Ok(entries) => entries?,
            Err(e) => {
                warn!("память окон: {e}");
                return None;
            }
        };
        if let Some(entry) = entries.get(title) {
            return Some(entry.fields.place());
        }
        let last = entries.values().max_by_key(|e| e.used)?;
        Some(Place {
            size: Size::default(),
            ..last.fields.place()
        })
    }

    /// Запомнить место. Пустое — посередине, размер выбирает окно — это
    /// забыть.
    pub fn save(&self, app: &str, title: &str, place: Place) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Job::Save {
                app: app.into(),
                title: title.into(),
                place,
            });
        }
    }

    fn set_limit(&mut self, limit: usize) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Job::Limit(limit));
        }
    }
}

/// Дописать, что не записано: выход ждёт поток.
impl Drop for Memory {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn write(state: &sal::State, rx: &mpsc::Receiver<Job>, mut limit: usize) {
    while let Ok(first) = rx.recv() {
        // Последнее место каждого окна за время, пока его двигали.
        let mut jobs = BTreeMap::new();
        let mut take = |job: Job, jobs: &mut BTreeMap<_, _>| match job {
            Job::Save { app, title, place } => {
                jobs.insert((app, title), place);
            }
            Job::Limit(new) => limit = new,
        };
        take(first, &mut jobs);
        while let Ok(job) = rx.recv_timeout(QUIET) {
            take(job, &mut jobs);
        }
        for ((app, title), place) in jobs {
            if let Err(e) = store(state, &app, &title, place) {
                warn!("память окон: {e}");
            }
        }
        if let Err(e) = evict(state, limit) {
            warn!("память окон: {e}");
        }
    }
}

fn store(state: &sal::State, app: &str, title: &str, place: Place) -> sal::Result<()> {
    let key = sal::key(&["windows", app, title]);
    if place.is_empty() {
        state.forget(&key)?;
        return Ok(());
    }
    let used = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    state.set(
        &key,
        &Entry {
            fields: Fields::of(&place),
            used,
        },
    )
}

fn evict(state: &sal::State, limit: usize) -> sal::Result<()> {
    let windows: Windows = state.get("windows")?.unwrap_or_default();
    let mut all: Vec<(u64, &str, &str)> = windows
        .iter()
        .flat_map(|(app, titles)| {
            titles
                .iter()
                .map(move |(title, e)| (e.used, app.as_str(), title.as_str()))
        })
        .collect();
    if all.len() <= limit {
        return Ok(());
    }
    all.sort();
    for (_, app, title) in &all[..all.len() - limit] {
        state.forget(&sal::key(&["windows", app, title]))?;
    }
    Ok(())
}

const FROZEN: &str = "\
# Места окон, которые запомнил Alchemist, правилами для config.toml.
# Запомненное главнее правила: чтобы окно открывалось только по правилу,
# допишите в него remember = false. Забыть всё:
#   sal forget --state alchemist windows
";

/// Всё запомненное правилами `[[rules]]`.
fn freeze() -> Result<String, Box<dyn std::error::Error>> {
    freeze_state(&sal::State::open("alchemist")?)
}

fn freeze_state(state: &sal::State) -> Result<String, Box<dyn std::error::Error>> {
    #[derive(Serialize)]
    #[serde(rename_all = "kebab-case")]
    struct Rule {
        app_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        floating: bool,
        #[serde(flatten)]
        fields: Fields,
    }
    #[derive(Serialize)]
    struct Rules {
        rules: Vec<Rule>,
    }
    let windows: Windows = state.get("windows")?.unwrap_or_default();
    let rules: Vec<Rule> = windows
        .iter()
        .flat_map(|(app, titles)| {
            titles.iter().map(move |(title, entry)| Rule {
                app_id: exactly(app),
                title: (!title.is_empty()).then(|| exactly(title)),
                floating: true,
                fields: entry.fields,
            })
        })
        .collect();
    if rules.is_empty() {
        return Ok("# Alchemist пока не запомнил ни одного окна.\n".into());
    }
    Ok(format!("{FROZEN}\n{}", toml::to_string(&Rules { rules })?))
}

/// Регулярное выражение ровно для этой строки.
fn exactly(text: &str) -> String {
    let mut out = String::from("^");
    for c in text.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('$');
    out
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use alchemist_api::Anchor;

    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("alchemist-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }

        fn state(&self) -> sal::State {
            sal::State::in_dir("alchemist", &self.0).unwrap()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pip() -> Place {
        Place {
            x: Some(Anchor::End(16)),
            y: Some(Anchor::End(16)),
            size: Size::new(480, 270),
        }
    }

    #[test]
    fn remembers_by_app_and_title() {
        let dir = Dir::new("memory");
        let memory = Memory::new(dir.state(), 100);
        memory.save("firefox", "Picture-in-Picture", pip());
        drop(memory);

        let memory = Memory::new(dir.state(), 100);
        assert_eq!(memory.recall("firefox", "Picture-in-Picture"), Some(pip()));
        // Другой заголовок — место последнего окна программы, без размера.
        let elsewhere = memory.recall("firefox", "Библиотека").unwrap();
        assert_eq!((elsewhere.x, elsewhere.y), (pip().x, pip().y));
        assert_eq!(elsewhere.size, Size::default());
        assert_eq!(memory.recall("mpv", "кино.mkv"), None);

        // Посередине и размер окна — нечего помнить.
        memory.save("firefox", "Picture-in-Picture", Place::default());
        drop(memory);
        let text = fs::read_to_string(dir.state().path()).unwrap();
        assert!(!text.contains("firefox"), "{text}");
    }

    #[test]
    fn old_windows_are_forgotten() {
        let dir = Dir::new("evict");
        let state = dir.state();
        for i in 0..13 {
            let entry = Entry {
                fields: Fields::of(&pip()),
                used: i as u64,
            };
            state
                .set(&sal::key(&["windows", "app", &i.to_string()]), &entry)
                .unwrap();
        }
        evict(&state, 10).unwrap();
        let windows: Windows = state.get("windows").unwrap().unwrap();
        assert_eq!(windows["app"].len(), 10);
        assert!(!windows["app"].contains_key("0") && !windows["app"].contains_key("2"));
        assert!(windows["app"].contains_key("3"));
    }

    #[test]
    fn freeze_prints_rules_that_match_the_window() {
        let dir = Dir::new("freeze");
        let state = dir.state();
        assert!(freeze_state(&state).unwrap().contains("ни одного"));
        let memory = Memory::new(state.clone(), 100);
        memory.save("org.mozilla.firefox-esr", "Картинка в картинке (1)", pip());
        drop(memory);

        let text = freeze_state(&state).unwrap();
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        struct Rule {
            app_id: String,
            title: String,
            floating: bool,
            #[serde(flatten)]
            fields: Fields,
        }
        #[derive(Deserialize)]
        struct Config {
            rules: Vec<Rule>,
        }
        let config: Config = toml::from_str(&text).unwrap();
        let rule = &config.rules[0];
        // Точка в app_id — не «любой символ», скобки — не группа.
        assert_eq!(rule.app_id, r"^org\.mozilla\.firefox-esr$");
        assert_eq!(rule.title, r"^Картинка в картинке \(1\)$");
        assert!(rule.floating);
        assert_eq!(rule.fields.place(), pip(), "{text}");
    }

    #[test]
    fn remember_false_keeps_a_window_out() {
        let dir = Dir::new("forget");
        let mut r = Remember {
            memory: Some(Memory::new(dir.state(), 100)),
            forgetful: HashSet::new(),
        };
        let mut window = WindowInfo::new(WindowId(1));
        window.app_id = Some("mpv".into());
        let rules = Settings::new(toml::from_str("remember = false").unwrap());
        let core: &mut dyn Core = &mut NoCore;
        assert_eq!(r.window_opened(&window, &rules, core).place, None);
        r.window_placed(&window, pip(), core);
        drop(r);
        let memory = Memory::new(dir.state(), 100);
        assert_eq!(memory.recall("mpv", ""), None);
    }

    /// Ядро, которое плагину памяти не нужно.
    struct NoCore;

    impl Core for NoCore {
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
        fn show_overlay(&mut self, _: &str, _: alchemist_api::Overlay) {}
        fn hide_overlay(&mut self, _: &str) {}
        fn move_window(&mut self, _: WindowId, _: WorkspaceId) {}
        fn set_floating(&mut self, _: WindowId, _: bool) {}
        fn mark(&mut self, _: WindowId, _: &str, _: bool) {}
        fn spawn(&mut self, _: &str) {}
        fn timer(&mut self, _: Duration, _: u64) {}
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
    }
}
