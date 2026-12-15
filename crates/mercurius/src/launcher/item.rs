//! Что лаунчер показывает и делает: строка результата (`Item`), действие
//! по ней (`Action`) и как строки ищутся (`score`).

/// Строка в списке.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Icon,
    /// Метка справа, мелко: откуда строка (ПРОГРАММА, КОМАНДА, = …).
    pub tag: String,
    /// Чем выше, тем раньше в списке.
    pub score: f64,
    pub action: Action,
    /// По нему лаунчер помнит, что открывали часто и недавно.
    pub key: Option<String>,
    /// Что подставить в строку по Tab.
    pub complete: Option<String>,
    /// Переспросить перед делом: выключение, перезагрузка.
    pub confirm: bool,
}

impl Item {
    pub fn new(title: impl Into<String>, tag: &str, action: Action) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            icon: Icon::None,
            tag: tag.into(),
            score: 0.0,
            action,
            key: None,
            complete: None,
            confirm: false,
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        let subtitle = subtitle.into();
        self.subtitle = (!subtitle.is_empty()).then_some(subtitle);
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }

    pub fn score(mut self, score: f64) -> Self {
        self.score = score;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn complete(mut self, text: impl Into<String>) -> Self {
        self.complete = Some(text.into());
        self
    }

    pub fn confirm(mut self) -> Self {
        self.confirm = true;
        self
    }
}

/// Значок строки.
#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    None,
    /// Знак шрифтом символов: алхимия, математика.
    Glyph(String),
    /// Значок программы: имя в теме или путь.
    App(String),
}

/// Что сделать, когда строку выбрали.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Запустить программу: слова команды; `terminal` — в терминале.
    Launch { argv: Vec<String>, terminal: bool },
    /// Команда оболочки (`sh -c`); `terminal` — в терминале, и окно не
    /// закроется, пока не нажмут Enter.
    Shell { command: String, terminal: bool },
    /// Скопировать в буфер обмена.
    Copy(String),
    /// Действие Alchemist, как в [binds]: «screen-off», «lock».
    Alchemist(String),
    /// Окно Alchemist: показать и дать фокус.
    FocusWindow(u64),
    /// Заменить строку поиска (перейти к режиму: «=», «>»).
    Query(String),
}

/// Насколько `query` подходит к `text`: 0 — никак, 1 — совпало целиком.
/// Регистр не важен; начало строки и начала слов ценнее середины, буквы
/// подряд — ценнее разбросанных. Набрано не в той раскладке («ашкуащч» —
/// это «firefox») — тоже находится, чуть ниже.
pub fn score(query: &str, text: &str) -> f64 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0.0;
    }
    let text = text.to_lowercase();
    let direct = score_lower(&query, &text);
    let swapped = swap_layout(&query);
    let other = if swapped != query {
        score_lower(&swapped, &text) * 0.9
    } else {
        0.0
    };
    direct.max(other)
}

fn score_lower(query: &str, text: &str) -> f64 {
    if text == query {
        return 1.0;
    }
    if text.starts_with(query) {
        return 0.9 + 0.05 * ratio(query, text);
    }
    // Начало слова: «code» в «Visual Studio Code».
    let mut at_word = false;
    for (i, _) in text.match_indices(query) {
        let before = text[..i].chars().next_back();
        if before.is_none_or(|c| !c.is_alphanumeric()) {
            at_word = true;
            break;
        }
    }
    if at_word {
        return 0.8 + 0.05 * ratio(query, text);
    }
    if text.contains(query) {
        return 0.6 + 0.05 * ratio(query, text);
    }
    // Буквы по порядку, с пропусками: «fx» — «Firefox». Только начала слов
    // или буквы подряд: иначе находится всё подряд.
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut gaps = 0;
    let mut word_starts = 0;
    for q in query.chars() {
        let mut found = false;
        let start = i;
        while i < chars.len() {
            if chars[i] == q {
                let start_of_word = i == 0 || !chars[i - 1].is_alphanumeric();
                if start_of_word {
                    word_starts += 1;
                }
                if i > start {
                    gaps += 1;
                }
                i += 1;
                found = true;
                break;
            }
            i += 1;
        }
        if !found {
            return 0.0;
        }
    }
    let n = query.chars().count() as f64;
    let quality = (word_starts as f64 + (n - gaps as f64).max(0.0)) / (2.0 * n);
    if n < 2.0 || quality < 0.45 {
        return 0.0;
    }
    0.3 + 0.25 * quality
}

fn ratio(query: &str, text: &str) -> f64 {
    query.chars().count() as f64 / text.chars().count().max(1) as f64
}

const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";

/// Текст, набранный не в той раскладке, — в той: «ашкуащч» → «firefox»,
/// «ghbdtn» → «привет».
pub fn swap_layout(text: &str) -> String {
    let en: Vec<char> = EN.chars().collect();
    let ru: Vec<char> = RU.chars().collect();
    let has_ru = text.chars().any(|c| ru.contains(&c));
    text.chars()
        .map(|c| {
            if has_ru {
                ru.iter().position(|&r| r == c).map_or(c, |i| en[i])
            } else {
                en.iter().position(|&e| e == c).map_or(c, |i| ru[i])
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_matches_score_higher() {
        let exact = score("firefox", "Firefox");
        let prefix = score("fire", "Firefox");
        let word = score("code", "Visual Studio Code");
        let middle = score("fox", "Firefox");
        let fuzzy = score("vsc", "Visual Studio Code");
        assert_eq!(exact, 1.0);
        assert!(exact > prefix && prefix > word && word > middle && middle > fuzzy);
        assert!(fuzzy > 0.0);
        assert_eq!(score("zzz", "Firefox"), 0.0);
        assert_eq!(score("", "Firefox"), 0.0);
        // Буквы, разбросанные как попало, — не находка.
        assert_eq!(score("eo", "Telegram Desktop"), 0.0);
    }

    #[test]
    fn wrong_layout_is_found() {
        assert_eq!(swap_layout("ашкуащч"), "firefox");
        assert_eq!(swap_layout("ghbdtn"), "привет");
        assert!(score("ашкуащч", "Firefox") > 0.8);
        assert!(score("ntktuhfv", "Телеграм") > 0.0);
    }
}
