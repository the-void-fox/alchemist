//! Категории программ (freedesktop menu spec, ключ `Categories` в
//! .desktop): у каждой главной — алхимический знак и имя по-русски. Одна
//! таблица на весь лаунчер; она же — в README, меняете здесь — поправьте и
//! там.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// Главная категория: чем рисуется и как подписана.
#[derive(Debug, PartialEq, Eq)]
pub struct Category {
    /// Имя из спецификации: `Network`.
    pub id: &'static str,
    /// Знак из Noto Sans Symbols.
    pub sign: &'static str,
    pub name: &'static str,
}

const fn category(id: &'static str, sign: &'static str, name: &'static str) -> Category {
    Category { id, sign, name }
}

/// Стихии — тому, чего на экране больше всего: воздух — сеть, вода —
/// картинки, земля — сама система, огонь — кузница программиста. Дальше —
/// планеты: Венера ведает искусствами, Марс — борьбой, Юпитер — порядком и
/// законом, Солнце — учением, Луна — наблюдением, Сатурн — границами и мерой.
/// Соль — всему, что под рукой каждый день.
pub const CATEGORIES: [Category; 11] = [
    category("Network", "🜁", "Сеть"),
    category("Graphics", "🜄", "Графика"),
    category("System", "🜃", "Система"),
    category("Development", "🜂", "Разработка"),
    category("AudioVideo", "♀", "Звук и видео"),
    category("Game", "♂", "Игры"),
    category("Office", "♃", "Офис"),
    category("Education", "☉", "Обучение"),
    category("Science", "☽", "Наука"),
    category("Settings", "♄", "Настройки"),
    category("Utility", "🜔", "Утилиты"),
];

/// Программа без категории (и окно, чья программа не нашлась): ртуть —
/// начало, общее всем.
pub const UNKNOWN: &str = "☿";

/// Добавочные категории, по которым главная видна точнее, чем по порядку в
/// файле: файловые менеджеры пишут себе и `Utility`, и `System`, игры —
/// сначала `Network`.
const PRECISE: [(&str, &str); 5] = [
    ("FileManager", "System"),
    ("TerminalEmulator", "System"),
    ("Game", "Game"),
    ("Audio", "AudioVideo"),
    ("Video", "AudioVideo"),
];

fn main_of(id: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

/// Главная категория программы по списку `Categories`: сначала — по точной
/// добавочной, потом первая главная из списка; `Utility` — если другой
/// нет: ею подписывают всё подряд.
pub fn of(categories: &[String]) -> Option<&'static Category> {
    let has = |id: &str| categories.iter().any(|c| c.eq_ignore_ascii_case(id));
    if let Some((_, main)) = PRECISE.iter().find(|(id, _)| has(id)) {
        return main_of(main);
    }
    let mains = || categories.iter().filter_map(|c| main_of(c));
    mains()
        .find(|c| c.id != "Utility")
        .or_else(|| mains().next())
}

/// Знак категории или общий.
pub fn sign(category: Option<&'static Category>) -> &'static str {
    category.map_or(UNKNOWN, |c| c.sign)
}

/// Знаки программ по app_id их окон (строчными): собирает источник
/// программ, читает источник окон.
pub type Signs = Rc<RefCell<HashMap<String, &'static str>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn pick(list: &str) -> Option<&'static str> {
        let list: Vec<String> = list
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect();
        of(&list).map(|c| c.id)
    }

    #[test]
    fn signs_and_names_are_all_different() {
        let signs: HashSet<_> = CATEGORIES.iter().map(|c| c.sign).collect();
        let names: HashSet<_> = CATEGORIES.iter().map(|c| c.name).collect();
        assert_eq!((signs.len(), names.len()), (11, 11));
        assert!(!signs.contains(UNKNOWN));
        // Точные добавочные ведут в настоящие главные.
        assert!(PRECISE.iter().all(|(_, main)| main_of(main).is_some()));
    }

    #[test]
    fn main_category_of_real_programs() {
        for (list, want) in [
            ("Network;WebBrowser;", "Network"),
            ("Graphics;2DGraphics;RasterGraphics;GTK;", "Graphics"),
            ("GNOME;GTK;Utility;Core;FileManager;", "System"),
            ("Network;FileTransfer;Game;", "Game"),
            ("Utility;TextEditor;Development;IDE;", "Development"),
            ("AudioVideo;Audio;Mixer;GTK;Settings;", "AudioVideo"),
            ("GTK;Office;Viewer;Graphics;", "Office"),
            ("System;TerminalEmulator;", "System"),
            ("Qt;KDE;Utility;Calculator;", "Utility"),
            ("Education;Science;Math;", "Education"),
            ("GNOME;GTK;Settings;DesktopSettings;", "Settings"),
        ] {
            assert_eq!(pick(list), Some(want), "{list}");
        }
        assert_eq!(pick("GTK;X-Something;"), None);
        assert_eq!(pick(""), None);
        assert_eq!(sign(None), "☿");
        assert_eq!(sign(main_of("Network")), "🜁");
    }
}
