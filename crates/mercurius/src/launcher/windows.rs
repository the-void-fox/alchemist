//! Окна Alchemist: найти по заголовку или программе и перейти к нему —
//! его монитор, его стол. Список берётся у Alchemist при каждом открытии
//! лаунчера; без Alchemist источник молчит.

use super::{
    Provider,
    item::{Action, Icon, Item, score},
};
use crate::alchemist;

pub struct Windows {
    prefix: String,
    windows: Vec<alchemist::Window>,
}

impl Windows {
    pub fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.into(),
            windows: Vec::new(),
        }
    }

    /// Значок по app_id: у большинства программ он так и называется.
    fn icon(&self, app_id: Option<&str>) -> Icon {
        match app_id {
            Some(app) if !app.is_empty() => Icon::App(app.into()),
            _ => Icon::Glyph("🜁".into()),
        }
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
                .join("  ·  ");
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
