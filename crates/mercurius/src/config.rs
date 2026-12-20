//! Настройки программ на Mercurius (панель, лаунчер) — слоями, как тема:
//!
//! 1. встроенные (файл в исходниках программы);
//! 2. системные: `mercurius/ИМЯ` в `$XDG_CONFIG_DIRS`, обычно `/etc/xdg`
//!    (в NixOS их собирает модуль);
//! 3. свои: `~/.config/mercurius/ИМЯ`.
//!
//! Таблицы сливаются вглубь: в своём файле достаточно того, что меняете.
//! Сломанный слой пропускается с предупреждением.

use std::{
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use tracing::{debug, warn};

use crate::config_error::{Problem, report};

pub struct Layers {
    builtin: &'static str,
    /// Главная папка — последней: она ложится сверху.
    system: Vec<PathBuf>,
    user: Option<PathBuf>,
}

impl Layers {
    /// Файл `file` (например, `shell.toml`) поверх встроенного `builtin`.
    pub fn new(file: &str, builtin: &'static str) -> Self {
        Self {
            builtin,
            system: system_paths(file),
            user: user_dir().map(|dir| dir.join(file)),
        }
    }

    /// Только встроенные и `user` поверх: для проверок.
    pub fn with_user(builtin: &'static str, user: PathBuf) -> Self {
        Self {
            builtin,
            system: Vec::new(),
            user: Some(user),
        }
    }

    /// Настройки из всех слоёв. Ошибка — только если сломаны встроенные.
    pub fn load<T: DeserializeOwned>(&self) -> Result<T> {
        let mut table: toml::Table =
            toml::from_str(self.builtin).context("встроенные настройки")?;
        // Встроенные должны разбираться и сами по себе.
        toml::Value::Table(table.clone())
            .try_into::<T>()
            .context("встроенные настройки")?;
        for path in self.system.iter().chain(&self.user) {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    warn!("{} пропущен: {e}", path.display());
                    continue;
                }
            };
            let over: toml::Table = match toml::from_str(&text) {
                Ok(over) => over,
                Err(e) => {
                    report(&Problem {
                        path,
                        text: &text,
                        message: e.message(),
                        span: e.span(),
                        over: None,
                        builtin: self.builtin,
                    });
                    continue;
                }
            };
            let mut next = table.clone();
            merge(&mut next, over.clone());
            match toml::Value::Table(next.clone()).try_into::<T>() {
                Ok(_) => table = next,
                Err(e) => report(&Problem {
                    path,
                    text: &text,
                    message: e.message(),
                    span: e.span(),
                    over: Some(&over),
                    builtin: self.builtin,
                }),
            }
        }
        Ok(toml::Value::Table(table).try_into()?)
    }

    /// За чем следить, чтобы перечитать на ходу: файлы всех слоёв и смена
    /// системы (после `rebuild switch` в /etc лежит новый файл).
    pub fn watch(&self) -> Vec<sal::Watch> {
        let mut watches = Vec::new();
        let mut add = |path: &Path| match sal::Watch::file(path) {
            Ok(watch) => watches.push(watch),
            Err(e) => debug!("не следить за {}: {e}", path.display()),
        };
        for path in self.system.iter().chain(&self.user) {
            add(path);
        }
        let system = Path::new("/run/current-system");
        if system.exists() {
            add(system);
        }
        watches
    }
}

/// `mercurius/ИМЯ` в каждой папке `$XDG_CONFIG_DIRS` (главная — последней).
pub(crate) fn system_paths(file: &str) -> Vec<PathBuf> {
    let dirs = (std::env::var("XDG_CONFIG_DIRS").ok())
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let mut paths = Vec::new();
    for dir in dirs.split(':').rev().filter(|dir| dir.starts_with('/')) {
        let path = Path::new(dir).join("mercurius").join(file);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// `~/.config/mercurius`.
pub(crate) fn user_dir() -> Option<PathBuf> {
    let dir = (std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(dir.join("mercurius"))
}

/// Таблица из файла; `None` — файла нет.
pub(crate) fn read_toml(path: &Path) -> Result<Option<toml::Table>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(toml::from_str(&text)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `over` — поверх `base`, таблицы вглубь.
pub(crate) fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Settings {
        a: u32,
        inner: Inner,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Inner {
        b: String,
        c: bool,
    }

    const BUILTIN: &str = "a = 1\n[inner]\nb = \"x\"\nc = true\n";

    #[test]
    fn user_layer_changes_only_what_it_sets_and_broken_is_skipped() {
        let path = std::env::temp_dir().join(format!("mercurius-config-{}", std::process::id()));
        let layers = Layers::with_user(BUILTIN, path.clone());
        let base: Settings = layers.load().unwrap();
        assert_eq!(base.a, 1);

        std::fs::write(&path, "[inner]\nc = false\n").unwrap();
        let s: Settings = layers.load().unwrap();
        assert_eq!((s.a, s.inner.b.as_str(), s.inner.c), (1, "x", false));

        std::fs::write(&path, "[inner]\nd = 1\n").unwrap();
        assert_eq!(
            layers.load::<Settings>().unwrap(),
            base,
            "лишний ключ — слой пропущен"
        );
        std::fs::write(&path, "[inner\n").unwrap();
        assert_eq!(layers.load::<Settings>().unwrap(), base, "не TOML — тоже");
        let _ = std::fs::remove_file(&path);
    }
}
