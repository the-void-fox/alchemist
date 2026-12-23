//! Окно пароля (`mercurius askpass ТЕКСТ`): для программ, которым нужен
//! пароль без терминала, — `sudo -A` через `SUDO_ASKPASS`. Набранное уходит в
//! stdout одной строкой, как ждёт sudo; Esc — выход с кодом 1. Клавиатура,
//! пока окно открыто, вся его.

use std::{cell::Cell, io::Write, os::fd::AsFd, path::PathBuf, rc::Rc};

use anyhow::Result;
use mercurius::{
    layout::{Align, Group},
    shell::{LayerSpec, Program, Shell, Spec, SurfaceId, run},
    text::TextStyle,
    theme::ThemeSource,
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Button, Label},
};

use crate::secret::{Secret, wipe};

const WIDTH: u32 = 420;
const HEIGHT: u32 = 236;
/// Больше ромбов не показываем: длину пароля знать незачем.
const DOTS: usize = 24;
/// Длиннее просьба не поместится.
const REASON: usize = 48;

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let answered = Rc::new(Cell::new(false));
    let askpass = Askpass {
        reason: reason(&args.join(" ")),
        secret: Secret::new(),
        surface: None,
        answered: answered.clone(),
    };
    run(askpass, theme, Some(source))?;
    if !answered.get() {
        // Отказ, а не ошибка: слова за нас скажет sudo.
        std::process::exit(1);
    }
    Ok(())
}

/// Зачем пароль, одной строкой. Свой «[sudo] password for …:» sudo пишет для
/// терминала: в окне и так видно, что это пароль.
fn reason(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches(':');
    if text.is_empty() || text.starts_with("[sudo]") {
        return "Нужны права администратора".into();
    }
    if text.chars().count() <= REASON {
        return text.into();
    }
    let start: String = text.chars().take(REASON - 1).collect();
    format!("{}…", start.trim_end())
}

struct Askpass {
    reason: String,
    secret: Secret,
    surface: Option<SurfaceId>,
    answered: Rc<Cell<bool>>,
}

impl Askpass {
    fn build(&self, shell: &Shell) -> Ui {
        let plate = Group::column().gap(14.0).padding(24.0).card().outline();
        let mut ui = Ui::new(shell.theme().clone(), "Пароль")
            .transparent()
            .root(plate);
        ui.group(Group::row().gap(12.0).align(Align::Center), |ui| {
            ui.push(Label::new("sign", "🜔").style(TextStyle::SYMBOL.scale(1.4)))
                .push(Label::new("reason", &self.reason).strong().shrink());
        });
        ui.push(Label::new("dots", "").style(TextStyle::SYMBOL).reserve("◆"));
        ui.separator();
        ui.push(
            Label::new("hint", "")
                .style(TextStyle::LABEL)
                .faint()
                .reserve("caps lock"),
        );
        ui.spacer();
        ui.group(Group::row().gap(12.0), |ui| {
            ui.spacer();
            ui.push(Button::new("cancel", "Отмена"))
                .push(Button::new("ok", "Применить"));
        });
        ui
    }

    /// Ромбы и подсказка: раскладка — чтобы не гадать, почему не подходит.
    fn show(&self, shell: &mut Shell) {
        let mut hint = Vec::new();
        if shell.caps_lock() {
            hint.push("caps lock".to_owned());
        }
        if shell.keyboard_layouts() > 1 {
            hint.extend(shell.keyboard_layout().map(str::to_lowercase));
        }
        if self.secret.is_empty() {
            hint.push("введите пароль".into());
        }
        let dots = vec!["◆"; self.secret.chars().min(DOTS)].join(" ");
        let Some(ui) = self.surface.and_then(|id| shell.ui(id)) else {
            return;
        };
        if let Some(label) = ui.get_mut::<Label>("dots") {
            label.set_text(dots);
        }
        if let Some(label) = ui.get_mut::<Label>("hint") {
            label.set_text(hint.join(" · "));
        }
    }

    fn answer(&mut self, shell: &mut Shell) {
        if self.secret.is_empty() {
            return;
        }
        // Мимо буфера stdout: в нём остался бы пароль.
        let mut line = Vec::with_capacity(self.secret.as_bytes().len() + 1);
        line.extend_from_slice(self.secret.as_bytes());
        line.push(b'\n');
        let sent = std::io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| std::fs::File::from(fd).write_all(&line));
        wipe(&mut line);
        self.secret.clear();
        match sent {
            Ok(()) => self.answered.set(true),
            Err(e) => tracing::warn!("пароль не передать: {e}"),
        }
        shell.exit();
    }
}

impl Program for Askpass {
    fn start(&mut self, shell: &mut Shell) {
        let ui = self.build(shell);
        let spec = LayerSpec::popup("mercurius-askpass", WIDTH, HEIGHT);
        match shell.open(Spec::Layer(spec), ui) {
            Ok(id) => self.surface = Some(id),
            Err(e) => {
                tracing::warn!("окно пароля не открыть: {e:#}");
                shell.exit();
                return;
            }
        }
        let motion = shell.theme().motion("askpass", "open", "askpass");
        let now = shell.now();
        if let Some(ui) = self.surface.and_then(|id| shell.ui(id)) {
            ui.appear("askpass", None, 8.0, &motion, now);
        }
        self.show(shell);
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, id: &str, response: Response) {
        match (id, response) {
            ("ok", Response::Clicked) => self.answer(shell),
            ("cancel", Response::Clicked) => shell.exit(),
            _ => {}
        }
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        match key.name {
            KeyName::Escape => shell.exit(),
            KeyName::Enter => self.answer(shell),
            KeyName::Backspace if key.mods.ctrl => self.secret.clear(),
            KeyName::Backspace => {
                self.secret.pop();
            }
            _ => {
                if let Some(text) = key.typed() {
                    self.secret.push_str(text);
                }
            }
        }
        self.show(shell);
        true
    }

    fn keyboard_changed(&mut self, shell: &mut Shell) {
        self.show(shell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_is_one_short_line() {
        assert_eq!(
            reason("Применить  новую\nсистему:"),
            "Применить новую систему"
        );
        assert_eq!(reason(""), "Нужны права администратора");
        assert_eq!(
            reason("[sudo] password for user: "),
            "Нужны права администратора"
        );
        assert_eq!(reason(&"я".repeat(200)).chars().count(), REASON);
    }
}
