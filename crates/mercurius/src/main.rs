//! `mercurius` — программы на Mercurius в одном бинаре, как busybox: одна
//! копия кода на диске и в памяти. Роли: `bar` (панель), `launcher`,
//! `wallpaper` (обои), `notify` (уведомления), `osd` (громкость и яркость),
//! `settings` (настройки),
//! `lock` (экран блокировки), `askpass` (окно пароля), `polkit` (агент
//! polkit на том же окне), `demo` и `gallery`.

#[cfg(any(feature = "bar", feature = "launcher", feature = "settings"))]
mod alchemist;
#[cfg(feature = "askpass")]
mod askpass;
#[cfg(any(feature = "bar", feature = "osd", feature = "settings-sound"))]
mod audio;
#[cfg(feature = "bar")]
mod bar;
#[cfg(any(
    feature = "bar",
    feature = "wallpaper",
    feature = "notify",
    feature = "lock"
))]
mod clock;
#[cfg(feature = "launcher")]
mod launcher;
#[cfg(any(feature = "askpass", feature = "polkit", feature = "permission"))]
mod lines;
#[cfg(feature = "lock")]
mod lock;
#[cfg(any(feature = "bar-media", feature = "lock-media"))]
mod media;
#[cfg(feature = "notify")]
mod notify;
#[cfg(feature = "osd")]
mod osd;
#[cfg(any(feature = "askpass", feature = "polkit"))]
mod password;
#[cfg(feature = "permission")]
mod permission;
#[cfg(feature = "polkit")]
mod polkit;
#[cfg(any(
    all(feature = "bar-cards", feature = "bar-battery"),
    feature = "settings-power"
))]
mod power;
#[cfg(any(feature = "lock", feature = "askpass", feature = "polkit"))]
mod secret;
#[cfg(feature = "settings")]
mod settings;
#[cfg(any(feature = "wallpaper-art", feature = "lock"))]
mod sign;
#[cfg(feature = "lock-sleep")]
mod sleep;
#[cfg(feature = "wallpaper")]
mod wallpaper;

use std::path::PathBuf;

use anyhow::{Result, bail};
use mercurius::{
    layout::Group,
    shell::{PanelSpec, WindowSpec, run_panel, run_window},
    theme::{Rgba, ThemeSource},
    ui::Ui,
    widget::Response,
    widgets::{
        Button, Checkbox, Chip, Choice, DropZone, Icon, Label, List, ListItem, Progress, Slider,
        TextInput, Toggle,
    },
};

const HELP: &str = "\
mercurius — виджеты для Wayland

  mercurius launcher [toggle|show|hide] [--query СТРОКА]
                                            лаунчер: открыть или закрыть
                                            (у демона, если он запущен)
  mercurius launcher --daemon               демон лаунчера: держится
                                            спрятанным, открывается сразу
  mercurius bar                             панель на каждом мониторе
  mercurius wallpaper                       обои на каждом мониторе
  mercurius notify                          сервер уведомлений
  mercurius notify send ЗАГОЛОВОК [ТЕКСТ]   прислать уведомление
  mercurius notify dismiss                  закрыть все
  mercurius notify dnd [on|off|toggle]      не беспокоить
  mercurius notify center [open|close|toggle]  центр уведомлений
  mercurius settings                        приложение настроек: выбор
                                            пишется в Соль, применяется
                                            сразу
  mercurius osd                             указатель громкости и яркости
  mercurius osd volume up|down|mute         громкость (с картинкой, если
  mercurius osd brightness up|down          служба osd запущена) и яркость
  mercurius lock                            запереть сеанс: экран блокировки
                                            на каждом мониторе, пароль — PAM
                                            (служба mercurius-lock); --ready —
                                            строчка в stdout, когда заперто
  mercurius sleep-lock                      запирать перед любым сном
                                            (служба: ждёт сигнала logind)
  mercurius askpass [ТЕКСТ]                 окно пароля для sudo -A
                                            (SUDO_ASKPASS): ответ — в stdout
  mercurius polkit                          агент polkit: окно пароля, когда
                                            программе нужно разрешение
                                            (смонтировать диск, править сеть)
  mercurius permission screen [ПРОГРАММА]   вопрос «пустить ли к экрану»:
                                            once, always или deny — в stdout
                                            (его задаёт плагин ask Alchemist)

  mercurius demo [--theme ПУТЬ] [--bottom]   панель-образец: кнопка, поле,
                                             ползунок, перетаскивание (хоть
                                             между двумя панелями: вверху и
                                             --bottom)

  mercurius gallery [--theme ПУТЬ]          окно со всеми виджетами

Клавиатура — щёлкнуть по панели: Tab и Shift+Tab ведут фокус, Enter и
пробел нажимают, стрелки двигают ползунок, Ctrl+C у фишки и Ctrl+V у места
делают то же, что перетаскивание.

Тема складывается из слоёв: встроенная → /etc/xdg/mercurius/theme.toml →
~/.config/mercurius/theme.toml (или --theme) → выбор из интерфейса (Соль,
sal/mercurius.nix). Поменяли любой слой — программы перерисуются сами.
Образец темы — theme.toml в исходниках. Настройки панели, лаунчера, обоев,
уведомлений, указателя и блокировки — такими же слоями: bar.toml,
launcher.toml, wallpaper.toml, notify.toml, osd.toml, lock.toml, а в Соли —
разделы с теми же именами:
sal set mercurius wallpaper.art.style orrery.";

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // Без запущенного диктора шины доступности нет — это не беда.
                .unwrap_or_else(|_| "warn,zbus=error".into()),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let role = args.next();
    let mut theme = None;
    let mut bottom = false;
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--theme" => theme = args.next().map(PathBuf::from),
            "--bottom" => bottom = true,
            _ => rest.push(arg),
        }
    }
    match role.as_deref() {
        #[cfg(feature = "launcher")]
        Some("launcher") => return launcher::main(&rest, theme),
        #[cfg(feature = "bar")]
        Some("bar") => return bar::main(&rest, theme),
        #[cfg(feature = "wallpaper")]
        Some("wallpaper") => return wallpaper::main(&rest, theme),
        #[cfg(feature = "notify")]
        Some("notify") => return notify::main(&rest, theme),
        #[cfg(feature = "osd")]
        Some("osd") => return osd::main(&rest, theme),
        #[cfg(feature = "settings")]
        Some("settings") => return settings::main(&rest, theme),
        #[cfg(feature = "lock")]
        Some("lock") => return lock::main(&rest, theme),
        #[cfg(feature = "lock-sleep")]
        Some("sleep-lock") => return sleep::main(&rest, theme),
        #[cfg(feature = "askpass")]
        Some("askpass") => return askpass::main(&rest, theme),
        #[cfg(feature = "permission")]
        Some("permission") => return permission::main(&rest, theme),
        #[cfg(feature = "polkit")]
        Some("polkit") => return polkit::main(&rest, theme),
        _ => {}
    }
    if let Some(other) = rest.first() {
        bail!("непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme);
    match role.as_deref() {
        Some("demo") => demo(Ui::new(source.load()?, "Mercurius").follow(source), bottom),
        Some("gallery") => gallery(Ui::new(source.load()?, "Mercurius: виджеты").follow(source)),
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => bail!("роли «{other}» нет; см. mercurius --help"),
    }
}

fn demo(mut ui: Ui, bottom: bool) -> Result<()> {
    ui.push(Label::new("title", "☿ Mercurius"))
        .push(Button::new("hello", "Нажми"))
        .push(Label::new("count", "нажато: 0").muted())
        .push(TextInput::new("name", "как вас зовут?"))
        .push(Chip::new("drag", if bottom { "снизу" } else { "сверху" }))
        .push(DropZone::new("drop", "брось сюда"))
        .push(Slider::new("volume", "Громкость", 0.5))
        .push(Label::new("value", "50%").muted().reserve("100%"));
    let mut presses = 0;
    let on = Box::new(
        move |ui: &mut Ui, id: &str, response: Response| match (id, response) {
            ("hello", Response::Clicked) => {
                presses += 1;
                if let Some(label) = ui.get_mut::<Label>("count") {
                    label.set_text(format!("нажато: {presses}"));
                }
            }
            ("name", Response::Submitted(name)) => {
                let name = name.trim();
                if let Some(label) = ui.get_mut::<Label>("title") {
                    label.set_text(if name.is_empty() {
                        "☿ Mercurius".into()
                    } else {
                        format!("☿ привет, {name}")
                    });
                }
            }
            ("volume", Response::Changed(v)) => {
                if let Some(label) = ui.get_mut::<Label>("value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
            }
            _ => {}
        },
    );
    run_panel(
        PanelSpec {
            namespace: "mercurius-demo".into(),
            height: 40,
            bottom,
        },
        ui,
        on,
    )
}

/// Акценты на выбор в карточке «Вид».
const ACCENTS: [(&str, &str); 4] = [
    ("золото", "#c9a43a"),
    ("лазурь", "#7aa2f7"),
    ("мята", "#73c991"),
    ("роза", "#e06c9f"),
];
const SIZES: [i64; 4] = [12, 13, 15, 17];

/// Ближайший акцент из набора: свой цвет из конфига подсветит похожий, а
/// точный покажет надпись рядом.
fn nearest_accent(color: Rgba) -> usize {
    let distance = |hex: &str| {
        let a = Rgba::parse(hex).unwrap_or_default().0;
        (0..3)
            .map(|i| (i32::from(a[i]) - i32::from(color.0[i])).pow(2))
            .sum::<i32>()
    };
    (0..ACCENTS.len())
        .min_by_key(|&i| distance(ACCENTS[i].1))
        .unwrap_or(0)
}

fn nearest_size(size: f32) -> usize {
    (0..SIZES.len())
        .min_by(|&a, &b| {
            let off = |i: usize| (SIZES[i] as f32 - size).abs();
            off(a).total_cmp(&off(b))
        })
        .unwrap_or(1)
}

fn hex(color: Rgba) -> String {
    let [r, g, b, _] = color.0;
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn motion_on(ui: &Ui) -> bool {
    (ui.theme.motion.get("default"))
        .and_then(|layer| layer.enabled)
        .unwrap_or(true)
}

/// Карточка «Вид» показывает тему, какая она сейчас: после правки в Соли
/// (здесь, в другой программе, `sal set`) или нового конфига.
fn show_look(ui: &mut Ui) {
    let accent = ui.theme.colors.accent;
    let size = nearest_size(ui.theme.font.size);
    let motion = motion_on(ui);
    if let Some(choice) = ui.get_mut::<Choice>("accent")
        && choice.selected() != nearest_accent(accent)
    {
        choice.set_selected(nearest_accent(accent));
    }
    if let Some(label) = ui.get_mut::<Label>("accent-hex") {
        label.set_text(hex(accent));
    }
    if let Some(choice) = ui.get_mut::<Choice>("font-size")
        && choice.selected() != size
    {
        choice.set_selected(size);
    }
    if let Some(toggle) = ui.get_mut::<Toggle>("motion")
        && toggle.is_on() != motion
    {
        toggle.set(motion);
    }
}

/// Окно со всеми виджетами: посмотреть, потрогать, проверить тему.
fn gallery(ui: Ui) -> Result<()> {
    let files = [
        ("Документы", "folder-documents-symbolic", "12 файлов"),
        ("Загрузки", "folder-download-symbolic", "3 файла"),
        ("Музыка", "folder-music-symbolic", "240 файлов"),
        ("Изображения", "folder-pictures-symbolic", "58 файлов"),
        ("README.md", "text-x-generic-symbolic", "4 КБ"),
        ("заметки.txt", "text-x-generic-symbolic", "1 КБ"),
        ("закат.png", "image-x-generic-symbolic", "2,1 МБ"),
        ("песня.flac", "audio-x-generic-symbolic", "31 МБ"),
        ("доклад.mkv", "video-x-generic-symbolic", "700 МБ"),
        ("диск.img", "drive-harddisk-symbolic", "4 ГБ"),
    ];
    let all: Vec<ListItem> = files
        .iter()
        .map(|(name, icon, detail)| ListItem::new(name).icon(icon).detail(detail))
        .collect();

    let values = sal::Values::open("mercurius").ok();
    let locked = |key: &str| values.as_ref().and_then(|v| v.locked(key).ok().flatten());
    let accent = ui.theme.colors.accent;
    let size = ui.theme.font.size;
    let mut ui = ui.root(Group::column().padding(16.0).gap(12.0));
    let motion = motion_on(&ui);
    ui.row(|ui| {
        ui.push(Label::new("title", "☿ Виджеты Mercurius"))
            .spacer()
            .push(Label::new("status", "").muted());
    });
    ui.group(Group::column().card(), |ui| {
        ui.row(|ui| {
            ui.push(Button::new("plain", "Кнопка"))
                .push(Button::new("save", "Сохранить").icon("document-save-symbolic"))
                .push(Button::icon_only(
                    "settings",
                    "emblem-system-symbolic",
                    "Настройки",
                ))
                .spacer()
                .push(
                    Label::new("clicks", "нажата: 0")
                        .muted()
                        .reserve("нажата: 99"),
                );
        });
        ui.separator();
        ui.row(|ui| {
            ui.push(Icon::named("wifi-icon", "network-wireless-symbolic"))
                .push(Label::new("wifi-label", "Wi-Fi"))
                .spacer()
                .push(Toggle::new("wifi", "Wi-Fi", true));
        });
        ui.row(|ui| {
            ui.push(Icon::named("bt-icon", "bluetooth-active-symbolic"))
                .push(Label::new("bt-label", "Bluetooth"))
                .spacer()
                .push(Toggle::new("bt", "Bluetooth", false));
        });
        ui.push(Checkbox::new("remember", "Запомнить выбор", true));
        ui.separator();
        ui.row(|ui| {
            ui.push(Label::new("layout-label", "Макет"))
                .spacer()
                .push(Choice::new(
                    "layout",
                    "Макет",
                    &["scrolling", "tiling", "floating"],
                    0,
                ));
        });
        ui.row(|ui| {
            ui.push(Icon::named("volume-icon", "audio-volume-medium-symbolic"))
                .push(Slider::new("volume", "Громкость", 0.5))
                .push(Label::new("volume-value", "50%").muted().reserve("100%"));
        });
        ui.row(|ui| {
            ui.push(Icon::named("disk-icon", "drive-harddisk-symbolic"))
                .push(Progress::new("disk", "Занято на диске", 0.62))
                .push(Label::new("disk-value", "62%").muted().reserve("100%"));
        });
    });
    // Вид — общий у всех программ Mercurius: выбор уходит в Соль, и тема
    // меняется сразу везде. Что задано в конфиге руками, здесь только видно.
    ui.group(Group::column().card(), |ui| {
        ui.row(|ui| {
            ui.push(Label::new("look-title", "Вид у всех программ"))
                .spacer()
                .push(Button::new("look-reset", "Как в конфиге"));
        });
        ui.row(|ui| {
            ui.push(Label::new("accent-label", "Акцент")).spacer();
            match locked("colors.accent") {
                Some(at) => ui.push(Label::new("accent-locked", &format!("задан в {at}")).muted()),
                None => ui
                    .push(
                        Label::new("accent-hex", &hex(accent))
                            .muted()
                            .reserve("#000000"),
                    )
                    .push(Choice::new(
                        "accent",
                        "Акцент",
                        &ACCENTS.map(|(name, _)| name),
                        nearest_accent(accent),
                    )),
            };
        });
        ui.row(|ui| {
            ui.push(Label::new("size-label", "Размер текста")).spacer();
            match locked("font.size") {
                Some(at) => ui.push(Label::new("size-locked", &format!("задан в {at}")).muted()),
                None => ui.push(Choice::new(
                    "font-size",
                    "Размер текста",
                    &SIZES
                        .map(|s| s.to_string())
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    nearest_size(size),
                )),
            };
        });
        ui.row(|ui| {
            ui.push(Label::new("motion-label", "Анимации")).spacer();
            match locked("motion.default.enabled") {
                Some(at) => ui.push(Label::new("motion-locked", &format!("заданы в {at}")).muted()),
                None => ui.push(Toggle::new("motion", "Анимации", motion)),
            };
        });
    });
    ui.group(Group::column().card().grow(), |ui| {
        ui.push(TextInput::new("search", "поиск по файлам").grow())
            .push(List::new("files", "Файлы", all.clone()));
    });

    let mut clicks = 0;
    let mut shown = all.clone();
    let on = Box::new(move |ui: &mut Ui, id: &str, response: Response| {
        let status = |ui: &mut Ui, text: String| {
            if let Some(label) = ui.get_mut::<Label>("status") {
                label.set_text(text);
            }
        };
        // Выбор — в Соль; тему перечитает слежка за её файлом, как и у
        // всех остальных программ.
        let save = |ui: &mut Ui, key: &str, value: sal::Value| {
            let result = match &values {
                Some(values) => values.set(key, &value).map_err(|e| e.to_string()),
                None => Err("Соль недоступна".into()),
            };
            if let Err(e) = result
                && let Some(label) = ui.get_mut::<Label>("status")
            {
                label.set_text(format!("не сохранить: {e}"));
            }
        };
        match (id, response) {
            (_, Response::ThemeChanged) => show_look(ui),
            ("accent", Response::Selected(i)) => save(ui, "colors.accent", ACCENTS[i].1.into()),
            ("font-size", Response::Selected(i)) => save(ui, "font.size", SIZES[i].into()),
            ("motion", Response::Toggled(on)) => save(ui, "motion.default.enabled", on.into()),
            ("look-reset", Response::Clicked) => {
                if let Some(values) = &values
                    && let Err(e) = mercurius::theme::forget(values)
                {
                    status(ui, format!("не сбросить: {e}"));
                }
            }
            ("plain", Response::Clicked) => {
                clicks += 1;
                if let Some(label) = ui.get_mut::<Label>("clicks") {
                    label.set_text(format!("нажата: {clicks}"));
                }
            }
            (_, Response::Clicked) => status(ui, format!("нажата «{id}»")),
            ("volume", Response::Changed(v)) => {
                let icon = match v {
                    v if v <= 0.0 => "audio-volume-muted-symbolic",
                    v if v < 0.34 => "audio-volume-low-symbolic",
                    v if v < 0.67 => "audio-volume-medium-symbolic",
                    _ => "audio-volume-high-symbolic",
                };
                if let Some(i) = ui.get_mut::<Icon>("volume-icon") {
                    i.set_name(icon);
                }
                if let Some(label) = ui.get_mut::<Label>("volume-value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
                // Полоса повторяет громкость: видно, как она подъезжает.
                if let Some(p) = ui.get_mut::<Progress>("disk") {
                    p.set(v);
                }
                if let Some(label) = ui.get_mut::<Label>("disk-value") {
                    label.set_text(format!("{:.0}%", v * 100.0));
                }
            }
            (_, Response::Toggled(on)) => {
                status(ui, format!("{id}: {}", if on { "вкл" } else { "выкл" }));
            }
            ("layout", Response::Selected(i)) => {
                let name = ["scrolling", "tiling", "floating"][i];
                status(ui, format!("макет: {name}"));
            }
            ("search", Response::Edited(text)) => {
                let needle = text.to_lowercase();
                shown = all
                    .iter()
                    .filter(|item| item.text.to_lowercase().contains(&needle))
                    .cloned()
                    .collect();
                if let Some(list) = ui.get_mut::<List>("files") {
                    list.set_items(shown.clone());
                }
            }
            ("files", Response::Selected(i)) => {
                status(ui, format!("выбрано: {}", shown[i].text));
            }
            ("files", Response::Activated(i)) => {
                status(ui, format!("открыто: {}", shown[i].text));
            }
            _ => {}
        }
    });
    run_window(
        WindowSpec {
            title: "Mercurius: виджеты".into(),
            app_id: "mercurius-gallery".into(),
            width: 560,
            height: 820,
        },
        ui,
        on,
    )
}
