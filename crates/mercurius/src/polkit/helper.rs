//! Помощник polkit: он с правами root спрашивает PAM и сам говорит polkitd,
//! подошёл ли пароль. Мы только передаём ему набранное — решаем не мы.
//!
//! Говорит строками: `PAM_PROMPT_ECHO_OFF Password: ` — ждёт ответа одной
//! строкой, `PAM_ERROR_MSG …` и `PAM_TEXT_INFO …` — слова PAM, в конце
//! `SUCCESS` или `FAILURE`. Сокет запускает помощника systemd (polkit 127 и
//! новее).

use std::{
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::PathBuf,
};

use crate::secret::{Secret, wipe};

const SOCKET: &str = "/run/polkit/agent-helper.socket";

/// Что сказал помощник.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// Ждёт ответа. Не скрытый (`false`) — не пароль: такого окно не умеет.
    Ask { secret: bool },
    /// Слова PAM: «пароль истёк», «приложите палец».
    Tell(String),
    /// Кончил: подошло или нет.
    Done(bool),
}

/// Разговор с помощником. Выбросили — оборвался, и пароль не подойдёт.
pub struct Helper(UnixStream);

fn socket() -> PathBuf {
    // Подставной помощник — только в сборке для проверки.
    #[cfg(feature = "polkit-fake-helper")]
    if let Some(path) = std::env::var_os("MERCURIUS_POLKIT_HELPER") {
        return path.into();
    }
    SOCKET.into()
}

impl Helper {
    /// Начать проверку `user` по просьбе `cookie`. `said` зовётся из своего
    /// потока.
    pub fn start(
        user: &str,
        cookie: &str,
        said: impl FnMut(Said) + Send + 'static,
    ) -> io::Result<Self> {
        // Перевод строки внутри дал бы помощнику лишний ответ.
        if [user, cookie].iter().any(|text| text.contains('\n')) {
            return Err(io::Error::other("непонятная просьба"));
        }
        let mut stream = UnixStream::connect(socket())?;
        stream.write_all(format!("{user}\n{cookie}\n").as_bytes())?;
        let read = stream.try_clone()?;
        std::thread::Builder::new()
            .name("polkit-helper".into())
            .spawn(move || listen(BufReader::new(read), said))?;
        Ok(Self(stream))
    }

    pub fn answer(&mut self, secret: &Secret) -> io::Result<()> {
        let mut line = Vec::with_capacity(secret.as_bytes().len() + 1);
        line.extend_from_slice(secret.as_bytes());
        line.push(b'\n');
        let sent = self.0.write_all(&line);
        wipe(&mut line);
        sent
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

fn listen(out: impl BufRead, mut said: impl FnMut(Said)) {
    for line in out.lines() {
        let Some(what) = line.ok().and_then(|line| parse(&line)) else {
            break;
        };
        let done = matches!(what, Said::Done(_));
        said(what);
        if done {
            return;
        }
    }
    // Оборвалось или непонятно — значит, нет.
    said(Said::Done(false));
}

fn parse(line: &str) -> Option<Said> {
    let (word, text) = line.split_once(' ').unwrap_or((line, ""));
    Some(match word {
        "PAM_PROMPT_ECHO_OFF" => Said::Ask { secret: true },
        "PAM_PROMPT_ECHO_ON" => Said::Ask { secret: false },
        "PAM_ERROR_MSG" | "PAM_TEXT_INFO" => Said::Tell(unescape(text)),
        "SUCCESS" => Said::Done(true),
        "FAILURE" => Said::Done(false),
        _ => return None,
    })
}

/// Помощник прячет всё, что не ASCII, за `\320\237` (`g_strescape`).
fn unescape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'\\' {
            out.push(*first);
            continue;
        }
        let digits = tail
            .iter()
            .take(3)
            .take_while(|b| (b'0'..=b'7').contains(*b))
            .count();
        if digits > 0 {
            let code = (tail[..digits].iter()).fold(0u32, |n, b| n * 8 + u32::from(b - b'0'));
            out.push(code as u8);
            rest = &tail[digits..];
        } else if let [escaped, tail @ ..] = tail {
            out.push(match escaped {
                b'n' | b't' | b'r' | b'b' | b'f' | b'v' => b' ',
                other => *other,
            });
            rest = tail;
        }
    }
    String::from_utf8_lossy(&out).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<Said> {
        let mut out = Vec::new();
        listen(text.as_bytes(), |said| out.push(said));
        out
    }

    #[test]
    fn words_of_the_helper() {
        assert_eq!(
            all("PAM_PROMPT_ECHO_OFF Password: \nSUCCESS\nFAILURE\n"),
            [Said::Ask { secret: true }, Said::Done(true)]
        );
        assert_eq!(
            all("PAM_TEXT_INFO \\320\\237\\320\\260\\320\\273\\320\\265\\321\\206\\n\nFAILURE\n"),
            [Said::Tell("Палец".into()), Said::Done(false)]
        );
    }

    #[test]
    fn silence_and_nonsense_are_a_refusal() {
        assert_eq!(all(""), [Said::Done(false)]);
        assert_eq!(all("SUCCESSFUL\nSUCCESS\n"), [Said::Done(false)]);
    }
}
