//! Программы из .desktop-файлов (freedesktop Desktop Entry): название на
//! языке системы, значок, команда, действия («Новое приватное окно»).
//!
//! Папки — `$XDG_DATA_HOME/applications` и `applications` в каждой папке
//! `$XDG_DATA_DIRS`; одноимённый файл из более ранней папки главнее (свой
//! .desktop заменяет системный). Список перечитывается, только когда
//! какая-то из папок поменялась.
//!
//! Знак и подпись строки — по категории программы (`super::category`).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{
    Provider,
    category::{self, Category, Signs},
    item::{Action, Icon, Item, highlight, score},
};

/// Программа из .desktop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Имя файла без папки, с `-` вместо `/`: firefox.desktop.
    pub id: String,
    pub name: String,
    /// Имя без перевода: ищется и по нему.
    pub name_c: String,
    pub generic: Option<String>,
    pub comment: Option<String>,
    pub icon: Option<String>,
    pub exec: Vec<String>,
    pub terminal: bool,
    pub keywords: Vec<String>,
    /// Главная категория freedesktop, если есть.
    pub category: Option<&'static Category>,
    /// app_id окон программы, если он не совпадает с именем файла.
    pub wm_class: Option<String>,
    pub actions: Vec<DesktopAction>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopAction {
    pub name: String,
    pub icon: Option<String>,
    pub exec: Vec<String>,
}

pub struct Apps {
    entries: Vec<Entry>,
    /// Когда папки менялись в прошлый раз: изменились — перечитать.
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    actions: bool,
    /// Вместо значков программ — знаки их категорий.
    signs: bool,
    /// Те же знаки для источника окон.
    known: Signs,
}

impl Apps {
    pub fn new(actions: bool, signs: bool, known: Signs) -> Self {
        Self {
            entries: Vec::new(),
            stamps: Vec::new(),
            actions,
            signs,
            known,
        }
    }

    /// Знак категории или значок программы `icon`; без значка — всё равно
    /// знак.
    fn icon(&self, e: &Entry, icon: Option<&String>) -> Icon {
        match icon {
            Some(icon) if !self.signs => Icon::App(icon.clone()),
            _ => Icon::Glyph(category::sign(e.category).into()),
        }
    }
}

/// Чем найдено: по имени — видно и так, по другому слову — сказать.
fn best_match<'a>(e: &'a Entry, query: &str) -> (f64, Option<&'a str>) {
    let exec = e.exec.first().map(|x| basename(x)).unwrap_or_default();
    let mut best = (score(query, &e.name), None);
    let others = [
        (e.name_c.as_str(), 0.98),
        (e.generic.as_deref().unwrap_or(""), 0.85),
        (exec, 0.85),
        (e.comment.as_deref().unwrap_or(""), 0.5),
    ];
    let keywords = e.keywords.iter().map(|k| (k.as_str(), 0.8));
    for (text, weight) in others.into_iter().chain(keywords) {
        let s = score(query, text) * weight;
        if s > best.0 {
            // Пояснение и так под названием: в нём видно, что совпало.
            let shown = Some(text) == e.generic.as_deref() || Some(text) == e.comment.as_deref();
            best = (s, (!shown).then_some(text));
        }
    }
    if best.1.is_some() && !highlight(&e.name, query).is_empty() {
        best.1 = None;
    }
    best
}

/// Пояснение под названием: «Сеть · веб-браузер», а если нашлось не по
/// имени — ещё и по какому слову.
fn describe(e: &Entry, word: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(c) = e.category {
        parts.push(c.name.into());
    }
    if let Some(text) = e.generic.as_deref().or(e.comment.as_deref()) {
        parts.push(if parts.is_empty() {
            text.into()
        } else {
            lower_first(text, &e.name)
        });
    }
    if let Some(word) = word {
        parts.push(format!("по слову {}", word.to_lowercase()));
    }
    parts.join(" · ")
}

/// Со строчной буквы — продолжение после «·». Сокращения («IRC-клиент») и
/// имя самой программы («Firefox для…») — как есть.
fn lower_first(text: &str, name: &str) -> String {
    let word: String = text.chars().take_while(|c| c.is_alphabetic()).collect();
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let keep = word.chars().skip(1).any(char::is_uppercase)
        || name
            .split(|c: char| !c.is_alphanumeric())
            .any(|n| !n.is_empty() && n.to_lowercase() == word.to_lowercase());
    if keep {
        return text.into();
    }
    first.to_lowercase().chain(chars).collect()
}

impl Provider for Apps {
    fn name(&self) -> &'static str {
        "apps"
    }

    fn refresh(&mut self) {
        let dirs = dirs();
        let stamps: Vec<_> = dirs.iter().map(|d| (d.clone(), tree_stamp(d))).collect();
        if stamps != self.stamps || self.entries.is_empty() {
            self.entries = scan(&dirs);
            self.stamps = stamps;
            let mut known = self.known.borrow_mut();
            known.clear();
            for e in &self.entries {
                let sign = category::sign(e.category);
                let id = e.id.strip_suffix(".desktop").unwrap_or(&e.id);
                known.insert(id.to_lowercase(), sign);
                if let Some(class) = &e.wm_class {
                    known.insert(class.to_lowercase(), sign);
                }
            }
            tracing::debug!(count = self.entries.len(), "программы перечитаны");
        }
    }

    fn query(&mut self, query: &str, _exclusive: bool, out: &mut Vec<Item>) {
        for e in &self.entries {
            let (s, word) = if query.trim().is_empty() {
                (0.05, None)
            } else {
                best_match(e, query)
            };
            if s <= 0.0 {
                continue;
            }
            out.push(
                Item::new(
                    &e.name,
                    "программа",
                    Action::Launch {
                        argv: e.exec.clone(),
                        terminal: e.terminal,
                    },
                )
                .subtitle(describe(e, word))
                .icon(self.icon(e, e.icon.as_ref()))
                .score(s)
                .key(format!("app:{}", e.id))
                .complete(e.name.clone()),
            );
            if !self.actions || query.trim().is_empty() {
                continue;
            }
            for a in &e.actions {
                let title = format!("{} — {}", e.name, a.name);
                let s = score(query, &a.name)
                    .max(s * 0.7)
                    .max(score(query, &title) * 0.9);
                if s <= 0.3 {
                    continue;
                }
                out.push(
                    Item::new(
                        title,
                        "действие",
                        Action::Launch {
                            argv: a.exec.clone(),
                            terminal: e.terminal,
                        },
                    )
                    .subtitle(format!("Действие программы {}", e.name))
                    .icon(self.icon(e, a.icon.as_ref().or(e.icon.as_ref())))
                    .score(s * 0.95)
                    .key(format!("app:{}:{}", e.id, a.name)),
                );
            }
        }
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Папки с .desktop, главная — первой.
pub fn dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    let mut seen = HashSet::new();
    dirs.into_iter()
        .map(|d| d.join("applications"))
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

/// Время последней перемены папки и вложенных (в NixOS это ссылки, и
/// после `rebuild switch` меняются они сами).
fn tree_stamp(dir: &Path) -> Option<SystemTime> {
    let own = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let link = std::fs::symlink_metadata(dir)
        .and_then(|m| m.modified())
        .ok();
    own.max(link)
}

/// Все программы из папок: первая найденная с таким id — главная. Файл без
/// группы [Desktop Entry] (пустой, битый) id не занимает: иначе он прячет
/// годный ярлык из папки пониже — так бывает, когда программа сама
/// «регистрирует» себя пустым файлом в ~/.local/share/applications.
pub fn scan(dirs: &[PathBuf]) -> Vec<Entry> {
    let locale = locale();
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(str::to_lowercase)
        .collect();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect(dir, dir, &mut files, 0);
        files.sort();
        for (id, path) in files {
            if seen.contains(&id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if !text.lines().any(|l| l.trim() == "[Desktop Entry]") {
                continue;
            }
            seen.insert(id.clone());
            if let Some(entry) = parse(&id, &text, &locale, &desktops) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    entries
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out, depth + 1);
        } else if path.extension().is_some_and(|e| e == "desktop")
            && let Ok(rel) = path.strip_prefix(root)
        {
            let id = rel.to_string_lossy().replace('/', "-");
            out.push((id, path));
        }
    }
}

/// Язык системы для ключей с переводом: ru_RU → [ru_RU, ru].
fn locale() -> Vec<String> {
    let lang = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let lang = lang.split(['.', '@']).next().unwrap_or("").to_string();
    let mut out = Vec::new();
    if !lang.is_empty() && lang != "C" && lang != "POSIX" {
        out.push(lang.clone());
        if let Some((short, _)) = lang.split_once('_') {
            out.push(short.to_string());
        }
    }
    out
}

/// Разобрать .desktop. `None` — не программа или её не показывать.
pub fn parse(id: &str, text: &str, locale: &[String], desktops: &[String]) -> Option<Entry> {
    let mut groups: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(group) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = group.to_string();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            groups
                .entry(current.clone())
                .or_default()
                .entry(key.trim().to_string())
                .or_insert_with(|| unescape(value.trim()));
        }
    }
    let main = groups.get("Desktop Entry")?;
    let get = |g: &HashMap<String, String>, key: &str| -> Option<String> {
        for l in locale {
            if let Some(v) = g.get(&format!("{key}[{l}]")) {
                return Some(v.clone());
            }
        }
        g.get(key).cloned()
    };
    let yes = |key: &str| main.get(key).is_some_and(|v| v == "true");
    if main.get("Type").map(String::as_str) != Some("Application")
        || yes("NoDisplay")
        || yes("Hidden")
    {
        return None;
    }
    let list = |key: &str| -> Vec<String> {
        main.get(key)
            .map(|v| {
                v.split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase)
                    .collect()
            })
            .unwrap_or_default()
    };
    let only = list("OnlyShowIn");
    if !only.is_empty() && !only.iter().any(|d| desktops.contains(d)) {
        return None;
    }
    if list("NotShowIn").iter().any(|d| desktops.contains(d)) {
        return None;
    }
    if let Some(try_exec) = main.get("TryExec")
        && !in_path(try_exec)
    {
        return None;
    }
    let name = get(main, "Name")?;
    let icon = main.get("Icon").cloned().filter(|i| !i.is_empty());
    let exec = exec_argv(main.get("Exec")?, &name, icon.as_deref());
    if exec.is_empty() {
        return None;
    }
    // Свои слова и английские: ищут и так, и так. Без перевода они одни.
    let mut keywords: Vec<String> = Vec::new();
    for k in get(main, "Keywords")
        .into_iter()
        .chain(main.get("Keywords").cloned())
    {
        for word in k.split(';').filter(|s| !s.is_empty()) {
            if !keywords.iter().any(|w| w == word) {
                keywords.push(word.into());
            }
        }
    }
    let actions = main
        .get("Actions")
        .map(|a| {
            a.split(';')
                .filter(|s| !s.is_empty())
                .filter_map(|a| {
                    let g = groups.get(&format!("Desktop Action {a}"))?;
                    let name = get(g, "Name")?;
                    let exec = exec_argv(g.get("Exec")?, &name, icon.as_deref());
                    (!exec.is_empty()).then(|| DesktopAction {
                        name,
                        icon: g.get("Icon").cloned(),
                        exec,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Entry {
        id: id.to_string(),
        name_c: main.get("Name").cloned().unwrap_or_else(|| name.clone()),
        name,
        generic: get(main, "GenericName").filter(|s| !s.is_empty()),
        comment: get(main, "Comment").filter(|s| !s.is_empty()),
        icon,
        exec,
        terminal: yes("Terminal"),
        keywords,
        category: category::of(&list("Categories")),
        wm_class: main.get("StartupWMClass").cloned(),
        actions,
    })
}

/// Общие экранирования значений: `\s`, `\n`, `\t`, `\r`, `\\`. `\;`
/// остаётся: это разделитель в списках.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Exec (уже без общих экранирований) — в слова команды: кавычки, `\`
/// перед `"`, `` ` ``, `$`, `\`; коды полей (%f %u… — без файлов их просто
/// нет; %i — значок, %c — имя).
pub fn exec_argv(exec: &str, name: &str, icon: Option<&str>) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    in_word = true;
                }
            }
            ' ' | '\t' if !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            _ => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    let mut out = Vec::new();
    for w in words {
        match w.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
            "%i" => {
                if let Some(icon) = icon {
                    out.push("--icon".into());
                    out.push(icon.into());
                }
            }
            "%c" => out.push(name.into()),
            _ => {
                let mut s = String::new();
                let mut chars = w.chars().peekable();
                while let Some(c) = chars.next() {
                    if c == '%' {
                        match chars.next() {
                            Some('%') => s.push('%'),
                            Some('c') => s.push_str(name),
                            Some(_) | None => {}
                        }
                    } else {
                        s.push(c);
                    }
                }
                out.push(s);
            }
        }
    }
    out
}

/// Есть ли программа: путь или имя в `PATH`.
pub fn in_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = r#"[Desktop Entry]
Type=Application
Name=Firefox
Name[ru]=Firefox (ru)
GenericName=Web Browser
GenericName[ru]=Веб-браузер
Comment=Browse the Web
Icon=firefox
Exec=firefox --name firefox %U
Keywords=Internet;WWW;
Categories=Network;WebBrowser;
Actions=new-private-window;

[Desktop Action new-private-window]
Name=New Private Window
Name[ru]=Новое приватное окно
Exec=firefox --private-window %U
"#;

    #[test]
    fn parses_localized_entry_and_actions() {
        let ru = vec!["ru_RU".to_string(), "ru".to_string()];
        let e = parse("firefox.desktop", FIREFOX, &ru, &[]).unwrap();
        assert_eq!(e.name, "Firefox (ru)");
        assert_eq!(e.name_c, "Firefox");
        assert_eq!(e.generic.as_deref(), Some("Веб-браузер"));
        assert_eq!(e.exec, ["firefox", "--name", "firefox"]);
        assert_eq!(e.keywords, ["Internet", "WWW"]);
        assert_eq!(e.category.map(|c| c.sign), Some("🜁"));
        assert_eq!(e.actions[0].name, "Новое приватное окно");
        assert_eq!(e.actions[0].exec, ["firefox", "--private-window"]);
    }

    #[test]
    fn subtitle_is_category_then_description() {
        let ru = vec!["ru".to_string()];
        let e = parse("firefox.desktop", FIREFOX, &ru, &[]).unwrap();
        assert_eq!(describe(&e, None), "Сеть · веб-браузер");
        // Нашлось по имени — слово не нужно, по ключевому — сказать.
        assert_eq!(best_match(&e, "fire").1, None);
        assert_eq!(best_match(&e, "веб").1, None);
        let (s, word) = best_match(&e, "inter");
        assert!(s > 0.5);
        assert_eq!(describe(&e, word), "Сеть · веб-браузер · по слову internet");
        // Данных меньше — только то, что есть.
        let mut e = Entry {
            name: "Irssi".into(),
            generic: Some("IRC-клиент".into()),
            ..Entry::default()
        };
        assert_eq!(describe(&e, None), "IRC-клиент");
        e.category = category::of(&["Network".into()]);
        assert_eq!(describe(&e, None), "Сеть · IRC-клиент");
        e.generic = Some("Irssi для терминала".into());
        assert_eq!(describe(&e, None), "Сеть · Irssi для терминала");
        e.generic = None;
        assert_eq!(describe(&e, None), "Сеть");
    }

    #[test]
    fn signs_or_icons_by_choice() {
        let known = Signs::default();
        let e = parse("firefox.desktop", FIREFOX, &[], &[]).unwrap();
        let signs = Apps::new(true, true, known.clone());
        assert_eq!(
            signs.icon(&e, e.icon.as_ref()),
            Icon::Glyph("🜁".to_string())
        );
        let icons = Apps::new(true, false, known);
        assert_eq!(icons.icon(&e, e.icon.as_ref()), Icon::App("firefox".into()));
        assert_eq!(icons.icon(&e, None), Icon::Glyph("🜁".into()));
    }

    #[test]
    fn hidden_and_foreign_entries_are_skipped() {
        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert!(parse("x.desktop", hidden, &[], &[]).is_none());
        let only = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nOnlyShowIn=KDE;\n";
        assert!(parse("x.desktop", only, &[], &["alchemist".into()]).is_none());
        assert!(parse("x.desktop", only, &[], &["kde".into()]).is_some());
        let link = "[Desktop Entry]\nType=Link\nName=X\nURL=https://x\n";
        assert!(parse("x.desktop", link, &[], &[]).is_none());
    }

    #[test]
    fn empty_file_does_not_mask_entry() {
        let root = std::env::temp_dir().join(format!("mercurius-apps-{}", std::process::id()));
        let (high, low) = (root.join("high"), root.join("low"));
        std::fs::create_dir_all(&high).unwrap();
        std::fs::create_dir_all(&low).unwrap();
        std::fs::write(high.join("game.desktop"), "").unwrap();
        std::fs::write(
            low.join("game.desktop"),
            "[Desktop Entry]\nType=Application\nName=Game\nExec=game\n",
        )
        .unwrap();
        std::fs::write(
            high.join("gone.desktop"),
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\nHidden=true\n",
        )
        .unwrap();
        std::fs::write(
            low.join("gone.desktop"),
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\n",
        )
        .unwrap();
        let names: Vec<String> = scan(&[high, low]).into_iter().map(|e| e.name).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, ["Game"], "пустой не прячет, Hidden=true — прячет");
    }

    #[test]
    fn exec_quoting_and_field_codes() {
        // В файле: sh -c "echo \\"hi\\" there" %f — общее \\ даёт \.
        let exec = unescape(r#"sh -c "echo \\"hi\\" there" %f"#);
        assert_eq!(
            exec_argv(&exec, "N", None),
            ["sh", "-c", r#"echo "hi" there"#]
        );
        assert_eq!(
            exec_argv("app %i --title=%c 100%%", "Имя", Some("app-icon")),
            ["app", "--icon", "app-icon", "--title=Имя", "100%"]
        );
        assert_eq!(unescape(r"a\sb\\c\;"), r"a b\c\;");
    }
}
