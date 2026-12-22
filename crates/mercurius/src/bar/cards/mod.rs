//! Карточки модулей: щелчок по звуку, сети, заряду или часам открывает
//! под ячейкой плашку с подробностями. Поверхность — такая же всплывающая
//! с захватом, как у меню трея: щелчок мимо и Esc закрывают, появляется и
//! гаснет слоем `menu` (`#audio.open`…).
//!
//! У открытой карточки — свой поток ([`Source`]): он читает состояние раз в
//! `[cards] interval` и исполняет просьбы ([`Ask`]); закрылась — поток
//! кончился, опроса нет. Прочитанное ([`Facts`]) само строит виджеты и само
//! меняет в них значения: поменялось только число — перерисовалась
//! карточка, поменялся состав строк — собрана заново.

#[cfg(feature = "bar-battery")]
mod battery;
#[cfg(feature = "bar-clock")]
mod calendar;
#[cfg(feature = "bar-network")]
mod network;
#[cfg(feature = "bar-network")]
mod nl80211;
mod parts;
#[cfg(feature = "bar-power-profiles")]
mod power;
#[cfg(feature = "bar-audio")]
mod sound;
mod track;

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender as StdSender, channel},
    time::Duration,
};

use mercurius::{
    layout::Group,
    shell::{PopupSpec, Sender, Shell, Side, Spec, SurfaceId},
    ui::Ui,
    widget::{Key, KeyName, Mods, Response},
};
use tracing::warn;
use vello_cpu::kurbo::Rect;

use super::{Bar, Cell, Config, MENU_GAP, MENU_SHADOW, Position};
use crate::audio::Audio;

/// Поля плашки: вместе с полем строки ([`parts::PAD`]) — 18 с каждого бока.
const INSET: (f64, f64) = (10.0, 12.0);
/// Второе чтение у того, кому нужны два замера.
const HURRY: Duration = Duration::from_millis(300);

/// Просьба карточки к её потоку.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    /// Громкость устройства, проценты.
    Volume(u32, u32),
    Mute(u32, bool),
    /// Устройство — по умолчанию.
    Default(u32),
    /// Режим питания.
    Profile(String),
}

/// Откуда карточка всё берёт; живёт в её потоке.
trait Source: Send {
    /// Исполнить просьбы и прочитать всё заново.
    fn read(&mut self, asks: Vec<Ask>) -> Box<dyn Facts>;
    /// Нужны два замера: второй — сразу, не ждать всего срока.
    fn hurry(&self) -> bool {
        false
    }
}

/// Прочитанное — и как его показать.
trait Facts: Send {
    /// Какие строки на карточке. Поменялось — её собирают заново.
    fn shape(&self) -> String;
    /// Добавить виджеты; значения в них поставит [`Facts::fill`].
    fn build(&self, ui: &mut Ui, config: &Config);
    /// Значения — в виджеты. `true` — что-то поменялось на вид.
    fn fill(&self, ui: &mut Ui, config: &Config) -> bool;
    /// Виджет `id` ответил: поменять своё сразу, не дожидаясь потока, и
    /// сказать, о чём его просить.
    fn respond(&mut self, id: &str, response: &Response, config: &Config) -> Vec<Ask>;
    /// Кому клавиатура, пока не нажали Tab.
    fn first(&self) -> Option<String> {
        None
    }
    /// Громкость выхода по умолчанию: число на панели — вслед за карточкой.
    fn audio(&self) -> Option<Audio> {
        None
    }
}

/// От потока карточки: прочитанное после просьбы номер `asked`.
pub(super) struct Fresh {
    card: u64,
    asked: u64,
    facts: Box<dyn Facts>,
}

/// Карточка на экране — одна на всю панель — и номер последней.
#[derive(Default)]
pub(super) struct Cards {
    open: Option<Open>,
    number: u64,
}

struct Open {
    module: String,
    number: u64,
    /// Панель и ячейка на ней: у неё карточка и встанет.
    panel: SurfaceId,
    cell: Rect,
    /// Ещё нет — ждёт первого чтения: размер — по содержимому.
    surface: Option<SurfaceId>,
    facts: Option<Box<dyn Facts>>,
    shape: String,
    size: (u32, u32),
    /// Просьбы потоку, с номерами. Отпустили — поток кончился.
    asks: Option<StdSender<(u64, Ask)>>,
    asked: u64,
}

/// Откуда читает карточка модуля; у часов — ниоткуда.
fn source(module: &str, config: &Config) -> Option<Box<dyn Source>> {
    match module {
        #[cfg(feature = "bar-audio")]
        "audio" => Some(Box::new(sound::Mixer {
            max: config.audio.max,
        })),
        #[cfg(feature = "bar-network")]
        "network" => Some(Box::new(network::Meter::new())),
        #[cfg(feature = "bar-battery")]
        "battery" => Some(Box::new(battery::Gauge::new())),
        _ => None,
    }
}

/// Поток карточки `card`: читает раз в `interval` и сразу после просьб.
fn watch(
    sender: Sender,
    mut source: Box<dyn Source>,
    card: u64,
    interval: Duration,
) -> StdSender<(u64, Ask)> {
    let (asks, from_card) = channel();
    let spawned = std::thread::Builder::new()
        .name("bar-card".into())
        .spawn(move || {
            work(source.as_mut(), &from_card, interval, |asked, facts| {
                let fresh = Fresh { card, asked, facts };
                sender.send(Box::new(fresh)).is_ok()
            });
        });
    if let Err(e) = spawned {
        warn!("панель: карточка: {e}");
    }
    asks
}

fn work(
    source: &mut dyn Source,
    from_card: &Receiver<(u64, Ask)>,
    interval: Duration,
    mut show: impl FnMut(u64, Box<dyn Facts>) -> bool,
) {
    let mut asks = Vec::new();
    let mut asked = 0;
    let mut wait = if source.hurry() {
        HURRY.min(interval)
    } else {
        interval
    };
    while show(asked, source.read(std::mem::take(&mut asks))) {
        match from_card.recv_timeout(wait) {
            // Накопилось, пока читали, — всё разом.
            Ok(first) => {
                for (number, ask) in std::iter::once(first).chain(from_card.try_iter()) {
                    asked = number;
                    asks.push(ask);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        wait = interval;
    }
}

impl Bar {
    /// Щелчок по модулю `module` на панели `panel`: открыть его карточку.
    /// Открытую щелчок по панели уже закрыл бы (захват), так что второй
    /// щелчок — закрыть — сюда не доходит.
    pub(super) fn open_card(&mut self, shell: &mut Shell, panel: SurfaceId, module: &str) {
        // Щёлкают быстрее, чем читается первое состояние: уже открывается.
        if (self.cards.open.as_ref()).is_some_and(|o| o.surface.is_none() && o.module == module) {
            return;
        }
        let Some(cell) = shell
            .peek(panel)
            .and_then(|ui| ui.get_mut::<Cell>(module))
            .map(|c| c.rect())
        else {
            return;
        };
        self.close_card(shell, false);
        self.cards.number += 1;
        let number = self.cards.number;
        let interval = Duration::from_secs_f64(self.config.cards.interval.clamp(0.25, 60.0));
        let asks = source(module, &self.config)
            .map(|source| watch(shell.sender(), source, number, interval));
        self.cards.open = Some(Open {
            module: module.into(),
            number,
            panel,
            cell,
            surface: None,
            facts: None,
            shape: String::new(),
            size: (0, 0),
            asks,
            asked: 0,
        });
        // Часам читать нечего — открываются сразу.
        #[cfg(feature = "bar-clock")]
        if module == "clock" {
            self.card_facts(shell, Box::new(calendar::Today(crate::clock::now())));
        }
    }

    /// Закрыть карточку: `animated` — гаснет (Esc), иначе сразу.
    pub(super) fn close_card(&mut self, shell: &mut Shell, animated: bool) {
        let Some(open) = self.cards.open.take() else {
            return;
        };
        let Some(surface) = open.surface else {
            return;
        };
        if animated {
            let motion = shell.theme().motion("menu", "close", &open.module);
            shell.dismiss(surface, self.menu_rise(), &motion);
        } else {
            shell.close(surface);
        }
    }

    /// Панель с карточкой закрылась — и карточка с ней.
    pub(super) fn forget_closed_card(&mut self, shell: &mut Shell) {
        let gone = |o: &Open| !shell.is_open(o.surface.unwrap_or(o.panel));
        if self.cards.open.as_ref().is_some_and(gone) {
            self.close_card(shell, false);
        }
    }

    pub(super) fn is_card(&self, surface: SurfaceId) -> bool {
        (self.cards.open.as_ref()).is_some_and(|o| o.surface == Some(surface))
    }

    /// Поток карточки прочитал новое.
    pub(super) fn card_fresh(&mut self, shell: &mut Shell, fresh: Fresh) {
        // Прочитано до последней просьбы — в карточке уже новее. Или она
        // уже другая.
        if (self.cards.open.as_ref())
            .is_some_and(|o| o.number == fresh.card && o.asked == fresh.asked)
        {
            self.card_facts(shell, fresh.facts);
        }
    }

    /// Минута прошла: в календаре может наступить завтра.
    pub(super) fn card_tick(&mut self, shell: &mut Shell) {
        #[cfg(feature = "bar-clock")]
        if self
            .cards
            .open
            .as_ref()
            .is_some_and(|o| o.module == "clock")
        {
            self.card_facts(shell, Box::new(calendar::Today(crate::clock::now())));
        }
    }

    /// Показать прочитанное: открыть карточку, поменять в ней значения или
    /// собрать заново.
    fn card_facts(&mut self, shell: &mut Shell, facts: Box<dyn Facts>) {
        let audio = facts.audio();
        let Some(open) = &mut self.cards.open else {
            return;
        };
        let shape = facts.shape();
        let same = shape == open.shape;
        open.shape = shape;
        open.facts = Some(facts);
        match open.surface {
            None => self.show_card(shell),
            Some(surface) if same => {
                // Размер могли попросить раньше, чем композитор её поставил.
                let size = open.size;
                if shell.size(surface) != Some(size) {
                    shell.resize(surface, size.0, size.1);
                }
                self.fill_card(shell, surface);
            }
            Some(surface) => self.rebuild_card(shell, surface),
        }
        self.follow_audio(shell, audio);
    }

    /// Число на панели — то же, что на карточке, не дожидаясь опроса.
    fn follow_audio(&mut self, shell: &mut Shell, audio: Option<Audio>) {
        if audio.is_some() && audio != self.sys.audio {
            self.sys.audio = audio;
            self.refresh(shell);
        }
    }

    fn fill_card(&self, shell: &mut Shell, surface: SurfaceId) {
        let facts = self.cards.open.as_ref().and_then(|o| o.facts.as_ref());
        let (Some(facts), Some(ui)) = (facts, shell.peek(surface)) else {
            return;
        };
        if facts.fill(ui, &self.config) {
            // Пометить устаревшей: перерисуется.
            shell.ui(surface);
        }
    }

    /// Виджеты карточки и размер поверхности под них, с полями под тень.
    fn card_ui(&self, shell: &Shell, facts: &dyn Facts) -> (Ui, (u32, u32)) {
        let margin = f64::from(MENU_SHADOW);
        let mut ui = Ui::new(shell.theme().clone(), "Карточка")
            .transparent()
            .backdrop(parts::Shade { margin })
            .root(Group::column().padding(margin).gap(0.0));
        let plate = Group::column().plate().inset(INSET.0, INSET.1).gap(0.0);
        ui.group(plate, |ui| facts.build(ui, &self.config));
        facts.fill(&mut ui, &self.config);
        let now = shell.now();
        if let Some(first) = facts.first() {
            ui.focus_widget(&first, now);
        }
        // Клавиатура — у верхнего всплывающего с захватом, даже если
        // композитор (wlroots) оставил её у панели и сюда не пришлёт.
        ui.keyboard_focus(true, now);
        let (w, h) = ui.natural_size(now);
        (ui, (w.ceil() as u32, h.ceil() as u32))
    }

    fn show_card(&mut self, shell: &mut Shell) {
        let Some(open) = &self.cards.open else { return };
        let Some(facts) = &open.facts else { return };
        let (mut ui, size) = self.card_ui(shell, facts.as_ref());
        let motion = shell.theme().motion("menu", "open", &open.module);
        ui.set_revealed(0.0);
        ui.reveal(1.0, self.menu_rise(), &motion, shell.now());
        let (side, gap) = if self.config.position == Position::Bottom {
            (Side::Above, -MENU_GAP)
        } else {
            (Side::Below, MENU_GAP)
        };
        // Якорь — ячейка во всю высоту плашки, как у меню.
        let (y0, y1) = self.config.plate();
        let spec = PopupSpec {
            parent: open.panel,
            anchor: Rect::new(open.cell.x0, y0, open.cell.x1, y1),
            side,
            width: size.0,
            height: size.1,
            offset: (0, gap),
            shadow: MENU_SHADOW,
            grab: true,
        };
        // Меню трея могло открыться, пока читалось первое состояние: два
        // захвата от одной панели — ошибка протокола.
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        self.close_menu(shell, false);
        match (shell.open(Spec::Popup(spec), ui), &mut self.cards.open) {
            (Ok(id), Some(open)) => {
                open.surface = Some(id);
                open.size = size;
            }
            (Ok(id), None) => shell.close(id),
            (Err(e), _) => {
                warn!("панель: карточка: {e:#}");
                self.cards.open = None;
            }
        }
    }

    /// Состав строк или тема поменялись: виджеты заново, размер — по ним.
    fn rebuild_card(&mut self, shell: &mut Shell, surface: SurfaceId) {
        let facts = self.cards.open.as_ref().and_then(|o| o.facts.as_ref());
        let Some(facts) = facts else { return };
        let (ui, size) = self.card_ui(shell, facts.as_ref());
        if let Some(old) = shell.ui(surface) {
            *old = ui;
        }
        if let Some(open) = &mut self.cards.open {
            open.size = size;
        }
        shell.resize(surface, size.0, size.1);
    }

    pub(super) fn card_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        response: &Response,
    ) {
        if *response == Response::ThemeChanged {
            return self.rebuild_card(shell, surface);
        }
        let Some(open) = &mut self.cards.open else {
            return;
        };
        let Some(facts) = &mut open.facts else { return };
        let asks = facts.respond(id, response, &self.config);
        if asks.is_empty() {
            return;
        }
        let audio = facts.audio();
        for ask in asks {
            open.asked += 1;
            if let Some(to) = &open.asks {
                let _ = to.send((open.asked, ask));
            }
        }
        self.fill_card(shell, surface);
        self.follow_audio(shell, audio);
    }

    /// Клавиша, пока карточка открыта. Вверх и вниз ходят по виджетам, как
    /// Tab; остальное — виджету в фокусе (у часов — всё).
    pub(super) fn card_key(&mut self, shell: &mut Shell, key: &Key) -> bool {
        let Some(open) = &self.cards.open else {
            return false;
        };
        let Some(surface) = open.surface else {
            return false;
        };
        if key.name == KeyName::Escape {
            self.close_card(shell, true);
            return true;
        }
        let back = match (key.name, open.module.as_str()) {
            (_, "clock") => return false,
            (KeyName::Up, _) => true,
            (KeyName::Down, _) => false,
            // Режимы питания стоят в ряд.
            (KeyName::Left, "battery") => true,
            (KeyName::Right, "battery") => false,
            _ => return false,
        };
        let now = shell.now();
        if let Some(ui) = shell.ui(surface) {
            let mods = if back { Mods::SHIFT } else { Mods::default() };
            ui.key(&Key::new(KeyName::Tab).with(mods), now);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    struct Nothing;

    impl Facts for Nothing {
        fn shape(&self) -> String {
            String::new()
        }
        fn build(&self, _: &mut Ui, _: &Config) {}
        fn fill(&self, _: &mut Ui, _: &Config) -> bool {
            false
        }
        fn respond(&mut self, _: &str, _: &Response, _: &Config) -> Vec<Ask> {
            Vec::new()
        }
    }

    /// Запоминает, о чём просили при каждом чтении.
    struct Log(Arc<Mutex<Vec<Vec<Ask>>>>);

    impl Source for Log {
        fn read(&mut self, asks: Vec<Ask>) -> Box<dyn Facts> {
            self.0.lock().unwrap().push(asks);
            Box::new(Nothing)
        }
    }

    #[test]
    fn card_thread_reads_after_asks_and_ends_with_the_card() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (asks, from_card) = channel();
        let (shown, seen) = channel();
        let mut source = Log(log.clone());
        let thread = std::thread::spawn(move || {
            work(&mut source, &from_card, Duration::from_secs(600), |n, _| {
                shown.send(n).is_ok()
            });
        });
        let wait = Duration::from_secs(5);
        assert_eq!(seen.recv_timeout(wait), Ok(0), "сразу");
        asks.send((1, Ask::Mute(7, true))).unwrap();
        assert_eq!(seen.recv_timeout(wait), Ok(1), "не дожидаясь срока");
        assert_eq!(log.lock().unwrap()[1], [Ask::Mute(7, true)]);
        // Карточка закрылась — потока больше нет, хотя срок не вышел.
        drop(asks);
        thread.join().unwrap();
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    #[test]
    fn cards_are_built_from_what_was_read() {
        let config = super::super::tests::bar("").config;
        let theme = mercurius::theme::Theme::default();
        let mut ui = Ui::new(theme, "test").root(Group::column().padding(0.0).gap(0.0));
        ui.group(Group::column().inset(INSET.0, INSET.1).gap(0.0), |ui| {
            ui.push(parts::Fact::new("a", "адрес"));
            parts::rule(ui);
            ui.push(track::Track::new("b", "Заряд", 100, 5));
        });
        // Две строки, черта с воздухом и поля.
        let (w, h) = ui.natural_size(Duration::ZERO);
        assert_eq!(w, parts::WIDTH + 2.0 * INSET.0);
        assert_eq!(h, 20.0 + 19.0 + 24.0 + 2.0 * INSET.1);
        assert!(source("clock", &config).is_none(), "часам читать нечего");
    }
}
