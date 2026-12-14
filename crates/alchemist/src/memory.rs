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

use std::{
    collections::BTreeMap,
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alchemist_api::Size;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::place::{Fields, Place};

/// Сколько окон помнить; забываются те, что дольше всех не трогали.
const LIMIT: usize = 100;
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

struct Job {
    app: String,
    title: String,
    place: Place,
}

pub struct Memory {
    state: sal::State,
    tx: Option<mpsc::Sender<Job>>,
    writer: Option<thread::JoinHandle<()>>,
}

impl Memory {
    /// Память в обычном месте. Нет дома — нет и памяти.
    pub fn open() -> Option<Self> {
        match sal::State::open("alchemist") {
            Ok(state) => Some(Self::new(state)),
            Err(e) => {
                warn!("память окон выключена: {e}");
                None
            }
        }
    }

    fn new(state: sal::State) -> Self {
        let (tx, rx) = mpsc::channel();
        let for_writer = state.clone();
        let writer = thread::Builder::new()
            .name("alchemist-memory".into())
            .spawn(move || write(&for_writer, &rx))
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
            let _ = tx.send(Job {
                app: app.into(),
                title: title.into(),
                place,
            });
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

fn write(state: &sal::State, rx: &mpsc::Receiver<Job>) {
    while let Ok(first) = rx.recv() {
        // Последнее место каждого окна за время, пока его двигали.
        let mut jobs = BTreeMap::new();
        jobs.insert((first.app, first.title), first.place);
        while let Ok(job) = rx.recv_timeout(QUIET) {
            jobs.insert((job.app, job.title), job.place);
        }
        for ((app, title), place) in jobs {
            if let Err(e) = store(state, &app, &title, place) {
                warn!("память окон: {e}");
            }
        }
        if let Err(e) = evict(state) {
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

fn evict(state: &sal::State) -> sal::Result<()> {
    let windows: Windows = state.get("windows")?.unwrap_or_default();
    let mut all: Vec<(u64, &str, &str)> = windows
        .iter()
        .flat_map(|(app, titles)| {
            titles
                .iter()
                .map(move |(title, e)| (e.used, app.as_str(), title.as_str()))
        })
        .collect();
    if all.len() <= LIMIT {
        return Ok(());
    }
    all.sort();
    for (_, app, title) in &all[..all.len() - LIMIT] {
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
pub fn freeze() -> Result<String> {
    freeze_state(&sal::State::open("alchemist")?)
}

fn freeze_state(state: &sal::State) -> Result<String> {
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

    use alchemist_api::{WindowId, WindowInfo};

    use super::*;
    use crate::{
        place::Anchor,
        rules::{RuleConfig, Rules},
    };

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
        let memory = Memory::new(dir.state());
        memory.save("firefox", "Picture-in-Picture", pip());
        drop(memory);

        let memory = Memory::new(dir.state());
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
        for i in 0..LIMIT + 3 {
            let entry = Entry {
                fields: Fields::of(&pip()),
                used: i as u64,
            };
            state
                .set(&sal::key(&["windows", "app", &i.to_string()]), &entry)
                .unwrap();
        }
        evict(&state).unwrap();
        let windows: Windows = state.get("windows").unwrap().unwrap();
        assert_eq!(windows["app"].len(), LIMIT);
        assert!(!windows["app"].contains_key("0") && !windows["app"].contains_key("2"));
        assert!(windows["app"].contains_key("3"));
    }

    #[test]
    fn freeze_prints_rules_that_match_the_window() {
        let dir = Dir::new("freeze");
        let state = dir.state();
        assert!(freeze_state(&state).unwrap().contains("ни одного"));
        let memory = Memory::new(state.clone());
        memory.save("org.mozilla.firefox-esr", "Картинка в картинке (1)", pip());
        drop(memory);

        let text = freeze_state(&state).unwrap();
        #[derive(Deserialize)]
        struct Config {
            rules: Vec<RuleConfig>,
        }
        let config: Config = toml::from_str(&text).unwrap();
        let rules = Rules::compile(&config.rules).unwrap();
        let window = WindowInfo {
            id: WindowId(1),
            app_id: Some("org.mozilla.firefox-esr".into()),
            title: Some("Картинка в картинке (1)".into()),
        };
        let decision = rules.decide(&window);
        assert_eq!(decision.floating, Some(true));
        assert_eq!(decision.fields.place(), pip(), "{text}");
        // Точка в app_id — не «любой символ».
        let other = WindowInfo {
            app_id: Some("org-mozilla-firefox-esr".into()),
            ..window
        };
        assert_eq!(rules.decide(&other).floating, None);
    }
}
