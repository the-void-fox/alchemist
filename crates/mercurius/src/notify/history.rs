//! История уведомлений: что пришло и что с этим стало. Живёт в памяти
//! сервера; с `persist = true` — ещё и в `$XDG_STATE_HOME/mercurius/`
//! (права 0600: в уведомлениях бывают коды и переписка). Содержимое
//! уведомлений в журнал не пишется — ни здесь, ни там, где её зовут.

use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Что стало с уведомлением.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fate {
    /// Висит на экране.
    #[default]
    Open,
    /// Пропущено: ушло по времени, вытеснено другими или не показывалось
    /// («не беспокоить»), и никто на него не откликнулся.
    Missed,
    /// Закрыто рукой, нажато действие, отозвано программой или было
    /// показано в самом центре.
    Handled,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    pub app: String,
    pub icon: String,
    pub summary: String,
    pub body: String,
    /// «03:41» и «21.12»: когда пришло, по местному времени.
    pub time: String,
    pub date: String,
    /// Секунды Unix: порядок и возраст.
    pub stamp: u64,
    pub critical: bool,
    pub fate: Fate,
    /// Пропущенное уже показали в центре: на панели его не считают.
    #[serde(default)]
    pub noticed: bool,
    // Дальше — только пока жив сервер: после перезапуска ответить
    // программе уже нечем.
    #[serde(skip)]
    pub actions: Vec<(String, String)>,
    #[serde(skip)]
    pub default_action: bool,
    /// Кто прислал (имя на шине): жива ли программа, можно ли ей ответить.
    #[serde(skip)]
    pub sender: Option<String>,
}

/// Записи одной программы, новые сверху.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub app: String,
    pub entries: Vec<Entry>,
}

pub struct History {
    /// Старые — в начале.
    entries: Vec<Entry>,
    limit: usize,
    ignore: Vec<String>,
}

impl History {
    pub fn new(limit: usize, ignore: &[String]) -> Self {
        let mut h = Self {
            entries: Vec::new(),
            limit: limit.max(1),
            ignore: Vec::new(),
        };
        h.configure(limit, ignore);
        h
    }

    /// Настройки поменялись: предел и список программ без истории.
    pub fn configure(&mut self, limit: usize, ignore: &[String]) {
        self.limit = limit.max(1);
        self.ignore = ignore.iter().map(|a| a.to_lowercase()).collect();
        self.trim();
    }

    fn ignored(&self, app: &str) -> bool {
        let app = app.to_lowercase();
        self.ignore.contains(&app)
    }

    fn trim(&mut self) {
        let extra = self.entries.len().saturating_sub(self.limit);
        self.entries.drain(..extra);
    }

    /// Записать. Обновлённое (то же `id`) заменяет прежнюю запись и
    /// становится самой новой. `false` — этой программе историю не ведут.
    pub fn record(&mut self, entry: Entry) -> bool {
        self.entries.retain(|e| e.id != entry.id);
        if self.ignored(&entry.app) {
            return false;
        }
        self.entries.push(entry);
        self.trim();
        true
    }

    /// Что стало с уведомлением.
    pub fn set_fate(&mut self, id: u32, fate: Fate) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.fate = fate;
        }
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) -> bool {
        let had = !self.entries.is_empty();
        self.entries.clear();
        had
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, id: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Сколько пропущенного, чего ещё не видели в центре.
    pub fn missed(&self) -> usize {
        (self.entries.iter())
            .filter(|e| e.fate == Fate::Missed && !e.noticed)
            .count()
    }

    /// Пропущенное показали: на панели его больше не считать. `true` —
    /// число поменялось.
    pub fn notice_all(&mut self) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if e.fate == Fate::Missed && !e.noticed {
                e.noticed = true;
                changed = true;
            }
        }
        changed
    }

    pub fn max_id(&self) -> u32 {
        self.entries.iter().map(|e| e.id).max().unwrap_or(0)
    }

    /// По программам: первой — та, у которой самое новое; внутри — новые
    /// сверху.
    pub fn groups(&self) -> Vec<Group> {
        let mut out: Vec<Group> = Vec::new();
        for e in self.entries.iter().rev() {
            match out.iter_mut().find(|g| g.app == e.app) {
                Some(g) => g.entries.push(e.clone()),
                None => out.push(Group {
                    app: e.app.clone(),
                    entries: vec![e.clone()],
                }),
            }
        }
        out
    }

    /// Прочитать с диска: что было на экране при выходе, считается
    /// пропущенным.
    pub fn load(&mut self, path: &Path) {
        let Some(mut list) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Entry>>(&t).ok())
        else {
            return;
        };
        for e in &mut list {
            if e.fate == Fate::Open {
                e.fate = Fate::Missed;
            }
        }
        list.retain(|e| !self.ignored(&e.app));
        self.entries = list;
        self.trim();
    }

    /// Записать на диск, права 0600, через переименование.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.new");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        // Файл мог остаться от прошлого раза с другими правами.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(&serde_json::to_vec(&self.entries)?)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    }
}

/// Где лежит история на диске.
pub fn path() -> Option<PathBuf> {
    (std::env::var_os("XDG_STATE_HOME").map(PathBuf::from))
        .filter(|d| d.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("mercurius/notify-history.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, app: &str, summary: &str) -> Entry {
        Entry {
            id,
            app: app.into(),
            summary: summary.into(),
            time: "03:41".into(),
            date: "21.12".into(),
            stamp: u64::from(id),
            ..Entry::default()
        }
    }

    #[test]
    fn limit_drops_the_oldest() {
        let mut h = History::new(3, &[]);
        for i in 1..=5 {
            h.record(entry(i, "a", "x"));
        }
        assert_eq!(h.len(), 3);
        assert!(h.get(2).is_none() && h.get(3).is_some());
        // Предел уменьшили на ходу.
        h.configure(1, &[]);
        assert_eq!(h.len(), 1);
        assert!(h.get(5).is_some());
    }

    #[test]
    fn replace_updates_the_entry() {
        let mut h = History::new(10, &[]);
        h.record(entry(1, "a", "старое"));
        h.record(entry(2, "a", "другое"));
        h.record(entry(1, "a", "новое"));
        assert_eq!(h.len(), 2);
        assert_eq!(h.get(1).unwrap().summary, "новое");
        // Обновлённое — самое новое.
        assert_eq!(h.groups()[0].entries[0].id, 1);
    }

    #[test]
    fn ignored_apps_are_not_kept() {
        let mut h = History::new(10, &["Signal".to_string()]);
        assert!(!h.record(entry(1, "signal", "секрет")));
        assert!(h.record(entry(2, "mail", "письмо")));
        assert_eq!(h.len(), 1);
        // Заменили запись программой из списка — прежняя тоже ушла.
        h.record(entry(2, "SIGNAL", "теперь"));
        assert_eq!(h.len(), 0);
    }

    #[test]
    fn missed_counts_until_noticed() {
        let mut h = History::new(10, &[]);
        h.record(entry(1, "a", "x"));
        h.record(entry(2, "a", "y"));
        h.record(entry(3, "a", "z"));
        h.set_fate(1, Fate::Missed);
        h.set_fate(2, Fate::Handled);
        h.set_fate(3, Fate::Missed);
        assert_eq!(h.missed(), 2);
        assert!(h.notice_all());
        assert_eq!(h.missed(), 0);
        assert!(!h.notice_all());
        // Запись осталась и по-прежнему отмечена пропущенной.
        assert_eq!(h.get(1).unwrap().fate, Fate::Missed);
    }

    #[test]
    fn groups_by_app_newest_first() {
        let mut h = History::new(10, &[]);
        h.record(entry(1, "a", "1"));
        h.record(entry(2, "b", "2"));
        h.record(entry(3, "a", "3"));
        let g = h.groups();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].app, "a");
        let ids: Vec<u32> = g[0].entries.iter().map(|e| e.id).collect();
        assert_eq!(ids, [3, 1]);
        assert_eq!(g[1].app, "b");
        h.remove(3);
        assert_eq!(h.groups()[0].app, "b");
        assert!(h.clear() && h.len() == 0 && !h.clear());
    }

    #[test]
    fn saved_file_is_private_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("mercurius-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("state/notify-history.json");
        let mut h = History::new(10, &[]);
        let mut e = entry(7, "mail", "тема");
        e.fate = Fate::Open;
        e.actions = vec![("reply".into(), "Ответить".into())];
        h.record(e);
        // Файл с широкими правами от прошлого раза — тоже закрывается.
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file.with_extension("json.new"), "{}").unwrap();
        std::fs::set_permissions(
            file.with_extension("json.new"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        h.save(&file).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let mut back = History::new(10, &[]);
        back.load(&file);
        let got = back.get(7).unwrap();
        assert_eq!(got.summary, "тема");
        // Висевшее при выходе — пропущено; ответить программе нечем.
        assert_eq!(got.fate, Fate::Missed);
        assert!(got.actions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
