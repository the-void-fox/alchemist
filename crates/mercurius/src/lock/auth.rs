//! Проверка пароля: за трейтом [`Authenticator`] — настоящий PAM (`pam.rs`)
//! или подставной ([`Fake`], только в тестах и в сборке с фичей
//! `lock-fake-auth`). Проверка идёт в своём потоке ([`Checker`]): PAM
//! может думать секунды (неверный пароль — нарочно с задержкой), а кадры
//! не должны замирать.
//!
//! Пароль живёт в [`Secret`]: буфер постоянного размера, который не
//! переезжает в памяти (нет старых копий после роста), по возможности
//! закреплён от выгрузки в своп и стирается нулями, как только не нужен.

use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        atomic::{Ordering, compiler_fence},
        mpsc::{Sender, channel},
    },
};

use tracing::warn;

/// Сколько байт пароля помещается: длиннее не печатается.
pub const CAPACITY: usize = 1024;

/// Пароль в памяти: не копируется, не печатается, стирается при выбросе.
pub struct Secret {
    buf: Box<[u8]>,
    len: usize,
    chars: usize,
    /// Буфер закреплён в памяти (`mlock`): снять при выбросе.
    pinned: bool,
}

impl Secret {
    pub fn new() -> Self {
        let buf = vec![0u8; CAPACITY].into_boxed_slice();
        // SAFETY: адрес и длина — нашего буфера; mlock его не меняет. Не
        // вышло (предел RLIMIT_MEMLOCK) — живём без закрепления.
        let pinned = unsafe { libc::mlock(buf.as_ptr().cast(), buf.len()) } == 0;
        Self {
            buf,
            len: 0,
            chars: 0,
            pinned,
        }
    }

    /// Дописать `text`. Не влезает целиком — не дописывается ничего.
    pub fn push_str(&mut self, text: &str) -> bool {
        let bytes = text.as_bytes();
        if self.len + bytes.len() > self.buf.len() {
            return false;
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        self.chars += text.chars().count();
        true
    }

    /// Стереть последний знак (целиком, сколько бы байт в нём ни было).
    pub fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut start = self.len - 1;
        // Продолжения знака UTF-8 — 0b10xx_xxxx.
        while start > 0 && self.buf[start] & 0xC0 == 0x80 {
            start -= 1;
        }
        wipe(&mut self.buf[start..self.len]);
        self.len = start;
        self.chars -= 1;
        true
    }

    pub fn clear(&mut self) {
        wipe(&mut self.buf[..self.len]);
        self.len = 0;
        self.chars = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Сколько знаков: столько ромбов на поле.
    #[cfg(test)]
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// Байты пароля — только для проверки.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Default for Secret {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.buf);
        if self.pinned {
            // SAFETY: тот же буфер, что закрепляли в `new`.
            unsafe { libc::munlock(self.buf.as_ptr().cast(), self.buf.len()) };
        }
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({} знаков)", self.chars)
    }
}

/// Стереть нулями так, чтобы компилятор не выбросил запись как ненужную.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` — живая ссылка на байт среза.
        unsafe { ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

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
    fn secret_counts_chars_and_pops_whole_ones() {
        let mut s = secret("пa𝔰");
        assert_eq!(s.chars(), 3);
        assert_eq!(s.as_bytes().len(), 2 + 1 + 4);
        assert!(s.pop());
        assert_eq!(s.as_bytes(), "пa".as_bytes());
        assert!(s.pop() && s.pop());
        assert!(s.is_empty() && !s.pop());
        assert_eq!(s.chars(), 0);
        // Стёртое — нули.
        assert!(s.buf[..8].iter().all(|b| *b == 0));
    }

    #[test]
    fn secret_does_not_grow() {
        let mut s = Secret::new();
        let before = s.buf.as_ptr();
        assert!(s.push_str(&"a".repeat(CAPACITY - 1)));
        assert!(!s.push_str("бб"), "не влезает — не пишется");
        assert!(s.push_str("b"));
        assert!(!s.push_str("c"));
        assert_eq!(s.as_bytes().len(), CAPACITY);
        assert_eq!(s.buf.as_ptr(), before, "буфер не переезжал");
        s.clear();
        assert!(s.buf.iter().all(|b| *b == 0));
        assert_eq!(format!("{s:?}"), "Secret(0 знаков)");
    }

    #[test]
    fn wipe_zeroes() {
        let mut bytes = *b"secret";
        wipe(&mut bytes);
        assert_eq!(bytes, [0; 6]);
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
