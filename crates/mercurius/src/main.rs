//! `mercurius` — программы на Mercurius в одном бинаре, как busybox: одна
//! копия кода на диске и в памяти. Пока — одна роль, `demo`.

use std::path::PathBuf;

use anyhow::{Result, bail};
use mercurius::{
    dnd::{Chip, DropZone},
    field::TextInput,
    shell::{PanelSpec, run_panel},
    theme::Theme,
    widget::{Button, Label, Response, Slider, Ui},
};

const HELP: &str = "\
mercurius — виджеты для Wayland

  mercurius demo [--theme ПУТЬ] [--bottom]   панель-образец: кнопка, поле,
                                             ползунок, перетаскивание (хоть
                                             между двумя панелями: вверху и
                                             --bottom)

Клавиатура — щёлкнуть по панели: Tab и Shift+Tab ведут фокус, Enter и
пробел нажимают, стрелки двигают ползунок, Ctrl+C у фишки и Ctrl+V у места
делают то же, что перетаскивание.

Тема: ~/.config/mercurius/theme.toml (образец — theme.toml в исходниках).";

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
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--theme" => theme = args.next().map(PathBuf::from),
            "--bottom" => bottom = true,
            other => bail!("непонятный аргумент «{other}»; см. mercurius --help"),
        }
    }
    match role.as_deref() {
        Some("demo") => demo(Theme::load(theme)?, bottom),
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => bail!("роли «{other}» нет; см. mercurius --help"),
    }
}

fn demo(theme: Theme, bottom: bool) -> Result<()> {
    let mut ui = Ui::new(theme, "Mercurius");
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
