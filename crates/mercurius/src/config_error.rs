//! Ошибка в файле настроек: журнал и, если собрано с `config-notify`,
//! уведомление с файлом, строкой и подсказкой.
//!
//! Один и тот же файл читают несколько программ сразу (тема — все), поэтому
//! уведомление одно на одну правку: метка-файл в `$XDG_RUNTIME_DIR` с
//! хешем пути и содержимого, кто создал — тот и говорит.

#[cfg(feature = "config-notify")]
use std::collections::hash_map::DefaultHasher;
#[cfg(feature = "config-notify")]
use std::hash::{Hash, Hasher};
use std::path::Path;

use tracing::warn;

/// Что не так с файлом.
pub(crate) struct Problem<'a> {
    pub path: &'a Path,
    pub text: &'a str,
    /// Сообщение разбора.
    pub message: &'a str,
    /// Место ошибки в тексте (байты), если разбор его назвал.
    pub span: Option<std::ops::Range<usize>>,
    /// Файл, который пытались наложить на встроенный: для подсказки.
    pub over: Option<&'a toml::Table>,
    pub builtin: &'a str,
}

/// Номер строки (с 1) для байта `offset`.
pub(crate) fn line_of(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    text.as_bytes()[..end]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
        + 1
}

/// Имя ключа из сообщения serde: «unknown field `style`, expected …».
pub(crate) fn unknown_key(message: &str) -> Option<&str> {
    let rest = message.split("unknown field `").nth(1)?;
    rest.split('`').next().filter(|key| !key.is_empty())
}

/// Раздел встроенного конфига, где есть ключ `key`.
pub(crate) fn section_of(builtin: &str, key: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(builtin).ok()?;
    table.iter().find_map(|(name, value)| {
        let section = value.as_table()?;
        section.contains_key(key).then(|| name.clone())
    })
}

/// Строка (с 1), где в тексте задан ключ `key`: `key =` в начале строки.
fn line_of_key(text: &str, key: &str) -> Option<usize> {
    text.lines()
        .position(|line| {
            let line = line.trim_start();
            line.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        })
        .map(|i| i + 1)
}

impl Problem<'_> {
    /// Строка (с 1) места ошибки.
    fn line(&self) -> Option<usize> {
        if let Some(span) = &self.span {
            return Some(line_of(self.text, span.start));
        }
        line_of_key(self.text, unknown_key(self.message)?)
    }

    /// «`style` — это ключ раздела `[art]`»: ключ лежит в корне файла, а
    /// во встроенном конфиге — в разделе.
    fn hint(&self) -> Option<String> {
        let key = unknown_key(self.message)?;
        let over = self.over?;
        if !over.contains_key(key) {
            return None;
        }
        let section = section_of(self.builtin, key)?;
        Some(format!("`{key}` — это ключ раздела `[{section}]`"))
    }

    /// Текст для человека: файл, строка, сообщение, подсказка.
    pub(crate) fn describe(&self) -> String {
        let mut out = self.path.display().to_string();
        if let Some(line) = self.line() {
            out.push_str(&format!(":{line}"));
        }
        out.push_str(&format!("\n{}", self.message.trim()));
        if let Some(hint) = self.hint() {
            out.push_str(&format!("\n{hint}"));
        }
        out
    }
}

/// В журнал и (с `config-notify`) уведомлением; слой пропущен.
pub(crate) fn report(problem: &Problem) {
    let text = problem.describe();
    warn!(
        "{} пропущен: {}",
        problem.path.display(),
        text.replace('\n', "; ")
    );
    // В тестах — только журнал: иначе `cargo test` слал бы уведомления на
    // настоящий рабочий стол. Сам вызов проверяет отдельный тест.
    #[cfg(all(feature = "config-notify", not(test)))]
    notify_once(problem.path, problem.text, text, runtime_dir().as_deref());
}

/// Уведомить, если об этой правке файла ещё не говорили; поток уведомления
/// возвращается, чтобы тест мог его дождаться.
#[cfg(feature = "config-notify")]
fn notify_once(
    path: &Path,
    file_text: &str,
    body: String,
    marks: Option<&Path>,
) -> Option<std::thread::JoinHandle<()>> {
    claim(path, file_text, marks).then(|| send(body)).flatten()
}

#[cfg(all(feature = "config-notify", not(test)))]
fn runtime_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    dir.is_absolute()
        .then(|| dir.join("mercurius/config-errors"))
}

#[cfg(feature = "config-notify")]
fn hash(path: &Path, text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

/// Можно ли говорить об этой правке файла: `true`, если метку создали мы.
/// Нет каталога меток — да без проверки.
#[cfg(feature = "config-notify")]
pub(crate) fn claim(path: &Path, text: &str, dir: Option<&Path>) -> bool {
    let Some(dir) = dir else { return true };
    if std::fs::create_dir_all(dir).is_err() {
        return true;
    }
    let mark = dir.join(format!("{:016x}", hash(path, text)));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&mark)
    {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::AlreadyExists,
    }
}

/// Уведомление в отдельном потоке: нет сервера — только журнал.
#[cfg(feature = "config-notify")]
fn send(body: String) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new()
        .name("config-notify".into())
        .spawn(move || {
            if let Err(e) = notify(&body) {
                tracing::debug!("уведомление об ошибке настроек не ушло: {e}");
            }
        });
    spawned
        .inspect_err(|e| tracing::debug!("поток уведомления: {e}"))
        .ok()
}

#[cfg(feature = "config-notify")]
fn notify(body: &str) -> zbus::Result<()> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    let bus = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(
        &bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )?;
    let hints: HashMap<&str, Value> = HashMap::new();
    let actions: Vec<&str> = Vec::new();
    let _: u32 = proxy.call(
        "Notify",
        &(
            "mercurius",
            0u32,
            "",
            "Ошибка в настройках",
            body,
            actions,
            hints,
            -1i32,
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALLPAPER: &str = include_str!("../wallpaper.toml");

    #[test]
    fn line_numbers_start_at_one() {
        let text = "a = 1\nb = 2\n\nc = 3\n";
        assert_eq!(line_of(text, 0), 1);
        assert_eq!(line_of(text, 6), 2);
        assert_eq!(line_of(text, text.find('c').unwrap()), 4);
        assert_eq!(line_of(text, 9999), 5);
    }

    #[test]
    fn key_from_serde_message() {
        let msg = "unknown field `style`, expected one of `art`, `enabled`";
        assert_eq!(unknown_key(msg), Some("style"));
        assert_eq!(unknown_key("missing field `x`"), None);
    }

    #[test]
    fn root_style_belongs_to_art() {
        assert_eq!(section_of(WALLPAPER, "style").as_deref(), Some("art"));
        assert_eq!(section_of(WALLPAPER, "no-such-key"), None);
    }

    #[test]
    fn describe_has_line_and_hint() {
        let text = "# wallpaper\nstyle = \"circle\"\n";
        let over: toml::Table = toml::from_str(text).unwrap();
        let problem = Problem {
            path: Path::new("/x/wallpaper.toml"),
            text,
            message: "unknown field `style`, expected `art`",
            span: None,
            over: Some(&over),
            builtin: WALLPAPER,
        };
        let out = problem.describe();
        assert!(out.starts_with("/x/wallpaper.toml:2\n"), "{out}");
        assert!(out.contains("`style` — это ключ раздела `[art]`"), "{out}");
    }

    #[test]
    #[cfg(feature = "config-notify")]
    fn marks_dedupe_per_content() {
        let dir = std::env::temp_dir().join(format!("mercurius-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = Path::new("/x/theme.toml");
        assert!(claim(path, "a", Some(&dir)));
        assert!(!claim(path, "a", Some(&dir)), "вторая программа молчит");
        assert!(claim(path, "b", Some(&dir)), "новая правка — новое слово");
        assert!(claim(path, "a", None), "без каталога — без проверки");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Поддельный сервер уведомлений на шине сеанса: одно уведомление на
    /// одну правку файла. Запуск (нужна своя шина):
    /// `nix develop .#alchemist -c dbus-run-session -- cargo test -p mercurius -- --ignored config`
    #[test]
    #[ignore = "нужна шина сеанса: dbus-run-session"]
    #[cfg(feature = "config-notify")]
    fn notification_is_sent_once_per_edit() {
        use std::sync::{Arc, Mutex};

        struct Fake(Arc<Mutex<Vec<(String, String)>>>);

        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl Fake {
            #[allow(clippy::too_many_arguments)]
            fn notify(
                &self,
                _app: &str,
                _id: u32,
                _icon: &str,
                summary: &str,
                body: &str,
                _actions: Vec<String>,
                _hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
                _timeout: i32,
            ) -> u32 {
                self.0.lock().unwrap().push((summary.into(), body.into()));
                1
            }
        }

        let got = Arc::new(Mutex::new(Vec::new()));
        let _server = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name("org.freedesktop.Notifications")
            .unwrap()
            .serve_at("/org/freedesktop/Notifications", Fake(got.clone()))
            .unwrap()
            .build()
            .unwrap();

        let base = std::env::temp_dir().join(format!("mercurius-notify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let marks = base.join("marks");
        let path = base.join("wallpaper.toml");
        let text = "style = \"circle\"\n";
        let over: toml::Table = toml::from_str(text).unwrap();
        let problem = Problem {
            path: &path,
            text,
            message: "unknown field `style`, expected `art`",
            span: None,
            over: Some(&over),
            builtin: WALLPAPER,
        };
        let body = problem.describe();
        let first = notify_once(&path, text, body.clone(), Some(&marks));
        first.expect("первое уведомление").join().unwrap();
        assert!(notify_once(&path, text, body, Some(&marks)).is_none());

        let got = got.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "Ошибка в настройках");
        assert!(got[0].1.contains("[art]"), "{}", got[0].1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
