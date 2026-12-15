//! Иконки SVG: свои файлы или по имени из темы значков freedesktop
//! (Adwaita, Papirus и другие; тема — `[icons]` в `theme.toml`).
//!
//! SVG разбирает usvg, а рисует vello_cpu — путями, как есть, без перевода в
//! пиксели: иконка чёткая при любом масштабе монитора. Значки `-symbolic`
//! перекрашиваются в цвет текста, так что подходят к любой теме. Градиенты
//! цветных значков пока рисуются цветом первой точки.
//!
//! Значки программ (`Icon=` в .desktop) бывают и картинками PNG — их ищет
//! `Icons::app`. Монохромная тема рисует их без цвета (`AppIcon::paint`).

use std::{
    collections::HashMap,
    io::BufReader,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use vello_cpu::Pixmap;

use anyhow::{Context, Result};
use usvg::tiny_skia_path::PathSegment;
use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Stroke};

use crate::{paint::Painter, theme::Rgba};

/// Разобранный SVG: пути с заливкой и обводкой.
#[derive(Debug)]
pub struct Svg {
    size: (f64, f64),
    shapes: Vec<Shape>,
    /// Одноцветный значок: рисуется цветом текста.
    pub symbolic: bool,
}

#[derive(Debug)]
struct Shape {
    path: BezPath,
    fill: Option<(Rgba, bool)>,
    stroke: Option<(Stroke, Rgba)>,
}

impl Svg {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &Default::default())
            .context("SVG не разобрать")?;
        let size = tree.size();
        let mut shapes = Vec::new();
        collect(tree.root(), 1.0, &mut shapes);
        Ok(Self {
            size: (f64::from(size.width()), f64::from(size.height())),
            shapes,
            symbolic: false,
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        let data = std::fs::read(path).with_context(|| format!("значок {}", path.display()))?;
        let mut svg = Self::parse(&data).with_context(|| format!("значок {}", path.display()))?;
        svg.symbolic = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with("-symbolic"));
        Ok(svg)
    }

    /// Нарисовать, вписав в `rect` с теми же пропорциями. `tint` — цвет
    /// вместо своих (прозрачность частей остаётся).
    pub fn paint(&self, painter: &mut Painter, rect: Rect, tint: Option<Rgba>) {
        let color = |c: Rgba| tint.map_or(c, |t| t.fade(f64::from(c.0[3]) / 255.0));
        self.paint_with(painter, rect, color);
    }

    /// Нарисовать, пропустив каждый цвет через `color`: без цвета, бледнее.
    pub fn paint_with(&self, painter: &mut Painter, rect: Rect, color: impl Fn(Rgba) -> Rgba) {
        let (w, h) = self.size;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let s = (rect.width() / w).min(rect.height() / h);
        let at = Affine::translate((
            rect.x0 + (rect.width() - w * s) / 2.0,
            rect.y0 + (rect.height() - h * s) / 2.0,
        )) * Affine::scale(s);
        for shape in &self.shapes {
            let path = at * shape.path.clone();
            if let Some((fill, even_odd)) = shape.fill {
                painter.fill_path_rule(&path, color(fill), even_odd);
            }
            if let Some((stroke, c)) = &shape.stroke {
                let mut stroke = stroke.clone();
                stroke.width *= s;
                painter.stroke_path(&path, stroke, color(*c));
            }
        }
    }
}

fn collect(group: &usvg::Group, opacity: f32, out: &mut Vec<Shape>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect(g, opacity * g.opacity().get(), out),
            usvg::Node::Path(p) if p.is_visible() => {
                let ts = p.abs_transform();
                let affine = Affine::new([ts.sx, ts.ky, ts.kx, ts.sy, ts.tx, ts.ty].map(f64::from));
                let mut path = BezPath::new();
                let pt =
                    |p: usvg::tiny_skia_path::Point| Point::new(f64::from(p.x), f64::from(p.y));
                for segment in p.data().segments() {
                    match segment {
                        PathSegment::MoveTo(a) => path.move_to(pt(a)),
                        PathSegment::LineTo(a) => path.line_to(pt(a)),
                        PathSegment::QuadTo(a, b) => path.quad_to(pt(a), pt(b)),
                        PathSegment::CubicTo(a, b, c) => path.curve_to(pt(a), pt(b), pt(c)),
                        PathSegment::Close => path.close_path(),
                    }
                }
                let path = affine * path;
                let fill = p.fill().and_then(|f| {
                    let c = paint_color(f.paint())?.fade(f64::from(f.opacity().get() * opacity));
                    Some((c, f.rule() == usvg::FillRule::EvenOdd))
                });
                let stroke = p.stroke().and_then(|s| {
                    let c = paint_color(s.paint())?.fade(f64::from(s.opacity().get() * opacity));
                    // Толщина — с масштабом самого пути.
                    let scale = (ts.sx * ts.sy - ts.kx * ts.ky).abs().sqrt();
                    let stroke = Stroke::new(f64::from(s.width().get() * scale))
                        .with_caps(match s.linecap() {
                            usvg::LineCap::Butt => Cap::Butt,
                            usvg::LineCap::Round => Cap::Round,
                            usvg::LineCap::Square => Cap::Square,
                        })
                        .with_join(match s.linejoin() {
                            usvg::LineJoin::Round => Join::Round,
                            usvg::LineJoin::Bevel => Join::Bevel,
                            _ => Join::Miter,
                        });
                    Some((stroke, c))
                });
                out.push(Shape { path, fill, stroke });
            }
            _ => {}
        }
    }
}

fn paint_color(paint: &usvg::Paint) -> Option<Rgba> {
    let (c, alpha) = match paint {
        usvg::Paint::Color(c) => (*c, 1.0),
        usvg::Paint::LinearGradient(g) => {
            let stop = g.stops().first()?;
            (stop.color(), stop.opacity().get())
        }
        usvg::Paint::RadialGradient(g) => {
            let stop = g.stops().first()?;
            (stop.color(), stop.opacity().get())
        }
        usvg::Paint::Pattern(_) => return None,
    };
    Some(Rgba([
        c.red,
        c.green,
        c.blue,
        (alpha * 255.0).round() as u8,
    ]))
}

/// Яркость цвета — серым той же яркости (и той же прозрачности).
pub fn gray(c: Rgba) -> Rgba {
    let [r, g, b, a] = c.0;
    let y = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)).round() as u8;
    Rgba([y, y, y, a])
}

/// Значок программы: SVG или картинка.
#[derive(Clone, Debug)]
pub enum AppIcon {
    Svg(Rc<Svg>),
    /// Картинка — и она же серым.
    Image {
        color: Arc<Pixmap>,
        gray: Arc<Pixmap>,
    },
}

impl AppIcon {
    /// Нарисовать в `rect` (картинку — вписав); `colored` — с цветом,
    /// иначе серым; `alpha` — насколько видно.
    pub fn paint(&self, painter: &mut Painter, rect: Rect, colored: bool, alpha: f64) {
        match self {
            AppIcon::Svg(svg) => svg.paint_with(painter, rect, |c| {
                let c = if colored { c } else { gray(c) };
                c.fade(alpha)
            }),
            AppIcon::Image { color, gray } => {
                let pixmap = if colored { color } else { gray };
                let (w, h) = (f64::from(pixmap.width()), f64::from(pixmap.height()));
                let s = (rect.width() / w).min(rect.height() / h);
                let (dw, dh) = (w * s, h * s);
                let at = Rect::new(
                    rect.x0 + (rect.width() - dw) / 2.0,
                    rect.y0 + (rect.height() - dh) / 2.0,
                    rect.x0 + (rect.width() + dw) / 2.0,
                    rect.y0 + (rect.height() + dh) / 2.0,
                );
                painter.image(pixmap, at, alpha as f32);
            }
        }
    }

    fn png(path: &Path) -> Result<Self> {
        let file =
            std::fs::File::open(path).with_context(|| format!("значок {}", path.display()))?;
        let color = Pixmap::from_png(BufReader::new(file))
            .with_context(|| format!("значок {}", path.display()))?;
        let mut gray = color.clone();
        // Пиксели уже умножены на прозрачность: яркость из них — тоже.
        for px in gray.data_as_u8_slice_mut().chunks_exact_mut(4) {
            let y =
                (0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]))
                    .round() as u8;
            px[..3].fill(y);
        }
        Ok(AppIcon::Image {
            color: Arc::new(color),
            gray: Arc::new(gray),
        })
    }
}

/// Значки по имени, из темы и тех, от кого она наследует (в конце всегда
/// hicolor). Ищутся по спецификации freedesktop: каталоги из
/// `index.theme`, в `$XDG_DATA_HOME/icons` и `$XDG_DATA_DIRS/*/icons`.
pub struct Icons {
    theme: String,
    /// Темы по порядку поиска; их каталоги с SVG.
    chain: Option<Vec<Vec<PathBuf>>>,
    cache: HashMap<String, Option<Rc<Svg>>>,
    apps: HashMap<String, Option<AppIcon>>,
}

impl Icons {
    pub fn new(theme: &str) -> Self {
        Self {
            theme: theme.into(),
            chain: None,
            cache: HashMap::new(),
            apps: HashMap::new(),
        }
    }

    /// Значок программы (`Icon=` из .desktop): путь к файлу или имя в теме —
    /// SVG, а нет его — самый подходящий PNG (около 64 точек), потом
    /// `/usr/share/pixmaps`.
    pub fn app(&mut self, name: &str) -> Option<AppIcon> {
        if let Some(found) = self.apps.get(name) {
            return found.clone();
        }
        let found = self.find_app(name);
        if found.is_none() {
            tracing::debug!(name, "значка программы нет");
        }
        self.apps.insert(name.into(), found.clone());
        found
    }

    fn find_app(&mut self, name: &str) -> Option<AppIcon> {
        let load = |path: &Path| -> Option<AppIcon> {
            let loaded = match path.extension().and_then(|e| e.to_str()) {
                Some("svg") => Svg::load(path).map(|svg| AppIcon::Svg(Rc::new(svg))),
                Some("png") => AppIcon::png(path),
                _ => return None,
            };
            loaded.inspect_err(|e| tracing::debug!("{e:#}")).ok()
        };
        if name.starts_with('/') {
            return load(Path::new(name));
        }
        if let Some(svg) = self.get(name) {
            return Some(AppIcon::Svg(svg));
        }
        let file = format!("{name}.png");
        let theme = self.theme.clone();
        let mut best: Option<(u32, PathBuf)> = None;
        for dir in self
            .chain
            .get_or_insert_with(|| theme_chain(&theme))
            .iter()
            .flatten()
        {
            let path = dir.join(&file);
            if !path.is_file() {
                continue;
            }
            // «48x48/apps» → 48; без размера — как 48.
            let size = dir
                .iter()
                .filter_map(|c| c.to_str()?.split('x').next()?.parse::<u32>().ok())
                .next()
                .unwrap_or(48);
            let fit = |s: u32| if s >= 64 { s - 64 } else { (64 - s) * 2 };
            if best.as_ref().is_none_or(|(b, _)| fit(size) < fit(*b)) {
                best = Some((size, path));
            }
        }
        if let Some((_, path)) = best {
            return load(&path);
        }
        base_dirs()
            .iter()
            .filter_map(|icons| icons.parent())
            .flat_map(|share| ["svg", "png"].map(|ext| share.join(format!("pixmaps/{name}.{ext}"))))
            .find(|p| p.is_file())
            .and_then(|p| load(&p))
    }

    /// Значок по имени: «audio-volume-high-symbolic». Нет — `None` (и
    /// второй раз диск уже не трогаем).
    pub fn get(&mut self, name: &str) -> Option<Rc<Svg>> {
        if let Some(found) = self.cache.get(name) {
            return found.clone();
        }
        let found = self.find(name).and_then(|path| match Svg::load(&path) {
            Ok(svg) => Some(Rc::new(svg)),
            Err(e) => {
                tracing::warn!("{e:#}");
                None
            }
        });
        if found.is_none() {
            tracing::debug!(name, theme = self.theme, "значка нет");
        }
        self.cache.insert(name.into(), found.clone());
        found
    }

    fn find(&mut self, name: &str) -> Option<PathBuf> {
        let file = format!("{name}.svg");
        let theme = self.theme.clone();
        // У программ значки в hicolor, среди картинок — SVG тоже бывает.
        self.chain
            .get_or_insert_with(|| theme_chain(&theme))
            .iter()
            .flatten()
            .map(|dir| dir.join(&file))
            .find(|p| p.is_file())
    }
}

/// Где искать темы значков.
fn base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let data =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs.into_iter().map(|d| d.join("icons")).collect()
}

/// Тема и её предки — каждая со своими каталогами, где лежат SVG.
fn theme_chain(theme: &str) -> Vec<Vec<PathBuf>> {
    let bases = base_dirs();
    let mut order = vec![theme.to_string()];
    let mut chain = Vec::new();
    let mut i = 0;
    while i < order.len() && i < 16 {
        let name = order[i].clone();
        let mut dirs = Vec::new();
        for base in &bases {
            let root = base.join(&name);
            let Ok(index) = std::fs::read_to_string(root.join("index.theme")) else {
                continue;
            };
            let info = parse_index(&index);
            // Сначала масштабируемые: они чище всего на любом размере.
            let mut subdirs = info.directories;
            subdirs.sort_by_key(|d| !(d.starts_with("scalable") || d.starts_with("symbolic")));
            dirs.extend(subdirs.iter().map(|d| root.join(d)));
            for parent in info.inherits {
                if !order.contains(&parent) {
                    order.push(parent);
                }
            }
        }
        chain.push(dirs);
        i += 1;
        if i == order.len() && !order.iter().any(|t| t == "hicolor") {
            order.push("hicolor".into());
        }
    }
    chain
}

struct Index {
    directories: Vec<String>,
    inherits: Vec<String>,
}

/// Нужное из `index.theme`: каталоги и предки.
fn parse_index(text: &str) -> Index {
    let mut index = Index {
        directories: Vec::new(),
        inherits: Vec::new(),
    };
    let mut in_theme = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_theme = line == "[Icon Theme]";
            continue;
        }
        if !in_theme {
            continue;
        }
        let list = |v: &str| -> Vec<String> {
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        };
        if let Some(v) = line.strip_prefix("Directories=") {
            index.directories.extend(list(v));
        } else if let Some(v) = line.strip_prefix("ScaledDirectories=") {
            index.directories.extend(list(v));
        } else if let Some(v) = line.strip_prefix("Inherits=") {
            index.inherits = list(v);
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
        <rect x="1" y="1" width="14" height="14" fill="#2ec27e" fill-opacity="0.5"/>
        <path d="M4 8 L7 11 L12 5" stroke="#000" stroke-width="2" fill="none"
              stroke-linecap="round"/>
    </svg>"##;

    #[test]
    fn parses_fills_and_strokes() {
        let svg = Svg::parse(CHECK.as_bytes()).unwrap();
        assert_eq!(svg.size, (16.0, 16.0));
        assert_eq!(svg.shapes.len(), 2);
        assert_eq!(
            svg.shapes[0].fill,
            Some((Rgba([0x2e, 0xc2, 0x7e, 128]), false))
        );
        let (stroke, _) = svg.shapes[1].stroke.as_ref().unwrap();
        assert_eq!((stroke.width, stroke.start_cap), (2.0, Cap::Round));
    }

    #[test]
    fn paints_tinted() {
        let svg = Svg::parse(CHECK.as_bytes()).unwrap();
        let mut painter = Painter::new();
        painter.begin(32, 32, 2.0);
        svg.paint(
            &mut painter,
            Rect::new(0.0, 0.0, 16.0, 16.0),
            Some(Rgba([255, 0, 0, 255])),
        );
        let mut buffer = vec![0; 32 * 32 * 4];
        painter.finish(&mut buffer);
        // Середина: полупрозрачная заливка, но красная, а не зелёная.
        let px = &buffer[(16 * 32 + 2) * 4..][..4];
        assert!(px[0] > 0 && px[1] == 0, "{px:?}");
    }

    #[test]
    fn index_theme_lists_dirs_and_parents() {
        let index = parse_index(
            "[Icon Theme]\nName=X\nInherits=Adwaita, hicolor\nDirectories=16x16/actions,scalable/actions\n\n[16x16/actions]\nSize=16\n",
        );
        assert_eq!(index.inherits, ["Adwaita", "hicolor"]);
        assert_eq!(index.directories, ["16x16/actions", "scalable/actions"]);
    }
}
