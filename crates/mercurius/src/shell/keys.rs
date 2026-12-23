//! Клавиши Wayland — в `widget::Key`: имя, текст, модификаторы. И
//! раскладки: их имена из описания клавиатуры (keymap) и короткие «EN».

use std::collections::HashMap;

use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym, Modifiers};

use crate::widget::{Key, KeyName, Mods};

/// Буквы по коду клавиши (evdev), как они стоят на латинской раскладке.
const LETTERS: [(u32, char); 26] = [
    (16, 'q'),
    (17, 'w'),
    (18, 'e'),
    (19, 'r'),
    (20, 't'),
    (21, 'y'),
    (22, 'u'),
    (23, 'i'),
    (24, 'o'),
    (25, 'p'),
    (30, 'a'),
    (31, 's'),
    (32, 'd'),
    (33, 'f'),
    (34, 'g'),
    (35, 'h'),
    (36, 'j'),
    (37, 'k'),
    (38, 'l'),
    (44, 'z'),
    (45, 'x'),
    (46, 'c'),
    (47, 'v'),
    (48, 'b'),
    (49, 'n'),
    (50, 'm'),
];

pub fn key(event: &KeyEvent, mods: &Modifiers) -> Key {
    Key {
        name: name(event.keysym, event.raw_code),
        text: event.utf8.clone(),
        mods: Mods {
            ctrl: mods.ctrl,
            shift: mods.shift,
            alt: mods.alt,
            logo: mods.logo,
        },
    }
}

fn name(sym: Keysym, code: u32) -> KeyName {
    match sym {
        Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::KP_Tab => KeyName::Tab,
        Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => KeyName::Enter,
        Keysym::space | Keysym::KP_Space => KeyName::Space,
        Keysym::Escape => KeyName::Escape,
        Keysym::BackSpace => KeyName::Backspace,
        Keysym::Delete | Keysym::KP_Delete => KeyName::Delete,
        Keysym::Left | Keysym::KP_Left => KeyName::Left,
        Keysym::Right | Keysym::KP_Right => KeyName::Right,
        Keysym::Up | Keysym::KP_Up => KeyName::Up,
        Keysym::Down | Keysym::KP_Down => KeyName::Down,
        Keysym::Home | Keysym::KP_Home => KeyName::Home,
        Keysym::End | Keysym::KP_End => KeyName::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => KeyName::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => KeyName::PageDown,
        sym => match sym.key_char() {
            // Латинская раскладка (и Dvorak) — буква как есть.
            Some(c) if c.is_ascii_alphabetic() => KeyName::Letter(c.to_ascii_lowercase()),
            // Русская и прочие — по месту клавиши, как у QWERTY: Ctrl+С
            // остаётся копированием.
            _ => LETTERS
                .iter()
                .find(|(c, _)| *c == code)
                .map_or(KeyName::Other, |&(_, l)| KeyName::Letter(l)),
        },
    }
}

/// Имена раскладок из описания клавиатуры, по порядку групп: строки
/// `name[Group1]="English (US)";` раздела `xkb_symbols`, у новых
/// libxkbcommon — `name[1]=`. Чего нет — пустая строка на её месте.
pub fn group_names(keymap: &str) -> Vec<String> {
    let symbols = keymap
        .find("xkb_symbols")
        .map_or(keymap, |at| &keymap[at..]);
    let mut names: Vec<String> = Vec::new();
    let mut rest = symbols;
    while let Some(at) = rest.find("name[") {
        rest = &rest[at + 5..];
        let Some(close) = rest.find(']') else { break };
        let group = rest[..close].trim().to_ascii_lowercase();
        rest = &rest[close..];
        let Some(n) = (group.strip_prefix("group").unwrap_or(&group))
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=8).contains(n))
        else {
            continue;
        };
        let (Some(open), Some(line_end)) = (rest.find('"'), rest.find(';')) else {
            break;
        };
        if open > line_end {
            continue;
        }
        let after = &rest[open + 1..];
        let Some(end) = after.find('"') else { break };
        if names.len() < n {
            names.resize(n, String::new());
        }
        names[n - 1] = after[..end].to_string();
        rest = &after[end..];
    }
    names
}

/// Короткое имя раскладки: «English (US)» → «EN». Свои имена — в `names`
/// (полное → короткое); незнакомая — первые две буквы.
pub fn short_layout(name: &str, names: &HashMap<String, String>) -> String {
    if let Some(short) = names.get(name) {
        return short.clone();
    }
    let known = [
        ("English", "EN"),
        ("Russian", "RU"),
        ("Ukrainian", "UA"),
        ("Belarusian", "BY"),
        ("Kazakh", "KZ"),
        ("German", "DE"),
        ("French", "FR"),
        ("Spanish", "ES"),
        ("Italian", "IT"),
        ("Polish", "PL"),
        ("Czech", "CZ"),
        ("Japanese", "JA"),
        ("Georgian", "KA"),
        ("Armenian", "HY"),
    ];
    if let Some((_, short)) = known.iter().find(|(full, _)| name.starts_with(full)) {
        return (*short).into();
    }
    name.chars()
        .filter(|c| c.is_alphabetic())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_names_from_keymap() {
        let keymap = r#"xkb_keymap {
xkb_keycodes "evdev+aliases(qwerty)" { minimum = 8; };
xkb_symbols "pc+us+ru:2+inet(evdev)" {
    name[Group1]="English (US)";
    name[group2]="Russian";
    key <AE01> { [ 1, exclam ] };
};
};"#;
        assert_eq!(group_names(keymap), ["English (US)", "Russian"]);
        assert_eq!(
            group_names("xkb_symbols { name[1]=\"English (US)\"; name[2]=\"Russian\"; };"),
            ["English (US)", "Russian"]
        );
        assert!(group_names("xkb_keymap {}").is_empty());
        // Пропущенная группа — пустое имя на её месте.
        assert_eq!(
            group_names("xkb_symbols { name[Group2]=\"Russian\"; };"),
            ["", "Russian"]
        );
    }

    #[test]
    fn letters_are_latin_in_any_layout() {
        assert_eq!(name(Keysym::c, 46), KeyName::Letter('c'));
        assert_eq!(name(Keysym::Cyrillic_es, 46), KeyName::Letter('c'));
        assert_eq!(name(Keysym::C, 46), KeyName::Letter('c'));
        // Dvorak: где у QWERTY «j», там «c».
        assert_eq!(name(Keysym::c, 36), KeyName::Letter('c'));
        assert_eq!(name(Keysym::ISO_Left_Tab, 15), KeyName::Tab);
        assert_eq!(name(Keysym::_1, 2), KeyName::Other);
    }
}
