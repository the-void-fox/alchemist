//! Окна Alchemist: найти по заголовку или программе и перейти к нему —
//! его монитор, его стол. Список берётся у Alchemist при каждом открытии
//! лаунчера; без Alchemist источник молчит.

use super::{
    Provider,
    category::{self, Signs},
    item::{Action, Icon, Item, score},
};
use crate::alchemist;

pub struct Windows {
    prefix: String,
    windows: Vec<alchemist::Window>,
    /// Вместо значков — знаки программ.
    signs: bool,
    /// Знак программы по app_id: собрал источник программ.
    known: Signs,
}

impl Windows {
    pub fn new(prefix: &str, signs: bool, known: Signs) -> Self {
        Self {
            prefix: prefix.into(),
            windows: Vec::new(),
            signs,
            known,
        }
    }

    /// Знак программы окна, если она нашлась, или её значок по app_id: у
    /// большинства программ он так и называется.
    fn icon(&self, app_id: Option<&str>) -> Icon {
        let app = app_id.unwrap_or_default();
        if !self.signs && !app.is_empty() {
            return Icon::App(app.into());
        }
        let known = self.known.borrow();
        let sign = known.get(&app.to_lowercase()).copied();
        Icon::Glyph(sign.unwrap_or(category::UNKNOWN).into())
    }
}

impl Provider for Windows {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }

    fn refresh(&mut self) {
        self.windows = alchemist::windows().unwrap_or_else(|e| {
            tracing::debug!("окна: {e:#}");
            Vec::new()
        });
    }

    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        let query = query.trim();
        if query.is_empty() && !exclusive {
            return;
        }
        for w in &self.windows {
            let title = w.title.clone().unwrap_or_default();
            let app = w.app_id.clone().unwrap_or_default();
            let s = if query.is_empty() {
                0.5
            } else {
                score(query, &title).max(score(query, &app) * 0.9)
            };
            if s <= 0.0 {
                continue;
            }
            let place = match (&w.monitor, w.workspace, &w.workspace_name) {
                (_, _, Some(name)) => format!("спецстол {name}"),
                (Some(m), Some(n), _) => format!("{m} · стол {n}"),
                _ => String::new(),
            };
            let subtitle = [app.as_str(), place.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            out.push(
                Item::new(
                    if title.is_empty() { app.clone() } else { title },
                    "окно",
                    Action::FocusWindow(w.id),
                )
                .subtitle(subtitle)
                .icon(self.icon(w.app_id.as_deref()))
                // Ниже программ с тем же именем: открыть новое — чаще.
                .score(if exclusive { s } else { s * 0.85 }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_takes_the_sign_of_its_program() {
        let known = Signs::default();
        known.borrow_mut().insert("firefox".into(), "🜁");
        let w = Windows::new("@", true, known.clone());
        assert_eq!(w.icon(Some("Firefox")), Icon::Glyph("🜁".into()));
        assert_eq!(w.icon(Some("чужое")), Icon::Glyph("☿".into()));
        assert_eq!(w.icon(None), Icon::Glyph("☿".into()));
        let w = Windows::new("@", false, known);
        assert_eq!(w.icon(Some("firefox")), Icon::App("firefox".into()));
        assert_eq!(w.icon(None), Icon::Glyph("☿".into()));
    }
}
