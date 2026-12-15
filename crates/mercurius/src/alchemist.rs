//! Alchemist по IPC (crates/alchemist/src/ipc.rs): поток событий — панели,
//! запросы — лаунчеру (открыть окно, запустить программу через композитор).
//!
//! Строки JSON: запрос в строке, ответ в строке. Неизвестные события
//! пропускаются: новый Alchemist не ломает старую панель.

// Панели нужны события, лаунчеру — запросы: без одной из ролей часть
// не нужна.
#![cfg_attr(
    not(all(feature = "bar", feature = "launcher-windows")),
    allow(dead_code)
)]

use std::{
    any::Any,
    io::{BufRead, BufReader, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use mercurius::shell::Sender;
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{debug, info, warn};

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub focused: bool,
    /// Стол на экране, с 1.
    pub workspace: usize,
    #[serde(default)]
    pub overlay: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Workspace {
    pub monitor: String,
    pub number: usize,
    pub layout: String,
    pub windows: usize,
    pub shown: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Window {
    pub id: u64,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub monitor: Option<String>,
    pub workspace: Option<usize>,
    #[serde(default)]
    pub workspace_name: Option<String>,
    #[serde(default)]
    pub floating: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Keyboard {
    pub layouts: Vec<String>,
    pub active: usize,
}

/// Что прислал Alchemist.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    Monitors(Vec<Monitor>),
    Workspaces(Vec<Workspace>),
    Windows(Vec<Window>),
    Focus(Option<Window>),
    Mode(Option<String>),
    Keyboard(Keyboard),
    /// Связь пропала (Alchemist перезапускают); придёт снова — всё
    /// состояние заново.
    #[serde(skip)]
    Lost,
}

/// Сокет Alchemist этого сеанса. `None` — сеанс не его.
pub fn socket() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ALCHEMIST_SOCKET") {
        return Some(path.into());
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    let path = PathBuf::from(dir).join(format!("alchemist.{display}.sock"));
    path.exists().then_some(path)
}

/// Спросить или попросить: ответ `ok`, ошибка — текстом Alchemist.
pub fn request(request: &Value) -> Result<Value> {
    let path = socket().context("Alchemist не запущен (нет сокета)")?;
    let mut stream =
        UnixStream::connect(&path).with_context(|| format!("сокет {}", path.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = serde_json::to_string(request)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    let mut reply: serde_json::Map<String, Value> =
        serde_json::from_str(&answer).context("ответ Alchemist не разобрать")?;
    if let Some(error) = reply.remove("error") {
        bail!("Alchemist: {}", error.as_str().unwrap_or_default());
    }
    Ok(reply.remove("ok").unwrap_or(Value::Null))
}

/// Действие, как в `[binds]`: «workspace 3», «spawn foot».
pub fn action(action: &str) -> Result<()> {
    request(&json!({ "action": action })).map(drop)
}

/// Окна — для лаунчера.
pub fn windows() -> Result<Vec<Window>> {
    Ok(serde_json::from_value(request(&json!("windows"))?)?)
}

/// Слушать события в своём потоке и отдавать их программе, обернув
/// `wrap`. Связь пропала — `Event::Lost`, и через секунду — заново.
pub fn subscribe<M: Any + Send>(sender: Sender, wrap: fn(Event) -> M) {
    let spawned = std::thread::Builder::new()
        .name("alchemist-events".into())
        .spawn(move || {
            let mut said = false;
            loop {
                match listen(&sender, wrap) {
                    Ok(()) => {
                        if sender.send(Box::new(wrap(Event::Lost))).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        if !said {
                            info!("Alchemist: {e:#} — жду");
                            said = true;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("поток событий Alchemist: {e}");
    }
}

fn listen<M: Any + Send>(sender: &Sender, wrap: fn(Event) -> M) -> Result<()> {
    let path = socket().context("нет сокета")?;
    let mut stream =
        UnixStream::connect(&path).with_context(|| format!("сокет {}", path.display()))?;
    stream.write_all(b"\"events\"\n")?;
    debug!("Alchemist: слушаю события");
    for line in BufReader::new(stream).lines() {
        let line = line?;
        match serde_json::from_str::<Event>(&line) {
            Ok(event) => {
                if sender.send(Box::new(wrap(event))).is_err() {
                    return Ok(());
                }
            }
            Err(e) => debug!("событие пропущено: {e}"),
        }
    }
    Ok(())
}

/// Запустить: через Alchemist (окружение сеанса, процесс — его, не наш),
/// а без него — самим, в своей группе процессов.
pub fn spawn(argv: &[String]) {
    if argv.is_empty() {
        return;
    }
    if socket().is_some() {
        match action(&format!("spawn {}", shell_quote(argv))) {
            Ok(()) => return,
            Err(e) => warn!("{e:#} — запускаю сам"),
        }
    }
    let spawned = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => warn!("не запустить {}: {e}", argv[0]),
    }
}

/// Слова команды — в строку для `sh -c` (spawn Alchemist), каждое в
/// одинарных кавычках, если нужно.
pub fn shell_quote(words: &[String]) -> String {
    words
        .iter()
        .map(|w| {
            let plain = !w.is_empty()
                && w.chars()
                    .all(|c| c.is_alphanumeric() || "-_./=:,+@%".contains(c));
            if plain {
                w.clone()
            } else {
                format!("'{}'", w.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_parse_and_unknown_are_errors_not_panics() {
        let e: Event = serde_json::from_str(
            r#"{"keyboard":{"layouts":["English (US)","Russian"],"active":1}}"#,
        )
        .unwrap();
        assert_eq!(
            e,
            Event::Keyboard(Keyboard {
                layouts: vec!["English (US)".into(), "Russian".into()],
                active: 1
            })
        );
        let e: Event = serde_json::from_str(r#"{"focus":null}"#).unwrap();
        assert_eq!(e, Event::Focus(None));
        let e: Event = serde_json::from_str(
            r#"{"workspaces":[{"monitor":"DP-1","number":2,"layout":"scrolling","windows":3,"shown":true,"focused":false}]}"#,
        )
        .unwrap();
        assert!(matches!(e, Event::Workspaces(w) if w[0].number == 2));
        assert!(serde_json::from_str::<Event>(r#"{"новое":1}"#).is_err());
    }

    #[test]
    fn quoting_survives_sh() {
        let words = ["foot", "-e", "echo it's", "a b"].map(String::from);
        assert_eq!(shell_quote(&words), r#"foot -e 'echo it'\''s' 'a b'"#);
    }
}
