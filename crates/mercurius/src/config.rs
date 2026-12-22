//! Настройки программ на Mercurius (панель, лаунчер) — слоями, как тема:
//!
//! 1. встроенные (файл в исходниках программы);
//! 2. системные: `mercurius/ИМЯ` в `$XDG_CONFIG_DIRS`, обычно `/etc/xdg`
//!    (в NixOS их собирает модуль);
//! 3. свои: `~/.config/mercurius/ИМЯ`;
//! 4. выбор из интерфейса — Соль (`sal/mercurius.nix`), раздел роли:
//!    `bar.position` — это `position` панели.
//!
//! Таблицы сливаются вглубь: в своём файле достаточно того, что меняете.
//! Сломанный слой пропускается с предупреждением.

use std::{
    cell::RefCell,
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use tracing::{debug, warn};

use crate::config_error::{Problem, report};

/// Роли оболочки: у каждой свой раздел в файле Соли, а остальные ключи там —
/// тема. Раздел зовётся как файл настроек роли: `bar.toml` — `bar`. Этот же
/// список — в модуле Nix (`modules/desktop/components/mercurius.nix`).
pub const ROLES: [&str; 6] = ["bar", "launcher", "wallpaper", "notify", "osd", "lock"];

pub struct Layers {
    builtin: &'static str,
    /// Главная папка — последней: она ложится сверху.
    system: Vec<PathBuf>,
    user: Option<PathBuf>,
    /// Соль и раздел роли в ней.
    sal: Option<(sal::Values, &'static str)>,
    /// Что прочитано в прошлый раз.
    seen: RefCell<Option<Seen>>,
}

/// По чему видно, поменялось ли своё: что вышло из слоёв и когда меняли
/// файлы. Одного содержимого мало: после `rebuild switch` или правки файла
/// перечитать нужно и то, на что настройки только ссылаются (картинку обоев).
#[derive(PartialEq)]
struct Seen {
    table: toml::Table,
    files: Vec<Option<SystemTime>>,
}

impl Layers {
    /// Файл `file` (например, `bar.toml`) поверх встроенного `builtin`. Если
    /// это файл роли из [`ROLES`], сверху — её раздел из Соли.
    pub fn new(file: &str, builtin: &'static str) -> Self {
        let role = (ROLES.into_iter()).find(|role| file.strip_suffix(".toml") == Some(role));
        let sal = role.and_then(|role| {
            let values = sal::Values::open("mercurius")
                .inspect_err(|e| warn!("Соль: {e}"))
                .ok()?;
            Some((values, role))
        });
        Self {
            builtin,
            system: system_paths(file),
            user: user_dir().map(|dir| dir.join(file)),
            sal,
            seen: RefCell::default(),
        }
    }

    /// Без Соли: что стоит в конфиге (настройки показывают «как в
    /// конфиге» и сбрасывают к нему).
    pub fn without_sal(mut self) -> Self {
        self.sal = None;
        self
    }

    /// Только встроенные и `user` поверх: для проверок.
    pub fn with_user(builtin: &'static str, user: PathBuf) -> Self {
        Self {
            builtin,
            system: Vec::new(),
            user: Some(user),
            sal: None,
            seen: RefCell::default(),
        }
    }

    /// Настройки из всех слоёв. Ошибка — только если сломаны встроенные.
    pub fn load<T: DeserializeOwned>(&self) -> Result<T> {
        let seen = self.read::<T>()?;
        let config = toml::Value::Table(seen.table.clone()).try_into()?;
        self.seen.replace(Some(seen));
        Ok(config)
    }

    /// Настройки заново, когда [`Layers::watch`] что-то заметил. `None` —
    /// своё не поменялось: файл Соли один на тему и все роли, и смена темы
    /// не должна перезапускать панель и обои.
    pub fn reload<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        let seen = self.read::<T>()?;
        if self.seen.borrow().as_ref() == Some(&seen) {
            return Ok(None);
        }
        let config = toml::Value::Table(seen.table.clone()).try_into()?;
        self.seen.replace(Some(seen));
        Ok(Some(config))
    }

    /// Таблица из всех слоёв, с которой `T` разбирается.
    fn read<T: DeserializeOwned>(&self) -> Result<Seen> {
        // Время файлов — до чтения: поменяют посреди — лучше перечитать
        // лишний раз.
        let files = (self.files().iter())
            .map(|path| std::fs::symlink_metadata(path).ok()?.modified().ok())
            .collect();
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
        if let Some((values, role)) = &self.sal {
            let skip = |e: &dyn std::fmt::Display| {
                let why = e.to_string().trim().replace('\n', " ");
                warn!(
                    "{}, раздел «{role}» пропущен: {why}",
                    values.path().display()
                );
            };
            match role_layer(values, role) {
                Ok(Some(over)) => {
                    let mut next = table.clone();
                    merge(&mut next, over);
                    match toml::Value::Table(next.clone()).try_into::<T>() {
                        Ok(_) => table = next,
                        Err(e) => skip(&e),
                    }
                }
                Ok(None) => {}
                Err(e) => skip(&e),
            }
        }
        Ok(Seen { table, files })
    }

    /// Файлы слоёв (кроме Соли) и ссылка на систему: после `rebuild switch`
    /// в /etc лежит новый файл.
    fn files(&self) -> Vec<PathBuf> {
        let system = PathBuf::from("/run/current-system");
        (self.system.iter().chain(&self.user).cloned())
            .chain(system.exists().then_some(system))
            .collect()
    }

    /// За чем следить, чтобы перечитать на ходу: файлы всех слоёв, Соль и
    /// смена системы.
    pub fn watch(&self) -> Vec<sal::Watch> {
        let mut watches = Vec::new();
        for path in self.files() {
            match sal::Watch::file(&path) {
                Ok(watch) => watches.push(watch),
                Err(e) => debug!("не следить за {}: {e}", path.display()),
            }
        }
        if let Some((values, _)) = &self.sal {
            match values.watch() {
                Ok(watch) => watches.push(watch),
                Err(e) => debug!("не следить за Солью: {e}"),
            }
        }
        watches
    }
}

/// Раздел роли в Соли. Закреплённого в Nix в нём нет: оно — из конфига, даже
/// если в Соли осталось.
fn role_layer(values: &sal::Values, role: &str) -> Result<Option<toml::Table>> {
    match values.toml()?.and_then(|mut all| all.remove(role)) {
        None => Ok(None),
        Some(toml::Value::Table(section)) => Ok(Some(section)),
        Some(_) => bail!("это раздел, а не значение: нужен набор {{ … }}"),
    }
}

/// Ключи темы в Соли — всё, кроме разделов ролей; закреплённого в Nix нет.
pub(crate) fn theme_layer(values: &sal::Values) -> Result<Option<toml::Table>> {
    let mut all = values.toml()?;
    if let Some(all) = &mut all {
        for role in ROLES {
            all.remove(role);
        }
    }
    Ok(all)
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

    /// Слои роли `bar` в своей папке: система, свой файл, Соль с
    /// закреплённым.
    fn role(name: &str) -> (PathBuf, Layers) {
        let dir =
            std::env::temp_dir().join(format!("mercurius-role-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let values = sal::Values::in_dir("mercurius", dir.join("sal"))
            .unwrap()
            .with_locks(dir.join("locks.json"));
        let layers = Layers {
            builtin: BUILTIN,
            system: vec![dir.join("system.toml")],
            user: Some(dir.join("user.toml")),
            sal: Some((values, "bar")),
            seen: RefCell::default(),
        };
        (dir, layers)
    }

    fn values(layers: &Layers) -> &sal::Values {
        &layers.sal.as_ref().unwrap().0
    }

    #[test]
    fn role_layers_go_builtin_system_user_sal() {
        let (dir, layers) = role("layers");
        let load = || layers.load::<Settings>().unwrap();
        assert_eq!(load().a, 1, "встроенный");
        std::fs::write(dir.join("system.toml"), "a = 2\n[inner]\nb = \"s\"\n").unwrap();
        assert_eq!(load().a, 2, "система");
        std::fs::write(dir.join("user.toml"), "a = 3\n").unwrap();
        assert_eq!(load().a, 3, "свой файл");
        values(&layers).set("bar.a", &4).unwrap();
        values(&layers).set("bar.inner.c", &false).unwrap();
        // Чужое: тема и другая роль.
        values(&layers).set("stage", "albedo").unwrap();
        values(&layers).set("osd.a", &9).unwrap();
        let s = load();
        assert_eq!(
            (s.a, s.inner.b.as_str(), s.inner.c),
            (4, "s", false),
            "Соль сверху, остальное — из слоёв под ней"
        );
        values(&layers).forget("bar.a").unwrap();
        assert_eq!(load().a, 3, "забыли — снова свой файл");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn role_keys_locked_in_nix_are_not_overridden() {
        let (dir, layers) = role("locks");
        std::fs::write(dir.join("system.toml"), "a = 2\n").unwrap();
        // Выбрано в интерфейсе раньше, чем закреплено.
        values(&layers).set("bar.a", &4).unwrap();
        values(&layers).set("bar.inner.b", "sal").unwrap();
        std::fs::write(
            dir.join("locks.json"),
            r#"{"bar": {"a": "configuration.nix:7"}}"#,
        )
        .unwrap();
        let s: Settings = layers.load().unwrap();
        assert_eq!((s.a, s.inner.b.as_str()), (2, "sal"));
        let error = values(&layers).set("bar.a", &5).unwrap_err().to_string();
        assert!(error.contains("configuration.nix:7"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_role_in_sal_breaks_neither_theme_nor_other_roles() {
        let (dir, layers) = role("broken");
        std::fs::write(dir.join("user.toml"), "a = 3\n").unwrap();
        let sal = values(&layers);
        sal.set("font.size", &17).unwrap();
        for bad in ["a = \"много\"", "no-such-key = 1", "inner = 5"] {
            let text = format!("{{\n  font.size = 17;\n  bar = {{ {bad}; }};\n  osd.a = 9;\n}}\n");
            std::fs::write(sal.path(), text).unwrap();
            let s: Settings = layers.load().unwrap();
            assert_eq!((s.a, s.inner.c), (3, true), "{bad}: слои под Солью");
            let osd = role_layer(sal, "osd").unwrap().unwrap();
            assert_eq!(osd["a"].as_integer(), Some(9), "{bad}");
            let theme = theme_layer(sal).unwrap().unwrap();
            assert_eq!(theme.keys().collect::<Vec<_>>(), ["font"], "{bad}");
        }
        // Не раздел вовсе.
        sal.set("bar", &5).unwrap();
        assert!(role_layer(sal, "bar").is_err());
        assert_eq!(layers.load::<Settings>().unwrap().a, 3);
        assert!(!theme_layer(sal).unwrap().unwrap().contains_key("bar"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn role_is_reread_only_when_its_own_settings_change() {
        let (dir, layers) = role("watch");
        let _: Settings = layers.load().unwrap();
        let watches = layers.watch();
        let noticed = || {
            // Все: иначе у непрочитанной останется старое известие.
            let seen: Vec<bool> = watches.iter().map(|w| w.changed().unwrap()).collect();
            seen.contains(&true)
        };
        let reload = || layers.reload::<Settings>().unwrap().map(|s| s.a);
        assert!(!noticed());

        values(&layers).set("bar.a", &4).unwrap();
        assert!(noticed());
        assert_eq!(reload(), Some(4));

        // Файл Соли общий: тему поменяли — роли это не касается.
        values(&layers).set("stage", "albedo").unwrap();
        assert!(noticed());
        assert_eq!(reload(), None);

        std::fs::write(dir.join("user.toml"), "a = 3\n").unwrap();
        assert!(noticed());
        assert_eq!(
            reload(),
            Some(4),
            "файл тронули — перечитать, даже если вышло то же"
        );
        values(&layers).forget("bar").unwrap();
        assert_eq!(reload(), Some(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_roles_have_a_section() {
        for role in ROLES {
            let layers = Layers::new(&format!("{role}.toml"), BUILTIN);
            assert_eq!(layers.sal.map(|(_, section)| section), Some(role));
        }
        assert!(Layers::new("theme.toml", BUILTIN).sal.is_none());
    }
}
