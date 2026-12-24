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

use std::{path::Path, time::Duration};

use crate::{
    Decorated, Effect, Hint, Input, Insets, Modifiers, Ornament, Place, Point, Rect, Settings,
    Size, TabBar, Transition, View, WindowId, WindowInfo,
};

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

/// На что программа просит разрешения.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Permission {
    /// Снимать экран: снимок, запись, трансляция.
    Screen,
}

/// Программа хочет того, чего ей не дали в `[permissions]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    /// Номер для ответа ([`Core::answer_permission`]).
    pub id: u64,
    pub what: Permission,
    /// Имя исполняемого файла; `None` — не узнать.
    pub program: Option<String>,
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
    /// Запустить команду через `sh -c` и дождаться её слов: когда закончит,
    /// ядро позовёт [`Extension::finished`] с тем же `token`. `args` — слова
    /// после команды, оболочка их не разбирает: в них можно класть что угодно.
    fn run(&mut self, _command: &str, _args: &[&str], _token: u64) {}
    /// Оборвать запущенное через [`Core::run`]: `finished` о нём не будет.
    fn stop(&mut self, _token: u64) {}
    /// Ответить на [`Extension::permission_asked`]. Разрешение — до
    /// отключения программы; отказ — на этот раз.
    fn answer_permission(&mut self, _id: u64, _allow: bool) {}
    /// Записать ключ своей таблицы в Соль: выбор человека переживёт
    /// перезапуск, а придёт обычным путём, через `configure`.
    fn remember(&mut self, _key: &str, _value: &str) -> Result<(), String> {
        Err("ядро не умеет запоминать".into())
    }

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

    // Дальше — для видов (view.rs). У этих методов есть пустые ответы по
    // умолчанию: новые просьбы не ломают подделки ядра в тестах плагинов.

    // ── Мониторы и окна для вида ──
    /// Мониторы по порядку.
    fn monitors(&self) -> Vec<String> {
        Vec::new()
    }
    /// Размер монитора в логических пикселях: вид рисуется на нём.
    fn monitor_size(&self, _monitor: &str) -> Option<Size> {
        None
    }
    /// На мониторе есть обои: `Element::Wallpaper` что-то нарисует.
    fn has_wallpaper(&self, _monitor: &str) -> bool {
        false
    }
    /// Столы монитора по номерам (1–9).
    fn workspaces(&self, _monitor: &str) -> Vec<WorkspaceId> {
        Vec::new()
    }
    /// Место для окон стола (монитор без панелей), в координатах его
    /// монитора.
    fn workspace_area(&self, _ws: WorkspaceId) -> Option<Rect> {
        None
    }
    /// Где макет ставит окна стола, в координатах `workspace_area`: снизу
    /// вверх, только видимые макетом. Окна вне экрана — тоже, за краем.
    /// Окно ещё едет на новое место (анимация `move`) — там, где его видно
    /// сейчас.
    fn window_rects(&mut self, _ws: WorkspaceId) -> Vec<(WindowId, Rect)> {
        Vec::new()
    }
    fn window_info(&self, _id: WindowId) -> Option<WindowInfo> {
        None
    }
    /// Размер окна без теней.
    fn window_size(&self, _id: WindowId) -> Option<Size> {
        None
    }
    /// Все окна по тому, как давно у них был фокус: сначала последнее.
    fn recent_windows(&self) -> Vec<WindowId> {
        Vec::new()
    }
    /// Полоски вкладок стола, в координатах `workspace_area`.
    fn tab_bars(&mut self, _ws: WorkspaceId) -> Vec<TabBar> {
        Vec::new()
    }

    // ── Что сделать для вида ──
    /// Показать окно и дать ему фокус: его монитор, его стол.
    fn activate_window(&mut self, _id: WindowId) {}
    /// Открыть стол на его мониторе.
    fn show_workspace(&mut self, _ws: WorkspaceId) {}
    /// Попросить окно закрыться.
    fn close_window(&mut self, _id: WindowId) {}

    // ── Перенос мышью в виде, как Mod+мышью ──
    /// Вынуть окно из макета, чтобы тащить его: соседи сдвигаются, в
    /// `window_rects` его больше нет. Плавающее и закрывшее стол не
    /// вынимаются — `false`.
    fn lift_window(&mut self, _id: WindowId) -> bool {
        false
    }
    /// Вынутое окно — обратно на его стол (перенос отменили).
    fn unlift_window(&mut self, _id: WindowId) {}
    /// Куда макет стола `ws` поставит вынутое окно, если бросить его в `at`
    /// (координаты `workspace_area`).
    fn drop_hint(&mut self, _ws: WorkspaceId, _at: Point) -> Option<Hint> {
        None
    }
    /// Бросить окно на стол `ws` в точку `at` (координаты `workspace_area`):
    /// макет ставит его туда — в колонку, вкладкой, между окнами, как
    /// Mod+мышью. Плавающее встаёт левым верхним углом в `corner`.
    fn drop_window(&mut self, _id: WindowId, _ws: WorkspaceId, _at: Point, _corner: Point) {}
    /// Следить за файлом (его может ещё не быть, папка должна быть):
    /// поменяется — `Extension::file_changed`.
    fn watch_file(&mut self, _path: &Path) {}
    /// Вид поменялся: нарисовать кадр.
    fn redraw(&mut self) {}

    // ── Ввод ──
    /// Взять себе клавиатуру и мышь: всё пойдёт в `Extension::grabbed`, окна
    /// ничего не получат, сочетания не работают (кроме Ctrl+Alt+F1…F12).
    /// Под блокировкой ввод у неё, после — снова у дополнения.
    fn grab_input(&mut self) {}
    /// Вернуть ввод: фокус — окну, у которого он был.
    fn release_input(&mut self) {}
    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }
    /// Монитор под курсором и точка на нём.
    fn pointer(&self) -> Option<(String, Point)> {
        None
    }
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

    /// Плагин выключают на ходу (`plugins` в конфиге или Соли). Окна со
    /// столов дополнения ядро вернёт само, захват ввода снимет само; своё —
    /// открытый вид, отметки окон, запущенное — убрать здесь. После этого
    /// дополнения нет, его таймеры не сработают. Включат снова — будет
    /// новое, с `started`.
    fn stopping(&mut self, _core: &mut dyn Core) {}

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

    /// Что нарисовать на мониторе в этом кадре; `None` — ничего. Ядро
    /// спрашивает перед каждым кадром, поэтому здесь только описывают: ввод
    /// не берут и окна не двигают.
    fn view(&mut self, _monitor: &str, _core: &mut dyn Core) -> Option<View> {
        None
    }

    /// Сколько места украшениям вокруг окна: макет отдаёт его вместе с окном,
    /// а окно получает остальное. У плавающего украшения — снаружи. Ядро
    /// спрашивает после запуска, `configure` и `file_changed`.
    fn insets(&self) -> Insets {
        Insets::default()
    }

    /// Украшения окна в этом кадре, снизу вверх, поверх самого окна. Ядро
    /// спрашивает перед каждым кадром о каждом видном окне: тяжёлое (текст)
    /// держите готовым. Окно во весь экран не украшают.
    fn decorate(&mut self, _window: &Decorated) -> Vec<Ornament> {
        Vec::new()
    }

    /// Украшения ещё движутся: после `decorate` нужен следующий кадр.
    fn decorations_move(&self) -> bool {
        false
    }

    /// Появляется или исчезает окно, слой поверх окон или его меню. Ядро
    /// спрашивает с `elapsed = 0`, и если есть ответ — каждый кадр, пока он
    /// есть; `None` в первый раз — «не моё»: обычная анимация, потом —
    /// «кончилось».
    fn transition(&mut self, _transition: &Transition) -> Option<Effect> {
        None
    }

    /// Программа хочет того, чего ей не дали в `[permissions]`. `true` —
    /// дополнение ответит через [`Core::answer_permission`], сразу или когда
    /// спросит человека; программа тем временем ждёт. Никто не взялся —
    /// отказ.
    fn permission_asked(&mut self, _request: &PermissionRequest, _core: &mut dyn Core) -> bool {
        false
    }

    /// Программа ушла или передумала: отвечать на вопрос `id` уже некому.
    fn permission_withdrawn(&mut self, _id: u64, _core: &mut dyn Core) {}

    /// Закончилась команда из [`Core::run`]: что она написала в stdout.
    /// `None` — не запустилась или вышла с ошибкой.
    fn finished(&mut self, _token: u64, _output: Option<&str>, _core: &mut dyn Core) {}

    /// Поменялся файл из `Core::watch_file`. После этого ядро разложит окна
    /// заново.
    fn file_changed(&mut self, _core: &mut dyn Core) {}

    /// Ввод, взятый `Core::grab_input`.
    fn grabbed(&mut self, _input: &Input, _core: &mut dyn Core) {}
}
