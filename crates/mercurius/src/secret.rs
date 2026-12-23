//! Пароль в памяти: у экрана блокировки и окна пароля (`password`). Буфер
//! постоянного размера, который не переезжает в памяти (нет старых копий
//! после роста), по возможности закреплён от выгрузки в своп и стирается
//! нулями, как только не нужен.

use std::{
    fmt, ptr,
    sync::atomic::{Ordering, compiler_fence},
};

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
    #[cfg(any(test, feature = "askpass", feature = "polkit"))]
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

#[cfg(test)]
mod tests {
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
}
