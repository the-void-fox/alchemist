//! Недавние файлы: те, что программы записали в
//! `~/.local/share/recently-used.xbel` (GTK, порталы, многие другие). Новые
//! — выше; открываются программой по умолчанию (`xdg-open`). Удалённых на
//! диске нет в списке. Только чтение одного файла: ни индекса диска, ни
//! сети.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{
    Provider,
    item::{Action, Icon, Item, score},
};

#[derive(Clone, Debug, PartialEq)]
struct Recent {
    path: PathBuf,
    /// ISO 8601 — сравнивается как строка.
    modified: String,
    mime: String,
}

pub struct Files {
    prefix: String,
    recent: Vec<Recent>,
    stamp: Option<SystemTime>,
    /// Вместо значков по типу — «/», как у префикса.
    signs: bool,
}

fn xbel() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("recently-used.xbel"))
}

/// `%D0%BF` → байты → строка.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

/// Разобрать xbel: href (только file://), modified, тип.
fn parse(text: &str) -> Vec<Recent> {
    let mut out = Vec::new();
    for chunk in text.split("<bookmark ").skip(1) {
        let head = chunk.split('>').next().unwrap_or("");
        let head = format!(" {head}");
        let Some(href) = attr(&head, "href") else {
            continue;
        };
        let Some(path) = href.strip_prefix("file://") else {
            continue;
        };
        let modified = attr(&head, "modified")
            .or_else(|| attr(&head, "visited"))
            .unwrap_or("")
            .to_string();
        let end = chunk.find("</bookmark>").unwrap_or(chunk.len());
        let mime = chunk[..end]
            .find("<mime:mime-type ")
            .and_then(|i| attr(&chunk[i + "<mime:mime-type".len()..end], "type"))
            .unwrap_or("")
            .to_string();
        out.push(Recent {
            path: PathBuf::from(percent_decode(path).replace("&amp;", "&")),
            modified,
            mime,
        });
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// Значок по типу: из темы, если найдётся.
fn mime_icon(mime: &str) -> String {
    if mime == "inode/directory" {
        return "folder".into();
    }
    let major = mime.split('/').next().unwrap_or("text");
    match major {
        "image" | "video" | "audio" | "text" => format!("{major}-x-generic"),
        _ if mime.contains("pdf") => "application-pdf".into(),
        _ if mime.contains("zip") || mime.contains("tar") || mime.contains("compressed") => {
            "package-x-generic".into()
        }
        _ => "text-x-generic".into(),
    }
}

fn tilde(path: &Path) -> String {
    let s = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && s.starts_with(&home) => format!("~{}", &s[home.len()..]),
        _ => s,
    }
}

impl Files {
    pub fn new(prefix: &str, signs: bool) -> Self {
        Self {
            prefix: prefix.into(),
            recent: Vec::new(),
            stamp: None,
            signs,
        }
    }

    fn item(&self, r: &Recent, s: f64) -> Item {
        let name = r.path.file_name().map_or_else(
            || r.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let dir = r.path.parent().map(tilde).unwrap_or_default();
        let path = r.path.display().to_string();
        let kind = if r.mime == "inode/directory" {
            "Недавняя папка"
        } else {
            "Недавний файл"
        };
        let icon = if self.signs {
            Icon::Mono("/".into())
        } else {
            Icon::App(mime_icon(&r.mime))
        };
        Item::new(
            name,
            "файл",
            Action::Launch {
                argv: vec!["xdg-open".into(), path.clone()],
                terminal: false,
            },
        )
        .subtitle(format!("{kind} · {dir}"))
        .icon(icon)
        .score(s)
        .key(format!("file:{path}"))
        .complete(path)
    }
}

impl Provider for Files {
    fn name(&self) -> &'static str {
        "files"
    }
    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }
    fn refresh(&mut self) {
        let Some(path) = xbel() else { return };
        let stamp = fs::metadata(&path).and_then(|m| m.modified()).ok();
        if stamp == self.stamp && !self.recent.is_empty() {
            return;
        }
        self.stamp = stamp;
        self.recent = fs::read_to_string(&path)
            .map(|t| parse(&t))
            .unwrap_or_default();
        self.recent.dedup_by(|a, b| a.path == b.path);
        self.recent.retain(|r| r.path.exists());
    }
    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        let q = query.trim();
        if exclusive {
            for (i, r) in self.recent.iter().enumerate().take(200) {
                // Свежее — чуть выше при равной похожести.
                let fresh = 0.1 * (1.0 - i as f64 / 200.0);
                let s = if q.is_empty() {
                    0.5 + fresh
                } else {
                    let name = r
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy())
                        .unwrap_or_default();
                    let by_name = score(q, &name);
                    let by_path = score(q, &r.path.to_string_lossy()) * 0.7;
                    let best = by_name.max(by_path);
                    if best <= 0.0 {
                        continue;
                    }
                    best + fresh
                };
                out.push(self.item(r, s));
            }
            return;
        }
        // Среди всего — только явные совпадения по имени, ниже программ.
        if q.chars().count() < 3 {
            return;
        }
        for r in self.recent.iter().take(200) {
            let name = r
                .path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            let s = score(q, &name);
            if s >= 0.6 {
                out.push(self.item(r, s * 0.6));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XBEL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0">
  <bookmark href="file:///tmp/%D0%BE%D1%82%D1%87%D1%91%D1%82.pdf" added="2026-10-08T14:41:25Z" modified="2026-10-08T14:41:25Z" visited="2026-10-08T14:41:25Z">
    <info><metadata owner="http://freedesktop.org">
      <mime:mime-type type="application/pdf"/>
    </metadata></info>
  </bookmark>
  <bookmark href="https://example.org/" modified="2026-12-01T00:00:00Z">
  </bookmark>
  <bookmark href="file:///tmp/a%20b.png" added="2026-11-01T09:48:14Z" modified="2026-11-01T09:48:14Z" visited="2026-11-01T09:48:14Z">
    <info><metadata owner="http://freedesktop.org">
      <mime:mime-type type="image/png"/>
    </metadata></info>
  </bookmark>
</xbel>"#;

    #[test]
    fn parses_local_files_newest_first() {
        let r = parse(XBEL);
        assert_eq!(r.len(), 2, "ссылки не на файлы — мимо");
        assert_eq!(r[0].path, PathBuf::from("/tmp/a b.png"));
        assert_eq!(r[0].mime, "image/png");
        assert_eq!(r[1].path, PathBuf::from("/tmp/отчёт.pdf"));
        assert_eq!(mime_icon(&r[1].mime), "application-pdf");
        assert_eq!(mime_icon("inode/directory"), "folder");
    }
}
