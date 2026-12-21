//! Что открывали часто и недавно: такие строки выше в списке, а при пустой
//! строке поиска — первые. Хранится в `$XDG_STATE_HOME/mercurius/launcher.json`
//! — только ключи строк (id программы, команда) и счёт, ничего больше.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tracing::warn;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
struct Entry {
    count: u32,
    /// Когда в последний раз, секунды Unix.
    last: u64,
}

pub struct History {
    path: Option<PathBuf>,
    entries: HashMap<String, Entry>,
    /// Помнить ли вообще (`history = false` в настройках).
    enabled: bool,
}

/// Больше не храним: самые старые забываются.
const LIMIT: usize = 500;

impl History {
    pub fn load(enabled: bool) -> Self {
        let path = state_dir().map(|d| d.join("mercurius/launcher.json"));
        let entries = (path.as_ref())
            .filter(|_| enabled)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            path,
            entries,
            enabled,
        }
    }

    #[cfg(test)]
    fn in_memory() -> Self {
        Self {
            path: None,
            entries: HashMap::new(),
            enabled: true,
        }
    }

    /// Прибавка к счёту строки: от 0 до 0.3. Часто и недавно — больше.
    pub fn boost(&self, key: &str) -> f64 {
        self.boost_at(key, now())
    }

    fn boost_at(&self, key: &str, now: u64) -> f64 {
        let Some(e) = self.entries.get(key) else {
            return 0.0;
        };
        let age = now.saturating_sub(e.last);
        let day = 24 * 3600;
        let weight = match age {
            a if a < day => 1.0,
            a if a < 7 * day => 0.7,
            a if a < 30 * day => 0.5,
            _ => 0.25,
        };
        let frecency = f64::from(e.count) * weight;
        0.3 * (1.0 - (-frecency / 4.0).exp())
    }

    /// Строку открыли.
    pub fn used(&mut self, key: &str) {
        if !self.enabled {
            return;
        }
        let entry = self.entries.entry(key.to_string()).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.last = now();
        if self.entries.len() > LIMIT {
            let mut by_age: Vec<_> = self
                .entries
                .iter()
                .map(|(k, e)| (e.last, k.clone()))
                .collect();
            by_age.sort();
            for (_, k) in by_age.into_iter().take(self.entries.len() - LIMIT) {
                self.entries.remove(&k);
            }
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string(&self.entries)?)?;
            std::fs::rename(&tmp, path)
        };
        if let Err(e) = write() {
            warn!("история лаунчера: {}: {e}", path.display());
        }
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn state_dir() -> Option<PathBuf> {
    (std::env::var_os("XDG_STATE_HOME").map(PathBuf::from))
        .filter(|d| d.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn often_and_recent_ranks_higher() {
        let mut h = History::in_memory();
        assert_eq!(h.boost("a"), 0.0);
        h.used("a");
        let once = h.boost("a");
        h.used("a");
        h.used("a");
        assert!(h.boost("a") > once && h.boost("a") < 0.3);
        // Старое весит меньше.
        let year = 365 * 24 * 3600;
        assert!(h.boost_at("a", now() + year) < h.boost("a"));
    }
}
