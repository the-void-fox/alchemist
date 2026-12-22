//! Поле пароля без экрана: что набрано и в каком оно состоянии. Четыре
//! состояния: покой («Начните печатать»), ввод (ромбы), проверка (ввод
//! закрыт, PAM думает) и ошибка (через 3 с без ввода — снова покой). Esc
//! стирает всё. Рисует его `screen.rs`, проверяет пароль `auth.rs`.

use std::time::Duration;

use super::auth::{Secret, Verdict, wipe};

/// Через сколько без ввода ошибка гаснет и поле возвращается в покой.
pub const FAILED_FOR: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Пусто, ждём первый знак.
    Idle,
    Typing,
    /// Пароль у PAM: ввод закрыт.
    Checking,
    /// Не подошёл: подпись цветом `signal`.
    Failed,
    /// Подошёл: экран уходит.
    Open,
}

pub struct Field {
    secret: Secret,
    phase: Phase,
    /// Когда набран каждый знак: ромбы проявляются по одному. Пока идёт
    /// проверка, длина — сколько ромбов (гаснущих) показывать.
    typed: Vec<Duration>,
    /// Сколько раз подряд не подошло.
    failures: u32,
    /// Когда не подошло и сколько ромбов было: они стираются справа налево.
    failed: Option<(Duration, usize)>,
    /// Что сказал PAM: сколько ждать после faillock, почему не проверить.
    note: Option<String>,
    /// Знаков набрано за всё время: столько делений повернулась шкала.
    turns: u64,
    pub caps_lock: bool,
    /// Раскладка коротко: «EN».
    pub layout: Option<String>,
}

impl Field {
    pub fn new() -> Self {
        Self {
            secret: Secret::new(),
            phase: Phase::Idle,
            typed: Vec::new(),
            failures: 0,
            failed: None,
            note: None,
            turns: 0,
            caps_lock: false,
            layout: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Сколько ромбов показать и когда появился каждый.
    pub fn dots(&self) -> &[Duration] {
        &self.typed
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn failed(&self) -> Option<(Duration, usize)> {
        self.failed
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn turns(&self) -> u64 {
        self.turns
    }

    /// Набрали `text`: сколько знаков легло. Пока идёт проверка — ни
    /// одного; после ошибки — с чистого листа.
    pub fn type_text(&mut self, text: &str, now: Duration) -> usize {
        match self.phase {
            Phase::Checking | Phase::Open => return 0,
            Phase::Failed => self.forget_failure(),
            Phase::Idle | Phase::Typing => {}
        }
        let mut taken = 0;
        let mut buf = [0u8; 4];
        for ch in text.chars() {
            if !self.secret.push_str(ch.encode_utf8(&mut buf)) {
                break;
            }
            self.typed.push(now);
            taken += 1;
        }
        wipe(&mut buf);
        self.turns += taken as u64;
        if !self.secret.is_empty() {
            self.phase = Phase::Typing;
        }
        taken
    }

    /// Стереть последний знак. Стёрли всё — покой.
    pub fn backspace(&mut self) -> bool {
        if self.phase != Phase::Typing || !self.secret.pop() {
            return false;
        }
        self.typed.pop();
        if self.secret.is_empty() {
            self.phase = Phase::Idle;
        }
        true
    }

    /// Esc: стереть всё, ошибку тоже. Пока идёт проверка — нечего.
    pub fn clear(&mut self) -> bool {
        match self.phase {
            Phase::Checking | Phase::Open => false,
            Phase::Idle if self.failed.is_none() => false,
            _ => {
                self.secret.clear();
                self.typed.clear();
                self.forget_failure();
                self.phase = Phase::Idle;
                true
            }
        }
    }

    /// Enter: отдать пароль на проверку. Поле при этом закрывается, а в
    /// нём остаётся пустой буфер.
    pub fn submit(&mut self) -> Option<Secret> {
        if self.phase != Phase::Typing || self.secret.is_empty() {
            return None;
        }
        self.phase = Phase::Checking;
        Some(std::mem::take(&mut self.secret))
    }

    /// Ответ проверки.
    pub fn checked(&mut self, verdict: &Verdict, now: Duration) {
        if self.phase != Phase::Checking {
            return;
        }
        match verdict {
            Verdict::Open => {
                self.phase = Phase::Open;
                self.failures = 0;
            }
            Verdict::Wrong { note } => self.fail(note.clone(), now),
            Verdict::Broken(why) => self.fail(Some(why.clone()), now),
        }
    }

    fn fail(&mut self, note: Option<String>, now: Duration) {
        self.phase = Phase::Failed;
        self.failures += 1;
        self.failed = Some((now, self.typed.len()));
        self.typed.clear();
        self.note = note;
    }

    fn forget_failure(&mut self) {
        self.failed = None;
        self.note = None;
    }

    /// Ошибка висит дольше [`FAILED_FOR`] — снова покой. `true` — сменилось.
    pub fn expire(&mut self, now: Duration) -> bool {
        match (self.phase, self.failed) {
            (Phase::Failed, Some((at, _))) if now >= at + FAILED_FOR => {
                self.forget_failure();
                self.phase = Phase::Idle;
                true
            }
            _ => false,
        }
    }
}

impl Default for Field {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn idle_typing_checking_open() {
        let mut f = Field::new();
        assert_eq!(f.phase(), Phase::Idle);
        assert!(f.submit().is_none(), "пустое не проверяется");
        assert_eq!(f.type_text("пароль", S), 6);
        assert_eq!(
            (f.phase(), f.dots().len(), f.turns()),
            (Phase::Typing, 6, 6)
        );
        let secret = f.submit().expect("пароль ушёл");
        assert_eq!(secret.as_bytes(), "пароль".as_bytes());
        assert_eq!(f.phase(), Phase::Checking);
        // Ввод закрыт: знаки не ложатся, Esc и Backspace ничего не делают.
        assert_eq!(f.type_text("x", S), 0);
        assert!(!f.clear() && !f.backspace());
        assert_eq!(f.dots().len(), 6, "ромбы гаснут, но видны");
        assert!(f.submit().is_none());
        f.checked(&Verdict::Open, 2 * S);
        assert_eq!(f.phase(), Phase::Open);
        assert_eq!(f.type_text("x", S), 0);
    }

    #[test]
    fn failure_then_quiet_after_three_seconds() {
        let mut f = Field::new();
        f.type_text("abc", S);
        f.submit();
        f.checked(&Verdict::Wrong { note: None }, 2 * S);
        assert_eq!(f.phase(), Phase::Failed);
        assert_eq!(f.failures(), 1);
        assert_eq!(f.failed(), Some((2 * S, 3)), "три ромба стираются");
        assert!(f.dots().is_empty());
        assert!(!f.expire(4 * S));
        assert!(f.expire(5 * S));
        assert_eq!(f.phase(), Phase::Idle);
        assert!(f.failed().is_none());
        // Счёт попыток — до верного пароля.
        f.type_text("d", 6 * S);
        f.submit();
        f.checked(&Verdict::Wrong { note: None }, 7 * S);
        assert_eq!(f.failures(), 2);
    }

    #[test]
    fn typing_after_failure_starts_clean() {
        let mut f = Field::new();
        f.type_text("abc", S);
        f.submit();
        let note = Some("подождите 2 минуты".to_string());
        f.checked(&Verdict::Wrong { note: note.clone() }, 2 * S);
        assert_eq!(f.note(), note.as_deref());
        assert_eq!(f.type_text("q", 3 * S), 1);
        assert_eq!(f.phase(), Phase::Typing);
        assert!(f.note().is_none() && f.failed().is_none());
        // Ввод начался — ошибка уже не гаснет сама.
        assert!(!f.expire(10 * S));
        assert_eq!(f.submit().unwrap().as_bytes(), b"q");
    }

    #[test]
    fn escape_and_backspace() {
        let mut f = Field::new();
        assert!(!f.clear(), "в покое стирать нечего");
        f.type_text("ab", S);
        assert!(f.backspace());
        assert_eq!((f.phase(), f.dots().len()), (Phase::Typing, 1));
        assert!(f.backspace());
        assert_eq!(f.phase(), Phase::Idle);
        assert!(!f.backspace());
        f.type_text("abc", S);
        assert!(f.clear());
        assert_eq!((f.phase(), f.dots().len()), (Phase::Idle, 0));
        assert!(f.submit().is_none());
        // Esc снимает и ошибку.
        f.type_text("x", S);
        f.submit();
        f.checked(&Verdict::Broken("нет службы PAM".into()), 2 * S);
        assert_eq!(f.note(), Some("нет службы PAM"));
        assert!(f.clear());
        assert_eq!(f.phase(), Phase::Idle);
        assert!(f.note().is_none());
    }

    #[test]
    fn answer_without_question_is_ignored() {
        let mut f = Field::new();
        f.checked(&Verdict::Open, S);
        assert_eq!(f.phase(), Phase::Idle);
    }
}
