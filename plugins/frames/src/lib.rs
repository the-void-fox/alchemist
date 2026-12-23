//! Рамка окна: черта по его краю, в верхнюю черту справа врезано имя окна
//! (заголовок; нет его — app-id). Окно в фокусе — с чертой заметнее. Слева
//! может стоять ярлык с app-id, по умолчанию он выключен. Окно во весь экран
//! — без рамки.
//!
//! Цвета и шрифт — из темы Mercurius (`theme.toml`, стадия, Соль) и меняются
//! вместе с ней на ходу; любой цвет можно задать своим в `[frames]`.
//!
//! Подпись закрывает верх окна, а там бывают кнопки: курсор подошёл —
//! подпись уступает место (`dodge`): отъезжает по черте, поднимается над
//! окном или гаснет. Время — слой `frames.dodge` темы.
//!
//! Подписи рисуются один раз и лежат картинками: пока имя, ширина, фокус и
//! тема прежние, на кадр уходит только поиск в таблице.

use std::{collections::HashMap, sync::Arc, time::Duration};

use alchemist_api::{
    Color, Core, Decorated, Extension, Insets, Knob, Ornament, Picture, Plugin, Point, Rect,
    Settings, WindowId, WorkspaceId,
};
use mercurius::{
    paint::Painter,
    text::{Fonts, TextStyle},
    theme::{Rgba, Theme, ThemeSource},
};
use serde::{Deserialize, Serialize};
use transmutatio::Tween;

pub static PLUGIN: Plugin = Plugin::new("frames", "Рамка окна с его именем, врезанным в черту")
    .with_extension(new)
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::toggle("title", "Имя окна", "Справа в верхней черте"),
    Knob::toggle("tag", "Ярлык программы", "Слева в верхней черте"),
    Knob::choice(
        "dodge",
        "Подпись и курсор",
        "Подошёл — подпись не мешает нажать",
        &[
            ("отъезжает", "side"),
            ("вверх", "up"),
            ("гаснет", "hide"),
            ("стоит", "off"),
        ],
    ),
    Knob::number(
        "dodge-distance",
        "Уступать за",
        "До курсора",
        (0.0, 64.0, 2.0),
        "px",
    ),
    Knob::number(
        "width",
        "Толщина черты",
        "0 — без рамки",
        (0.0, 8.0, 1.0),
        "px",
    )
    .group("размеры"),
    Knob::number(
        "gap",
        "Просвет",
        "Между окном и чертой",
        (0.0, 24.0, 1.0),
        "px",
    )
    .group("размеры"),
    Knob::number(
        "offset",
        "До подписи",
        "От угла рамки",
        (0.0, 96.0, 2.0),
        "px",
    )
    .group("размеры"),
    Knob::number(
        "max-label",
        "Подпись не шире",
        "Доля ширины окна",
        (0.05, 1.0, 0.05),
        "",
    )
    .group("размеры"),
    Knob::color("color", "Черта", "Пусто — из темы").group("цвета"),
    Knob::color("active-color", "Черта в фокусе", "Пусто — из темы").group("цвета"),
    Knob::color("text", "Подпись", "Пусто — из темы").group("цвета"),
    Knob::color("active-text", "Подпись в фокусе", "Пусто — из темы").group("цвета"),
    Knob::color("background", "Подложка подписи", "Пусто — из темы").group("цвета"),
];

/// Поле вокруг подписи: черта до неё не доходит.
const PAD: i32 = 8;
/// Короче подпись не нужна: не прочесть.
const MIN_LABEL: i32 = 24;

/// Что делает подпись, когда к ней подошёл курсор.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Dodge {
    /// Отъезжает по черте от своего угла; некуда — гаснет.
    Side,
    /// Поднимается над окном.
    Up,
    /// Гаснет.
    Hide,
    /// Стоит на месте.
    Off,
}

/// Таблица `[frames]`. Цвета без своего значения — из темы.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Толщина черты.
    width: i32,
    /// Просвет между окном и чертой.
    gap: i32,
    /// Имя окна справа.
    title: bool,
    /// Ярлык с app-id слева.
    tag: bool,
    /// От угла рамки до подписи.
    offset: i32,
    /// Сколько ширины окна может занять подпись, доля.
    max_label: f64,
    dodge: Dodge,
    /// За сколько до курсора уступать.
    dodge_distance: i32,
    color: Option<Color>,
    active_color: Option<Color>,
    text: Option<Color>,
    active_text: Option<Color>,
    /// Подложка подписи.
    background: Option<Color>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 1,
            gap: 0,
            title: true,
            tag: false,
            offset: 16,
            max_label: 0.45,
            dodge: Dodge::Side,
            dodge_distance: 12,
            color: None,
            active_color: None,
            text: None,
            active_text: None,
            background: None,
        }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if config.width < 0 || config.gap < 0 || config.offset < 0 || config.dodge_distance < 0 {
        return Err("width, gap, offset и dodge-distance — 0 или больше".into());
    }
    if !(0.0..=1.0).contains(&config.max_label) {
        return Err(format!("max-label = {}: нужно от 0 до 1", config.max_label));
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    let source = ThemeSource::new(None);
    let theme = source.load().unwrap_or_default();
    Ok(Box::new(Frames::new(parse(settings)?, Some(source), theme)))
}

/// Какая из двух подписей окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Title,
    Tag,
}

/// Готовая подпись и то, от чего она зависит.
struct Label {
    text: String,
    focused: bool,
    scale: f64,
    limit: i32,
    /// Влезла целиком: от ширины окна не зависит, пока та не меньше её.
    whole: bool,
    /// Ширина и высота в логических пикселях и сама картинка. `None` —
    /// места нет.
    drawn: Option<(i32, i32, Arc<Picture>)>,
}

impl Label {
    fn fits(&self, text: &str, focused: bool, scale: f64, limit: i32) -> bool {
        let width = self.drawn.as_ref().map_or(i32::MAX, |d| d.0);
        self.text == text
            && self.focused == focused
            && self.scale == scale
            && (self.limit == limit || (self.whole && width <= limit))
    }
}

struct Frames {
    config: Config,
    source: Option<ThemeSource>,
    theme: Theme,
    /// Шрифты системы читаются с первой подписью.
    fonts: Option<Fonts>,
    painter: Painter,
    labels: HashMap<(WindowId, Side), Label>,
    /// Насколько подпись уступила курсору: 0 — на месте, 1 — совсем.
    dodged: HashMap<(WindowId, Side), Tween>,
    /// В кадре `frame` какая-то подпись ехала.
    moving: bool,
    frame: Duration,
}

impl Frames {
    fn new(config: Config, source: Option<ThemeSource>, theme: Theme) -> Self {
        Self {
            config,
            source,
            theme,
            fonts: None,
            painter: Painter::new(),
            labels: HashMap::new(),
            dodged: HashMap::new(),
            moving: false,
            frame: Duration::ZERO,
        }
    }

    /// Высота подписи: строка мелкого моноширинного.
    fn label_height(&self) -> i32 {
        (self.theme.font.size * TextStyle::TAG.scale * 1.4).ceil() as i32
    }

    fn labels_on(&self) -> bool {
        self.config.title || self.config.tag
    }

    /// Насколько подпись с местом `home` уступила курсору в этом кадре.
    fn dodge(&mut self, key: (WindowId, Side), home: Rect, window: &Decorated) -> f64 {
        if self.config.dodge == Dodge::Off {
            return 0.0;
        }
        // Меряем от места, а не от того, где подпись сейчас: иначе она
        // дрожала бы, уезжая из-под курсора и возвращаясь под него.
        let near = self.config.dodge_distance;
        let zone = Rect::new(
            home.x - near,
            home.y - near,
            home.w + 2 * near,
            home.h + 2 * near,
        );
        let close = window.pointer.is_some_and(|p: Point| zone.contains(p));
        if !close && !self.dodged.contains_key(&key) {
            return 0.0;
        }
        let motion = self.theme.motion("frames", "dodge", "frames");
        let tween = self.dodged.entry(key).or_insert_with(|| Tween::new(0.0));
        tween.go(f64::from(u8::from(close)), &motion, window.now);
        let at = tween.value(window.now);
        if tween.moving(window.now) {
            self.moving = true;
        } else if !close {
            self.dodged.remove(&key);
        }
        at
    }

    /// Подпись `text` не шире `limit`: из готовых или новая.
    fn label(
        &mut self,
        key: (WindowId, Side),
        text: &str,
        window: &Decorated,
        limit: i32,
    ) -> Option<(i32, i32, Arc<Picture>)> {
        let (focused, scale) = (window.focused, window.scale);
        let ready = (self.labels.get(&key)).is_some_and(|l| l.fits(text, focused, scale, limit));
        if !ready {
            let (whole, drawn) = self.draw(key.1, text, focused, scale, limit);
            let label = Label {
                text: text.to_owned(),
                focused,
                scale,
                limit,
                whole,
                drawn,
            };
            self.labels.insert(key, label);
        }
        self.labels.get(&key)?.drawn.clone()
    }

    fn draw(
        &mut self,
        side: Side,
        text: &str,
        focused: bool,
        scale: f64,
        limit: i32,
    ) -> (bool, Option<(i32, i32, Arc<Picture>)>) {
        let colors = &self.theme.colors;
        let own = if focused {
            self.config.active_text
        } else {
            self.config.text
        };
        let ink = own.map_or(
            if focused {
                colors.text_muted
            } else {
                colors.text_faint
            },
            rgba,
        );
        let back = self.config.background.map_or(colors.card, rgba);
        let style = match side {
            Side::Title => TextStyle::TAG,
            Side::Tag => TextStyle::LABEL,
        };
        let room = (limit - 2 * PAD) as f32;
        if limit < MIN_LABEL {
            return (false, None);
        }
        let font = &self.theme.font;
        let fonts = self.fonts.get_or_insert_with(Fonts::new);
        let mut layout = fonts.styled(text, font, style, ink, None);
        let whole = layout.width() <= room;
        if !whole {
            // Самое длинное начало, которое влезает вместе с «…».
            let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let (mut low, mut high) = (0, ends.len());
            while low < high {
                let middle = (low + high).div_ceil(2);
                let end = ends.get(middle).copied().unwrap_or(text.len());
                let cut = shorten(&text[..end]);
                if fonts.styled(&cut, font, style, ink, None).width() <= room {
                    low = middle;
                } else {
                    high = middle - 1;
                }
            }
            if low == 0 {
                return (false, None);
            }
            let end = ends.get(low).copied().unwrap_or(text.len());
            layout = fonts.styled(&shorten(&text[..end]), font, style, ink, None);
        }
        let width = layout.width().ceil() as i32 + 2 * PAD;
        let height = self.label_height();
        let pixels = |len: i32| (f64::from(len) * scale).round().clamp(1.0, 16384.0) as u16;
        let (w, h) = (pixels(width), pixels(height));
        self.painter.begin(w, h, scale);
        let all = self.painter.visible();
        self.painter.fill(all, 0.0, back);
        let y = (f64::from(height) - f64::from(layout.height())) / 2.0;
        self.painter.text(&layout, f64::from(PAD), y);
        let mut buffer = vec![0; usize::from(w) * usize::from(h) * 4];
        self.painter.finish(&mut buffer);
        let picture = Picture::new(w, h, buffer).map(|p| (width, height, Arc::new(p)));
        (whole, picture)
    }
}

/// Начало имени и многоточие; переводы строк в имени — пробелами.
fn shorten(text: &str) -> String {
    format!("{}…", text.trim_end())
}

fn rgba(color: Color) -> Rgba {
    Rgba(color.0.map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8))
}

fn color(rgba: Rgba) -> Color {
    Color(rgba.0.map(|c| f32::from(c) / 255.0))
}

impl Extension for Frames {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = parse(settings)?;
        self.labels.clear();
        self.dodged.clear();
        self.moving = false;
        Ok(())
    }

    fn action(&mut self, _name: &str, _args: &str, _core: &mut dyn Core) {}

    fn started(&mut self, core: &mut dyn Core) {
        for path in self.source.iter().flat_map(ThemeSource::paths) {
            core.watch_file(&path);
        }
    }

    fn file_changed(&mut self, _core: &mut dyn Core) {
        // Тема с ошибкой — остаётся прежняя.
        if let Some(Ok(theme)) = self.source.as_ref().map(ThemeSource::load) {
            self.theme = theme;
            self.labels.clear();
        }
    }

    fn window_left(&mut self, id: WindowId, _from: WorkspaceId, gone: bool, _core: &mut dyn Core) {
        if gone {
            self.labels.retain(|(window, _), _| *window != id);
            self.dodged.retain(|(window, _), _| *window != id);
        }
    }

    fn insets(&self) -> Insets {
        let edge = self.config.width + self.config.gap;
        // Подпись стоит посередине черты и выступает над ней.
        let above = if self.labels_on() {
            ((self.label_height() - self.config.width + 1) / 2).max(0)
        } else {
            0
        };
        Insets {
            top: edge + above,
            right: edge,
            bottom: edge,
            left: edge,
        }
    }

    fn decorate(&mut self, window: &Decorated) -> Vec<Ornament> {
        // Окон в кадре много, время у них одно.
        if self.frame != window.now {
            self.frame = window.now;
            self.moving = false;
        }
        let (t, edge) = (self.config.width, self.config.width + self.config.gap);
        let (w, h) = (window.size.w + 2 * edge, window.size.h + 2 * edge);
        let frame = Rect::new(-edge, -edge, w, h);
        let colors = &self.theme.colors;
        let line = if window.focused {
            (self.config.active_color).unwrap_or(color(colors.line_strong))
        } else {
            self.config.color.unwrap_or(color(colors.line))
        };

        let offset = self.config.offset;
        let limit = (f64::from(w) * self.config.max_label) as i32;
        let limit = limit.min(w - 2 * offset);
        let app = window.info.app_id.clone().filter(|a| !a.trim().is_empty());
        let title = window
            .info
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty());
        // Заголовок — одной строкой, что бы в нём ни было.
        let title = title.or(app.as_deref()).map(|t| {
            t.split(char::is_control)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        });
        let id = window.info.id;
        let tag = app.filter(|_| self.config.tag);
        let tag = tag.and_then(|text| self.label((id, Side::Tag), &text, window, limit));
        // Место справа — то, что осталось от ярлыка слева.
        let taken = tag.as_ref().map_or(0, |(width, ..)| width + PAD);
        let limit = limit.min(w - 2 * offset - taken);
        let title = title.filter(|_| self.config.title);
        let title = title.and_then(|text| self.label((id, Side::Title), &text, window, limit));

        // Где подпись стоит и что от неё осталось: место, разрыв в черте
        // (начало и ширина), насколько видна.
        let right = frame.x + frame.w;
        let mut out = Vec::new();
        let mut gaps = Vec::new();
        let mut images = Vec::new();
        let both = [(Side::Tag, tag), (Side::Title, title)];
        // Свободно на черте: сторона одной подписи до места другой.
        let widths: i32 = both.iter().flat_map(|(_, l)| l).map(|l| l.0).sum();
        let room = w - 2 * offset - widths;
        for (side, label) in both {
            let Some((width, height, picture)) = label else {
                continue;
            };
            let x = match side {
                Side::Tag => frame.x + offset,
                Side::Title => right - offset - width,
            };
            let home = Rect::new(x, frame.y - (height - t + 1) / 2, width, height);
            let at = self.dodge((id, side), home, window);
            // Отъехать — чтобы место с запасом освободилось целиком.
            let away = width + self.config.dodge_distance;
            let how = match self.config.dodge {
                Dodge::Side if away > room => Dodge::Hide,
                how => how,
            };
            let part = |len: i32| (f64::from(len) * at).round() as i32;
            let (mut rect, mut gap, mut opacity) = (home, width, 1.0);
            match how {
                Dodge::Side => {
                    rect.x += if side == Side::Tag {
                        part(away)
                    } else {
                        -part(away)
                    }
                }
                // Над чертой, до края подписи: окно под ней открыто.
                Dodge::Up => {
                    rect.y -= part(home.y + height - frame.y);
                    gap -= part(width);
                }
                Dodge::Hide => {
                    opacity = (1.0 - at).clamp(0.0, 1.0) as f32;
                    gap -= part(width);
                }
                Dodge::Off => {}
            }
            let gap = gap.clamp(0, width);
            gaps.push((rect.x + (width - gap) / 2, gap));
            if opacity > 0.0 {
                images.push(Ornament::Image {
                    rect,
                    picture,
                    opacity,
                });
            }
        }
        let mut solid = |rect: Rect| {
            if rect.w > 0 && rect.h > 0 {
                out.push(Ornament::Solid { rect, color: line });
            }
        };
        // Верхняя черта — с разрывами под подписи: цвет темы прозрачный, и
        // под подложкой черта просвечивала бы. Подписи могут разъезжаться
        // навстречу: разрывы — слева направо.
        gaps.sort_unstable();
        let mut x = frame.x;
        for (start, width) in gaps {
            solid(Rect::new(x, frame.y, start - x, t));
            x = x.max(start + width);
        }
        solid(Rect::new(x, frame.y, right - x, t));
        solid(Rect::new(frame.x, frame.y + frame.h - t, frame.w, t));
        // Бока — между чертами, чтобы углы не темнели дважды.
        solid(Rect::new(frame.x, frame.y + t, t, frame.h - 2 * t));
        solid(Rect::new(right - t, frame.y + t, t, frame.h - 2 * t));
        out.extend(images);
        out
    }

    fn decorations_move(&self) -> bool {
        self.moving
    }
}

#[cfg(test)]
mod tests {
    use alchemist_api::{Size, WindowInfo};

    use super::*;

    fn frames(config: &str) -> Frames {
        let settings = Settings::new(toml::from_str(config).unwrap());
        Frames::new(parse(&settings).unwrap(), None, Theme::default())
    }

    fn window(title: &str, w: i32) -> Decorated {
        let mut info = WindowInfo::new(WindowId(1));
        info.app_id = Some("app".into());
        info.title = Some(title.into());
        Decorated {
            info,
            size: Size::new(w, 300),
            focused: true,
            floating: false,
            scale: 1.0,
            pointer: None,
            now: Duration::ZERO,
        }
    }

    fn images(ornaments: &[Ornament]) -> Vec<(Rect, Arc<Picture>)> {
        ornaments
            .iter()
            .filter_map(|o| match o {
                Ornament::Image { rect, picture, .. } => Some((*rect, picture.clone())),
                Ornament::Solid { .. } => None,
            })
            .collect()
    }

    #[test]
    fn plain_frame_goes_around_the_window() {
        let mut f = frames("title = false\nwidth = 2\ngap = 3");
        let out = f.decorate(&window("x", 400));
        let rects: Vec<Rect> = out.iter().map(Ornament::rect).collect();
        assert_eq!(
            rects,
            [
                Rect::new(-5, -5, 410, 2),
                Rect::new(-5, 303, 410, 2),
                Rect::new(-5, -3, 2, 306),
                Rect::new(403, -3, 2, 306),
            ]
        );
        let i = f.insets();
        assert_eq!((i.top, i.right, i.bottom, i.left), (5, 5, 5, 5));
    }

    #[test]
    fn everything_stays_inside_the_insets() {
        let mut f = frames("tag = true");
        let outer = f.insets().grow(Rect::new(0, 0, 400, 300));
        for o in f.decorate(&window("Имя окна", 400)) {
            let r = o.rect();
            assert!(r.y >= outer.y && r.x >= outer.x, "{r:?} за {outer:?}");
            assert!(r.x + r.w <= outer.x + outer.w && r.y + r.h <= outer.y + outer.h);
        }
    }

    #[test]
    fn active_window_has_the_stronger_line() {
        let mut f = frames("color = \"#000000ff\"\nactive-color = \"#ffffffff\"\ntitle = false");
        let mut w = window("x", 400);
        let line = |out: Vec<Ornament>| match out[0] {
            Ornament::Solid { color, .. } => color,
            _ => panic!("черта первой"),
        };
        assert_eq!(line(f.decorate(&w)), Color::rgba(0xffffffff));
        w.focused = false;
        assert_eq!(line(f.decorate(&w)), Color::rgba(0x000000ff));
    }

    #[test]
    fn label_is_reused_until_something_changes() {
        let mut f = frames("");
        let first = images(&f.decorate(&window("Имя", 600)));
        assert_eq!(first.len(), 1, "справа имя, слева ничего");
        let same = images(&f.decorate(&window("Имя", 640)));
        assert!(Arc::ptr_eq(&first[0].1, &same[0].1), "влезло — та же");
        let other = images(&f.decorate(&window("Другое", 640)));
        assert!(!Arc::ptr_eq(&first[0].1, &other[0].1));
        // Масштаб монитора — картинка крупнее, место то же.
        let mut big = window("Другое", 640);
        big.scale = 2.0;
        let big = images(&f.decorate(&big));
        assert_eq!(big[0].0, other[0].0);
        assert_eq!(big[0].1.width(), other[0].1.width() * 2);
    }

    #[test]
    fn long_title_is_cut_and_a_tiny_window_has_none() {
        let mut f = frames("max-label = 0.5");
        let long = "Очень длинное имя окна, ".repeat(20);
        let out = images(&f.decorate(&window(&long, 400)));
        assert!(out[0].0.w <= 201, "{:?}", out[0].0);
        assert!(images(&f.decorate(&window(&long, 40))).is_empty());
    }

    /// Курсор у подписи `dodge = how`, прошло достаточно: где она и видна ли.
    fn dodged(how: &str, w: i32) -> (Rect, Option<Rect>) {
        let mut f = frames(&format!("dodge = \"{how}\""));
        let mut win = window("Имя окна", w);
        let home = images(&f.decorate(&win))[0].0;
        win.pointer = Some(Point::new(home.x - 5, home.y + 20));
        f.decorate(&win);
        win.now = Duration::from_secs(5);
        let there = images(&f.decorate(&win)).first().map(|i| i.0);
        assert!(!f.decorations_move_after(&win), "доехала — кадры не нужны");
        // Курсор ушёл — вернулась.
        win.pointer = None;
        f.decorate(&win);
        win.now = Duration::from_secs(9);
        assert_eq!(images(&f.decorate(&win))[0].0, home);
        assert!(f.dodged.is_empty());
        (home, there)
    }

    impl Frames {
        fn decorations_move_after(&mut self, window: &Decorated) -> bool {
            self.decorate(window);
            self.moving
        }
    }

    #[test]
    fn label_gives_way_to_the_pointer() {
        let (home, there) = dodged("side", 600);
        let there = there.unwrap();
        assert_eq!(there.y, home.y);
        assert!(there.x + there.w <= home.x - 12, "место свободно");
        let (home, there) = dodged("up", 600);
        let there = there.unwrap();
        assert_eq!((there.x, there.y + there.h), (home.x, -1), "вся над чертой");
        assert_eq!(dodged("hide", 600).1, None);
        let (home, there) = dodged("off", 600);
        assert_eq!(there, Some(home));
        // Отъехать некуда — гаснет.
        assert_eq!(dodged("side", 160).1, None);
    }

    #[test]
    fn label_moves_only_while_it_has_to() {
        let mut f = frames("");
        let mut w = window("Имя", 600);
        w.pointer = Some(Point::new(100, 200));
        f.decorate(&w);
        assert!(!f.decorations_move(), "курсор далеко");
        w.pointer = Some(Point::new(570, 5));
        f.decorate(&w);
        assert!(f.decorations_move());
    }

    #[test]
    fn window_without_title_shows_app_id() {
        let mut f = frames("");
        let named = images(&f.decorate(&window("app", 600)));
        let mut w = window("  ", 600);
        let blank = images(&f.decorate(&w));
        assert_eq!(named[0].0, blank[0].0);
        w.info.app_id = None;
        assert!(images(&f.decorate(&w)).is_empty());
    }

    #[test]
    fn bad_settings_are_errors() {
        for bad in ["width = -1", "max-label = 2.0", "titel = true"] {
            let settings = Settings::new(toml::from_str(bad).unwrap());
            assert!(parse(&settings).is_err(), "{bad}");
        }
    }
}
