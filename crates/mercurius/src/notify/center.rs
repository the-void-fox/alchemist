//! Центр уведомлений: плашка справа под панелью с историей. Один виджет на
//! всю прозрачную поверхность — так он видит и щелчок мимо плашки (закрыть).
//! Шапка («УВЕДОМЛЕНИЯ · N», «ОЧИСТИТЬ»), переключатель «не беспокоить»,
//! дальше записи по программам, новые сверху, карточками как всплывающие.
//! Колесо листает; что нажали — лежит в `take_event`, а виджет отвечает
//! `Response::Clicked`.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Scroll, Wheel, Widget, bounds},
};
use parley::Layout;
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{Point, Rect};

use super::{
    card::{self, Laid, Note},
    history::{Entry, Fate, Group},
};

/// Что нажали.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Запись: действие по умолчанию и убрать.
    Open(u32),
    /// Действие записи по номеру.
    Action(u32, usize),
    Clear,
    ToggleDnd,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Clear,
    Toggle,
    Card(u32),
    Action(u32, usize),
}

/// Отступ по бокам плашки.
const PAD: f64 = 22.0;
const HEAD: f64 = 54.0;
const DND: f64 = 70.0;
/// Воздух над первой записью и под последней.
const LIST_PAD: f64 = 16.0;
const GROUP_HEAD: f64 = 30.0;
const CARD_GAP: f64 = 8.0;
const GROUP_GAP: f64 = 14.0;
/// Колесо: точек за шаг.
const WHEEL: f64 = 56.0;
const EMPTY: f64 = 200.0;
const SWITCH: (f64, f64) = (36.0, 20.0);

fn label() -> TextStyle {
    TextStyle {
        spacing: 0.22,
        ..TextStyle::LABEL
    }
}

enum Item {
    Head {
        y: f64,
        text: Box<Layout<Rgba>>,
    },
    Card {
        y: f64,
        note: Box<Note>,
        laid: Box<Laid>,
        missed: bool,
    },
}

struct Built {
    width: f64,
    items: Vec<Item>,
    /// Высота всех записей с воздухом.
    height: f64,
}

pub struct Center {
    id: String,
    /// Ширина плашки и отступы от краёв поверхности (сверху и снизу, с
    /// боков).
    width: f64,
    margin: [f64; 2],
    groups: Vec<Group>,
    total: usize,
    dnd: bool,
    caption: String,
    today: String,
    /// Кому из программ ещё можно ответить (имена на шине).
    alive: Vec<String>,
    built: Option<Built>,
    scroll: Tween,
    max_scroll: f64,
    page: f64,
    hover: Option<Hit>,
    shown: Tween,
    pressed: Option<Option<Hit>>,
    press_outside: bool,
    hits: Vec<(Rect, Hit)>,
    plate: Rect,
    event: Option<Event>,
    switch: Tween,
}

impl Center {
    pub fn new(id: &str, width: u32, margin: [i32; 2]) -> Self {
        Self {
            id: id.into(),
            width: f64::from(width),
            margin: [f64::from(margin[0]), f64::from(margin[1])],
            groups: Vec::new(),
            total: 0,
            dnd: false,
            caption: String::new(),
            today: String::new(),
            alive: Vec::new(),
            built: None,
            scroll: Tween::new(0.0),
            max_scroll: 0.0,
            page: 0.0,
            hover: None,
            shown: Tween::new(0.0),
            pressed: None,
            press_outside: false,
            hits: Vec::new(),
            plate: Rect::ZERO,
            event: None,
            switch: Tween::new(0.0),
        }
    }

    /// Новые данные. Что поменялось — перевёрстывается.
    pub fn set_model(
        &mut self,
        groups: Vec<Group>,
        dnd: bool,
        caption: String,
        today: String,
        alive: Vec<String>,
    ) {
        let total = groups.iter().map(|g| g.entries.len()).sum();
        if groups != self.groups || today != self.today || alive != self.alive {
            self.groups = groups;
            self.today = today;
            self.alive = alive;
            self.built = None;
        }
        self.total = total;
        self.dnd = dnd;
        self.caption = caption;
    }

    pub fn take_event(&mut self) -> Option<Event> {
        self.event.take()
    }

    /// Запись под точкой (правый щелчок: убрать).
    pub fn entry_at(&self, p: Point) -> Option<u32> {
        self.hit_at(p).and_then(|h| match h {
            Hit::Card(id) | Hit::Action(id, _) => Some(id),
            _ => None,
        })
    }

    /// Высота окна записей: на сколько листать «страницей».
    pub fn page(&self) -> f64 {
        self.page
    }

    /// Листать на `dy` точек (вниз — плюс), с анимацией `center.scroll`.
    pub fn scroll_by(&mut self, dy: f64, motion: &Motion, now: Duration) {
        let to = (self.scroll.target() + dy).clamp(0.0, self.max_scroll);
        if to != self.scroll.target() {
            self.scroll.go(to, motion, now);
        }
    }

    pub fn scroll_to_end(&mut self, end: bool, motion: &Motion, now: Duration) {
        let to = if end { self.max_scroll } else { 0.0 };
        self.scroll_by(to - self.scroll.target(), motion, now);
    }

    fn hit_at(&self, p: Point) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(p))
            .map(|(_, h)| *h)
    }

    fn card_width(&self, plate_w: f64) -> f64 {
        plate_w - 2.0 * PAD
    }

    fn note_of(&self, e: &Entry) -> Note {
        let live = e.sender.as_ref().is_some_and(|s| self.alive.contains(s));
        let time = if e.date == self.today || e.date.is_empty() {
            e.time.clone()
        } else {
            format!("{} {}", e.date, e.time)
        };
        Note {
            id: e.id,
            app: if e.app.is_empty() {
                "—".into()
            } else {
                e.app.clone()
            },
            icon: e.icon.clone(),
            summary: e.summary.clone(),
            body: e.body.clone(),
            actions: if live { e.actions.clone() } else { Vec::new() },
            default_action: live && e.default_action,
            critical: e.critical,
            timeout: None,
            time,
            transient: false,
            sender: None,
        }
    }

    fn build(&mut self, cx: &mut Cx, plate_w: f64) {
        let width = self.card_width(plate_w);
        if self.built.as_ref().is_some_and(|b| b.width == width) {
            return;
        }
        let c = &cx.theme.colors;
        let mut items = Vec::new();
        let mut y = LIST_PAD;
        for (n, g) in self.groups.iter().enumerate() {
            if n > 0 {
                y += GROUP_GAP;
            }
            let title = format!("{} · {}", g.app, g.entries.len());
            let text = cx
                .fonts
                .styled(&title, &cx.theme.font, label(), c.text_faint, None);
            items.push(Item::Head {
                y,
                text: Box::new(text),
            });
            y += GROUP_HEAD;
            for (i, e) in g.entries.iter().enumerate() {
                if i > 0 {
                    y += CARD_GAP;
                }
                let note = self.note_of(e);
                let laid = card::lay(cx.fonts, cx.theme, &note, width);
                let h = laid.height;
                items.push(Item::Card {
                    y,
                    note: Box::new(note),
                    laid: Box::new(laid),
                    missed: e.fate == Fate::Missed,
                });
                y += h;
            }
        }
        self.built = Some(Built {
            width,
            items,
            height: y + LIST_PAD,
        });
    }

    fn paint_plate(&mut self, cx: &mut Cx, painter: &mut Painter, plate: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let font = cx.theme.font.clone();
        painter.fill(plate, radius, c.card);
        let frame = Rect::new(
            plate.x0 + 0.5,
            plate.y0 + 0.5,
            plate.x1 - 0.5,
            plate.y1 - 0.5,
        );
        painter.stroke(frame, radius, 1.0, c.line);
        let x0 = plate.x0 + PAD;
        let x1 = plate.x1 - PAD;
        // Шапка.
        let title = cx.fonts.styled(
            &format!("уведомления · {}", self.total),
            &font,
            label(),
            c.text_faint,
            None,
        );
        let ty = plate.y0 + (HEAD - f64::from(title.height())) / 2.0;
        painter.text(&title, x0, ty);
        if self.total > 0 {
            let hovered = self.hover == Some(Hit::Clear);
            let ink = if hovered { c.text_strong } else { c.text_muted };
            let clear = cx.fonts.styled("очистить", &font, label(), ink, None);
            let (w, h) = (f64::from(clear.width()), f64::from(clear.height()));
            let cy = plate.y0 + (HEAD - h) / 2.0;
            painter.text(&clear, x1 - w, cy);
            self.hits.push((
                Rect::new(x1 - w - 10.0, plate.y0, x1 + 6.0, plate.y0 + HEAD),
                Hit::Clear,
            ));
        }
        let rule = |painter: &mut Painter, y: f64| {
            painter.fill(
                Rect::new(plate.x0 + 1.0, y, plate.x1 - 1.0, y + 1.0),
                0.0,
                c.line,
            );
        };
        rule(painter, plate.y0 + HEAD);
        // «Не беспокоить».
        let top = plate.y0 + HEAD + 1.0;
        let name = cx.fonts.styled(
            "Не беспокоить",
            &font,
            TextStyle::BODY.scale(1.077),
            c.text,
            None,
        );
        let sub = cx.fonts.styled(
            &self.caption,
            &font,
            TextStyle::BODY.scale(0.92),
            c.text_muted,
            None,
        );
        let (nh, sh) = (f64::from(name.height()), f64::from(sub.height()));
        let block = if self.caption.is_empty() {
            nh
        } else {
            nh + 3.0 + sh
        };
        let by = top + (DND - block) / 2.0;
        painter.text(&name, x0, by);
        if !self.caption.is_empty() {
            painter.text(&sub, x0, by + nh + 3.0);
        }
        let (sw, sh) = SWITCH;
        let track = Rect::new(x1 - sw, top + (DND - sh) / 2.0, x1, top + (DND + sh) / 2.0);
        let t = self.switch.value(cx.now).clamp(0.0, 1.0);
        painter.fill(track, sh / 2.0, c.surface_hover.mix(c.accent, t));
        let edge = Rect::new(
            track.x0 + 0.5,
            track.y0 + 0.5,
            track.x1 - 0.5,
            track.y1 - 0.5,
        );
        painter.stroke(edge, sh / 2.0 - 0.5, 1.0, c.line_strong.fade(1.0 - t));
        let r = sh / 2.0 - 3.0;
        let kx = track.x0 + 3.0 + r + (sw - 6.0 - 2.0 * r) * t;
        let knob = Rect::new(kx - r, track.y0 + 3.0, kx + r, track.y1 - 3.0);
        painter.fill(knob, r, c.text.mix(c.accent_text, t));
        self.hits
            .push((Rect::new(plate.x0, top, plate.x1, top + DND), Hit::Toggle));
        rule(painter, top + DND);
        // Записи.
        let list = Rect::new(
            plate.x0 + 1.0,
            top + DND + 1.0,
            plate.x1 - 1.0,
            plate.y1 - 1.0,
        );
        self.page = list.height();
        if self.total == 0 {
            let sign =
                cx.fonts
                    .styled("🜄", &font, TextStyle::SYMBOL.scale(2.6), c.text_faint, None);
            let word = cx.fonts.styled(
                "всё спокойно",
                &font,
                TextStyle::BODY.scale(1.077),
                c.text_muted,
                None,
            );
            let (sh2, wh) = (f64::from(sign.height()), f64::from(word.height()));
            let total = sh2 + 12.0 + wh;
            let cy = list.y0 + (list.height() - total) / 2.0;
            let cx0 = (list.x0 + list.x1) / 2.0;
            painter.text(&sign, cx0 - f64::from(sign.width()) / 2.0, cy);
            painter.text(&word, cx0 - f64::from(word.width()) / 2.0, cy + sh2 + 12.0);
            self.max_scroll = 0.0;
            return;
        }
        self.build(cx, plate.width());
        let Some(built) = self.built.as_ref() else {
            return;
        };
        self.max_scroll = (built.height - list.height()).max(0.0);
        if self.scroll.target() > self.max_scroll {
            self.scroll = Tween::new(self.max_scroll);
        }
        let offset = self.scroll.value(cx.now).clamp(0.0, self.max_scroll);
        let card_w = self.card_width(plate.width());
        let hl = self.shown.value(cx.now);
        let hover = self.hover;
        let mut hits = Vec::new();
        painter.clipped(list, |painter| {
            for item in &built.items {
                match item {
                    Item::Head { y, text } => {
                        let top = list.y0 + y - offset;
                        if top + GROUP_HEAD < list.y0 || top > list.y1 {
                            continue;
                        }
                        let h = f64::from(text.height());
                        painter.text(text, x0, top + (GROUP_HEAD - h) / 2.0 + 2.0);
                    }
                    Item::Card {
                        y,
                        note,
                        laid,
                        missed,
                    } => {
                        let top = list.y0 + y - offset;
                        let rect = Rect::new(x0, top, x0 + card_w, top + laid.height);
                        if rect.y1 < list.y0 || rect.y0 > list.y1 {
                            continue;
                        }
                        let over =
                            matches!(hover, Some(Hit::Card(i) | Hit::Action(i, _)) if i == note.id);
                        if over {
                            painter.fill(rect, radius, c.surface.fade(hl));
                        }
                        let edge = if note.critical { c.signal } else { c.line };
                        let frame =
                            Rect::new(rect.x0 + 0.5, rect.y0 + 0.5, rect.x1 - 0.5, rect.y1 - 0.5);
                        painter.stroke(frame, radius, 1.0, edge);
                        let on_action = match hover {
                            Some(Hit::Action(i, n)) if i == note.id => Some(n),
                            _ => None,
                        };
                        let actions = card::paint_note(cx, painter, rect, laid, note, on_action);
                        if *missed {
                            // Точка у края карточки: пропущено.
                            let d = 6.0;
                            let dy = rect.y0 + card::TOP + laid.head() / 2.0;
                            let dot = Rect::new(
                                rect.x0 + 8.0 - d / 2.0,
                                dy - d / 2.0,
                                rect.x0 + 8.0 + d / 2.0,
                                dy + d / 2.0,
                            );
                            painter.fill(dot, d / 2.0, c.text_strong);
                        }
                        if let Some(visible) = clip(rect, list) {
                            hits.push((visible, Hit::Card(note.id)));
                        }
                        for (i, r) in actions.into_iter().enumerate() {
                            if let Some(visible) = clip(r, list) {
                                hits.push((visible, Hit::Action(note.id, i)));
                            }
                        }
                    }
                }
            }
        });
        self.hits.extend(hits);
    }
}

fn clip(r: Rect, to: Rect) -> Option<Rect> {
    let r = r.intersect(to);
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

impl Widget for Center {
    fn kind(&self) -> &'static str {
        "center"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.built = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (self.width, 200.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.hits.clear();
        let [my, mx] = self.margin;
        let plate_w = self.width.min((rect.width() - 2.0 * mx).max(240.0));
        let max_h = (rect.height() - 2.0 * my).max(HEAD + DND + EMPTY);
        let fixed = HEAD + 1.0 + DND + 1.0 + 1.0;
        // Высота по записям, но не больше экрана.
        let content = if self.total == 0 {
            EMPTY
        } else {
            self.build(cx, plate_w);
            self.built.as_ref().map_or(EMPTY, |b| b.height)
        };
        let plate_h = (fixed + content).min(max_h);
        let plate = Rect::new(
            rect.x1 - mx - plate_w,
            rect.y0 + my,
            rect.x1 - mx,
            rect.y0 + my + plate_h,
        );
        self.plate = plate;
        // Переключатель едет к нужному.
        let want = if self.dnd { 1.0 } else { 0.0 };
        if self.switch.target() != want {
            let motion = cx.motion("toggle", "move", "center-dnd");
            self.switch.go(want, &motion, cx.now);
        }
        self.paint_plate(cx, painter, plate);
    }
    fn input(&mut self, cx: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        let click = |this: &mut Self, e: Event| {
            this.event = Some(e);
            Some(Response::Clicked)
        };
        match input {
            Input::Enter(p) | Input::Move(p) => {
                let hit = self.hit_at(p);
                if hit != self.hover {
                    self.hover = hit;
                    let motion = cx.motion("center", "hover", &self.id);
                    self.shown = Tween::new(0.0);
                    self.shown.go(1.0, &motion, cx.now);
                }
            }
            Input::Leave => {
                self.hover = None;
                self.pressed = None;
            }
            Input::Press(p) => {
                self.press_outside = !self.plate.contains(p);
                self.pressed = Some(self.hit_at(p));
            }
            Input::Release(p) => {
                let pressed = self.pressed.take()?;
                if self.press_outside && !self.plate.contains(p) {
                    return click(self, Event::Close);
                }
                let hit = self.hit_at(p)?;
                if pressed != Some(hit) {
                    return None;
                }
                return match hit {
                    Hit::Clear => click(self, Event::Clear),
                    Hit::Toggle => click(self, Event::ToggleDnd),
                    Hit::Card(id) => click(self, Event::Open(id)),
                    Hit::Action(id, i) => click(self, Event::Action(id, i)),
                };
            }
            Input::Scroll(Scroll { steps, .. }) => {
                let motion = cx.motion("center", "scroll", &self.id);
                self.scroll_by(steps * WHEEL, &motion, cx.now);
            }
        }
        None
    }
    fn plate(&self, _: Rect) -> Option<Rect> {
        Some(self.plate)
    }
    fn supports(&self, _: Rect) -> Vec<Rect> {
        let p = self.plate;
        let rule = |y: f64| Rect::new(p.x0, p.y0 + y, p.x1, p.y0 + y + 1.0);
        vec![p, rule(HEAD), rule(HEAD + 1.0 + DND)]
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.scroll.moving(now) || self.shown.moving(now) || self.switch.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Group);
        node.set_label(format!("Уведомления: {}", self.total));
        node.set_bounds(bounds(rect));
        node
    }
    fn wheel(&self) -> Wheel {
        Wheel::Own
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mercurius::{layout::Group as Column, paint::Painter, text::Fonts, theme::Theme, ui::Ui};

    fn entry(id: u32, app: &str, fate: Fate) -> Entry {
        Entry {
            id,
            app: app.into(),
            summary: format!("Тема {id}"),
            body: "Выдуманный текст для проверки переноса строк в карточке центра.".into(),
            time: "03:41".into(),
            date: "21.12".into(),
            fate,
            ..Entry::default()
        }
    }

    #[test]
    fn rows_are_laid_out_by_group() {
        let mut center = Center::new("center", 460, [12, 12]);
        center.set_model(
            vec![
                Group {
                    app: "почта".into(),
                    entries: vec![
                        entry(2, "почта", Fate::Missed),
                        entry(1, "почта", Fate::Handled),
                    ],
                },
                Group {
                    app: "часы".into(),
                    entries: vec![entry(3, "часы", Fate::Handled)],
                },
            ],
            false,
            String::new(),
            "21.12".into(),
            Vec::new(),
        );
        assert_eq!(center.total, 3);
        // Без экрана раскладку не проверить целиком, но Note собирается:
        // сегодняшнее — без даты, чужой день — с датой; без живой программы
        // — без действий.
        let mut e = entry(5, "a", Fate::Missed);
        e.actions = vec![("reply".into(), "Ответить".into())];
        e.sender = Some(":1.5".into());
        assert_eq!(center.note_of(&e).time, "03:41");
        assert!(center.note_of(&e).actions.is_empty());
        center.alive = vec![":1.5".into()];
        assert_eq!(center.note_of(&e).actions.len(), 1);
        e.date = "20.12".into();
        assert_eq!(center.note_of(&e).time, "20.12 03:41");
        let mut fonts = Fonts::new();
        let theme = Theme::default();
        let note = center.note_of(&e);
        assert!(card::height(&mut fonts, &theme, &note, 400.0) > 40.0);
    }

    /// Центр на экране 1000×800 с тремя записями: что даёт щелчок.
    fn shown() -> Ui {
        let mut ui = Ui::new(Theme::default(), "центр")
            .root(Column::column().padding(0.0).gap(0.0))
            .transparent();
        let mut center = Center::new("center", 460, [12, 12]);
        let mut e = entry(1, "почта", Fate::Missed);
        e.actions = vec![("reply".into(), "Ответить".into())];
        e.default_action = true;
        e.sender = Some(":1.9".into());
        center.set_model(
            vec![Group {
                app: "почта".into(),
                entries: vec![e, entry(2, "почта", Fate::Handled)],
            }],
            true,
            "до 08:00".into(),
            "21.12".into(),
            vec![":1.9".into()],
        );
        ui.push(center);
        ui.resize(1000.0, 800.0);
        let mut painter = Painter::new();
        painter.begin(1000, 800, 1.0);
        ui.paint(&mut painter, Duration::ZERO);
        ui
    }

    fn click(ui: &mut Ui, p: Point, t: u64) -> Option<Event> {
        let at = Duration::from_millis(t);
        ui.pointer(Input::Move(p), at);
        ui.pointer(Input::Press(p), at);
        let out = ui.pointer(Input::Release(p), at);
        assert!(out.is_empty() || out == [("center".to_string(), Response::Clicked)]);
        ui.get_mut::<Center>("center")?.take_event()
    }

    #[test]
    fn clicks_become_events() {
        let mut ui = shown();
        let c = ui.get_mut::<Center>("center").unwrap();
        let plate = c.plate;
        assert!(plate.x1 <= 1000.0 - 12.0 && plate.y0 == 12.0 && plate.width() == 460.0);
        let hits = c.hits.clone();
        let find = |want: Hit| {
            hits.iter()
                .find(|(_, h)| *h == want)
                .map(|(r, _)| r.center())
        };
        // «Очистить» и переключатель.
        let clear = find(Hit::Clear).unwrap();
        assert_eq!(click(&mut ui, clear, 10), Some(Event::Clear));
        let toggle = find(Hit::Toggle).unwrap();
        assert_eq!(click(&mut ui, toggle, 20), Some(Event::ToggleDnd));
        // Кнопка действия — своё событие, не «открыть».
        let action = find(Hit::Action(1, 0)).unwrap();
        assert_eq!(click(&mut ui, action, 30), Some(Event::Action(1, 0)));
        let card = hits
            .iter()
            .find(|(_, h)| *h == Hit::Card(2))
            .map(|(r, _)| r.center())
            .unwrap();
        assert_eq!(click(&mut ui, card, 40), Some(Event::Open(2)));
        assert_eq!(
            ui.get_mut::<Center>("center").unwrap().entry_at(card),
            Some(2)
        );
        // Мимо плашки — закрыть; а по плашке мимо записей — ничего.
        assert_eq!(
            click(&mut ui, Point::new(300.0, 400.0), 50),
            Some(Event::Close)
        );
        assert_eq!(
            click(&mut ui, Point::new(plate.x0 + 5.0, plate.y0 + 5.0), 60),
            None
        );
    }

    #[test]
    fn wheel_scrolls_only_when_there_is_more() {
        let mut ui = shown();
        ui.pointer(Input::Move(Point::new(800.0, 300.0)), Duration::ZERO);
        ui.pointer(Input::Scroll(Scroll::wheel(3.0)), Duration::from_millis(5));
        // Три записи на 800 точек помещаются целиком: листать нечего.
        assert_eq!(ui.get_mut::<Center>("center").unwrap().scroll.target(), 0.0);
    }

    #[test]
    fn scroll_stays_inside() {
        let mut center = Center::new("center", 460, [12, 12]);
        center.max_scroll = 300.0;
        let motion = Motion::default();
        center.scroll_by(1000.0, &motion, Duration::ZERO);
        assert_eq!(center.scroll.target(), 300.0);
        center.scroll_by(-1000.0, &motion, Duration::ZERO);
        assert_eq!(center.scroll.target(), 0.0);
    }
}
