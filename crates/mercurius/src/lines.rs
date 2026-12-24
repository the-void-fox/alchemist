//! Длинный текст — по строкам: для окон пароля и вопроса о доступе.

/// Одной строкой, не длиннее `max` знаков.
#[cfg(any(test, feature = "polkit", feature = "permission"))]
pub fn cut(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let start: String = text.chars().take(max - 1).collect();
    format!("{}…", start.trim_end())
}

/// По словам на `lines` строк, слово длиннее строки — по знакам; не влезло
/// всё — последняя с «…».
pub fn wrap(text: &str, max: usize, lines: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in text.split_whitespace() {
        let last = out.last().map_or(0, |line| line.chars().count());
        if last > 0 && last + 1 + word.chars().count() > max {
            out.push(String::new());
        }
        for (i, c) in word.chars().enumerate() {
            let Some(line) = out.last_mut() else { continue };
            if i == 0 && !line.is_empty() {
                line.push(' ');
            }
            if line.chars().count() < max {
                line.push(c);
            } else {
                out.push(c.into());
            }
        }
    }
    if out.len() > lines {
        out.truncate(lines);
        if let Some(line) = out.last_mut() {
            if line.chars().count() >= max {
                line.pop();
            }
            line.push('…');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_wrapped_and_then_cut() {
        assert_eq!(
            cut("Применить  новую\nсистему", 48),
            "Применить новую систему"
        );
        assert_eq!(cut(&"я".repeat(200), 48).chars().count(), 48);
        assert_eq!(wrap("раз два три", 7, 2), ["раз два", "три"]);
        assert_eq!(wrap("раз два три четыре", 7, 2), ["раз два", "три…"]);
        assert_eq!(wrap("", 7, 2), [""]);
        assert_eq!(wrap("абвгд", 2, 2), ["аб", "в…"]);
        // Ни одно слово не пропадает молча.
        let long = "org.freedesktop.udisks2.filesystem-mount-system";
        assert_eq!(wrap(long, 44, 2).concat(), long);
    }
}
