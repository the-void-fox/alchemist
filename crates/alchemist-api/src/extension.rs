//! Дополнения: плагины, которые не раскладывают окна, а добавляют
//! возможности поверх столов — спецстолы, закреплённые окна и подобное.
//!
//! Ядро держит один экземпляр дополнения на весь сеанс, зовёт его на
//! события (`Extension`) и даёт ему `Core` — что дополнение может узнать и
//! попросить. Ядро знает только механизм (стол поверх стола, перенос окна,
//! метка окна), а когда и зачем им пользоваться, решает дополнение.
//!
//! Пока дополнение выполняет свою просьбу, ядро других дополнений о ней не
//! извещает: о переносе окна через `Core::move_window` никто не узнает.

use std::time::Duration;

use crate::{Place, Point, Settings, WindowId, WindowInfo};

/// Стол ядра: обычный (у монитора их 1–9) или заведённый дополнением.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkspaceId(pub usize);

/// Стол поверх открытого стола монитора, как спецстол в Hyprland.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    pub workspace: WorkspaceId,
    /// Отступ от краёв свободной части монитора: вокруг виден стол под ним.
    pub margin: i32,
    /// Затемнение стола под ним: 0 — никакого, 1 — чёрный.
    pub dim: f32,
}

/// Клавиша, которой нет в `[binds]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Key<'a> {
    /// Имя по xkb в латинской раскладке: `Escape`, `Return`, `q`.
    pub name: &'a str,
    /// Зажат ли какой-нибудь модификатор (Ctrl, Alt, Shift, Super).
    pub modifiers: bool,
}

/// Что дополнение решило о новом окне. `None` — решать не ему.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Opened {
    pub workspace: Option<WorkspaceId>,
    pub floating: Option<bool>,
    /// Место, если окно будет плавать (память окон). Размер 0 — какой
    /// велит правило или выберет окно.
    pub place: Option<Place>,
}

/// Ядро глазами дополнения. Мониторы — по именам (`DP-3`).
pub trait Core {
    // ── Что есть ──
    fn focused_monitor(&self) -> Option<String>;
    /// Окно в фокусе на верхнем столе монитора в фокусе.
    fn focused_window(&self) -> Option<WindowId>;
    /// Открытый стол монитора (под столом поверх, если он есть).
    fn shown_workspace(&self, monitor: &str) -> Option<WorkspaceId>;
    /// Стол поверх открытого на мониторе.
    fn overlay(&self, monitor: &str) -> Option<WorkspaceId>;
    /// Монитор, на котором стол `ws` показан поверх.
    fn overlay_monitor(&self, ws: WorkspaceId) -> Option<String>;
    /// Окна стола, в порядке появления.
    fn windows(&self, ws: WorkspaceId) -> Vec<WindowId>;
    fn workspace_of(&self, id: WindowId) -> Option<WorkspaceId>;
    fn is_floating(&self, id: WindowId) -> bool;

    // ── Что сделать ──
    /// Завести стол с именем (его видно в `alchemist msg`). Макета `layout`
    /// нет или `None` — макет по умолчанию.
    fn new_workspace(&mut self, name: &str, layout: Option<&str>) -> WorkspaceId;
    /// Показать стол поверх открытого стола монитора. Прежний стол поверх
    /// прячется; показанный на другом мониторе — переезжает сюда.
    fn show_overlay(&mut self, monitor: &str, overlay: Overlay);
    fn hide_overlay(&mut self, monitor: &str);
    /// Окно — на другой стол. Плавающее стоит там же, фокус не уходит к
    /// нему. Во время `Extension::workspace_switching` перенесённое окно не
    /// едет вместе со столами: оно остаётся на экране, где было.
    fn move_window(&mut self, id: WindowId, to: WorkspaceId);
    fn set_floating(&mut self, id: WindowId, floating: bool);
    /// Метка окна для `alchemist msg windows` и панелей: `pin`, `scratch`.
    fn mark(&mut self, id: WindowId, mark: &str, on: bool);
    /// Запустить команду через `sh -c`.
    fn spawn(&mut self, command: &str);

    // ── Время и сеанс ──
    /// Позвать `Extension::timer(token)` через `after`. Таймеры одного
    /// дополнения различаются `token`.
    fn timer(&mut self, after: Duration, token: u64);
    /// Сколько времени человек ничего не делал.
    fn idle_for(&self) -> Duration;
    /// Программа просит не засыпать: идёт видео или звонок (idle-inhibit).
    fn idle_inhibited(&self) -> bool;
    /// Сеанс заблокирован (ext-session-lock).
    fn is_locked(&self) -> bool;
    /// Погасить мониторы; любой ввод зажжёт их снова.
    fn screen_off(&mut self);
}

/// Дополнение. Всё, кроме `action`, по умолчанию ничего не делает.
pub trait Extension {
    /// Таблица плагина в конфиге поменялась на ходу. `Err` — оставить
    /// прежние настройки.
    fn configure(&mut self, _settings: &Settings) -> Result<(), String> {
        Ok(())
    }

    /// Действие из `[binds]` или `alchemist msg action`: имя из
    /// `Plugin::with_actions` и остаток строки после него.
    fn action(&mut self, name: &str, args: &str, core: &mut dyn Core);

    /// Новое окно, ещё не на столе. `rules` — ключи из подошедших
    /// `[[rules]]`, которых не знает ядро (`Plugin::with_rule_keys`).
    fn window_opened(
        &mut self,
        _window: &WindowInfo,
        _rules: &Settings,
        _core: &mut dyn Core,
    ) -> Opened {
        Opened::default()
    }

    /// Окно ушло со стола `from`: закрылось (`gone`) или его перенесли.
    fn window_left(
        &mut self,
        _id: WindowId,
        _from: WorkspaceId,
        _gone: bool,
        _core: &mut dyn Core,
    ) {
    }

    /// Плавающее окно передвинули или сменили ему размер: мышью или
    /// клавишами. `place` — где оно теперь, от ближайших краёв.
    fn window_placed(&mut self, _window: &WindowInfo, _place: Place, _core: &mut dyn Core) {}

    /// Окно стало плавающим или вернулось в макет.
    fn window_floating(&mut self, _id: WindowId, _floating: bool, _core: &mut dyn Core) {}

    /// Монитор сменил открытый стол `from` на `to`, анимация ещё не
    /// началась.
    fn workspace_switching(
        &mut self,
        _monitor: &str,
        _from: WorkspaceId,
        _to: WorkspaceId,
        _core: &mut dyn Core,
    ) {
    }

    /// Клавиша без сочетания, до того как её получит окно. `true` —
    /// забрать: окно её не получит, а ядро позовёт `key_taken`. Здесь
    /// только решить: просить ядро можно в `key_taken`.
    fn key(&mut self, _key: &Key, _core: &dyn Core) -> bool {
        false
    }

    fn key_taken(&mut self, _key: &Key, _core: &mut dyn Core) {}

    /// Щелчок мимо окон: по пустому месту или по затемнённому столу.
    /// `true` — забрать щелчок.
    fn click(&mut self, _monitor: &str, _at: Point, _core: &mut dyn Core) -> bool {
        false
    }

    /// Композитор запустился: мониторы есть, цикл событий идёт. Здесь
    /// заводят первые таймеры.
    fn started(&mut self, _core: &mut dyn Core) {}

    /// Сработал таймер из `Core::timer`.
    fn timer(&mut self, _token: u64, _core: &mut dyn Core) {}

    /// Человек что-то сделал (мышь, клавиатура) — не чаще раза в секунду. И
    /// когда программа перестала запрещать сон.
    fn input(&mut self, _core: &mut dyn Core) {}

    /// Окно на столе, которого не видно и который не принадлежит ни одному
    /// монитору, просит внимания (xdg-activation). `true` — показал.
    fn reveal(&mut self, _ws: WorkspaceId, _core: &mut dyn Core) -> bool {
        false
    }
}
