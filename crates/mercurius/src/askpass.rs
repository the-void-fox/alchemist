//! Окно пароля (`mercurius askpass ТЕКСТ`): для программ, которым нужен
//! пароль без терминала, — `sudo -A` через `SUDO_ASKPASS`. Набранное уходит в
//! stdout одной строкой, как ждёт sudo; Esc — выход с кодом 1. Клавиатура,
//! пока окно открыто, вся его.

use std::{cell::Cell, io::Write, os::fd::AsFd, path::PathBuf, rc::Rc};

use anyhow::Result;
use mercurius::{
    shell::{Program, Shell, SurfaceId, run},
    theme::ThemeSource,
    widget::{Key, Response},
};

use crate::{
    password::{Answer, Prompt},
    secret::wipe,
};

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let answered = Rc::new(Cell::new(false));
    let askpass = Askpass {
        prompt: Prompt::new(&reason(&args.join(" ")), &[]),
        answered: answered.clone(),
    };
    run(askpass, theme, Some(source))?;
    if !answered.get() {
        // Отказ, а не ошибка: слова за нас скажет sudo.
        std::process::exit(1);
    }
    Ok(())
}

/// Зачем пароль. Свой «[sudo] password for …:» sudo пишет для терминала: в
/// окне и так видно, что это пароль.
fn reason(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches(':');
    if text.is_empty() || text.starts_with("[sudo]") {
        return "Нужны права администратора".into();
    }
    text.into()
}

struct Askpass {
    prompt: Prompt,
    answered: Rc<Cell<bool>>,
}

impl Askpass {
    fn answered(&mut self, shell: &mut Shell, answer: Answer) {
        match answer {
            Answer::Typing => {}
            Answer::Cancel => shell.exit(),
            Answer::Ready => self.print(shell),
        }
    }

    fn print(&mut self, shell: &mut Shell) {
        let secret = &mut self.prompt.secret;
        // Мимо буфера stdout: в нём остался бы пароль.
        let mut line = Vec::with_capacity(secret.as_bytes().len() + 1);
        line.extend_from_slice(secret.as_bytes());
        line.push(b'\n');
        let sent = std::io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| std::fs::File::from(fd).write_all(&line));
        wipe(&mut line);
        secret.clear();
        match sent {
            Ok(()) => self.answered.set(true),
            Err(e) => tracing::warn!("пароль не передать: {e}"),
        }
        shell.exit();
    }
}

impl Program for Askpass {
    fn start(&mut self, shell: &mut Shell) {
        if let Err(e) = self.prompt.open(shell, "mercurius-askpass") {
            tracing::warn!("окно пароля не открыть: {e:#}");
            shell.exit();
        }
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, id: &str, response: Response) {
        let answer = self.prompt.response(id, &response);
        self.answered(shell, answer);
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        let answer = self.prompt.key(shell, key);
        self.answered(shell, answer);
        true
    }

    fn keyboard_changed(&mut self, shell: &mut Shell) {
        self.prompt.show(shell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_is_one_line() {
        assert_eq!(
            reason("Применить  новую\nсистему:"),
            "Применить новую систему"
        );
        assert_eq!(reason(""), "Нужны права администратора");
        assert_eq!(
            reason("[sudo] password for user: "),
            "Нужны права администратора"
        );
    }
}
