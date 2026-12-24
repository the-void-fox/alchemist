//! Лаунчер: строка поиска поверх всего и список того, что нашлось, —
//! программы, команды, вычисления, окна, система, знаки. Каждый источник —
//! плагин (`Provider`): cargo-фича `launcher-…` и выключатель в
//! `launcher.toml`.
//!
//! `mercurius launcher --daemon` живёт в сеансе спрятанным и открывается
//! мгновенно; `mercurius launcher` просит его открыться (или закрыться) по
//! сокету, а без него открывает лаунчер сам и выходит, когда тот закроется.
//!
//! Клавиши: стрелки, Ctrl+N/P — выбор; Enter — открыть, Shift+Enter — в
//! терминале; Tab — дополнить строку; Alt+1…9 — открыть строку с этим
//! номером; Shift+Delete — забыть запись истории буфера; Esc — закрыть.

// Источники выключаются фичами: с неполным набором часть общего кода
// (значки программ, переспрос, настройки выключенного) не нужна — это не
// ошибка.
#![cfg_attr(
    not(all(
        feature = "launcher-apps",
        feature = "launcher-calc",
        feature = "launcher-files",
        feature = "launcher-run",
        feature = "launcher-windows",
        feature = "launcher-power",
        feature = "launcher-symbols",
        feature = "launcher-clipboard",
        feature = "launcher-emoji"
    )),
    allow(dead_code, unused_imports, unused_variables)
)]

#[cfg(feature = "launcher-apps")]
mod apps;
#[cfg(feature = "launcher-calc")]
mod calc;
mod category;
#[cfg(feature = "launcher-clipboard")]
mod clipboard;
#[cfg(feature = "launcher-emoji")]
mod emoji;
#[cfg(feature = "launcher-files")]
mod files;
mod footer;
#[cfg(feature = "launcher-history")]
mod history;
#[cfg(not(feature = "launcher-history"))]
#[path = "history_off.rs"]
mod history;
mod item;
#[cfg(feature = "launcher-power")]
mod power;
mod results;
#[cfg(feature = "launcher-run")]
mod run;
#[cfg(any(feature = "launcher-history", feature = "launcher-clipboard"))]
mod state;
#[cfg(feature = "launcher-symbols")]
mod symbols;
#[cfg(feature = "launcher-windows")]
mod windows;

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use mercurius::{
    config::Layers,
    layout::{Align, Group},
    shell::{Edges, LayerSpec, Program, Shell, Spec, SurfaceId, run},
    text::TextStyle,
    theme::ThemeSource,
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Label, TextInput},
};
use serde::Deserialize;
use serde_json::json;
use tracing::{debug, info, warn};

use self::{
    footer::Footer,
    history::History,
    item::{Action, Item},
    results::Results,
};
use crate::alchemist::{self, spawn};

const BUILTIN: &str = include_str!("../../launcher.toml");

/// Источник строк — плагин лаунчера.
pub trait Provider {
    /// Имя, как в `launcher.toml`.
    fn name(&self) -> &'static str;
    /// С чего начинается строка, чтобы искать только здесь.
    fn prefix(&self) -> Option<&str> {
        None
    }
    /// Лаунчер открывается: обновить, что устарело (дёшево).
    fn refresh(&mut self) {}
    /// Строки для `query` (уже без префикса); `exclusive` — ищут только
    /// здесь.
    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>);
    /// Что сказать, когда по одному префиксу без слова ничего нет.
    fn nothing(&self) -> &'static str {
        "Ничего не нашлось"
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    width: u32,
    height: u32,
    /// Где плашка по высоте: 0 — сверху, 0.5 — посередине, 1 — внизу.
    position: f64,
    scrim: bool,
    /// Чем рисовать строки: знаками или значками программ.
    icons: Icons,
    limit: usize,
    history: bool,
    terminal: Vec<String>,
    apps: AppsConfig,
    calc: Prefixed,
    run: Prefixed,
    windows: Prefixed,
    power: Toggle,
    symbols: SymbolsConfig,
    files: Prefixed,
    clipboard: ClipboardConfig,
}

/// Что слева в строках.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Icons {
    /// Алхимические знаки по категории программы.
    Signs,
    /// Значки программ и типов файлов из темы значков.
    Apps,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct AppsConfig {
    enable: bool,
    actions: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct Prefixed {
    enable: bool,
    prefix: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct SymbolsConfig {
    enable: bool,
    prefix: String,
    /// Искать и среди эмодзи.
    emoji: bool,
}

/// История буфера обмена (`clipboard.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct ClipboardConfig {
    enable: bool,
    prefix: String,
    /// Записей, не больше: старые забываются.
    limit: usize,
    /// Запись больше стольких КиБ не хранится.
    max_kib: usize,
    /// Хранить и на диске, только для владельца.
    persist: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct Toggle {
    enable: bool,
}

/// Просьбы к демону по сокету.
#[derive(Debug)]
enum Request {
    Toggle(Option<String>),
    Show(Option<String>),
    Hide,
}

/// На сколько точек ниже своего места лаунчер, пока не виден: появляясь,
/// поднимается, прячась — опускается.
const RISE: f64 = 10.0;

const HIDE: u64 = 1 << 32;
const LINGER: u64 = 2 << 32;
const CONFIG: u64 = 1;

/// Сокет демона: свой у каждого дисплея Wayland.
fn socket() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Some(PathBuf::from(dir).join(format!("mercurius-launcher.{display}.sock")))
}

/// `mercurius launcher [--daemon] [toggle|show|hide] [--query СТРОКА]`.
pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let mut daemon = false;
    let mut verb = "toggle";
    let mut query = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--daemon" => daemon = true,
            "toggle" | "show" | "hide" => verb = arg,
            "--query" | "-q" => query = it.next().cloned(),
            other => bail!("лаунчер: непонятный аргумент «{other}»; см. mercurius --help"),
        }
    }
    if !daemon {
        // Демон жив — пусть он.
        if let Some(path) = socket()
            && let Ok(mut stream) = UnixStream::connect(&path)
        {
            let line = match &query {
                Some(q) => format!("{verb} {q}\n"),
                None => format!("{verb}\n"),
            };
            stream.write_all(line.as_bytes())?;
            return Ok(());
        }
        if verb == "hide" {
            return Ok(());
        }
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let layers = Layers::new("launcher.toml", BUILTIN);
    let config: Config = layers.load()?;
    let mut launcher = Launcher::new(config, layers, daemon);
    launcher.initial = (!daemon).then(|| query.unwrap_or_default());
    run(launcher, theme, Some(source))
}

struct Launcher {
    config: Config,
    layers: Layers,
    providers: Vec<Box<dyn Provider>>,
    history: History,
    surface: Option<SurfaceId>,
    hiding: bool,
    /// Номер очередного прятанья: старый таймер не закроет открытое заново.
    generation: u64,
    daemon: bool,
    /// Без демона: открыть сразу с этой строкой.
    initial: Option<String>,
    query: String,
    /// История буфера обмена, если включена и есть откуда её брать.
    #[cfg(feature = "launcher-clipboard")]
    clipboard: Option<clipboard::Keeper>,
}

impl Launcher {
    fn new(config: Config, layers: Layers, daemon: bool) -> Self {
        let history = History::load(config.history);
        let mut launcher = Self {
            providers: Vec::new(),
            history,
            surface: None,
            hiding: false,
            generation: 0,
            daemon,
            initial: None,
            query: String::new(),
            #[cfg(feature = "launcher-clipboard")]
            clipboard: None,
            config,
            layers,
        };
        launcher.providers = launcher.make_providers();
        launcher
    }

    /// Включённые источники, в порядке важности.
    fn make_providers(&self) -> Vec<Box<dyn Provider>> {
        #[allow(unused_mut)]
        let mut out: Vec<Box<dyn Provider>> = Vec::new();
        #[allow(unused_variables)]
        let c = &self.config;
        #[allow(unused_variables)]
        let signs = c.icons == Icons::Signs;
        #[allow(unused_variables)]
        let known = category::Signs::default();
        #[cfg(feature = "launcher-calc")]
        if c.calc.enable {
            out.push(Box::new(Prefixing::new(&c.calc.prefix, calc::Calc)));
        }
        #[cfg(feature = "launcher-apps")]
        if c.apps.enable {
            out.push(Box::new(apps::Apps::new(
                c.apps.actions,
                signs,
                known.clone(),
            )));
        }
        #[cfg(feature = "launcher-windows")]
        if c.windows.enable {
            out.push(Box::new(windows::Windows::new(
                &c.windows.prefix,
                signs,
                known.clone(),
            )));
        }
        #[cfg(feature = "launcher-power")]
        if c.power.enable {
            out.push(Box::new(power::Power));
        }
        #[cfg(feature = "launcher-run")]
        if c.run.enable {
            out.push(Box::new(run::Run::new(&c.run.prefix)));
        }
        #[cfg(feature = "launcher-files")]
        if c.files.enable {
            out.push(Box::new(files::Files::new(&c.files.prefix, signs)));
        }
        #[cfg(feature = "launcher-symbols")]
        if c.symbols.enable {
            out.push(Box::new(symbols::Symbols::new(
                &c.symbols.prefix,
                c.symbols.emoji,
            )));
        }
        #[cfg(feature = "launcher-clipboard")]
        if let Some(keeper) = &self.clipboard {
            out.push(Box::new(clipboard::Clips::new(
                &c.clipboard.prefix,
                keeper.store.clone(),
            )));
        }
        out
    }

    /// Включить, выключить или перенастроить историю буфера — по
    /// `config.clipboard`.
    #[cfg(feature = "launcher-clipboard")]
    fn keep_clipboard(&mut self, shell: &Shell) {
        clipboard::Keeper::update(
            &mut self.clipboard,
            &self.config.clipboard,
            self.daemon,
            shell.sender(),
        );
    }

    /// Демон узнал, что скопировали: в историю, и если она на экране —
    /// показать.
    #[cfg(feature = "launcher-clipboard")]
    fn copied(&mut self, shell: &mut Shell, text: String) {
        let Some(keeper) = &self.clipboard else {
            return;
        };
        keeper.store.borrow_mut().add(text);
        let shown = self.surface.is_some() && !self.hiding;
        if shown && self.query.starts_with(&self.config.clipboard.prefix) {
            let q = self.query.clone();
            self.update(shell, &q);
        }
    }

    /// Shift+Delete: забыть выбранную запись истории. `false` — выбрана не
    /// она.
    fn forget(&mut self, shell: &mut Shell) -> bool {
        let Some(results) = self.results(shell) else {
            return false;
        };
        let Some(Action::Clip(id)) = results.selected().map(|i| i.action.clone()) else {
            return false;
        };
        let (index, scroll) = (results.selected_index(), results.scroll());
        #[cfg(feature = "launcher-clipboard")]
        if let Some(keeper) = &self.clipboard {
            keeper.store.borrow_mut().remove(id);
        }
        let _ = id;
        let q = self.query.clone();
        self.update(shell, &q);
        if let Some(results) = self.results(shell) {
            results.restore(index, scroll);
        }
        true
    }

    fn listen(&self, shell: &mut Shell) -> Result<()> {
        let path = socket().context("нет XDG_RUNTIME_DIR")?;
        if UnixStream::connect(&path).is_ok() {
            bail!("лаунчер уже запущен ({})", path.display());
        }
        let _ = std::fs::remove_file(&path);
        let listener =
            UnixListener::bind(&path).with_context(|| format!("сокет {}", path.display()))?;
        info!("лаунчер ждёт: {}", path.display());
        let sender = shell.sender();
        std::thread::Builder::new()
            .name("launcher-socket".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut line = String::new();
                    if BufReader::new(stream).read_line(&mut line).is_err() {
                        continue;
                    }
                    let line = line.trim_end_matches('\n');
                    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
                    let query = (!rest.is_empty()).then(|| rest.to_string());
                    let command = match verb {
                        "show" => Request::Show(query),
                        "hide" => Request::Hide,
                        _ => Request::Toggle(query),
                    };
                    if sender.send(Box::new(command)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(())
    }

    fn show(&mut self, shell: &mut Shell, query: Option<String>) {
        let now = shell.now();
        if let Some(id) = self.surface {
            // Уже открыт (или прячется) — вернуть.
            if self.hiding {
                self.hiding = false;
                self.generation += 1;
                let motion = shell.theme().motion("launcher", "open", "launcher");
                if let Some(ui) = shell.ui(id) {
                    ui.reveal(1.0, RISE, &motion, now);
                }
            }
            if let Some(q) = query {
                self.set_query(shell, &q);
            }
            return;
        }
        for p in &mut self.providers {
            p.refresh();
        }
        let ui = self.build(shell);
        let mut spec =
            LayerSpec::popup("mercurius-launcher", self.config.width, self.config.height);
        if self.config.scrim {
            // Во весь монитор: плашка посреди, остальное затемнено, щелчок
            // мимо закрывает.
            spec.edges = Edges::ALL;
            spec.width = 0;
            spec.height = 0;
        } else if let Some((output, top)) = self.place(shell) {
            // Только плашка: выше середины её ставит отступ от верха — его
            // высота известна, когда известен монитор.
            spec.edges.top = true;
            spec.margin[0] = top;
            spec.output = output;
        }
        match shell.open(Spec::Layer(spec), ui) {
            Ok(id) => self.surface = Some(id),
            Err(e) => {
                warn!("лаунчер не открыть: {e:#}");
                return;
            }
        }
        self.hiding = false;
        self.query.clear();
        let q = query.unwrap_or_default();
        self.set_query(shell, &q);
        let motion = shell.theme().motion("launcher", "open", "launcher");
        if let Some(ui) = self.surface.and_then(|id| shell.ui(id)) {
            // Начнётся с первым кадром: см. `Ui::reveal`.
            ui.appear("launcher", None, RISE, &motion, now);
        }
    }

    /// Без затемнения: на каком мониторе и насколько ниже его верха
    /// плашка. `None` — не узнать, пусть стоит посередине.
    fn place(&self, shell: &Shell) -> Option<(Option<String>, i32)> {
        let outputs: Vec<_> = (shell.outputs().into_iter())
            .map(|o| (o.name, o.height))
            .collect();
        // Какой монитор в фокусе, знает композитор; спрашивать — только если
        // от этого что-то зависит.
        let same = outputs.windows(2).all(|w| w[0].1 == w[1].1);
        let focused = if same { None } else { focused_monitor() };
        top_margin(
            &outputs,
            focused.as_deref(),
            self.config.position,
            self.config.height,
        )
    }

    fn hide(&mut self, shell: &mut Shell) {
        let Some(id) = self.surface else { return };
        if self.hiding {
            return;
        }
        self.hiding = true;
        self.generation += 1;
        let now = shell.now();
        let motion = shell.theme().motion("launcher", "close", "launcher");
        if let Some(ui) = shell.ui(id) {
            ui.reveal(0.0, RISE, &motion, now);
        }
        // `length` — с замедлением (`slowdown`): иначе закроется на полпути.
        shell.after(
            motion.length() + Duration::from_millis(16),
            HIDE | self.generation,
        );
    }

    fn build(&self, shell: &Shell) -> Ui {
        let (w, h) = (f64::from(self.config.width), f64::from(self.config.height));
        let above = share_above(self.config.position);
        let plate = Group::column().gap(0.0).padding(1.0).card().outline();
        let mut ui = Ui::new(shell.theme().clone(), "Лаунчер").transparent();
        if self.config.scrim {
            ui = ui
                .scrim()
                .root(Group::column().gap(0.0).padding(0.0).align(Align::Center));
            ui.spacer_share(above);
            ui.group(Group::row().gap(0.0).padding(0.0), |ui| {
                ui.spacer();
                ui.group(plate.width(w).height(h), Self::content);
                ui.spacer();
            });
            ui.spacer_share(1.0 - above);
        } else {
            ui = ui.root(plate);
            Self::content(&mut ui);
        }
        ui.focus_widget("query", shell.now());
        ui
    }

    /// Начинка плашки: строка ввода, список, подвал.
    fn content(ui: &mut Ui) {
        ui.group(
            Group::row()
                .inset(24.0, 0.0)
                .gap(16.0)
                .align(Align::Center)
                .height(68.0),
            |ui| {
                ui.push(
                    // Шрифтом знаков: в моноширинном ❯ нет, а в запасном —
                    // ростом со строчную букву. Ростом почти со строку.
                    Label::new("glyph", "❯")
                        .style(TextStyle::SYMBOL.scale(1.43))
                        .faint(),
                )
                .push(
                    TextInput::new("query", "Программа, команда, число…")
                        .plain()
                        .strong()
                        .grow()
                        .style(TextStyle::BODY.scale(1.69)),
                )
                .push(Label::new("mode", "").style(TextStyle::LABEL).faint());
            },
        );
        ui.separator();
        ui.push(Results::new("results"));
        ui.separator();
        ui.push(Footer::new("footer"));
    }

    fn set_query(&mut self, shell: &mut Shell, text: &str) {
        if let Some(input) = self
            .surface
            .and_then(|id| shell.ui(id))
            .and_then(|ui| ui.get_mut::<TextInput>("query"))
        {
            input.set_text(text);
        }
        self.update(shell, text);
    }

    /// Строка поиска поменялась: спросить источники заново.
    fn update(&mut self, shell: &mut Shell, text: &str) {
        self.query = text.to_string();
        let exclusive = self.providers.iter().position(|p| {
            p.prefix()
                .is_some_and(|prefix| !prefix.is_empty() && text.starts_with(prefix))
        });
        let mut items = Vec::new();
        let mut nothing = "Ничего не нашлось";
        let (mode, shown) = match exclusive {
            Some(i) => {
                let p = &mut self.providers[i];
                let rest = &text[p.prefix().unwrap_or("").len()..];
                p.query(rest, true, &mut items);
                if rest.trim().is_empty() {
                    nothing = p.nothing();
                }
                (mode_of(p.name()), rest.to_string())
            }
            None => {
                for p in &mut self.providers {
                    p.query(text, false, &mut items);
                }
                ("всё", text.to_string())
            }
        };
        for item in &mut items {
            if let Some(key) = &item.key {
                item.score += self.history.boost(key);
            }
        }
        items.sort_by(|a, b| b.score.total_cmp(&a.score));
        let total = items.len();
        items.truncate(self.config.limit);
        let count = if total > items.len() {
            format!("{} из {total}", items.len())
        } else {
            format!("{total}")
        };
        let mode = format!("{mode} · {count}");
        let footer = footer::entries(self.providers.iter().map(|p| (p.name(), p.prefix())));
        let Some(ui) = self.surface.and_then(|id| shell.ui(id)) else {
            return;
        };
        if let Some(results) = ui.get_mut::<Results>("results") {
            results.set_items(items, &shown);
            results.set_empty(if text.trim().is_empty() {
                "Начните печатать"
            } else {
                nothing
            });
        }
        if let Some(label) = ui.get_mut::<Label>("mode") {
            label.set_text(mode);
        }
        if let Some(footer_w) = ui.get_mut::<Footer>("footer") {
            footer_w.set_entries(footer);
        }
    }

    fn results<'a>(&self, shell: &'a mut Shell) -> Option<&'a mut Results> {
        shell.ui(self.surface?)?.get_mut::<Results>("results")
    }

    fn step(&mut self, shell: &mut Shell, by: isize) {
        let now = shell.now();
        let motion = shell.theme().motion("results", "move", "results");
        if let Some(results) = self.results(shell) {
            let by = match by {
                isize::MAX => results.page(),
                isize::MIN => -results.page(),
                by => by,
            };
            results.step(by, now, &motion);
        }
    }

    /// Открыть строку `index` (`None` — выбранную); `alt` — в терминале.
    fn activate(&mut self, shell: &mut Shell, index: Option<usize>, alt: bool) {
        let Some(results) = self.results(shell) else {
            return;
        };
        let index = index.unwrap_or_else(|| results.selected_index());
        let Some(item) = results.items().get(index).cloned() else {
            return;
        };
        if item.confirm && results.armed() != Some(index) {
            let now = shell.now();
            let motion = shell.theme().motion("results", "move", "results");
            if let Some(results) = self.results(shell) {
                results.select(index, now, &motion);
                results.arm(Some(index));
            }
            return;
        }
        if let Some(key) = &item.key {
            self.history.used(key);
        }
        // Записи буфера обмена — не в журнал: там бывает что угодно.
        if !matches!(item.action, Action::Clip(_)) {
            debug!(title = item.title, "лаунчер: открываю");
        }
        match item.action {
            Action::Launch { argv, terminal } => {
                let argv = if terminal || alt {
                    [self.terminal(), argv].concat()
                } else {
                    argv
                };
                spawn(&argv);
            }
            Action::Shell { command, terminal } => {
                if terminal || alt {
                    let keep = format!("{command}; printf '\\n— готово, Enter — закрыть '; read _");
                    let argv = [self.terminal(), vec!["sh".into(), "-c".into(), keep]].concat();
                    spawn(&argv);
                } else {
                    spawn(&["sh".into(), "-c".into(), command]);
                }
            }
            Action::Copy(text) => shell.copy_text(text),
            Action::Alchemist(action) => {
                if let Err(e) = alchemist::action(&action) {
                    warn!("{e:#}");
                }
            }
            Action::FocusWindow(id) => {
                if let Err(e) = alchemist::request(&json!({ "focus-window": id })) {
                    warn!("{e:#}");
                }
            }
            Action::Query(text) => {
                self.set_query(shell, &text);
                return;
            }
            // Вернуть в буфер: демон увидит это как новое скопированное и
            // поднимет запись наверх, а не повторит.
            Action::Clip(id) => {
                #[cfg(feature = "launcher-clipboard")]
                if let Some(text) = (self.clipboard.as_ref())
                    .and_then(|k| k.store.borrow().text(id).map(String::from))
                {
                    shell.copy_text(text);
                }
                let _ = id;
            }
            Action::ClearClips => {
                #[cfg(feature = "launcher-clipboard")]
                if let Some(keeper) = &self.clipboard {
                    keeper.store.borrow_mut().clear();
                    info!("история буфера обмена очищена");
                }
                let q = self.query.clone();
                self.update(shell, &q);
                return;
            }
        }
        self.hide(shell);
    }

    /// Чем открыть терминал: начало команды.
    fn terminal(&self) -> Vec<String> {
        if !self.config.terminal.is_empty() {
            return self.config.terminal.clone();
        }
        let known = |name: &str| -> Vec<String> {
            let rest: &[&str] = match name {
                "foot" | "kitty" => &[],
                "wezterm" => &["start", "--"],
                "gnome-terminal" | "kgx" => &["--"],
                _ => &["-e"],
            };
            std::iter::once(name)
                .chain(rest.iter().copied())
                .map(String::from)
                .collect()
        };
        if let Ok(term) = std::env::var("TERMINAL")
            && !term.is_empty()
        {
            let name = term.rsplit('/').next().unwrap_or(&term).to_string();
            let mut argv = known(&name);
            argv[0] = term;
            return argv;
        }
        for name in [
            "ghostty",
            "foot",
            "kitty",
            "alacritty",
            "wezterm",
            "konsole",
            "xterm",
        ] {
            if on_path(name) {
                return known(name);
            }
        }
        vec!["xterm".into(), "-e".into()]
    }

    fn reload(&mut self, shell: &mut Shell) {
        match self.layers.reload::<Config>() {
            Ok(None) => {}
            Ok(Some(config)) => {
                info!("лаунчер: настройки перечитаны");
                self.history = History::load(config.history);
                self.config = config;
                #[cfg(feature = "launcher-clipboard")]
                self.keep_clipboard(shell);
                self.providers = self.make_providers();
                if self.surface.is_some() {
                    for p in &mut self.providers {
                        p.refresh();
                    }
                    let q = self.query.clone();
                    self.update(shell, &q);
                }
            }
            Err(e) => warn!("лаунчер: настройки не перечитать: {e:#}"),
        }
    }
}

/// Какая доля свободного места — над плашкой.
fn share_above(position: f64) -> f64 {
    if position.is_finite() {
        position.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Отступ плашки высотой `height` от верха монитора — и на каком она.
/// `outputs` — имена и высоты; монитор в фокусе известен — он, один или
/// все одной высоты — без разницы, какой (`None`: выберет композитор).
fn top_margin(
    outputs: &[(String, i32)],
    focused: Option<&str>,
    position: f64,
    height: u32,
) -> Option<(Option<String>, i32)> {
    let top = |screen: i32| {
        let free = f64::from(screen) - f64::from(height);
        (free.max(0.0) * share_above(position)).round() as i32
    };
    if let Some((name, h)) = outputs.iter().find(|o| Some(o.0.as_str()) == focused) {
        return Some((Some(name.clone()), top(*h)));
    }
    let &(_, first) = outputs.first()?;
    let same = first > 0 && outputs.iter().all(|o| o.1 == first);
    same.then(|| (None, top(first)))
}

/// Монитор в фокусе, если сеанс — Alchemist.
fn focused_monitor() -> Option<String> {
    let reply = alchemist::request(&json!("monitors")).ok()?;
    let monitors: Vec<alchemist::Monitor> = serde_json::from_value(reply).ok()?;
    monitors.into_iter().find(|m| m.focused).map(|m| m.name)
}

/// Подпись режима по источнику.
fn mode_of(name: &str) -> &'static str {
    match name {
        "calc" => "вычисление",
        "run" => "команда",
        "windows" => "окна",
        "symbols" => "знаки",
        "power" => "система",
        "files" => "файлы",
        "clipboard" => "буфер",
        _ => "всё",
    }
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// Источник с префиксом, у которого своего префикса нет (калькулятор): `=`
/// из настроек.
struct Prefixing<P> {
    prefix: String,
    inner: P,
}

impl<P> Prefixing<P> {
    #[allow(dead_code)]
    fn new(prefix: &str, inner: P) -> Self {
        Self {
            prefix: prefix.into(),
            inner,
        }
    }
}

impl<P: Provider> Provider for Prefixing<P> {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }
    fn refresh(&mut self) {
        self.inner.refresh();
    }
    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        self.inner.query(query, exclusive, out);
    }
}

impl Program for Launcher {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        if self.daemon {
            if let Err(e) = self.listen(shell) {
                warn!("{e:#}");
                shell.exit();
                return;
            }
            #[cfg(feature = "launcher-clipboard")]
            {
                self.keep_clipboard(shell);
                self.providers = self.make_providers();
            }
            // Разобрать .desktop и PATH сразу: первое открытие — мгновенное,
            // и буквы, набранные сразу после Mod+D, не теряются.
            for p in &mut self.providers {
                p.refresh();
            }
        } else if let Some(q) = self.initial.take() {
            #[cfg(feature = "launcher-clipboard")]
            {
                self.keep_clipboard(shell);
                self.providers = self.make_providers();
            }
            self.show(shell, Some(q));
        }
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, id: &str, response: Response) {
        match (id, response) {
            ("query", Response::Edited(text)) => self.update(shell, &text),
            ("query", Response::Submitted(_)) => self.activate(shell, None, false),
            ("scrim", Response::Activated(_)) => self.hide(shell),
            ("results", Response::Activated(i)) => self.activate(shell, Some(i), false),
            _ => {}
        }
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        let m = key.mods;
        match key.name {
            KeyName::Escape => {
                let armed = self.results(shell).and_then(|r| r.armed());
                match armed {
                    Some(_) => {
                        if let Some(r) = self.results(shell) {
                            r.arm(None);
                        }
                    }
                    None => self.hide(shell),
                }
            }
            KeyName::Enter => self.activate(shell, None, m.shift),
            KeyName::Down => self.step(shell, 1),
            KeyName::Up => self.step(shell, -1),
            KeyName::PageDown => self.step(shell, isize::MAX),
            KeyName::PageUp => self.step(shell, isize::MIN),
            KeyName::Delete if m.shift => return self.forget(shell),
            KeyName::Tab if !m.shift => {
                // Запись истории буфера в строку поиска не попадает.
                let complete = self.results(shell).and_then(|r| {
                    r.selected()
                        .filter(|i| !matches!(i.action, Action::Clip(_) | Action::ClearClips))
                        .map(|i| i.complete.clone().unwrap_or_else(|| i.title.clone()))
                });
                if let Some(text) = complete {
                    self.set_query(shell, &text);
                }
            }
            KeyName::Tab => self.step(shell, -1),
            _ if m.ctrl
                && (key.name == KeyName::Letter('n') || key.name == KeyName::Letter('j')) =>
            {
                self.step(shell, 1)
            }
            _ if m.ctrl
                && (key.name == KeyName::Letter('p') || key.name == KeyName::Letter('k')) =>
            {
                self.step(shell, -1)
            }
            _ if m.alt => {
                let digit = key
                    .text
                    .as_deref()
                    .and_then(|t| t.parse::<usize>().ok())
                    .filter(|d| (1..=9).contains(d));
                match digit {
                    Some(d) => self.activate(shell, Some(d - 1), false),
                    None => return false,
                }
            }
            _ => return false,
        }
        true
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
        if self.surface == Some(surface) {
            self.surface = None;
            self.hiding = false;
            if !self.daemon {
                shell.exit();
            }
        }
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == HIDE | self.generation && self.hiding {
            if let Some(id) = self.surface.take() {
                shell.close(id);
            }
            self.hiding = false;
            if !self.daemon {
                self.linger_or_exit(shell);
            }
        } else if token == LINGER {
            self.linger_or_exit(shell);
        }
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        #[cfg(feature = "launcher-clipboard")]
        let message = match message.downcast::<clipboard::Copied>() {
            Ok(copied) => return self.copied(shell, copied.0),
            Err(other) => other,
        };
        let Ok(command) = message.downcast::<Request>() else {
            return;
        };
        match *command {
            Request::Toggle(query) => {
                if self.surface.is_some() && !self.hiding && query.is_none() {
                    self.hide(shell);
                } else {
                    self.show(shell, query);
                }
            }
            Request::Show(query) => self.show(shell, query),
            Request::Hide => self.hide(shell),
        }
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        if token == CONFIG {
            self.reload(shell);
        }
    }
}

impl Launcher {
    /// Без демона: скопированное живёт, пока жив процесс, — ждём, пока
    /// буфер обмена не займёт кто-то другой.
    fn linger_or_exit(&mut self, shell: &mut Shell) {
        if shell.owns_clipboard() {
            shell.after(Duration::from_secs(2), LINGER);
        } else {
            shell.exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_parses() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        assert_eq!(config.calc.prefix, "=");
        assert!(config.apps.enable);
        assert!(config.scrim);
        assert_eq!((config.width, config.height), (680, 468));
        assert_eq!((config.position, config.icons), (0.37, Icons::Signs));
        // История буфера — только в памяти, пока не попросят иначе.
        let clip = &config.clipboard;
        assert!(clip.enable && !clip.persist);
        assert_eq!(
            (clip.prefix.as_str(), clip.limit, clip.max_kib),
            ("\"", 50, 256)
        );
        assert!(config.symbols.emoji);
    }

    #[test]
    fn clipboard_and_emoji_keys() {
        let dir =
            std::env::temp_dir().join(format!("mercurius-launcher-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("launcher.toml");
        let text = "[clipboard]\npersist = true\nlimit = 5\nmax-kib = 8\nprefix = \"'\"\n[symbols]\nemoji = false\n";
        std::fs::write(&user, text).unwrap();
        let config: Config = Layers::with_user(BUILTIN, user.clone()).load().unwrap();
        assert!(config.clipboard.persist && config.clipboard.enable);
        assert_eq!((config.clipboard.limit, config.clipboard.max_kib), (5, 8));
        assert_eq!(config.clipboard.prefix, "'");
        assert!(!config.symbols.emoji && config.symbols.enable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plate_place_without_scrim() {
        let out = |list: &[(&str, i32)]| -> Vec<(String, i32)> {
            list.iter().map(|(n, h)| (n.to_string(), *h)).collect()
        };
        // Как в макете: 1440 − 468 = 972, 37 % — 360.
        let one = out(&[("DP-1", 1440)]);
        assert_eq!(top_margin(&one, None, 0.37, 468), Some((None, 360)));
        assert_eq!(top_margin(&one, None, 0.0, 468), Some((None, 0)));
        assert_eq!(top_margin(&one, None, 7.0, 468), Some((None, 972)));
        assert_eq!(top_margin(&one, None, f64::NAN, 468), Some((None, 486)));
        assert_eq!(top_margin(&one, None, 0.37, 2000), Some((None, 0)));
        let two = out(&[("DP-1", 1440), ("HDMI-A-1", 1080)]);
        assert_eq!(
            top_margin(&two, Some("HDMI-A-1"), 0.5, 480),
            Some((Some("HDMI-A-1".into()), 300))
        );
        // Высоты разные, а какой в фокусе — не узнать: посередине.
        assert_eq!(top_margin(&two, None, 0.37, 468), None);
        assert_eq!(top_margin(&[], None, 0.37, 468), None);
    }

    #[test]
    fn scrim_can_be_turned_off() {
        let dir =
            std::env::temp_dir().join(format!("mercurius-launcher-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("launcher.toml");
        std::fs::write(
            &user,
            "scrim = false\nwidth = 700\nposition = 0.5\nicons = \"apps\"\n",
        )
        .unwrap();
        let config: Config = Layers::with_user(BUILTIN, user).load().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!config.scrim);
        assert_eq!(config.width, 700);
        assert_eq!((config.position, config.icons), (0.5, Icons::Apps));
    }
}
