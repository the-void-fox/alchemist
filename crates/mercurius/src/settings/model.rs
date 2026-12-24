//! Чистая логика настроек, без экрана: разделы, что лежит в Соли, закреплено
//! ли в Nix, поиск по строкам, пресеты «воздуха».

use sal::Value;

use super::rows::{Control, Row, all_rows};

/// Раздел слева.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Look,
    Wallpaper,
    Bar,
    Animations,
    Notify,
    Launcher,
    Plugins,
    Input,
    Monitors,
    Sound,
    Power,
    System,
}

impl Section {
    pub const ALL: [Self; 12] = [
        Self::Look,
        Self::Wallpaper,
        Self::Bar,
        Self::Animations,
        Self::Notify,
        Self::Launcher,
        Self::Plugins,
        Self::Input,
        Self::Monitors,
        Self::Sound,
        Self::Power,
        Self::System,
    ];

    /// Имя для кнопки и для разбора ответа.
    pub fn id(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Wallpaper => "wallpaper",
            Self::Bar => "bar",
            Self::Animations => "animations",
            Self::Notify => "notify",
            Self::Launcher => "launcher",
            Self::Plugins => "plugins",
            Self::Input => "input",
            Self::Monitors => "monitors",
            Self::Sound => "sound",
            Self::Power => "power",
            Self::System => "system",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Look => "Вид",
            Self::Wallpaper => "Обои",
            Self::Bar => "Панель",
            Self::Animations => "Анимации",
            Self::Notify => "Уведомления",
            Self::Launcher => "Лаунчер",
            Self::Plugins => "Плагины",
            Self::Input => "Клавиши и мышь",
            Self::Monitors => "Мониторы",
            Self::Sound => "Звук",
            Self::Power => "Питание и сон",
            Self::System => "Система",
        }
    }

    /// Алхимический знак раздела.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Look => "☉",
            Self::Wallpaper => "🜃",
            Self::Bar => "☿",
            Self::Animations => "🜄",
            Self::Notify => "☽",
            Self::Launcher => "🜂",
            Self::Plugins => "🜍",
            Self::Input => "♂",
            Self::Monitors => "♃",
            Self::Sound => "♀",
            Self::Power => "♄",
            Self::System => "🜔",
        }
    }

    /// Строка под заголовком раздела.
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Look => "тема · theme.toml · для всех программ mercurius",
            Self::Wallpaper => "обои · wallpaper.toml",
            Self::Bar => "панель · bar.toml",
            Self::Animations => "слои · общее → программа → часть · своё перекрывает общее",
            Self::Notify => "уведомления · notify.toml",
            Self::Launcher => "лаунчер · launcher.toml",
            Self::Plugins => "плагины Alchemist",
            Self::Input => "Alchemist · [input]",
            Self::Monitors => "Alchemist · [outputs]",
            Self::Sound => "PipeWire · указатель — osd.toml",
            Self::Power => "Alchemist · [idle] · lock.toml",
            Self::System => "опции NixOS · custom",
        }
    }

    /// Ключи верхнего уровня в Соли `mercurius`, которые принадлежат
    /// разделу: по ним считают «◆ N» и сбрасывают «всё как в конфиге».
    pub fn roots(self) -> &'static [&'static str] {
        match self {
            Self::Look => &[
                "stage",
                "colors",
                "font",
                "shape",
                "icons",
                "appear",
                "construct",
            ],
            Self::Wallpaper => &["wallpaper"],
            Self::Bar => &["bar"],
            Self::Animations => &["motion"],
            Self::Notify => &["notify"],
            Self::Launcher => &["launcher"],
            Self::Sound => &["osd"],
            Self::Power => &["lock"],
            Self::Plugins | Self::Input | Self::Monitors | Self::System => &[],
        }
    }
}

/// Чему принадлежит ключ Соли; `None` — никому.
pub fn section_of(root: &str) -> Option<Section> {
    Section::ALL
        .into_iter()
        .find(|section| section.roots().contains(&root))
}

/// Что сейчас лежит в Соли: листья набора, ключи частями.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Salt {
    leaves: Vec<Vec<String>>,
}

impl Salt {
    /// Из значений Соли (лучше без закреплённого в Nix: оно — из конфига).
    pub fn new(values: &Value) -> Self {
        fn walk(value: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
            match value {
                Value::Object(map) => {
                    for (key, value) in map {
                        path.push(key.clone());
                        walk(value, path, out);
                        path.pop();
                    }
                }
                Value::Null => {}
                _ => out.push(path.clone()),
            }
        }
        let mut leaves = Vec::new();
        walk(values, &mut Vec::new(), &mut leaves);
        Self { leaves }
    }

    /// Сколько всего выборов.
    pub fn total(&self) -> usize {
        self.leaves.len()
    }

    /// Сколько выборов у раздела.
    pub fn count(&self, section: Section) -> usize {
        self.leaves
            .iter()
            .filter(|leaf| leaf.first().and_then(|root| section_of(root)) == Some(section))
            .count()
    }

    /// Есть ли в Соли сам ключ, что-то под ним или над ним.
    pub fn has(&self, key: &str) -> bool {
        let Ok(key) = sal::parse_key(key) else {
            return false;
        };
        self.leaves.iter().any(|leaf| {
            let n = leaf.len().min(key.len());
            leaf[..n] == key[..n]
        })
    }

    /// Есть ли в Соли хоть один из ключей.
    pub fn has_any(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| self.has(key))
    }
}

/// «1 выбор», «3 выбора», «5 выборов».
pub fn choices(n: usize) -> String {
    let word = match (n % 100, n % 10) {
        (11..=14, _) => "выборов",
        (_, 1) => "выбор",
        (_, 2..=4) => "выбора",
        _ => "выборов",
    };
    format!("{n} {word}")
}

/// Строки, подходящие под запрос: по имени и пояснению, без учёта регистра.
/// Пустой запрос — все.
pub fn filter(query: &str) -> Vec<&'static Row> {
    let query = query.trim().to_lowercase();
    all_rows()
        .filter(|row| {
            query.is_empty()
                || row.name.to_lowercase().contains(&query)
                || row.help.to_lowercase().contains(&query)
        })
        .collect()
}

/// Где закреплена строка в Nix: «файл:строка» первого из её ключей.
pub fn pinned(row: &Row, locked: impl Fn(&str) -> Option<String>) -> Option<String> {
    row.keys.iter().find_map(|key| locked(key))
}

/// Какой из пунктов «воздуха» (и вообще пресетов) подходит значениям:
/// `read` отдаёт число по ключу.
pub fn segment_of(control: &Control, read: impl Fn(&str) -> Option<f64>) -> Option<usize> {
    let Control::Segments(segments) = control else {
        return None;
    };
    segments.iter().position(|segment| {
        segment
            .set
            .iter()
            .all(|(key, value)| read(key).is_some_and(|v| (v - *value as f64).abs() < 1e-6))
    })
}

/// Строка семейства для Соли: выбранное имя, дальше — запасные из
/// встроенной темы (знаки, кириллица): без них пропали бы алхимические
/// знаки. `default` — как в встроенной теме, «Geist, Noto Sans Symbols, …».
pub fn family_value(name: &str, default: &str) -> String {
    let tail: Vec<&str> = default.split(',').skip(1).map(str::trim).collect();
    if tail.is_empty() {
        name.to_owned()
    } else {
        format!("{name}, {}", tail.join(", "))
    }
}

/// Первое семейство из списка как в CSS: то, что показываем как название.
pub fn first_family(list: &str) -> &str {
    list.split(',')
        .next()
        .unwrap_or(list)
        .trim()
        .trim_matches('"')
}

/// Число без лишнего «.0»: 13, 13.5.
pub fn number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::settings::rows::AIR;

    fn salt() -> Salt {
        Salt::new(&json!({
            "font": {"size": 14},
            "shape": {"padding": 12, "spacing": 18},
            "bar": {"position": "bottom"},
            "osd": {"timeout": 3},
        }))
    }

    #[test]
    fn counts_leaves_by_section_and_total() {
        let salt = salt();
        assert_eq!(salt.total(), 5);
        assert_eq!(salt.count(Section::Look), 3);
        assert_eq!(salt.count(Section::Bar), 1);
        assert_eq!(salt.count(Section::Sound), 1);
        assert_eq!(salt.count(Section::Wallpaper), 0);
        assert_eq!(Salt::default().total(), 0);
    }

    #[test]
    fn key_is_in_salt_when_it_or_something_around_it_is() {
        let salt = salt();
        assert!(salt.has("font.size"));
        assert!(salt.has("font"), "что-то под ним");
        assert!(salt.has("shape.padding.x"), "над ним");
        assert!(!salt.has("font.family"));
        assert!(salt.has_any(&["font.family", "shape.spacing"]));
        assert!(!salt.has_any(&["stage", "colors"]));
    }

    #[test]
    fn choices_decline_in_russian() {
        let words: Vec<String> = [0, 1, 2, 4, 5, 11, 12, 21, 22, 25, 111]
            .into_iter()
            .map(choices)
            .collect();
        assert_eq!(
            words,
            [
                "0 выборов",
                "1 выбор",
                "2 выбора",
                "4 выбора",
                "5 выборов",
                "11 выборов",
                "12 выборов",
                "21 выбор",
                "22 выбора",
                "25 выборов",
                "111 выборов"
            ]
        );
    }

    #[test]
    fn search_matches_name_and_help_in_any_case() {
        assert_eq!(filter("").len(), all_rows().count());
        let names = |q: &str| filter(q).iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names("СКРУГЛ"), ["Скругление"]);
        assert!(names("метки").contains(&"Моно"), "по пояснению");
        assert!(names("  размер ").contains(&"Размер текста"));
        assert!(names("такого нет").is_empty());
    }

    #[test]
    fn every_row_has_unique_id_and_keys() {
        let mut ids: Vec<_> = all_rows().map(|r| r.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
        assert!(all_rows().all(|r| !r.keys.is_empty()));
    }

    #[test]
    fn air_presets_write_padding_and_spacing_and_are_recognised() {
        let Control::Segments(segments) = &AIR else {
            panic!("воздух — сегменты")
        };
        let pairs: Vec<_> = segments.iter().map(|s| s.set.to_vec()).collect();
        assert_eq!(
            pairs[0],
            [("shape.padding", 6), ("shape.spacing", 8)],
            "плотно"
        );
        assert_eq!(pairs[1], [("shape.padding", 8), ("shape.spacing", 12)]);
        assert_eq!(pairs[2], [("shape.padding", 12), ("shape.spacing", 18)]);
        let read = |p: f64, s: f64| {
            move |key: &str| match key {
                "shape.padding" => Some(p),
                "shape.spacing" => Some(s),
                _ => None,
            }
        };
        assert_eq!(segment_of(&AIR, read(12.0, 18.0)), Some(2));
        assert_eq!(segment_of(&AIR, read(8.0, 12.0)), Some(1));
        assert_eq!(segment_of(&AIR, read(8.0, 13.0)), None, "свой выбор");
    }

    #[test]
    fn family_keeps_fallbacks_from_the_built_in_theme() {
        let default = "Geist, Noto Sans Symbols, sans-serif";
        assert_eq!(
            family_value("Inter", default),
            "Inter, Noto Sans Symbols, sans-serif"
        );
        assert_eq!(family_value("Inter", "Geist"), "Inter");
        assert_eq!(first_family("Geist, Noto Sans Symbols"), "Geist");
        assert_eq!(first_family("\"Fira Code\", monospace"), "Fira Code");
        assert_eq!(number(13.0), "13");
        assert_eq!(number(13.5), "13.5");
    }

    #[test]
    fn pinned_takes_the_first_locked_key_of_a_row() {
        let air = all_rows().find(|r| r.id == "air").unwrap();
        let at = pinned(air, |key| {
            (key == "shape.spacing").then(|| "configuration.nix:42".to_owned())
        });
        assert_eq!(at.as_deref(), Some("configuration.nix:42"));
        assert_eq!(pinned(air, |_| None), None);
    }

    #[test]
    fn locks_from_the_nix_file_are_seen_through_sal() {
        let dir = std::env::temp_dir().join(format!("mercurius-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("locks.json"),
            r#"{"font": {"mono": "configuration.nix:42"}}"#,
        )
        .unwrap();
        let values = sal::Values::in_dir("mercurius", dir.join("sal"))
            .unwrap()
            .with_locks(dir.join("locks.json"));
        let mono = all_rows().find(|r| r.id == "font.mono").unwrap();
        let text = all_rows().find(|r| r.id == "font.family").unwrap();
        let at = |row| pinned(row, |key| values.locked(key).ok().flatten());
        assert_eq!(at(mono).as_deref(), Some("configuration.nix:42"));
        assert_eq!(at(text), None);
        // Закреплённое из Соли не берётся: оно — из конфига.
        values.set("font.family", "X").unwrap();
        values.set("font.size", &14).unwrap();
        assert!(values.set("font.mono", "Y").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
