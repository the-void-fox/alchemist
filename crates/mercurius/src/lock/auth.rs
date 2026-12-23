//! Проверка пароля: за трейтом [`Authenticator`] — настоящий PAM (`pam.rs`)
//! или подставной ([`Fake`], только в тестах и в сборке с фичей
//! `lock-fake-auth`). Проверка идёт в своём потоке ([`Checker`]): PAM
//! может думать секунды (неверный пароль — нарочно с задержкой), а кадры
//! не должны замирать.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc::{Sender, channel},
};

use tracing::warn;

pub use crate::secret::{Secret, wipe};

/// Чем кончилась проверка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Пароль верный — отпереть.
    Open,
    /// Не подошёл. `note` — что сказал PAM (faillock: сколько ждать).
    Wrong { note: Option<String> },
    /// Проверить не вышло: PAM сломан или нет службы. Сеанс не отпирается.
    Broken(String),
}

/// Кто проверяет пароль. Зовётся в потоке проверки, по одному паролю.
pub trait Authenticator: Send {
    fn check(&mut self, secret: &Secret) -> Verdict;
}

/// Поток проверки: получает пароли, отвечает вердиктами.
pub struct Checker {
    secrets: Sender<Secret>,
}

impl Checker {
    /// Запустить поток с `auth`; вердикты — в `reply`.
    pub fn start(
        mut auth: Box<dyn Authenticator>,
        reply: impl Fn(Verdict) + Send + 'static,
    ) -> Self {
        let (secrets, rx) = channel::<Secret>();
        let spawned = std::thread::Builder::new()
            .name("lock-auth".into())
            .spawn(move || {
                for secret in rx {
                    // Модуль PAM упал паникой — пароль всё равно стирается, а
                    // поле получает ответ, а не ждёт вечно.
                    let verdict = catch_unwind(AssertUnwindSafe(|| auth.check(&secret)))
                        .unwrap_or_else(|_| Verdict::Broken("проверка пароля упала".into()));
                    drop(secret);
                    reply(verdict);
                }
            });
        if let Err(e) = spawned {
            warn!("блокировка: поток проверки не запустился: {e}");
        }
        Self { secrets }
    }

    /// Отдать пароль на проверку. `false` — потока нет (пароль стёрт).
    pub fn check(&self, secret: Secret) -> bool {
        self.secrets.send(secret).is_ok()
    }
}

/// Подставной пароль для живой проверки (`lock-fake-auth`): в пакет Nix не
/// входит.
#[cfg(any(test, feature = "lock-fake-auth"))]
pub const FAKE_PASSWORD: &str = "alchemist";

/// Подставная проверка: верный — [`FAKE_PASSWORD`], думает `delay`.
#[cfg(any(test, feature = "lock-fake-auth"))]
pub struct Fake {
    pub delay: std::time::Duration,
}

#[cfg(any(test, feature = "lock-fake-auth"))]
impl Authenticator for Fake {
    fn check(&mut self, secret: &Secret) -> Verdict {
        std::thread::sleep(self.delay);
        if secret.as_bytes() == FAKE_PASSWORD.as_bytes() {
            Verdict::Open
        } else {
            Verdict::Wrong { note: None }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn secret(text: &str) -> Secret {
        let mut s = Secret::new();
        assert!(s.push_str(text));
        s
    }

    #[test]
    fn checker_answers_from_its_thread() {
        let (tx, rx) = channel();
        let checker = Checker::start(
            Box::new(Fake {
                delay: Duration::ZERO,
            }),
            move |v| {
                let _ = tx.send(v);
            },
        );
        assert!(checker.check(secret("неверный")));
        assert!(checker.check(secret(FAKE_PASSWORD)));
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait), Ok(Verdict::Wrong { note: None }));
        assert_eq!(rx.recv_timeout(wait), Ok(Verdict::Open));
    }

    struct Panics;

    impl Authenticator for Panics {
        fn check(&mut self, _: &Secret) -> Verdict {
            panic!("модуль упал");
        }
    }

    #[test]
    fn panic_in_check_is_an_answer() {
        let (tx, rx) = channel();
        let checker = Checker::start(Box::new(Panics), move |v| {
            let _ = tx.send(v);
        });
        assert!(checker.check(secret("x")));
        let answer = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(answer, Verdict::Broken(_)));
        // Поток жив и после паники.
        assert!(checker.check(secret("y")));
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
