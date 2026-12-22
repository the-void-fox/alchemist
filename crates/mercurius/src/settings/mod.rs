//! `mercurius settings` — приложение настроек: окно, где выбор пишется в
//! Соль (`sal/mercurius.nix`), а в рукописный конфиг — никогда. Слева
//! разделы и поиск, справа — строки раздела. Кнопки «Сохранить» нет: выбор
//! применяется сразу, тема меняется на ходу у всех программ.
//!
//! Раздел — список описаний строк ([`rows`]); чистая логика (что лежит в
//! Соли, закреплено ли в Nix, поиск) — в [`model`].

mod model;
mod rows;
mod widgets;

use std::{path::PathBuf, time::Duration};

use anyhow::{Result, bail};
use mercurius::{
    layout::{Align, Group},
    shell::{Program, Shell, Spec, SurfaceId, WindowSpec, run},
    text::{Fonts, TextStyle},
    theme::{Stage, Theme, ThemeSource},
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Button, Choice, Label, Slider, TextInput},
};

use model::{LATER, Salt, Section, choices, family_value, filter, first_family, number, pinned};
use rows::{Control, FontKind, Row, config_note, find, theme_family, theme_number};
use widgets::{CONTROL_W, GlyphButton, Locked, NavItem, Pick, StageCard};

/// Размеры крупных надписей — во сколько раз больше текста темы (на макете
/// при тексте 14: заголовок раздела около 72, «Настройки» около 40).
const SECTION_TITLE: f32 = 5.0;
const APP_TITLE: f32 = 2.9;

/// Таймер: Соль поменялась, пора перестроить окно.
const SYNC: u64 = 1;
/// Подождать, пока тема подхватит новый файл Соли: иначе окно на миг
/// покажет старые значения.
const SYNC_DELAY: Duration = Duration::from_millis(60);

const TEXT_FONTS: [&str; 8] = [
    "Geist",
    "Inter",
    "IBM Plex Sans",
    "Noto Sans",
    "Cantarell",
    "Roboto",
    "Source Sans 3",
    "DejaVu Sans",
];
const MONO_FONTS: [&str; 8] = [
    "Martian Mono",
    "JetBrains Mono",
    "JuliaMono",
    "Fira Code",
    "IBM Plex Mono",
    "Iosevka",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
];
const DISPLAY_FONTS: [&str; 6] = [
    "Cormorant",
    "EB Garamond",
    "Playfair Display",
    "Noto Serif",
    "Source Serif 4",
    "DejaVu Serif",
];

fn candidates(kind: FontKind) -> &'static [&'static str] {
    match kind {
        FontKind::Text => &TEXT_FONTS,
        FontKind::Mono => &MONO_FONTS,
        FontKind::Display => &DISPLAY_FONTS,
    }
}

/// `mercurius settings`.
pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("настройки: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path.clone());
    let theme = source.load()?;
    run(Settings::new(theme_path), theme, Some(source))
}

struct Settings {
    values: Option<sal::Values>,
    theme_path: Option<PathBuf>,
    section: Section,
    query: String,
    /// Окно «Закрепить в Nix»: вывод `freeze` или причина, почему его нет.
    freeze: Option<Result<String, String>>,
    /// У какой строки раскрыт список шрифтов.
    open_font: Option<&'static str>,
    /// Какие из шрифтов-кандидатов есть в системе.
    installed: Option<Vec<&'static str>>,
    status: String,
    sync_pending: bool,
    window: Option<SurfaceId>,
}

/// Что окно знает на момент сборки.
struct Snapshot {
    salt: Salt,
    /// Тема без Соли: «как в конфиге».
    config: Theme,
}

impl Settings {
    fn new(theme_path: Option<PathBuf>) -> Self {
        Self {
            values: sal::Values::open("mercurius")
                .inspect_err(|e| tracing::warn!("Соль: {e}"))
                .ok(),
            theme_path,
            section: Section::Look,
            query: String::new(),
            freeze: None,
            open_font: None,
            installed: None,
            status: String::new(),
            sync_pending: false,
            window: None,
        }
    }

    fn config_theme(&self) -> Theme {
        ThemeSource::new(self.theme_path.clone())
            .without_sal()
            .load()
            .unwrap_or_default()
    }

    fn snapshot(&self) -> Snapshot {
        let salt = (self.values.as_ref())
            .and_then(|values| values.unlocked().ok())
            .map(|all| Salt::new(&all))
            .unwrap_or_default();
        Snapshot {
            salt,
            config: self.config_theme(),
        }
    }

    fn locked(&self, row: &Row) -> Option<String> {
        let values = self.values.as_ref()?;
        pinned(row, |key| values.locked(key).ok().flatten())
    }

    /// Шрифты, что можно выбрать: тот, что в конфиге, и кандидаты,
    /// установленные в системе.
    fn font_options(&mut self, kind: FontKind) -> Vec<String> {
        let config = self.config_theme();
        let installed = self.installed.get_or_insert_with(|| {
            let mut fonts = Fonts::new();
            [&TEXT_FONTS[..], &MONO_FONTS[..], &DISPLAY_FONTS[..]]
                .concat()
                .into_iter()
                .filter(|name| fonts.has_family(name))
                .collect()
        });
        let mut out = vec![first_family(theme_family(&config, kind)).to_owned()];
        for name in candidates(kind) {
            if installed.contains(name) && !out.iter().any(|o| o == name) {
                out.push((*name).to_owned());
            }
        }
        out
    }

    /// Имена виджетов, которые переживают пересборку: поле поиска (текст и
    /// фокус), ползунки и выборы (захват мыши, движение подсветки).
    fn kept_ids() -> Vec<&'static str> {
        let mut ids = vec!["search"];
        for row in rows::all_rows() {
            if matches!(row.control, Control::Slider { .. } | Control::Segments(_)) {
                ids.push(row.id);
            }
        }
        ids
    }

    // Сборка окна

    fn populate(&mut self, ui: &mut Ui) {
        let snap = self.snapshot();
        let theme = ui.theme.clone();
        let open = self.open_font.and_then(|id| match &find(id)?.control {
            Control::Font(kind) => Some((id, *kind)),
            _ => None,
        });
        // Список шрифтов считается до сборки: он меняет кэш.
        let list = open.map(|(id, kind)| (id, self.font_options(kind)));
        let this = &*self;
        ui.group(
            Group::column().card().width(340.0).padding(24.0).gap(10.0),
            |ui| this.sidebar(ui, &snap),
        );
        ui.group(
            Group::column().grow().shrinkable().padding(40.0).gap(28.0),
            |ui| {
                this.content(ui, &snap, &theme, list.as_ref());
            },
        );
    }

    fn sidebar(&self, ui: &mut Ui, snap: &Snapshot) {
        ui.row(|ui| {
            ui.push(
                Label::new("sign", "⊖")
                    .style(TextStyle::SYMBOL.scale(APP_TITLE))
                    .strong(),
            )
            .push(
                Label::new("app-title", "Настройки")
                    .style(TextStyle::DISPLAY.scale(APP_TITLE))
                    .strong(),
            );
        });
        ui.push(
            Label::new("app-sub", "соль · выбор из интерфейса")
                .style(TextStyle::LABEL)
                .faint(),
        );
        // Поиск без рамки: одна черта снизу и «/» справа.
        ui.group(Group::column().gap(4.0), |ui| {
            ui.row(|ui| {
                ui.push_kept(TextInput::new("search", "Найти настройку").plain().grow());
                ui.push(Label::new("search-key", "/").style(TextStyle::MONO).faint());
            });
            ui.separator();
        });
        ui.push(
            Label::new("nav-shell", "оболочка")
                .style(TextStyle::LABEL)
                .faint(),
        );
        ui.group(Group::column().gap(2.0), |ui| {
            for section in Section::ALL {
                let selected = self.query.trim().is_empty() && section == self.section;
                ui.push(NavItem::new(
                    &format!("nav:{}", section.id()),
                    section.glyph(),
                    section.title(),
                    snap.salt.count(section),
                    selected,
                    true,
                ));
            }
        });
        ui.push(
            Label::new("nav-later", "система · позже")
                .style(TextStyle::LABEL)
                .faint(),
        );
        ui.group(Group::column().gap(2.0), |ui| {
            for (i, (glyph, title)) in LATER.into_iter().enumerate() {
                ui.push(NavItem::new(
                    &format!("later:{i}"),
                    glyph,
                    title,
                    0,
                    false,
                    false,
                ));
            }
        });
        ui.spacer();
        ui.push(
            Label::new(
                "salt-count",
                &format!("◆ {} в Соли", choices(snap.salt.total())),
            )
            .style(TextStyle::LABEL),
        );
        ui.group(Group::column().gap(2.0), |ui| {
            let lines = [
                "Выбор лежит в sal/mercurius.nix.",
                "Чтобы он стал частью системы,",
                "закрепите его в configuration.nix.",
            ];
            for (i, line) in lines.into_iter().enumerate() {
                ui.push(Label::new(&format!("salt-help:{i}"), line).muted());
            }
        });
        ui.row(|ui| {
            ui.push(Button::new("freeze", "Закрепить в Nix")).spacer();
        });
    }

    fn content(
        &self,
        ui: &mut Ui,
        snap: &Snapshot,
        theme: &Theme,
        fonts: Option<&(&'static str, Vec<String>)>,
    ) {
        let searching = !self.query.trim().is_empty();
        let found = filter(&self.query);
        let (title, subtitle, reset) = if self.freeze.is_some() {
            (
                "Закрепить в Nix",
                "что перенести в configuration.nix".to_owned(),
                false,
            )
        } else if searching {
            ("Поиск", format!("найдено: {}", found.len()), false)
        } else {
            let section = self.section;
            let reset = !section.roots().is_empty();
            (section.title(), section.subtitle().to_owned(), reset)
        };
        ui.group(Group::row().shrinkable(), |ui| {
            ui.group(Group::column().shrinkable(), |ui| {
                ui.push(
                    Label::new("title", title)
                        .style(TextStyle::DISPLAY.scale(SECTION_TITLE))
                        .strong()
                        .shrink(),
                );
                ui.push(
                    Label::new("subtitle", &subtitle)
                        .style(TextStyle::LABEL)
                        .faint()
                        .shrink(),
                );
            });
            ui.spacer();
            if reset {
                ui.push(Button::new("reset", "↺ Всё как в конфиге").label_style());
            }
        });
        if let Some(freeze) = &self.freeze {
            self.freeze_view(ui, freeze);
        } else if searching {
            if found.is_empty() {
                ui.push(Label::new("none", "Ничего не найдено").faint());
            }
            self.rows_view(ui, &found, snap, theme, fonts);
        } else {
            let rows = rows::rows(self.section);
            if rows.is_empty() {
                ui.push(Label::new("wip", "Раздел в работе").faint());
            }
            let rows: Vec<&Row> = rows.iter().collect();
            self.rows_view(ui, &rows, snap, theme, fonts);
        }
        ui.spacer();
        if !self.status.is_empty() {
            ui.push(Label::new("status", &self.status).muted().shrink());
        }
        // Легенда: сжимается и обрезается, а не вылезает за окно.
        let tag = |id: &str, text: &str| {
            Label::new(id, text)
                .style(TextStyle::LABEL)
                .faint()
                .shrink()
        };
        ui.group(Group::row().shrinkable(), |ui| {
            ui.push(tag("legend-salt", "◆ выбрано здесь, лежит в Соли"))
                .push(tag("legend-pin", "⊣ закреплено в Nix, здесь только видно"))
                .push(tag("legend-config", "↺ как в конфиге"));
        });
        ui.push(tag(
            "legend-save",
            "кнопки «Сохранить» нет · всё применяется сразу",
        ));
    }

    fn rows_view(
        &self,
        ui: &mut Ui,
        rows: &[&Row],
        snap: &Snapshot,
        theme: &Theme,
        fonts: Option<&(&'static str, Vec<String>)>,
    ) {
        let mut at = 0;
        while at < rows.len() {
            let group = rows[at].group;
            let end = rows[at..]
                .iter()
                .position(|row| row.group != group)
                .map_or(rows.len(), |n| at + n);
            let chunk = &rows[at..end];
            ui.group(Group::column().gap(4.0), |ui| {
                ui.push(
                    Label::new(&format!("group:{group}"), group)
                        .style(TextStyle::LABEL)
                        .muted(),
                );
                for row in chunk {
                    self.row_view(ui, row, snap, theme, fonts);
                }
            });
            at = end;
        }
    }

    fn row_view(
        &self,
        ui: &mut Ui,
        row: &Row,
        snap: &Snapshot,
        theme: &Theme,
        fonts: Option<&(&'static str, Vec<String>)>,
    ) {
        let salted = snap.salt.has_any(row.keys);
        let lock = self.locked(row);
        let id = row.id;
        if let Control::Stage = row.control {
            return self.stage_view(ui, row, theme, lock.as_deref());
        }
        let mut help = row.help.to_owned();
        if salted && let Some(note) = config_note(row, &snap.config) {
            help = format!("{help} · в конфиге {note}");
        }
        ui.group(Group::row().shrinkable().inset(0.0, 12.0).gap(16.0), |ui| {
            ui.push(
                Label::new(&format!("{id}:mark"), if salted { "◆" } else { "" })
                    .style(TextStyle::SYMBOL.scale(0.6))
                    .reserve("◆"),
            );
            ui.group(Group::column().shrinkable().gap(2.0).grow(), |ui| {
                let mut name = Label::new(&format!("{id}:name"), row.name).shrink();
                name.set_strong(salted);
                ui.push(name);
                ui.push(Label::new(&format!("{id}:help"), &help).muted().shrink());
            });
            ui.group(Group::column().gap(4.0).align(Align::End), |ui| {
                self.control_view(ui, row, snap, theme, lock.as_deref(), fonts);
            });
            ui.push(GlyphButton::new(
                &format!("{id}:forget"),
                "↺",
                "Вернуть как в конфиге",
                salted && lock.is_none(),
            ));
        });
        ui.separator();
    }

    /// Правая часть строки: сам выбор или, если закреплено, его значение
    /// пунктиром и «закреплено в …».
    fn control_view(
        &self,
        ui: &mut Ui,
        row: &Row,
        snap: &Snapshot,
        theme: &Theme,
        lock: Option<&str>,
        fonts: Option<&(&'static str, Vec<String>)>,
    ) {
        let id = row.id;
        match &row.control {
            Control::Stage => {}
            Control::Font(kind) => {
                let family = theme_family(theme, *kind);
                let name = first_family(family);
                if lock.is_some() {
                    ui.push(Locked::new(&format!("{id}:locked"), name, Some(family)));
                } else {
                    ui.push(Pick::new(&format!("{id}:pick"), name, family, true, false));
                    if let Some((open, options)) = fonts
                        && *open == id
                    {
                        for (i, option) in options.iter().enumerate() {
                            let chosen = option == name;
                            ui.push(Pick::new(
                                &format!("{id}:opt:{i}"),
                                option,
                                option,
                                false,
                                chosen,
                            ));
                        }
                    }
                }
            }
            Control::Slider { min, max } => {
                let now = theme_number(theme, row.keys[0]).unwrap_or(*min as f64);
                if lock.is_some() {
                    ui.push(Locked::new(&format!("{id}:locked"), &number(now), None));
                } else {
                    let unit = |v: f64| (v - *min as f64) / (*max - *min) as f64;
                    let salted = snap.salt.has_any(row.keys);
                    let config = theme_number(&snap.config, row.keys[0]);
                    ui.row(|ui| {
                        ui.push_kept(Slider::new(id, row.name, unit(now)).width(CONTROL_W - 70.0));
                        if let Some(slider) = ui.get_mut::<Slider>(id) {
                            slider.set_value(unit(now));
                            slider.set_mark((salted).then_some(config).flatten().map(unit));
                        }
                        ui.push(
                            Label::new(&format!("{id}:value"), &number(now))
                                .style(TextStyle::MONO)
                                .strong()
                                .reserve("00"),
                        );
                    });
                }
            }
            Control::Segments(segments) => {
                let selected = model::segment_of(&row.control, |key| theme_number(theme, key));
                if lock.is_some() {
                    let text = selected.map_or("—", |i| segments[i].label);
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    let labels: Vec<&str> = segments.iter().map(|s| s.label).collect();
                    let at = selected.unwrap_or(0);
                    ui.push_kept(Choice::new(id, row.name, &labels, at).quiet());
                    if let Some(choice) = ui.get_mut::<Choice>(id)
                        && choice.selected() != at
                    {
                        choice.set_selected(at);
                    }
                }
            }
        }
        if let Some(at) = lock {
            ui.push(
                Label::new(&format!("{id}:lock"), &format!("закреплено в {at}"))
                    .style(TextStyle::LABEL)
                    .faint(),
            );
        }
    }

    /// Стадия: заголовок со строкой пояснения и четыре карточки.
    fn stage_view(&self, ui: &mut Ui, row: &Row, theme: &Theme, lock: Option<&str>) {
        ui.push(Label::new("stage:help", row.help).muted().shrink());
        if let Some(at) = lock {
            ui.push(
                Label::new("stage:lock", &format!("⊣ закреплено в {at}"))
                    .style(TextStyle::LABEL)
                    .faint(),
            );
        }
        ui.group(Group::row().shrinkable().gap(12.0).padding(0.0), |ui| {
            for stage in Stage::ALL {
                ui.push(StageCard::new(
                    &format!("stage:{}", stage.name()),
                    stage,
                    stage == theme.stage,
                    lock.is_some(),
                ));
            }
        });
    }

    fn freeze_view(&self, ui: &mut Ui, freeze: &Result<String, String>) {
        match freeze {
            Ok(text) if text.trim().is_empty() => {
                ui.push(Label::new("freeze:empty", "В Соли пока ничего нет.").faint());
            }
            Ok(text) => {
                ui.push(Label::new("freeze:hint", "Вставьте это в configuration.nix:").muted());
                ui.group(Group::column().card().gap(2.0).padding(16.0), |ui| {
                    for (i, line) in text.lines().take(40).enumerate() {
                        let line = if line.is_empty() { " " } else { line };
                        ui.push(Label::new(&format!("freeze:{i}"), line).style(TextStyle::MONO));
                    }
                    if text.lines().count() > 40 {
                        ui.push(Label::new("freeze:more", "…").muted());
                    }
                });
            }
            Err(e) => {
                ui.push(Label::new("freeze:error", &format!("Не получилось: {e}")).muted());
            }
        }
        ui.row(|ui| {
            if matches!(freeze, Ok(text) if !text.trim().is_empty()) {
                ui.push(Button::new("freeze:copy", "Скопировать"));
            }
            ui.push(Button::new("freeze:back", "Назад"));
        });
    }

    // Что делают ответы

    fn sync(&mut self, shell: &mut Shell) {
        let Some(window) = self.window else { return };
        let now = shell.now();
        let keep = Self::kept_ids();
        if let Some(ui) = shell.ui(window) {
            ui.rebuild(&keep, now, |ui| self.populate(ui));
        }
    }

    fn put(&mut self, key: &str, value: sal::Value) {
        let result = match &self.values {
            Some(values) => values.set(key, &value).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сохранить: {e}"),
        };
    }

    fn forget(&mut self, key: &str) {
        let result = match &self.values {
            Some(values) => values.forget(key).map(|_| ()).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сбросить: {e}"),
        };
    }

    fn reset_section(&mut self) {
        for root in self.section.roots() {
            self.forget(&sal::key(&[root]));
        }
    }

    /// Ответ выбора в строке. `true` — окно надо перестроить сразу.
    fn row_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        r: Response,
    ) -> bool {
        if let Some(rest) = id.strip_suffix(":forget") {
            if let Some(row) = find(rest) {
                for key in row.keys {
                    self.forget(key);
                }
            }
            return false;
        }
        if let Some(name) = id.strip_prefix("stage:") {
            if let Some(stage) = Stage::ALL.into_iter().find(|s| s.name() == name) {
                self.put("stage", stage.name().into());
            }
            return false;
        }
        if let Some((row_id, i)) = id.split_once(":opt:") {
            let (Some(row), Ok(i)) = (find(row_id), i.parse::<usize>()) else {
                return false;
            };
            if let Control::Font(kind) = row.control {
                let options = self.font_options(kind);
                if let Some(name) = options.get(i) {
                    let default = match kind {
                        FontKind::Text => Theme::default().font.family,
                        FontKind::Mono => Theme::default().font.mono,
                        FontKind::Display => Theme::default().font.display,
                    };
                    self.put(row.keys[0], family_value(name, &default).into());
                }
            }
            self.open_font = None;
            return true;
        }
        if let Some(row_id) = id.strip_suffix(":pick") {
            if let Some(row) = find(row_id) {
                self.open_font = (self.open_font != Some(row.id)).then_some(row.id);
            }
            return true;
        }
        let Some(row) = find(id) else { return false };
        match (&row.control, r) {
            (Control::Slider { min, max }, Response::Changed(v)) => {
                let n = (*min as f64 + v * (*max - *min) as f64).round() as i64;
                let theme = shell.ui(surface).map(|ui| ui.theme.clone());
                if let Some(ui) = shell.ui(surface)
                    && let Some(label) = ui.get_mut::<Label>(&format!("{id}:value"))
                {
                    label.set_text(number(n as f64));
                }
                let same = theme
                    .as_ref()
                    .and_then(|t| theme_number(t, row.keys[0]))
                    .is_some_and(|now| now == n as f64);
                if !same {
                    self.put(row.keys[0], n.into());
                }
            }
            (Control::Segments(segments), Response::Selected(i)) => {
                if let Some(segment) = segments.get(i) {
                    for (key, value) in segment.set {
                        self.put(key, (*value).into());
                    }
                }
            }
            _ => {}
        }
        false
    }
}

impl Program for Settings {
    fn start(&mut self, shell: &mut Shell) {
        let mut ui = Ui::new(shell.theme().clone(), "Настройки")
            .root(Group::row().gap(0.0).padding(0.0).align(Align::Stretch));
        self.populate(&mut ui);
        let spec = Spec::Window(WindowSpec {
            title: "Настройки".into(),
            app_id: "mercurius-settings".into(),
            width: 1600,
            height: 1180,
        });
        match shell.open(spec, ui) {
            Ok(id) => self.window = Some(id),
            Err(e) => {
                tracing::warn!("{e:#}");
                shell.exit();
                return;
            }
        }
        if let Some(watch) = self.values.as_ref().and_then(|v| v.watch().ok()) {
            shell.watch(watch, SYNC);
        }
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response) {
        let rebuild = match (id, response) {
            ("", Response::ThemeChanged) => true,
            ("search", Response::Edited(text)) => {
                self.query = text;
                self.freeze = None;
                true
            }
            ("reset", Response::Clicked) => {
                self.reset_section();
                false
            }
            ("freeze", Response::Clicked) => {
                self.freeze = Some(match &self.values {
                    Some(values) => values.freeze().map_err(|e| e.to_string()),
                    None => Err("Соль недоступна".into()),
                });
                true
            }
            ("freeze:copy", Response::Clicked) => {
                if let Some(Ok(text)) = &self.freeze {
                    shell.copy_text(text.clone());
                    self.status = "Скопировано".into();
                }
                true
            }
            ("freeze:back", Response::Clicked) => {
                self.freeze = None;
                self.status.clear();
                true
            }
            (id, Response::Clicked) if id.starts_with("nav:") => {
                if let Some(section) = Section::from_id(&id["nav:".len()..]) {
                    self.section = section;
                    self.freeze = None;
                    self.open_font = None;
                    self.status.clear();
                    if !self.query.is_empty() {
                        self.query.clear();
                        if let Some(search) = shell
                            .ui(surface)
                            .and_then(|ui| ui.get_mut::<TextInput>("search"))
                        {
                            search.set_text("");
                        }
                    }
                }
                true
            }
            (id, response) => self.row_response(shell, surface, id, response),
        };
        if rebuild {
            self.sync(shell);
        }
    }

    fn key(&mut self, shell: &mut Shell, surface: SurfaceId, key: &Key) -> bool {
        let now = shell.now();
        let focused_search = shell
            .peek(surface)
            .is_some_and(|ui| ui.focused_id() == Some("search"));
        if key.typed() == Some("/") && !focused_search {
            if let Some(ui) = shell.ui(surface) {
                ui.focus_widget("search", now);
            }
            return true;
        }
        if key.name == KeyName::Escape && !self.query.is_empty() {
            self.query.clear();
            if let Some(search) = shell
                .ui(surface)
                .and_then(|ui| ui.get_mut::<TextInput>("search"))
            {
                search.set_text("");
            }
            self.sync(shell);
            return true;
        }
        false
    }

    fn closed(&mut self, shell: &mut Shell, _: SurfaceId) {
        shell.exit();
    }

    fn watched(&mut self, shell: &mut Shell, _: u64) {
        if !self.sync_pending {
            self.sync_pending = true;
            shell.after(SYNC_DELAY, SYNC);
        }
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == SYNC {
            self.sync_pending = false;
            self.sync(shell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ни один виджет не выходит за окно такой ширины.
    fn assert_fits(width: f64, height: f64) {
        let mut settings = Settings::new(None);
        settings.values = None;
        let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
        let mut ui = Ui::new(Theme::default(), "test").root(root);
        settings.populate(&mut ui);
        ui.resize(width, height);
        let tree = ui.access_tree(Duration::ZERO);
        let mut seen = 0;
        for (_, node) in &tree.nodes {
            let Some(b) = node.bounds() else { continue };
            seen += 1;
            let what = format!("{:?} {:?} {:?}", node.role(), node.label(), node.value());
            assert!(
                b.x0 >= -0.5 && b.x1 <= width + 0.5,
                "{what}: {b:?} при {width}"
            );
            assert!(b.y1 <= height + 0.5, "{what}: {b:?} по высоте {height}");
        }
        assert!(seen > 20, "виджетов должно быть много, а их {seen}");
    }

    #[test]
    fn content_fits_any_window_width() {
        for width in [1600.0, 1268.0, 1100.0, 900.0] {
            assert_fits(width, 1180.0);
        }
    }
}
