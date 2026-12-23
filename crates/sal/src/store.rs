//! Файлы Соли: где лежат, как читаются и пишутся.

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::nix::{self, Doc, SyntaxError};
use crate::watch::Watch;
use crate::{Error, Result, key};

/// Настройки самой NixOS: ключ — путь опции под `custom` (`shell.theme`).
/// Какие опции можно менять, описывают модули (`/etc/sal/system.json`).
pub const SYSTEM: &str = "system";

/// Обойти листья: путь опции и значение.
fn options<'a>(
    value: &'a Value,
    path: &mut Vec<&'a str>,
    each: &mut impl FnMut(&[&str], &Value) -> Result<()>,
) -> Result<()> {
    let Value::Object(map) = value else {
        return each(path, value);
    };
    for (name, value) in map {
        path.push(name);
        options(value, path, each)?;
        path.pop();
    }
    Ok(())
}

/// Значения, выбранные в интерфейсе: `$SAL_DIR/<программа>.nix`, а без
/// `SAL_DIR` — `~/.config/sal/<программа>.nix`.
///
/// Они перекрывают конфиг программы, но не то, что закреплено в Nix: такие
/// ключи [`Values::set`] не меняет, а [`Values::locked`] говорит, где они
/// заданы.
pub struct Values {
    program: String,
    store: Store,
    locks: Option<PathBuf>,
    sections: Option<PathBuf>,
}

impl Values {
    /// Значения программы там, где их ищет система.
    pub fn open(program: &str) -> Result<Self> {
        let dir = match env_dir("SAL_DIR") {
            Some(dir) => dir,
            None => xdg_dir("XDG_CONFIG_HOME", ".config")?.join("sal"),
        };
        let nix = env_dir("SAL_LOCKS_DIR").unwrap_or_else(|| PathBuf::from("/etc/sal"));
        Ok(Self::in_dir(program, dir)?
            .with_locks(nix.join(format!("{program}.locks.json")))
            .with_sections(nix.join(format!("{program}.sections.json"))))
    }

    /// Значения программы в своей папке, без закреплённых ключей.
    pub fn in_dir(program: &str, dir: impl Into<PathBuf>) -> Result<Self> {
        check_name(program)?;
        let header = format!(
            "# Соль: значения, выбранные в интерфейсе ({program}).\n\
             # Можно править руками, но только данные: без let, функций и import.\n\
             # Перенести в конфиг: sal freeze {program}\n"
        );
        Ok(Self {
            program: program.into(),
            store: Store {
                dir: dir.into(),
                name: format!("{program}.nix"),
                header,
            },
            locks: None,
            sections: None,
        })
    }

    /// Файл закреплённых ключей. Его пишет модуль Nix: JSON, где у каждого
    /// закреплённого ключа строка — место в конфиге
    /// (`{"font": {"size": "configuration.nix:42"}}`).
    pub fn with_locks(mut self, path: impl Into<PathBuf>) -> Self {
        self.locks = Some(path.into());
        self
    }

    /// Файл разделов: у каких частей программы в Nix своя опция. Его тоже
    /// пишет модуль Nix: JSON, список имён (`["bar", "wallpaper"]`). Нужен
    /// он только [`Values::freeze`].
    pub fn with_sections(mut self, path: impl Into<PathBuf>) -> Self {
        self.sections = Some(path.into());
        self
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn path(&self) -> PathBuf {
        self.store.path()
    }

    /// Все значения одним набором; пустой, если файла нет.
    pub fn all(&self) -> Result<Value> {
        self.store.all()
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.store.get(key)
    }

    /// Записывает значение. Ошибка [`Error::Locked`], если ключ закреплён.
    pub fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        if let Some(at) = self.locked(key)? {
            return Err(Error::Locked {
                key: key.into(),
                at,
            });
        }
        self.store.set(key, value)
    }

    /// Убирает значение: снова действует конфиг. `false` — его и не было.
    pub fn forget(&self, key: &str) -> Result<bool> {
        self.store.forget(key)
    }

    /// Убирает все значения программы вместе с файлом.
    pub fn forget_all(&self) -> Result<bool> {
        self.store.forget_all()
    }

    /// Где закреплён ключ, если закреплён он сам, что-то над ним или под ним.
    pub fn locked(&self, key: &str) -> Result<Option<String>> {
        let key = key::parse(key)?;
        Ok(self.locks()?.and_then(|locks| lock_of(&locks, &key)))
    }

    /// Все значения без закреплённых в Nix: их программа берёт из конфига,
    /// даже если в файле Соли они остались с тех пор, как их не закрепили,
    /// или вписаны руками.
    pub fn unlocked(&self) -> Result<Value> {
        let mut values = self.all()?;
        if let Some(locks) = self.locks()? {
            strip(&mut values, &locks);
        }
        Ok(values)
    }

    /// [`Values::unlocked`] таблицей TOML — для программ с конфигом в TOML.
    /// `None` — значений нет.
    pub fn toml(&self) -> Result<Option<toml::Table>> {
        Ok(match crate::to_toml(&self.unlocked()?) {
            Some(toml::Value::Table(table)) if !table.is_empty() => Some(table),
            _ => None,
        })
    }

    /// Закреплённые ключи: дерево JSON, в листьях — «файл:строка».
    fn locks(&self) -> Result<Option<Value>> {
        read_json(self.locks.as_deref())
    }

    /// Строки для `configuration.nix`:
    /// `custom.<программа>.settings = { … };`, а для разделов со своей
    /// опцией — `custom.<программа>.<раздел>.settings = { … };`.
    ///
    /// У [`SYSTEM`] ключи — сами опции: `custom.shell.theme = "nixi";`.
    pub fn freeze(&self) -> Result<String> {
        if self.program == SYSTEM {
            let mut lines = String::new();
            let all = self.all()?;
            options(&all, &mut vec!["custom"], &mut |path, value| {
                let value = crate::to_nix(value)?;
                lines += &format!("{} = {value};\n", key::render(path));
                Ok(())
            })?;
            return Ok(lines);
        }
        let sections: Vec<String> = read_json(self.sections.as_deref())?.unwrap_or_default();
        let mut common = self.all()?;
        let mut own = String::new();
        for section in &sections {
            let part = (common.as_object_mut()).and_then(|all| all.remove(section));
            let Some(part) = part else { continue };
            if !part.is_object() {
                return Err(Error::Value(format!(
                    "«{section}» в {}: это раздел, а не значение: нужен набор {{ … }}",
                    self.path().display()
                )));
            }
            let option = key::render(&["custom", &self.program, section, "settings"]);
            own += &nix::freeze(&part, Some(&option)).map_err(Error::Value)?;
        }
        if !own.is_empty() && common.as_object().is_some_and(Map::is_empty) {
            return Ok(own);
        }
        let option = key::render(&["custom", &self.program, "settings"]);
        Ok(nix::freeze(&common, Some(&option)).map_err(Error::Value)? + &own)
    }

    /// Следить, не поменяли ли файл.
    pub fn watch(&self) -> Result<Watch> {
        self.store.watch()
    }
}

/// Что программа помнит сама: место окон, последняя вкладка.
/// `$XDG_STATE_HOME/<программа>/state.nix`, обычно
/// `~/.local/state/<программа>/state.nix`. Стереть — ничего не потеряно.
///
/// Копия смотрит в тот же файл: её можно отдать другому потоку.
#[derive(Clone, Debug)]
pub struct State {
    store: Store,
}

impl State {
    pub fn open(program: &str) -> Result<Self> {
        check_name(program)?;
        Self::in_dir(
            program,
            xdg_dir("XDG_STATE_HOME", ".local/state")?.join(program),
        )
    }

    pub fn in_dir(program: &str, dir: impl Into<PathBuf>) -> Result<Self> {
        check_name(program)?;
        let header = format!(
            "# Соль: что запомнила программа {program}. Стереть файл — ничего не потеряно.\n"
        );
        Ok(Self {
            store: Store {
                dir: dir.into(),
                name: "state.nix".into(),
                header,
            },
        })
    }

    pub fn path(&self) -> PathBuf {
        self.store.path()
    }

    pub fn all(&self) -> Result<Value> {
        self.store.all()
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.store.get(key)
    }

    pub fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.store.set(key, value)
    }

    pub fn forget(&self, key: &str) -> Result<bool> {
        self.store.forget(key)
    }

    pub fn forget_all(&self) -> Result<bool> {
        self.store.forget_all()
    }

    /// Всё запомненное строками `путь = значение;`.
    pub fn freeze(&self) -> Result<String> {
        nix::freeze(&self.all()?, None).map_err(Error::Value)
    }

    pub fn watch(&self) -> Result<Watch> {
        self.store.watch()
    }
}

/// Один файл.
#[derive(Clone, Debug)]
struct Store {
    dir: PathBuf,
    name: String,
    /// Комментарий в начале нового файла.
    header: String,
}

impl Store {
    fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    fn load(&self) -> Result<Option<Doc>> {
        let path = self.path();
        match fs::read_to_string(&path) {
            Ok(text) => Doc::parse(text)
                .map(Some)
                .map_err(|error| Error::Syntax { path, error }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Io { path, error }),
        }
    }

    fn all(&self) -> Result<Value> {
        Ok(match self.load()? {
            Some(doc) => doc.value().clone(),
            None => Value::Object(Map::new()),
        })
    }

    fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let key = key::parse(key)?;
        let Some(doc) = self.load()? else {
            return Ok(None);
        };
        let Some(value) = doc.get(&key) else {
            return Ok(None);
        };
        serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|e| {
                Error::Value(format!(
                    "«{}» в {}: {e}",
                    key::render(&key),
                    self.path().display()
                ))
            })
    }

    fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let key = key::parse(key)?;
        let value = serde_json::to_value(value).map_err(|e| Error::Value(e.to_string()))?;
        self.update(|doc| doc.set(&key, &value))
    }

    fn forget(&self, key: &str) -> Result<bool> {
        let key = key::parse(key)?;
        if !self.path().exists() {
            return Ok(false);
        }
        self.update(|doc| doc.forget(&key))
    }

    fn forget_all(&self) -> Result<bool> {
        if !self.dir.exists() {
            return Ok(false);
        }
        let _lock = lock(&self.dir)?;
        match fs::remove_file(self.path()) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::Io {
                path: self.path(),
                error,
            }),
        }
    }

    /// Меняет файл под замком папки. Пишет, только если текст изменился.
    fn update<R>(&self, change: impl FnOnce(&mut Doc) -> Result<R, String>) -> Result<R> {
        fs::create_dir_all(&self.dir).map_err(|error| Error::Io {
            path: self.dir.clone(),
            error,
        })?;
        let _lock = lock(&self.dir)?;
        let mut doc = self.load()?.unwrap_or_else(|| Doc::new(&self.header));
        let before = doc.text().to_string();
        let result = change(&mut doc).map_err(Error::Value)?;
        if doc.text() != before {
            write(&self.dir, &self.name, doc.text()).map_err(|error| Error::Io {
                path: self.path(),
                error,
            })?;
        }
        Ok(result)
    }

    fn watch(&self) -> Result<Watch> {
        let io = |error| Error::Io {
            path: self.dir.clone(),
            error,
        };
        fs::create_dir_all(&self.dir).map_err(io)?;
        Watch::new(&self.dir, self.name.as_ref()).map_err(io)
    }
}

/// Замок на папку: пока он взят, другие программы с Солью в ней не пишут.
fn lock(dir: &Path) -> Result<File> {
    let io = |error| Error::Io {
        path: dir.to_path_buf(),
        error,
    };
    let file = File::open(dir).map_err(io)?;
    file.lock().map_err(io)?;
    Ok(file)
}

/// Пишет файл целиком или никак: во временный рядом, потом подмена. Кто
/// читает, не увидит его записанным наполовину.
fn write(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    let path = dir.join(name);
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = File::create(&tmp)?;
        if let Ok(meta) = fs::metadata(&path) {
            file.set_permissions(meta.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, &path)?;
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Файл JSON, который пишет модуль Nix. `None` — файла нет: система не NixOS.
fn read_json<T: DeserializeOwned>(path: Option<&Path>) -> Result<Option<T>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::Io {
                path: path.into(),
                error,
            });
        }
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| Error::Syntax {
            path: path.into(),
            error: SyntaxError {
                line: e.line(),
                column: e.column(),
                message: format!("ошибка в JSON: {e}"),
            },
        })
}

/// Убрать из значений всё, что закреплено.
fn strip(values: &mut Value, locks: &Value) {
    let (Value::Object(values), Value::Object(locks)) = (values, locks) else {
        return;
    };
    for (key, lock) in locks {
        match lock {
            Value::Object(_) => {
                if let Some(value) = values.get_mut(key) {
                    strip(value, lock);
                    if value.as_object().is_some_and(Map::is_empty) {
                        values.remove(key);
                    }
                }
            }
            _ => {
                values.remove(key);
            }
        }
    }
}

/// Где закреплён ключ: строка-место на нём, над ним или под ним.
fn lock_of(locks: &Value, key: &[String]) -> Option<String> {
    fn first(value: &Value) -> Option<String> {
        match value {
            Value::String(at) => Some(at.clone()),
            Value::Object(map) => map.values().find_map(first),
            _ => None,
        }
    }
    let mut node = locks;
    for part in key {
        match node {
            Value::String(at) => return Some(at.clone()),
            Value::Object(map) => node = map.get(part)?,
            _ => return None,
        }
    }
    first(node)
}

fn check_name(program: &str) -> Result<()> {
    let mut chars = program.chars();
    let good = program.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if good {
        Ok(())
    } else {
        Err(Error::Name(program.into()))
    }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Папка XDG или её место по умолчанию в домашней.
fn xdg_dir(name: &str, fallback: &str) -> Result<PathBuf> {
    env_dir(name)
        .or_else(|| Some(env_dir("HOME")?.join(fallback)))
        .ok_or(Error::NoHome)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    /// Своя пустая папка на тест, убирается в конце.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!("sal-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn values_round_trip() {
        let tmp = TempDir::new();
        let values = Values::in_dir("mercurius", tmp.0.join("sal")).unwrap();
        assert_eq!(values.all().unwrap(), json!({}));
        assert_eq!(values.get::<String>("colors.accent").unwrap(), None);
        assert!(!values.forget("colors.accent").unwrap());
        assert!(
            !tmp.0.join("sal").exists(),
            "забыть несуществующее — не создавать файл"
        );

        values.set("colors.accent", "#7aa2f7").unwrap();
        values.set("font.size", &13.5).unwrap();
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Motion {
            enabled: bool,
            duration: u32,
        }
        let motion = Motion {
            enabled: false,
            duration: 140,
        };
        values.set("motion.default", &motion).unwrap();

        assert_eq!(
            values.get::<String>("colors.accent").unwrap().as_deref(),
            Some("#7aa2f7")
        );
        assert_eq!(values.get::<f64>("font.size").unwrap(), Some(13.5));
        assert_eq!(
            values.get::<Motion>("motion.default").unwrap(),
            Some(motion)
        );
        assert!(values.get::<u32>("colors.accent").is_err());

        let text = fs::read_to_string(values.path()).unwrap();
        assert!(text.starts_with("# Соль: значения"), "{text}");
        assert!(text.contains("  colors.accent = \"#7aa2f7\";\n"), "{text}");

        assert!(values.forget("colors").unwrap());
        assert_eq!(values.get::<String>("colors.accent").unwrap(), None);
        assert_eq!(
            values.freeze().unwrap(),
            "custom.mercurius.settings = {\n  font.size = 13.5;\n  \
             motion.default.duration = 140;\n  motion.default.enabled = false;\n};\n"
        );
        assert!(values.forget_all().unwrap());
        assert!(!values.path().exists());
    }

    #[test]
    fn hand_edits_survive_and_bad_files_stay_untouched() {
        let tmp = TempDir::new();
        let values = Values::in_dir("alchemist", &tmp.0).unwrap();
        let mine = "# моё\n{\n  input.repeat-rate = 30; # быстрее\n}\n";
        fs::write(values.path(), mine).unwrap();
        values.set("input.repeat-delay", &250).unwrap();
        assert_eq!(
            fs::read_to_string(values.path()).unwrap(),
            "# моё\n{\n  input.repeat-rate = 30; # быстрее\n  input.repeat-delay = 250;\n}\n"
        );

        let bad = "{\n  a = import ./evil.nix;\n}\n";
        fs::write(values.path(), bad).unwrap();
        let error = values.set("b", &1).unwrap_err().to_string();
        assert!(
            error.contains("alchemist.nix:2:7: вызовы нельзя"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(values.path()).unwrap(), bad);
    }

    #[test]
    fn locked_keys_are_read_only() {
        let tmp = TempDir::new();
        let locks = tmp.0.join("mercurius.locks.json");
        let json = r#"{"font": {"size": "configuration.nix:42"}, "colors": {}}"#;
        fs::write(&locks, json).unwrap();
        let values = Values::in_dir("mercurius", &tmp.0)
            .unwrap()
            .with_locks(&locks);
        let at = Some("configuration.nix:42".to_string());
        assert_eq!(values.locked("font.size").unwrap(), at);
        assert_eq!(
            values.locked("font.size.x").unwrap(),
            at,
            "под закреплённым"
        );
        assert_eq!(values.locked("font").unwrap(), at, "над закреплённым");
        assert_eq!(values.locked("font.family").unwrap(), None);
        assert_eq!(values.locked("colors").unwrap(), None);
        let error = values.set("font.size", &14).unwrap_err();
        assert!(matches!(error, Error::Locked { .. }), "{error}");
        values.set("font.family", "Inter").unwrap();
        assert_eq!(
            values.get::<String>("font.family").unwrap().as_deref(),
            Some("Inter")
        );

        // Записано до того, как закрепили: программа это значение не видит.
        let text =
            "{\n  font.size = 20;\n  font.family = \"Inter\";\n  colors.accent = \"#fff\";\n}\n";
        fs::write(values.path(), text).unwrap();
        let unlocked = values.unlocked().unwrap();
        assert_eq!(
            unlocked,
            serde_json::json!({"font": {"family": "Inter"}, "colors": {"accent": "#fff"}})
        );
        let table = values.toml().unwrap().unwrap();
        assert_eq!(table["font"]["family"].as_str(), Some("Inter"));
        assert!(table["font"].get("size").is_none());
    }

    /// У частей программы в Nix свои опции: `freeze` раскладывает строки по
    /// ним, а закреплённое в них Соль узнаёт по тому же пути.
    #[test]
    fn sections_freeze_into_their_own_options() {
        let tmp = TempDir::new();
        let sections = tmp.0.join("mercurius.sections.json");
        let locks = tmp.0.join("mercurius.locks.json");
        let values = Values::in_dir("mercurius", &tmp.0)
            .unwrap()
            .with_locks(&locks)
            .with_sections(&sections);
        values.set("wallpaper.art.style", "orrery").unwrap();
        assert_eq!(
            values.freeze().unwrap(),
            "custom.mercurius.settings = {\n  wallpaper.art.style = \"orrery\";\n};\n",
            "разделов нет — всё в одной опции"
        );

        fs::write(&sections, r#"["bar", "wallpaper"]"#).unwrap();
        assert_eq!(
            values.freeze().unwrap(),
            "custom.mercurius.wallpaper.settings = {\n  art.style = \"orrery\";\n};\n"
        );
        values.set("stage", "albedo").unwrap();
        values.set("bar.position", "bottom").unwrap();
        assert_eq!(
            values.freeze().unwrap(),
            "custom.mercurius.settings = {\n  stage = \"albedo\";\n};\n\
             custom.mercurius.bar.settings = {\n  position = \"bottom\";\n};\n\
             custom.mercurius.wallpaper.settings = {\n  art.style = \"orrery\";\n};\n"
        );

        fs::write(&locks, r#"{"bar": {"position": "configuration.nix:7"}}"#).unwrap();
        let error = values.set("bar.position", "top").unwrap_err();
        assert!(matches!(error, Error::Locked { .. }), "{error}");
        values.set("bar.height", &32).unwrap();
        let table = values.toml().unwrap().unwrap();
        assert_eq!(table["bar"]["height"].as_integer(), Some(32));
        assert!(table["bar"].get("position").is_none());

        assert!(values.forget("bar").unwrap());
        assert_eq!(values.get::<Value>("bar").unwrap(), None);
        fs::write(&locks, "{}").unwrap();
        values.set("bar", "bottom").unwrap();
        let error = values.freeze().unwrap_err().to_string();
        assert!(error.contains("«bar»"), "{error}");
        values.forget("bar").unwrap();
        assert_eq!(
            values.get::<String>("stage").unwrap().as_deref(),
            Some("albedo")
        );
    }

    #[test]
    fn system_freezes_into_options() {
        let tmp = TempDir::new();
        let values = Values::in_dir(SYSTEM, &tmp.0).unwrap();
        values.set("shell.theme", "nixi").unwrap();
        values.set("today.autostart", "off").unwrap();
        assert_eq!(
            values.freeze().unwrap(),
            "custom.shell.theme = \"nixi\";\ncustom.today.autostart = \"off\";\n"
        );
    }

    #[test]
    fn state_lives_apart_and_freezes_bare() {
        let tmp = TempDir::new();
        let state = State::in_dir("alchemist", tmp.0.join("alchemist")).unwrap();
        let firefox = key::render(&["windows", "org.mozilla.firefox", "size"]);
        state.set(&firefox, &[1280, 800]).unwrap();
        assert_eq!(state.get::<[u32; 2]>(&firefox).unwrap(), Some([1280, 800]));
        assert_eq!(state.path(), tmp.0.join("alchemist/state.nix"));
        assert_eq!(
            state.freeze().unwrap(),
            "windows.\"org.mozilla.firefox\".size = [ 1280 800 ];\n"
        );
    }

    #[test]
    fn names_are_checked() {
        for bad in ["", "../etc", ".hidden", "a/b", "с кириллицей"] {
            assert!(Values::in_dir(bad, "/tmp").is_err(), "{bad}");
        }
        assert!(Values::in_dir("org.gnome.Nautilus", "/tmp").is_ok());
    }

    #[test]
    fn watch_sees_writes_and_ignores_neighbours() {
        let tmp = TempDir::new();
        let values = Values::in_dir("mercurius", &tmp.0).unwrap();
        let watch = values.watch().unwrap();
        assert!(!watch.changed().unwrap());
        fs::write(tmp.0.join("other.nix"), "{ }").unwrap();
        assert!(
            !watch.wait(Some(Duration::from_millis(50))).unwrap(),
            "чужой файл"
        );
        values.set("a", &1).unwrap();
        assert!(watch.wait(Some(Duration::from_secs(5))).unwrap());
        assert!(!watch.changed().unwrap(), "одна запись — одно известие");
        fs::write(values.path(), "{ a = 2; }\n").unwrap();
        assert!(
            watch.wait(Some(Duration::from_secs(5))).unwrap(),
            "правка руками"
        );
        values.forget_all().unwrap();
        assert!(
            watch.wait(Some(Duration::from_secs(5))).unwrap(),
            "удаление"
        );
    }
}
