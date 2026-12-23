//! Агент polkit (`mercurius polkit`): окно пароля, когда программе нужно
//! разрешение, — смонтировать диск, поправить сеть. Служба без окон: окно
//! появляется с просьбой. Пароль проверяет не агент, а помощник polkit
//! ([`helper`]); подошёл ли, polkitd узнаёт от него.

mod agent;
mod helper;

use std::{collections::VecDeque, ffi::CStr, path::PathBuf};

use anyhow::{Result, bail};
use mercurius::{
    shell::{Program, Shell, SurfaceId, run},
    theme::ThemeSource,
    widget::{Key, Response},
};

use crate::password::{Answer, Prompt};
use agent::{Outcome, Request, Withdrawn};
use helper::{Helper, Said};

/// Столько раз можно ошибиться, потом — отказ.
const TRIES: u32 = 3;

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("polkit: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let polkit = Polkit::default();
    let failed = polkit.failed.clone();
    run(polkit, theme, Some(source))?;
    // Код ошибки — чтобы systemd поднял службу снова.
    if let Some(why) = failed.take() {
        return Err(why);
    }
    Ok(())
}

#[derive(Default)]
struct Polkit {
    /// Соединение с шиной: закрылось — агента нет.
    bus: Option<zbus::blocking::Connection>,
    failed: std::rc::Rc<std::cell::Cell<Option<anyhow::Error>>>,
    now: Option<Talk>,
    /// Просят несколько сразу: окна — по одному.
    waiting: VecDeque<Request>,
    /// Счёт разговоров с помощником: прошлый договаривает уже ни о чём.
    round: u64,
}

/// Одна просьба на экране.
struct Talk {
    request: Request,
    user: String,
    prompt: Prompt,
    helper: Option<Helper>,
    /// Помощник ждёт пароль.
    asked: bool,
    /// Человек уже нажал Enter.
    ready: bool,
    tries: u32,
}

/// Слова помощника и из какого они разговора.
struct Heard(u64, Said);

impl Polkit {
    /// Показать следующую просьбу, если экран свободен.
    fn next(&mut self, shell: &mut Shell) {
        while self.now.is_none() {
            let Some(request) = self.waiting.pop_front() else {
                return;
            };
            // SAFETY: getuid ничего не требует и не ошибается.
            let me = unsafe { libc::getuid() };
            let Some(user) = whose(&request.users, me).and_then(user_name) else {
                tracing::warn!("{}: некого спросить", request.action);
                continue;
            };
            let own = Some(&user) == user_name(me).as_ref();
            let whose = format!("Пароль: {user}");
            let mut detail = Vec::new();
            if !own {
                detail.push(whose.as_str());
            }
            detail.push(&request.action);
            let mut prompt = Prompt::new(&request.message, &detail);
            if let Err(e) = prompt.open(shell, "mercurius-polkit") {
                tracing::warn!("окно пароля не открыть: {e:#}");
                continue;
            }
            self.now = Some(Talk {
                request,
                user,
                prompt,
                helper: None,
                asked: false,
                ready: false,
                tries: 0,
            });
            self.ask(shell);
        }
    }

    /// Начать разговор с помощником.
    fn ask(&mut self, shell: &mut Shell) {
        let Some(talk) = &mut self.now else { return };
        self.round += 1;
        let round = self.round;
        let sender = shell.sender();
        talk.asked = false;
        talk.ready = false;
        let started = Helper::start(&talk.user, &talk.request.cookie, move |said| {
            let _ = sender.send(Box::new(Heard(round, said)));
        });
        match started {
            Ok(helper) => talk.helper = Some(helper),
            Err(e) => {
                tracing::warn!("помощник polkit: {e}");
                self.finish(shell, Outcome::Cancelled);
            }
        }
    }

    fn finish(&mut self, shell: &mut Shell, outcome: Outcome) {
        if let Some(mut talk) = self.now.take() {
            talk.helper = None;
            talk.prompt.close(shell);
            talk.request.verdict.set(outcome);
        }
        self.next(shell);
    }

    fn answered(&mut self, shell: &mut Shell, answer: Answer) {
        match answer {
            Answer::Typing => {}
            Answer::Cancel => self.finish(shell, Outcome::Cancelled),
            Answer::Ready => {
                if let Some(talk) = &mut self.now {
                    talk.ready = true;
                    talk.prompt.set_busy(true);
                    talk.send();
                    talk.prompt.show(shell);
                }
            }
        }
    }

    fn heard(&mut self, shell: &mut Shell, said: Said) {
        let Some(talk) = &mut self.now else { return };
        match said {
            Said::Ask { secret: true } => {
                // Спросили второй раз (новый пароль вместо старого) — ждём
                // нового ответа.
                talk.asked = true;
                talk.send();
            }
            Said::Ask { secret: false } => {
                tracing::warn!("помощник polkit просит не пароль, такого окно не умеет");
                return self.finish(shell, Outcome::Cancelled);
            }
            Said::Tell(text) => talk.prompt.set_note(&text),
            Said::Done(true) => return self.finish(shell, Outcome::Answered),
            Said::Done(false) => {
                talk.tries += 1;
                if talk.tries >= TRIES {
                    return self.finish(shell, Outcome::Answered);
                }
                talk.prompt.secret.clear();
                talk.prompt.set_busy(false);
                talk.prompt.set_note("не подошёл, ещё раз");
                self.ask(shell);
            }
        }
        if let Some(talk) = &self.now {
            talk.prompt.show(shell);
        }
    }
}

impl Talk {
    /// Отдать пароль, когда набран и когда просят: что случится раньше,
    /// неизвестно.
    fn send(&mut self) {
        if !(self.asked && self.ready) {
            return;
        }
        self.asked = false;
        self.ready = false;
        if let Some(helper) = &mut self.helper
            && let Err(e) = helper.answer(&self.prompt.secret)
        {
            // Помощник ушёл: он же скажет `Done(false)`.
            tracing::warn!("помощник polkit: {e}");
        }
        self.prompt.secret.clear();
    }
}

/// Кого спросить: себя, если можно, иначе первого из списка.
fn whose(users: &[u32], me: u32) -> Option<u32> {
    (users.iter().find(|uid| **uid == me))
        .or(users.first())
        .copied()
}

fn user_name(uid: u32) -> Option<String> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buf = vec![0; 16 * 1024];
    let mut found = std::ptr::null_mut();
    // SAFETY: буферы живы и их размеры верны; `entry` читаем, только если
    // запись нашлась, а имя указывает внутрь `buf`.
    unsafe {
        let code = libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        );
        if code != 0 || found.is_null() {
            return None;
        }
        Some(CStr::from_ptr((*found).pw_name).to_str().ok()?.to_owned())
    }
}

impl Program for Polkit {
    fn start(&mut self, shell: &mut Shell) {
        match agent::serve(shell.sender()) {
            Ok(bus) => self.bus = Some(bus),
            Err(e) => {
                self.failed.set(Some(e));
                shell.exit();
            }
        }
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        let message = match message.downcast::<Request>() {
            Ok(request) => {
                self.waiting.push_back(*request);
                return self.next(shell);
            }
            Err(message) => message,
        };
        let message = match message.downcast::<Heard>() {
            Ok(heard) if heard.0 == self.round => return self.heard(shell, heard.1),
            Ok(_) => return,
            Err(message) => message,
        };
        if let Ok(withdrawn) = message.downcast::<Withdrawn>() {
            self.waiting.retain(|r| r.cookie != withdrawn.0);
            if (self.now.as_ref()).is_some_and(|talk| talk.request.cookie == withdrawn.0) {
                self.finish(shell, Outcome::Cancelled);
            }
        }
    }

    fn response(&mut self, shell: &mut Shell, _: SurfaceId, id: &str, response: Response) {
        if let Some(talk) = &self.now {
            let answer = talk.prompt.response(id, &response);
            self.answered(shell, answer);
        }
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &Key) -> bool {
        if let Some(talk) = &mut self.now {
            let answer = talk.prompt.key(shell, key);
            self.answered(shell, answer);
        }
        true
    }

    fn keyboard_changed(&mut self, shell: &mut Shell) {
        if let Some(talk) = &self.now {
            talk.prompt.show(shell);
        }
    }

    /// Окно закрыл композитор: это отказ, а служба живёт дальше.
    fn closed(&mut self, shell: &mut Shell, _: SurfaceId) {
        self.finish(shell, Outcome::Cancelled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_password_is_asked_when_it_fits() {
        assert_eq!(whose(&[0, 1000], 1000), Some(1000));
        assert_eq!(whose(&[0, 1001], 1000), Some(0));
        assert_eq!(whose(&[], 1000), None);
        assert_eq!(user_name(0).as_deref(), Some("root"));
        assert_eq!(user_name(u32::MAX - 1), None);
    }
}
