//! Чистая логика списков: порядок модулей панели и плагины Alchemist. Без
//! экрана и сокета — всё проверяется тестами.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::{knobs::KnobInfo, rows::Roles};

/// Черта между группами модулей на панели.
pub const RULE: &str = "|";

/// Модули, о которых знает панель.
pub const MODULES: [&str; 16] = [
    "sigil",
    "workspaces",
    "mode",
    "title",
    "clock",
    "keyboard",
    "audio",
    "battery",
    "network",
    "vpn",
    "cpu",
    "memory",
    "dnd",
    "media",
    "bluetooth",
    "tray",
];

/// Плашка панели.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Center,
    Right,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    /// Имя для ключа виджета.
    pub fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// Ключ Соли: `bar.left`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Left => "bar.left",
            Self::Center => "bar.center",
            Self::Right => "bar.right",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Left => "слева",
            Self::Center => "посередине",
            Self::Right => "справа",
        }
    }
}

/// Модули панели по плашкам.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
}

impl Layout {
    pub fn from_roles(roles: &Roles) -> Self {
        let side = |side: Side| roles.strings(side.key()).unwrap_or_default();
        Self {
            left: side(Side::Left),
            center: side(Side::Center),
            right: side(Side::Right),
        }
    }

    pub fn side(&self, side: Side) -> &[String] {
        match side {
            Side::Left => &self.left,
            Side::Center => &self.center,
            Side::Right => &self.right,
        }
    }

    /// Известные модули, которых нет ни на одной плашке.
    pub fn absent(&self) -> Vec<&'static str> {
        MODULES
            .into_iter()
            .filter(|name| {
                Side::ALL
                    .into_iter()
                    .all(|s| !self.side(s).iter().any(|m| m == name))
            })
            .collect()
    }
}

/// Поменять модуль с соседом: `down` — вправо по панели. `None` — на краю.
pub fn moved(list: &[String], at: usize, down: bool) -> Option<Vec<String>> {
    let to = if down {
        at.checked_add(1)?
    } else {
        at.checked_sub(1)?
    };
    if at >= list.len() || to >= list.len() {
        return None;
    }
    let mut out = list.to_vec();
    out.swap(at, to);
    Some(out)
}

/// Что сделал щелчок по кнопке порядка модулей.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Записать новый список плашки в Соль.
    Set(Side, Vec<String>),
    /// Вернуть плашку как в конфиге.
    Forget(Side),
}

/// Кнопка порядка по её имени: `mod:left:2:up`, `mod:left:2:down`,
/// `mod:left:2:del`, `mod:left:forget`, `mod:add:clock:right`.
pub fn edit(id: &str, layout: &Layout) -> Option<Edit> {
    let mut parts = id.strip_prefix("mod:")?.split(':');
    let first = parts.next()?;
    if first == "add" {
        let (name, side) = (parts.next()?, Side::from_id(parts.next()?)?);
        return Some(Edit::Set(side, added(layout.side(side), name)));
    }
    let side = Side::from_id(first)?;
    let what = parts.next()?;
    if what == "forget" {
        return Some(Edit::Forget(side));
    }
    let at: usize = what.parse().ok()?;
    let list = layout.side(side);
    let list = match parts.next()? {
        "up" => moved(list, at, false)?,
        "down" => moved(list, at, true)?,
        "del" => removed(list, at)?,
        _ => return None,
    };
    Some(Edit::Set(side, list))
}

/// Убрать модуль с плашки.
pub fn removed(list: &[String], at: usize) -> Option<Vec<String>> {
    if at >= list.len() {
        return None;
    }
    let mut out = list.to_vec();
    out.remove(at);
    Some(out)
}

/// Поставить модуль в конец плашки.
pub fn added(list: &[String], name: &str) -> Vec<String> {
    let mut out = list.to_vec();
    out.push(name.to_owned());
    out
}

// ── Плагины Alchemist ───────────────────────────────────────────────────

/// Плагин из ответа `alchemist msg plugins` (поля, нужные настройкам).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PluginInfo {
    pub name: String,
    #[serde(default)]
    pub about: String,
    pub built: bool,
    pub enabled: bool,
    #[serde(default)]
    pub layout: bool,
    #[serde(default)]
    pub extension: bool,
    /// Что плагин даёт настроить.
    #[serde(default, deserialize_with = "knobs")]
    pub knobs: Vec<KnobInfo>,
}

fn knobs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<KnobInfo>, D::Error> {
    Vec::deserialize(d).map(super::knobs::parse)
}

impl PluginInfo {
    /// «макет», «дополнение», «макет, дополнение».
    pub fn kind(&self) -> &'static str {
        match (self.layout, self.extension) {
            (true, true) => "макет, дополнение",
            (true, false) => "макет",
            (false, true) => "дополнение",
            (false, false) => "",
        }
    }
}

/// Разобрать ответ Alchemist (то, что внутри `ok`).
pub fn parse_plugins(value: &Value) -> Result<Vec<PluginInfo>, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("ответ Alchemist не разобрать: {e}"))
}

/// Почему выключатель не сработал.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Плагина нет в списке.
    Unknown,
    /// Не собран: его не включить из настроек.
    NotBuilt,
    /// Последний макет: без него Alchemist нечем расставлять окна.
    LastLayout,
}

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::Unknown => "такого плагина нет",
            Self::NotBuilt => "плагин не собран",
            Self::LastLayout => "нужен хотя бы один макет",
        }
    }
}

/// Это последний включённый макет?
pub fn is_last_layout(plugins: &[PluginInfo], name: &str) -> bool {
    let layouts = || plugins.iter().filter(|p| p.enabled && p.layout);
    layouts().count() == 1 && layouts().any(|p| p.name == name)
}

/// Список `plugins` для Соли после щелчка по плагину `name`.
pub fn toggled(plugins: &[PluginInfo], name: &str) -> Result<Vec<String>, Refusal> {
    let target = plugins
        .iter()
        .find(|p| p.name == name)
        .ok_or(Refusal::Unknown)?;
    if !target.built {
        return Err(Refusal::NotBuilt);
    }
    if target.enabled && is_last_layout(plugins, name) {
        return Err(Refusal::LastLayout);
    }
    Ok(plugins
        .iter()
        .filter(|p| p.built && (p.enabled != (p.name == name)))
        .map(|p| p.name.clone())
        .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn modules_move_by_swapping_and_stop_at_the_edges() {
        let list = strings(&["a", "b", "c"]);
        assert_eq!(moved(&list, 0, true), Some(strings(&["b", "a", "c"])));
        assert_eq!(moved(&list, 2, false), Some(strings(&["a", "c", "b"])));
        assert_eq!(moved(&list, 0, false), None);
        assert_eq!(moved(&list, 2, true), None);
        assert_eq!(moved(&list, 7, false), None);
    }

    #[test]
    fn modules_are_removed_and_added_at_the_end() {
        let list = strings(&["a", "b"]);
        assert_eq!(removed(&list, 0), Some(strings(&["b"])));
        assert_eq!(removed(&list, 2), None);
        assert_eq!(added(&list, "c"), strings(&["a", "b", "c"]));
        assert_eq!(added(&[], RULE), strings(&["|"]));
    }

    #[test]
    fn buttons_of_the_order_become_edits() {
        let layout = Layout {
            left: strings(&["a", "b"]),
            center: strings(&["c"]),
            right: vec![],
        };
        let set = |side, items: &[&str]| Some(Edit::Set(side, strings(items)));
        assert_eq!(
            edit("mod:left:0:down", &layout),
            set(Side::Left, &["b", "a"])
        );
        assert_eq!(edit("mod:left:1:up", &layout), set(Side::Left, &["b", "a"]));
        assert_eq!(edit("mod:left:0:up", &layout), None);
        assert_eq!(edit("mod:center:0:del", &layout), set(Side::Center, &[]));
        assert_eq!(
            edit("mod:add:tray:right", &layout),
            set(Side::Right, &["tray"])
        );
        assert_eq!(
            edit("mod:add:|:left", &layout),
            set(Side::Left, &["a", "b", "|"])
        );
        assert_eq!(
            edit("mod:right:forget", &layout),
            Some(Edit::Forget(Side::Right))
        );
        assert_eq!(edit("mod:up:0:up", &layout), None);
        assert_eq!(edit("stage:x", &layout), None);
    }

    #[test]
    fn layout_is_read_from_the_built_in_bar_and_lists_absent_modules() {
        let layout = Layout::from_roles(&Roles::builtin());
        assert_eq!(layout.center, strings(&["clock"]));
        assert_eq!(layout.left.first().map(String::as_str), Some("sigil"));
        assert!(layout.side(Side::Right).iter().any(|m| m == "tray"));
        // Встроенная панель ставит всё, кроме имени окна: оно на рамке.
        assert_eq!(layout.absent(), ["title"]);
        let mut less = layout.clone();
        less.right.retain(|m| m != "vpn");
        let mut absent = less.absent();
        absent.sort_unstable();
        assert_eq!(absent, ["title", "vpn"]);
        assert_eq!(Side::from_id("center"), Some(Side::Center));
        assert_eq!(Side::Right.key(), "bar.right");
    }

    fn plugin(name: &str, built: bool, enabled: bool, layout: bool) -> PluginInfo {
        PluginInfo {
            name: name.into(),
            about: String::new(),
            built,
            enabled,
            layout,
            extension: !layout,
            knobs: Vec::new(),
        }
    }

    fn sample() -> Vec<PluginInfo> {
        vec![
            plugin("scrolling", true, true, true),
            plugin("tiling", true, false, true),
            plugin("overview", true, true, false),
            plugin("gaps", false, false, false),
        ]
    }

    #[test]
    fn reply_of_alchemist_is_parsed_and_a_broken_one_is_an_error() {
        let reply = json!([
            {"name": "scrolling", "about": "Прокрутка", "built": true, "enabled": true,
             "layout": true, "extension": false, "actions": ["scroll-left"]},
            {"name": "gaps", "about": "", "built": false, "enabled": false,
             "layout": false, "extension": false, "actions": []},
        ]);
        let plugins = parse_plugins(&reply).unwrap();
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0].kind(), "макет");
        assert_eq!(plugins[0].about, "Прокрутка");
        assert!(!plugins[1].built);
        assert!(parse_plugins(&json!({"oops": 1})).is_err());
        assert!(parse_plugins(&json!([{"name": "x"}])).is_err());
    }

    #[test]
    fn click_gives_the_list_for_salt() {
        let plugins = sample();
        // Включить ещё один макет.
        assert_eq!(
            toggled(&plugins, "tiling"),
            Ok(strings(&["scrolling", "tiling", "overview"]))
        );
        // Выключить дополнение.
        assert_eq!(toggled(&plugins, "overview"), Ok(strings(&["scrolling"])));
    }

    #[test]
    fn last_layout_and_missing_plugins_are_refused() {
        let plugins = sample();
        assert!(is_last_layout(&plugins, "scrolling"));
        assert!(!is_last_layout(&plugins, "overview"));
        assert_eq!(toggled(&plugins, "scrolling"), Err(Refusal::LastLayout));
        assert_eq!(toggled(&plugins, "gaps"), Err(Refusal::NotBuilt));
        assert_eq!(toggled(&plugins, "нет"), Err(Refusal::Unknown));
        // Когда макетов два — любой выключается.
        let mut two = plugins;
        two[1].enabled = true;
        assert!(!is_last_layout(&two, "scrolling"));
        assert_eq!(
            toggled(&two, "scrolling"),
            Ok(strings(&["tiling", "overview"]))
        );
    }
}
