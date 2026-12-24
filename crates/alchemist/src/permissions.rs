//! Что программам можно сверх обычного Wayland: `[permissions]` в конфиге.
//! Буфер обмена без фокуса (data-control), снимать экран (wlr-screencopy) и
//! забрать сочетания себе (keyboard-shortcuts-inhibit).
//!
//! Программа узнаётся по имени своего исполняемого файла. Это предохранитель,
//! а не замок: программа, которая хочет обойти запрет, может запустить
//! разрешённый wl-paste сама. Зато буфер не читают программы, которые
//! просто могут.

use std::{
    fs,
    sync::{Arc, OnceLock, RwLock},
};

use serde::Deserialize;
use smithay::reexports::wayland_server::{Client, DisplayHandle};

#[cfg(feature = "data-control")]
use crate::state::ClientState;

/// Кому можно: всем, никому или программам из списка.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Access {
    All(bool),
    Only(Vec<String>),
}

impl Access {
    #[cfg(any(
        feature = "data-control",
        feature = "screencopy",
        feature = "shortcuts-inhibit",
        test
    ))]
    pub fn allows(&self, executable: Option<&str>) -> bool {
        match self {
            Self::All(all) => *all,
            Self::Only(names) => executable.is_some_and(|exe| names.iter().any(|n| n == exe)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PermissionsConfig {
    /// Читать и менять буфер обмена без окна в фокусе: менеджеры истории
    /// (cliphist через `wl-paste --watch`, лаунчер Mercurius), wl-copy и
    /// wl-paste.
    // Без фичи ключ только разбирается: конфиг не должен стать ошибочным.
    // Так и у остальных.
    #[cfg_attr(not(feature = "data-control"), allow(dead_code))]
    pub clipboard: Access,
    /// Снимать экран: скриншоты, запись, трансляция через портал. Кого нет в
    /// списке — о тех спрашивает плагин `ask`; без него — отказ.
    #[cfg_attr(not(feature = "screencopy"), allow(dead_code))]
    pub screencopy: Access,
    /// Забрать сочетания себе, пока окно в фокусе: виртуальные машины,
    /// удалённый рабочий стол. Сочетания с `allow-inhibit = false` и
    /// Ctrl+Alt+F1…F12 работают всё равно.
    #[cfg_attr(not(feature = "shortcuts-inhibit"), allow(dead_code))]
    pub inhibit_shortcuts: Access,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            clipboard: Access::Only(vec![
                "wl-copy".into(),
                "wl-paste".into(),
                "mercurius".into(),
            ]),
            screencopy: Access::Only(Vec::new()),
            inhibit_shortcuts: Access::All(true),
        }
    }
}

/// Разрешения, общие у ядра и проверок протоколов: конфиг поменялся —
/// новые программы проверяются уже по новому.
pub type Shared = Arc<RwLock<PermissionsConfig>>;

/// Чья программа подключилась: имя исполняемого файла по её PID.
/// Запоминается один раз, при подключении.
#[derive(Debug, Default)]
pub struct Identity {
    executable: OnceLock<Option<String>>,
}

impl Identity {
    pub fn learn(&self, client: &Client, dh: &DisplayHandle) {
        let executable = client
            .get_credentials(dh)
            .ok()
            .and_then(|c| executable(c.pid));
        let _ = self.executable.set(executable);
    }

    pub fn executable(&self) -> Option<&str> {
        self.executable.get().and_then(|e| e.as_deref())
    }
}

/// Имя исполняемого файла процесса. Обёртки Nix (`.wl-paste-wrapped`)
/// называются по программе, которую оборачивают.
fn executable(pid: i32) -> Option<String> {
    let path = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = path.file_name()?.to_str()?;
    Some(normalize(name).to_string())
}

fn normalize(name: &str) -> &str {
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    name.strip_prefix('.')
        .and_then(|n| n.strip_suffix("-wrapped"))
        .unwrap_or(name)
}

/// Проверка для глобала data-control: видит ли его программа.
#[cfg(feature = "data-control")]
pub fn clipboard_filter(shared: Shared) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
    filter(shared, "clipboard", |p| &p.clipboard)
}

/// Для wlr-screencopy: глобал видят все, пока снимать не запрещено вовсе. Кому
/// можно, решается перед самим снимком: человека ещё могут спросить.
#[cfg(feature = "screencopy")]
pub fn screencopy_filter(shared: Shared) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
    move |_| (shared.read()).is_ok_and(|p| p.screencopy != Access::All(false))
}

#[cfg(feature = "data-control")]
fn filter(
    shared: Shared,
    key: &'static str,
    of: fn(&PermissionsConfig) -> &Access,
) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
    move |client| {
        let executable = client
            .get_data::<ClientState>()
            .and_then(|state| state.identity.executable());
        let allowed = shared.read().is_ok_and(|p| of(&p).allows(executable));
        if !allowed {
            tracing::debug!(?executable, "не дано: [permissions] {key}");
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_by_name() {
        let only = Access::Only(vec!["wl-paste".into()]);
        assert!(only.allows(Some("wl-paste")));
        assert!(!only.allows(Some("firefox")));
        assert!(!only.allows(None));
        assert!(Access::All(true).allows(None));
        assert!(!Access::All(false).allows(Some("wl-paste")));
    }

    #[test]
    fn nix_wrappers_are_named_after_the_program() {
        assert_eq!(normalize(".wl-paste-wrapped"), "wl-paste");
        assert_eq!(normalize("wl-paste"), "wl-paste");
        assert_eq!(normalize("foot (deleted)"), "foot");
        assert_eq!(normalize(".hidden"), ".hidden");
    }

    /// История буфера в лаунчере работает сразу, но её можно запретить.
    #[test]
    fn mercurius_reads_the_clipboard_unless_told_otherwise() {
        let default: PermissionsConfig = toml::from_str("").unwrap();
        assert!(default.clipboard.allows(Some("mercurius")));
        assert!(!default.clipboard.allows(Some("firefox")));
        let without: PermissionsConfig =
            toml::from_str("clipboard = [\"wl-copy\", \"wl-paste\"]").unwrap();
        assert!(!without.clipboard.allows(Some("mercurius")));
    }

    #[test]
    fn config_takes_bool_or_list() {
        let all: PermissionsConfig = toml::from_str("clipboard = true").unwrap();
        assert_eq!(all.clipboard, Access::All(true));
        let only: PermissionsConfig = toml::from_str("clipboard = [\"wl-paste\"]").unwrap();
        assert_eq!(only.clipboard, Access::Only(vec!["wl-paste".into()]));
        assert!(toml::from_str::<PermissionsConfig>("clipboard = 3").is_err());
        // Снимать экран — никому без спроса, пока не сказано иначе.
        assert_eq!(only.screencopy, Access::Only(Vec::new()));
        assert!(!only.screencopy.allows(Some("grim")));
        let grim: PermissionsConfig = toml::from_str("screencopy = [\"grim\"]").unwrap();
        assert!(grim.screencopy.allows(Some("grim")));
        assert!(!grim.screencopy.allows(Some("firefox")));
    }
}
