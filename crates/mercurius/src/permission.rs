//! Вопрос о доступе (`mercurius permission screen ПРОГРАММА`): программа хочет
//! видеть экран. Ответ — слово в stdout: `once` (пока она работает), `always`
//! или `deny`. Окно открывает плагин `ask` Alchemist, он же ответ и слушает.
//!
//! Окно выскакивает само, и человек может в этот миг печатать. Поэтому
//! кнопка заранее не выбрана: случайные Enter и пробел ничего не разрешат.
//! Esc и закрытие — отказ.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use anyhow::{Result, bail};
use mercurius::{
    layout::{Align, Group},
    shell::{LayerSpec, Program, Shell, Spec, SurfaceId, run},
    text::TextStyle,
    theme::ThemeSource,
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Button, Label},
};

use crate::lines::{cut, wrap};

const WIDTH: u32 = 500;
const HEIGHT: u32 = 226;
const GAP: f64 = 14.0;
/// Знаков в строке вопроса и пояснения.
const TITLE: usize = 42;
const DETAIL: usize = 54;
/// Имя длиннее обрежем: оно не должно вытеснить сам вопрос.
const NAME: usize = 60;

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let program = match args {
        [what] if what == "screen" => None,
        [what, program] if what == "screen" => Some(program.as_str()),
        _ => bail!("permission: нужно «screen [ПРОГРАММА]»; см. mercurius --help"),
    };
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let answer = Rc::new(Cell::new(Answer::Deny));
    let question = Question::new(program, answer.clone());
    run(question, theme, Some(source))?;
    // Окна на экране уже нет: на снимок оно не попадёт.
    println!("{}", answer.get().word());
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Deny,
    Once,
    Always,
}

impl Answer {
    fn word(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Once => "once",
            Self::Always => "always",
        }
    }

    fn of(id: &str) -> Option<Self> {
        [Self::Deny, Self::Once, Self::Always]
            .into_iter()
            .find(|a| a.word() == id)
    }
}

struct Question {
    title: Vec<String>,
    detail: Vec<String>,
    /// Имя известно — есть что запомнить.
    named: bool,
    answer: Rc<Cell<Answer>>,
}

impl Question {
    fn new(program: Option<&str>, answer: Rc<Cell<Answer>>) -> Self {
        let (title, detail) = words(program);
        Self {
            title: wrap(&title, TITLE, 3),
            detail: wrap(&detail, DETAIL, 3),
            named: program.is_some(),
            answer,
        }
    }

    fn open(&self, shell: &mut Shell) -> Result<()> {
        let lines = (self.title.len() + self.detail.len()).saturating_sub(2);
        let height = HEIGHT + (lines as f32 * shell.theme().font.size * 1.7).ceil() as u32;
        let ui = self.build(shell);
        let spec = LayerSpec::popup("mercurius-permission", WIDTH, height);
        let id = shell.open(Spec::Layer(spec), ui)?;
        let motion = shell.theme().motion("permission", "open", "permission");
        let now = shell.now();
        if let Some(ui) = shell.ui(id) {
            ui.appear("permission", None, 8.0, &motion, now);
        }
        Ok(())
    }

    fn build(&self, shell: &Shell) -> Ui {
        let plate = Group::column().gap(GAP).padding(24.0).card().outline();
        let mut ui = Ui::new(shell.theme().clone(), "Доступ к экрану")
            .transparent()
            .root(plate);
        ui.group(Group::row().gap(12.0).align(Align::Center), |ui| {
            ui.push(Label::new("sign", "☿").style(TextStyle::SYMBOL.scale(1.4)));
            ui.group(Group::column().shrinkable().gap(2.0), |ui| {
                for (i, line) in self.title.iter().enumerate() {
                    ui.push(Label::new(&format!("title:{i}"), line).strong().shrink());
                }
            });
        });
        ui.group(Group::column().shrinkable().gap(2.0), |ui| {
            for (i, line) in self.detail.iter().enumerate() {
                let label = Label::new(&format!("detail:{i}"), line);
                ui.push(label.muted().shrink());
            }
        });
        ui.separator();
        ui.push(
            Label::new("hint", "«разрешить» — пока программа работает")
                .style(TextStyle::LABEL)
                .faint()
                .shrink(),
        );
        ui.spacer();
        ui.group(Group::row().gap(12.0), |ui| {
            ui.push(Button::new("deny", "Отказать"));
            ui.spacer();
            if self.named {
                ui.push(Button::new("always", "Разрешить навсегда"));
            }
            ui.push(Button::new("once", "Разрешить"));
        });
        ui
    }
}

/// Вопрос и пояснение. Портал просит не за себя: сказать, за кого.
fn words(program: Option<&str>) -> (String, String) {
    let program = program.map(|name| cut(name, NAME));
    match program.as_deref() {
        Some(name) if name.starts_with("xdg-desktop-portal") => (
            "Портал хочет видеть экран".into(),
            format!(
                "{name}: через него экран показывают браузеры, звонки и OBS. \
                 Что именно показать, он спросит сам."
            ),
        ),
        Some(name) => (
            format!("{name} хочет видеть экран"),
            "Снимок, запись или трансляция всего, что на мониторе.".into(),
        ),
        None => (
            "Неизвестная программа хочет видеть экран".into(),
            "Её имя узнать не удалось, поэтому и запомнить нечего.".into(),
        ),
    }
}

impl Program for Question {
    fn start(&mut self, shell: &mut Shell) {
        if let Err(e) = self.open(shell) {
            tracing::warn!("вопрос не показать: {e:#}");
            shell.exit();
        }
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, id: &str, response: Response) {
        if matches!(response, Response::Clicked)
            && let Some(answer) = Answer::of(id)
        {
            self.answer.set(answer);
            shell.exit();
        }
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        let escape = key.name == KeyName::Escape;
        if escape {
            shell.exit();
        }
        escape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_are_the_words_alchemist_waits_for() {
        for word in ["deny", "once", "always"] {
            assert_eq!(Answer::of(word).unwrap().word(), word);
        }
        assert_eq!(Answer::of("title:0"), None);
    }

    #[test]
    fn question_names_the_program() {
        assert!(words(Some("grim")).0.starts_with("grim "));
        // Портал называет и того, кто просит, и зачем.
        let (title, detail) = words(Some("xdg-desktop-portal-wlr"));
        assert!(title.starts_with("Портал") && detail.contains("xdg-desktop-portal-wlr"));
        let question = Question::new(None, Rc::new(Cell::new(Answer::Deny)));
        assert!(!question.named);
    }

    /// Имя любой длины не вытесняет вопрос из окна.
    #[test]
    fn long_name_is_cut() {
        let name = "x".repeat(400);
        let question = Question::new(Some(&name), Rc::new(Cell::new(Answer::Deny)));
        assert!(question.title.len() <= 3);
        assert!(question.title.concat().ends_with("экран"));
    }
}
