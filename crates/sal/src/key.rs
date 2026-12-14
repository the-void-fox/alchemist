//! Ключи — как пути в Nix: `colors.accent`, `windows."org.gnome.Nautilus".size`.

use crate::{Error, Result};

/// Слова Nix, которые нельзя писать именем без кавычек.
const KEYWORDS: [&str; 9] = [
    "if", "then", "else", "assert", "with", "let", "in", "rec", "inherit",
];

/// Разбирает ключ на части. Часть с точкой, пробелом или кавычкой берут в
/// кавычки, как в Nix.
pub fn parse(key: &str) -> Result<Vec<String>> {
    let bad = |why: &str| Error::Key(format!("ключ «{key}»: {why}"));
    let mut parts = Vec::new();
    let mut chars = key.chars().peekable();
    loop {
        let mut part = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err(bad("нет закрывающей кавычки")),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('n') => part.push('\n'),
                        Some('t') => part.push('\t'),
                        Some('r') => part.push('\r'),
                        Some(c) => part.push(c),
                        None => return Err(bad("нет закрывающей кавычки")),
                    },
                    Some(c) => part.push(c),
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                match c {
                    '.' => break,
                    '"' => return Err(bad("кавычка посреди части")),
                    c if c.is_whitespace() => {
                        return Err(bad("пробел в ключе: возьмите часть в кавычки"));
                    }
                    c => part.push(c),
                }
                chars.next();
            }
            if part.is_empty() {
                return Err(bad("пустая часть"));
            }
        }
        parts.push(part);
        match chars.next() {
            None => return Ok(parts),
            Some('.') => {}
            Some(_) => return Err(bad("после кавычки нужна точка")),
        }
    }
}

/// Собирает ключ из частей: обратно к [`parse`].
///
/// ```
/// assert_eq!(sal::key(&["windows", "org.gnome.Nautilus", "size"]),
///            r#"windows."org.gnome.Nautilus".size"#);
/// ```
pub fn render<S: AsRef<str>>(parts: &[S]) -> String {
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        let part = part.as_ref();
        if is_ident(part) {
            out.push_str(part);
        } else {
            out.push_str(&crate::nix::string(part));
        }
    }
    out
}

/// Можно ли написать имя без кавычек.
fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '-'))
        && !KEYWORDS.contains(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_quoted_parts() {
        assert_eq!(parse("colors.accent").unwrap(), ["colors", "accent"]);
        assert_eq!(
            parse(r#"windows."org.gnome.Nautilus".size"#).unwrap(),
            ["windows", "org.gnome.Nautilus", "size"]
        );
        assert_eq!(parse(r#""a \"b\"""#).unwrap(), [r#"a "b""#]);
        for bad in ["", "a..b", "a.", "a b", r#""a"b"#, r#"a"b""#, r#""a"#] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn renders_back() {
        for parts in [
            vec!["colors", "accent"],
            vec!["windows", "org.gnome.Nautilus", "size"],
            vec!["let", "2x", "", "a b", "${x}"],
        ] {
            let key = render(&parts);
            assert_eq!(parse(&key).unwrap(), parts, "{key}");
        }
        assert_eq!(render(&["let", "a-b'"]), r#""let".a-b'"#);
    }
}
