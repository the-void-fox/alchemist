//! Живая линия: пока играет звук, линия за плашками идёт тихой волной.
//!
//! Громкость — уровень выхода по умолчанию из PipeWire: `pw-cat` слушает
//! монитор выхода (`stream.capture.sink`, не микрофон) в своём потоке, а
//! отсюда выходит одно число. Звук никуда не пишется и не посылается. Поток
//! пассивный: выход из-за него не просыпается, и в тишине, когда PipeWire
//! выход усыпил, `pw-cat` просто ждёт. Кадры — только пока линия движется.

use std::{
    cell::Cell,
    f64::consts::TAU,
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use mercurius::shell::Sender;
use transmutatio::Motion;
use vello_cpu::kurbo::{BezPath, Rect};

use super::LineConfig;

/// Отсчётов в секунду и в одном замере. `pw-cat` пишет кусками по 4 КБ: при
/// низкой частоте замеры шли бы рывками, раз в четверть секунды.
const RATE: usize = 48000;
const CHUNK: usize = RATE / 25;
/// Тише и громче этого (дБ от полной громкости) — уже 0 и 1.
const QUIET: f64 = -54.0;
const LOUD: f64 = -10.0;
/// Столько без новых замеров — тишина: выход уснул, `pw-cat` молчит.
const STALE: Duration = Duration::from_millis(250);
/// PipeWire перезапустили или его нет — попробовать ещё раз.
const RETRY: Duration = Duration::from_secs(10);
/// Волна ниже этого, точек, — уже прямая.
const FLAT: f64 = 0.15;
/// Точки кривой — через столько.
const STEP: f64 = 4.0;

/// Громкость от 0 до 1. Тишина приходит один раз.
pub struct Level(pub f64);

/// Поток с `pw-cat`. Отпустили — он кончился.
pub struct Meter(Arc<Mutex<Run>>);

#[derive(Default)]
struct Run {
    child: Option<Child>,
    stop: bool,
}

impl Meter {
    pub fn start(sender: Sender) -> Self {
        let run = Arc::new(Mutex::new(Run::default()));
        let shared = run.clone();
        let spawned = std::thread::Builder::new()
            .name("bar-wave".into())
            .spawn(move || listen(&sender, &shared));
        if let Err(e) = spawned {
            tracing::warn!("волна: {e}");
        }
        Self(run)
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        let Ok(mut run) = self.0.lock() else { return };
        run.stop = true;
        if let Some(child) = &mut run.child {
            let _ = child.kill();
        }
    }
}

fn command() -> Command {
    let mut command = Command::new("pw-cat");
    command
        .args(["--record", "--raw", "--format", "s16", "--channels", "1"])
        .args(["--rate", &RATE.to_string(), "--latency", "40ms"])
        // Монитор выхода, а не вход; не будить выход; для других программ
        // это указатель уровня, а не запись.
        .args([
            "--properties",
            "{ stream.capture.sink=true node.passive=true stream.monitor=true \
             node.name=\"mercurius-wave\" }",
        ])
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Панель убили — `pw-cat` в тишине этого не заметил бы (писать ему
    // нечего) и остался бы жить: службу останавливают без её детей.
    // SAFETY: между fork и exec — один системный вызов, без памяти и замков.
    unsafe {
        command.pre_exec(|| {
            match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        });
    }
    command
}

fn listen(sender: &Sender, run: &Mutex<Run>) {
    let mut warned = false;
    loop {
        let out = {
            let Ok(mut run) = run.lock() else { return };
            if run.stop {
                return;
            }
            match command().spawn() {
                Ok(mut child) => {
                    let out = child.stdout.take();
                    run.child = Some(child);
                    out
                }
                Err(e) => {
                    if !std::mem::replace(&mut warned, true) {
                        tracing::warn!("волна: pw-cat: {e}");
                    }
                    None
                }
            }
        };
        if let Some(mut out) = out {
            let mut bytes = [0; CHUNK * 2];
            let mut silent = true;
            while out.read_exact(&mut bytes).is_ok() {
                let level = level(&bytes);
                if level == 0.0 && silent {
                    continue;
                }
                silent = level == 0.0;
                if sender.send(Box::new(Level(level))).is_err() {
                    break;
                }
            }
        }
        let child = match run.lock() {
            Ok(mut run) => run.child.take(),
            Err(_) => return,
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        if run.lock().map_or(true, |run| run.stop) {
            return;
        }
        std::thread::sleep(RETRY);
    }
}

/// Уровень куска s16: среднеквадратичный, по шкале децибел.
fn level(bytes: &[u8]) -> f64 {
    let (samples, _) = bytes.as_chunks::<2>();
    let sum: f64 = (samples.iter())
        .map(|b| f64::from(i16::from_ne_bytes(*b)) / 32768.0)
        .map(|v| v * v)
        .sum();
    let rms = (sum / samples.len().max(1) as f64).sqrt();
    if rms <= 0.0 {
        return 0.0;
    }
    ((20.0 * rms.log10() - QUIET) / (LOUD - QUIET)).clamp(0.0, 1.0)
}

/// Форма линии сейчас.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Form {
    /// Насколько отходит от середины, точек.
    height: f64,
    /// Длина волны, точек.
    length: f64,
    /// Сколько волн уже прошло.
    phase: f64,
}

impl Form {
    pub fn path(&self, area: Rect, y: f64) -> Option<BezPath> {
        if self.height < FLAT {
            return None;
        }
        // Две волны навстречу: одна была бы ровной, как в учебнике.
        let at = |x: f64| {
            let long = (TAU * (x / self.length - self.phase)).sin();
            let short = (TAU * (x / (self.length * 0.618) + self.phase * 0.5)).sin();
            y + self.height * (0.68 * long + 0.32 * short)
        };
        let mut path = BezPath::new();
        path.move_to((area.x0, at(area.x0)));
        let steps = (area.width() / STEP).ceil() as usize;
        for i in 1..=steps {
            let x = (area.x0 + i as f64 * STEP).min(area.x1);
            path.line_to((x, at(x)));
        }
        Some(path)
    }
}

/// Волна всех панелей: у них один звук и одна форма.
#[derive(Default)]
pub struct Wave {
    meter: Option<Meter>,
    form: Rc<Cell<Form>>,
    level: f64,
    /// Когда был последний замер и последний шаг.
    heard: Duration,
    stepped: Duration,
    /// Сглаженная громкость.
    now: f64,
    /// Таймер кадров заведён.
    running: bool,
}

impl Wave {
    /// Слушать или нет: настройки могли поменяться.
    pub fn listen(&mut self, on: bool, sender: impl FnOnce() -> Sender) {
        match (on, self.meter.is_some()) {
            (true, false) => self.meter = Some(Meter::start(sender())),
            (false, true) => {
                self.meter = None;
                self.level = 0.0;
            }
            _ => {}
        }
    }

    pub fn form(&self) -> Rc<Cell<Form>> {
        self.form.clone()
    }

    /// Новый замер. `true` — линия стояла, пора завести кадры.
    pub fn heard(&mut self, level: f64, now: Duration) -> bool {
        self.level = level;
        self.heard = now;
        if self.running || level <= 0.0 {
            return false;
        }
        self.running = true;
        self.stepped = now;
        true
    }

    /// Шаг к `now`. `false` — линия снова прямая, кадров больше не надо.
    pub fn step(&mut self, config: &LineConfig, motion: &Motion, now: Duration) -> bool {
        let dt = now.saturating_sub(self.stepped).as_secs_f64();
        self.stepped = now;
        let quiet = now.saturating_sub(self.heard) > STALE;
        let goal = if quiet { 0.0 } else { self.level };
        // За длительность слоя волна проходит почти весь путь (e⁻⁴).
        let slow = motion.length().as_secs_f64() / 4.0;
        if slow > 0.0 {
            self.now += (goal - self.now) * (1.0 - (-dt / slow).exp());
        } else {
            self.now = 0.0;
        }
        let height = config.wave_height.clamp(0.0, 100.0) * self.now;
        self.running = slow > 0.0 && (goal > 0.0 || height >= FLAT);
        if !self.running {
            self.now = 0.0;
        }
        let length = config.wave_length.max(8.0);
        let was = self.form.get();
        self.form.set(Form {
            height: if self.running { height } else { 0.0 },
            length,
            phase: (was.phase + dt * config.wave_speed / length) % 2.0,
        });
        self.running
    }
}

/// Время между кадрами волны.
pub fn frame(config: &LineConfig) -> Duration {
    Duration::from_secs_f64(1.0 / config.wave_fps.clamp(5.0, 240.0))
}

#[cfg(test)]
mod tests {
    use vello_cpu::kurbo::Shape;

    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn config() -> LineConfig {
        LineConfig {
            enabled: true,
            wave: true,
            wave_height: 6.0,
            wave_length: 180.0,
            wave_speed: 40.0,
            wave_fps: 30.0,
        }
    }

    fn motion(ms: u64) -> Motion {
        Motion {
            duration: MS(ms),
            ..Motion::default()
        }
    }

    #[test]
    fn level_is_zero_in_silence_and_grows_with_loudness() {
        let tone = |loud: i16| -> f64 {
            let bytes: Vec<u8> = (0..CHUNK)
                .flat_map(|i| (if i % 2 == 0 { loud } else { -loud }).to_ne_bytes())
                .collect();
            level(&bytes)
        };
        assert_eq!(tone(0), 0.0);
        assert_eq!(tone(10), 0.0, "шорох — тоже тишина");
        assert!(tone(300) > 0.0 && tone(300) < tone(3000));
        assert_eq!(tone(i16::MAX), 1.0);
    }

    #[test]
    fn line_waves_while_it_plays_and_stops_in_silence() {
        let (config, motion) = (config(), motion(600));
        let mut wave = Wave::default();
        assert!(!wave.heard(0.0, MS(0)), "тишина кадров не просит");
        assert!(wave.heard(1.0, MS(1000)));
        assert!(!wave.heard(1.0, MS(1040)), "кадры уже идут");
        let mut t = 1000;
        while t < 2000 {
            t += 40;
            wave.heard(1.0, MS(t));
            assert!(wave.step(&config, &motion, MS(t)));
        }
        let area = Rect::new(0.0, 0.0, 1000.0, 40.0);
        let bounds = wave.form().get().path(area, 20.5).unwrap().bounding_box();
        assert_eq!((bounds.x0, bounds.x1), (0.0, 1000.0));
        assert!(bounds.height() > 6.0 && bounds.height() <= 12.0);
        // `pw-cat` замолчал, нуля не прислав: выход уснул.
        let mut frames = 0;
        while wave.step(&config, &motion, MS(t)) {
            t += 33;
            frames += 1;
            assert!(frames < 60, "линия не успокаивается");
        }
        assert_eq!(wave.form().get().path(area, 20.5), None);
        assert!(wave.heard(0.5, MS(t)), "снова звук — снова кадры");
    }

    #[test]
    fn disabled_motion_keeps_the_line_straight() {
        let off = Motion {
            enabled: false,
            ..motion(600)
        };
        let mut wave = Wave::default();
        wave.heard(1.0, MS(0));
        assert!(!wave.step(&config(), &off, MS(33)));
        assert_eq!(wave.form().get().height, 0.0);
    }

    /// Слушаем выход, а не микрофон.
    #[test]
    fn command_asks_for_the_output_monitor() {
        let command = command();
        let args: Vec<_> = command.get_args().filter_map(|a| a.to_str()).collect();
        let props = args.iter().find(|a| a.starts_with('{')).unwrap();
        assert!(props.contains("stream.capture.sink=true"));
        assert!(props.contains("node.passive=true"));
    }
}
