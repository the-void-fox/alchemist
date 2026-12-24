//! Проверка звука из настроек: пробный звук на выбранный выход и уровень
//! выбранного входа. Всё — через `pw-cat`; записанное никуда не пишется и не
//! хранится, от него берётся только громкость куска.

use std::{
    f64::consts::TAU,
    io::{Read, Write},
    process::{Command, Stdio},
};

use super::listen::{self, Listener};

const RATE: usize = 48000;
/// Замеров уровня в секунду.
const PER_SECOND: usize = 20;
const CHUNK: usize = RATE / PER_SECOND;
/// Тише и громче этого (дБ от полной громкости) — уже 0 и 1.
const QUIET: f64 = -60.0;
/// Громкость пробного звука: негромко, но на ползунке 20–30 % слышно.
const LOUD: f64 = 0.25;
/// Ноты пробного звука, Гц: первая слева, вторая справа.
const NOTES: [f64; 2] = [523.25, 783.99];
/// Сколько звучит каждая, отсчётов.
const NOTE: usize = RATE * 6 / 10;

/// Общее у обеих проверок. Для других программ это не музыка и не запись, а
/// проверка уровня: в списке программ её нет.
fn cat(mode: &str, serial: u64, channels: usize) -> Command {
    let mut command = listen::command("pw-cat");
    command
        .args([mode, "--raw", "--format", "s16"])
        .args(["--rate", &RATE.to_string()])
        .args(["--channels", &channels.to_string()])
        .args(["--target", &serial.to_string()])
        .args([
            "--properties",
            "{ stream.monitor=true node.name=\"mercurius-check\" }",
        ]);
    command
}

/// Сыграть пробный звук на выходе `serial`: слева, потом справа.
pub fn play(serial: u64) {
    let play = move || -> std::io::Result<()> {
        let mut command = cat("--playback", serial, 2);
        let mut child = (command.arg("-").stdin(Stdio::piped()))
            .stdout(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&tone())?;
        }
        child.wait()?;
        Ok(())
    };
    let spawned = std::thread::Builder::new()
        .name("settings-tone".into())
        .spawn(move || {
            if let Err(e) = play() {
                tracing::warn!("пробный звук: {e}");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("пробный звук: {e}");
    }
}

/// Отсчёты пробного звука, стерео s16. Ноты начинаются и кончаются плавно,
/// без щелчка.
fn tone() -> Vec<u8> {
    let mut out = Vec::with_capacity(NOTES.len() * NOTE * 4);
    for (side, hz) in NOTES.into_iter().enumerate() {
        for i in 0..NOTE {
            let t = i as f64 / RATE as f64;
            let attack = (t / 0.01).min(1.0);
            let decay = 1.0 - i as f64 / NOTE as f64;
            let v = (t * hz * TAU).sin() * attack * decay * decay * LOUD;
            let sample = (v * f64::from(i16::MAX)) as i16;
            for channel in 0..2 {
                let heard = if channel == side { sample } else { 0 };
                out.extend(heard.to_ne_bytes());
            }
        }
    }
    out
}

/// Слушать вход `serial`, пока не отпустят: `tell` — уровень от 0 до 1.
pub fn level(serial: u64, mut tell: impl FnMut(f64) + Send + 'static) -> Listener {
    let command = move || {
        let mut command = cat("--record", serial, 1);
        command.args(["--latency", "40ms", "-"]);
        command
    };
    Listener::start("settings-level", command, move |out| match out {
        Ok(mut out) => {
            let mut bytes = [0; CHUNK * 2];
            while out.read_exact(&mut bytes).is_ok() {
                tell(peak(&bytes));
            }
        }
        Err(e) => tracing::warn!("уровень входа: {e}"),
    })
}

/// Самый громкий отсчёт куска s16, по шкале децибел.
fn peak(bytes: &[u8]) -> f64 {
    let (samples, _) = bytes.as_chunks::<2>();
    let peak = (samples.iter())
        .map(|b| f64::from(i16::from_ne_bytes(*b)).abs() / 32768.0)
        .fold(0.0, f64::max);
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() - QUIET) / -QUIET).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_is_left_then_right_soft_and_without_clicks() {
        let bytes = tone();
        let (samples, _) = bytes.as_chunks::<2>();
        let samples: Vec<i16> = samples.iter().map(|b| i16::from_ne_bytes(*b)).collect();
        let (first, second) = samples.split_at(NOTE * 2);
        assert!(first.iter().skip(1).step_by(2).all(|v| *v == 0));
        assert!(second.iter().step_by(2).all(|v| *v == 0));
        let max = samples.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((4000..=8300).contains(&max), "{max}");
        // Начало и конец каждой ноты — почти ноль.
        for note in [first, second] {
            assert!(note[..4].iter().all(|v| v.abs() < 50));
            assert!(note[note.len() - 4..].iter().all(|v| v.abs() < 50));
        }
    }

    #[test]
    fn peak_is_in_decibels() {
        let of = |v: i16| peak(&v.to_ne_bytes().repeat(8));
        assert_eq!(of(0), 0.0);
        assert_eq!(of(1), 0.0, "тише −60 дБ — тишина");
        assert!((of(i16::MIN) - 1.0).abs() < 1e-9);
        // Половина амплитуды — минус 6 дБ, десятая часть шкалы.
        assert!((of(i16::MIN / 2) - 0.9).abs() < 0.01);
    }
}
