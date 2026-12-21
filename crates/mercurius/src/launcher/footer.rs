//! Подвал лаунчера: префиксы источников — «= СЧЁТ  > КОМАНДА  @ ОКНА».
//! Только у тех источников, что собраны, включены и имеют префикс.

use std::any::Any;

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use vello_cpu::kurbo::Rect;

/// Высота подвала, логические точки.
const HEIGHT: f64 = 44.0;
/// Отступ по бокам и между префиксами.
const SIDE: f64 = 24.0;
const BETWEEN: f64 = 22.0;
/// Между знаком префикса и его подписью.
const GAP: f64 = 6.0;

/// Порядок в подвале.
const ORDER: [&str; 6] = ["calc", "run", "windows", "files", "symbols", "clipboard"];

/// Подпись источника в подвале (по имени из `launcher.toml`).
pub fn label_of(name: &str) -> &'static str {
    match name {
        "calc" => "счёт",
        "run" => "команда",
        "windows" => "окна",
        "files" => "файлы",
        "symbols" => "знаки",
        "clipboard" => "буфер",
        "power" => "система",
        _ => "",
    }
}

/// Что показать: (префикс, подпись) по источникам `(имя, префикс)` — в их
/// порядке; без префикса или подписи источник в подвале не нужен.
pub fn entries<'a>(
    sources: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Vec<(String, String)> {
    let mut found: Vec<(usize, String, String)> = sources
        .into_iter()
        .filter_map(|(name, prefix)| {
            let prefix = prefix.filter(|p| !p.is_empty())?;
            let label = label_of(name);
            let rank = ORDER.iter().position(|n| *n == name)?;
            (!label.is_empty()).then(|| (rank, prefix.to_string(), label.to_string()))
        })
        .collect();
    // Всегда в одном порядке, как в макете, что бы ни было с источниками.
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|(_, p, l)| (p, l)).collect()
}

pub struct Footer {
    id: String,
    entries: Vec<(String, String)>,
    laid: Option<Vec<(Layout<Rgba>, Layout<Rgba>)>>,
}

impl Footer {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            entries: Vec::new(),
            laid: None,
        }
    }

    pub fn set_entries(&mut self, entries: Vec<(String, String)>) {
        if self.entries != entries {
            self.entries = entries;
            self.laid = None;
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &[(Layout<Rgba>, Layout<Rgba>)] {
        if self.laid.is_none() {
            let c = cx.theme.colors.clone();
            let laid = (self.entries.iter())
                .map(|(prefix, label)| {
                    (
                        cx.styled(prefix, TextStyle::TAG.scale(0.85), c.text_muted),
                        cx.styled(label, TextStyle::LABEL, c.text_faint),
                    )
                })
                .collect();
            self.laid = Some(laid);
        }
        self.laid.as_deref().unwrap_or_default()
    }
}

impl Widget for Footer {
    fn kind(&self) -> &'static str {
        "footer"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.laid = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, HEIGHT)
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let mid = rect.center().y;
        let mut x = rect.x0 + SIDE;
        let laid = self.ensure(cx);
        painter.clipped(rect, |p| {
            for (prefix, label) in laid {
                p.text(prefix, x, mid - f64::from(prefix.height()) / 2.0);
                x += f64::from(prefix.width()) + GAP;
                p.text(label, x, mid - f64::from(label.height()) / 2.0);
                x += f64::from(label.width()) + BETWEEN;
            }
        });
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: std::time::Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Label);
        let text: Vec<String> = (self.entries.iter())
            .map(|(p, l)| format!("{p} {l}"))
            .collect();
        node.set_value(text.join(", "));
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_prefixed_sources() {
        let sources = [
            ("symbols", Some(":")),
            ("calc", Some("=")),
            ("apps", None),
            ("run", Some(">")),
            ("windows", Some("")),
        ];
        let got = entries(sources);
        assert_eq!(
            got,
            vec![
                ("=".to_string(), "счёт".to_string()),
                (">".to_string(), "команда".to_string()),
                (":".to_string(), "знаки".to_string()),
            ]
        );
    }

    #[test]
    fn no_sources_no_footer() {
        assert!(entries([]).is_empty());
    }
}
