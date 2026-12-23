//! Живая линия: пока играет звук, линия за плашками повторяет его волну,
//! как осциллограф, или идёт своей тихой волной (`wave-form`).
//!
//! Звук — выход по умолчанию из PipeWire: `pw-cat` слушает монитор выхода
//! (`stream.capture.sink`, не микрофон) в своём потоке, а отсюда выходят
//! громкость и прореженные отсчёты. В памяти — последние полсекунды; звук
//! никуда не пишется и не посылается. Поток
//! пассивный: выход из-за него не просыпается, и в тишине, когда PipeWire
//! выход усыпил, `pw-cat` просто ждёт. Кадры — только пока линия движется.

use std::{
    cell::RefCell,
    collections::VecDeque,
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

use super::{LineConfig, WaveForm};

/// Отсчётов в секунду и в одном замере. `pw-cat` пишет кусками по 4 КБ: при
/// низкой частоте замеры шли бы рывками, раз в четверть секунды.
const RATE: usize = 48000;
const CHUNK: usize = RATE / 25;
/// Для формы столько отсчётов — в один: на линии видны только низкие и
/// средние частоты, остальное слилось бы в кашу.
const THIN: usize = 8;
/// Прореженных отсчётов в миллисекунду и сколько их помнить (полсекунды).
const PER_MS: f64 = (RATE / THIN) as f64 / 1000.0;
const MEMORY: usize = RATE / THIN / 2;
/// Точек осциллограммы на всю линию.
const POINTS: usize = 512;
/// На линии помещается не больше стольких горбов: чаще — уже шум.
const RIPPLES: usize = 40;
/// За столько секунд забывается прошлый громкий удар.
const FORGET: f64 = 1.5;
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

/// Кусок звука. Тишина приходит один раз.
pub struct Heard {
    /// Громкость от 0 до 1.
    pub level: f64,
    /// Отсчёты от −1 до 1, прореженные в `THIN` раз.
    pub samples: Vec<f32>,
}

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
                let samples = thin(&bytes);
                if sender.send(Box::new(Heard { level, samples })).is_err() {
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

/// Отсчёты для формы: каждый — среднее `THIN` соседних.
fn thin(bytes: &[u8]) -> Vec<f32> {
    let (samples, _) = bytes.as_chunks::<2>();
    (samples.chunks_exact(THIN))
        .map(|chunk| {
            let sum: f32 = (chunk.iter())
                .map(|b| f32::from(i16::from_ne_bytes(*b)) / 32768.0)
                .sum();
            sum / THIN as f32
        })
        .collect()
}

/// Форма линии сейчас.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// Насколько отходит от середины, точек.
    height: f64,
    /// Длина тихой волны, точек.
    length: f64,
    /// Сколько тихих волн уже прошло.
    phase: f64,
    /// Осциллограмма от края до края, от −1 до 1; пусто — тихая волна.
    trace: Vec<f32>,
}

impl Form {
    pub fn path(&self, area: Rect, y: f64) -> Option<BezPath> {
        if self.height < FLAT {
            return None;
        }
        let at = |x: f64| y + self.height * self.offset(x, area);
        let mut path = BezPath::new();
        path.move_to((area.x0, at(area.x0)));
        let steps = (area.width() / STEP).ceil() as usize;
        for i in 1..=steps {
            let x = (area.x0 + i as f64 * STEP).min(area.x1);
            path.line_to((x, at(x)));
        }
        Some(path)
    }

    /// Отклонение в точке `x`, от −1 до 1.
    fn offset(&self, x: f64, area: Rect) -> f64 {
        if let Some(last) = self.trace.len().checked_sub(1) {
            let pos = (x - area.x0) / area.width().max(1.0) * last as f64;
            let i = (pos as usize).min(last);
            let (a, b) = (self.trace[i], self.trace[(i + 1).min(last)]);
            // Вверх на экране — это меньше y.
            return -(f64::from(a) + f64::from(b - a) * pos.fract());
        }
        // Две волны навстречу: одна была бы ровной, как в учебнике.
        let long = (TAU * (x / self.length - self.phase)).sin();
        let short = (TAU * (x / (self.length * 0.618) + self.phase * 0.5)).sin();
        0.68 * long + 0.32 * short
    }
}

/// Осциллограф: последние отсчёты и линия по ним.
#[derive(Default)]
struct Scope {
    samples: VecDeque<f32>,
    /// Куда линия идёт и где она сейчас, от −1 до 1.
    goal: Vec<f32>,
    now: Vec<f32>,
    /// Недавняя вершина: по ней громкость растягивается на всю высоту.
    peak: f32,
}

impl Scope {
    /// Новый кусок звука громкостью `level`; на линии — `span` миллисекунд.
    fn hear(&mut self, samples: &[f32], level: f64, span: f64) {
        self.samples.extend(samples);
        let extra = self.samples.len().saturating_sub(MEMORY);
        self.samples.drain(..extra);
        self.now.resize(POINTS, 0.0);

        let window = ((span.clamp(5.0, 250.0) * PER_MS) as usize).max(2);
        let sound = smooth(self.samples.make_contiguous(), window / RIPPLES);
        let Some(room) = sound.len().checked_sub(window + 1) else {
            // Звука ещё меньше, чем на линию.
            return;
        };
        // Откуда начать: там, где кусок больше всего похож на то, что уже
        // на линии. Иначе ровный тон прыгал бы с каждым куском.
        let at = |start: usize, i: usize| {
            let pos = i as f64 / (POINTS - 1) as f64 * window as f64;
            let (k, part) = (pos as usize, pos.fract() as f32);
            let a = sound[start + k];
            let b = sound[(start + k + 1).min(sound.len() - 1)];
            a + (b - a) * part
        };
        let alike = |start: usize| -> f32 {
            (0..POINTS)
                .step_by(8)
                .map(|i| at(start, i) * self.now[i])
                .sum()
        };
        let mut best = (room, alike(room));
        for start in (room.saturating_sub(CHUNK / THIN)..room).rev() {
            let score = alike(start);
            if score > best.1 {
                best = (start, score);
            }
        }
        self.goal = (0..POINTS).map(|i| at(best.0, i)).collect();
        // Удар виден целиком сразу, тихое за ним — тише него.
        let top = self.goal.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let past = (-(samples.len() as f64) / PER_MS / 1000.0 / FORGET).exp();
        self.peak = top.max(self.peak * past as f32);
        let gain = level as f32 / self.peak.max(1e-6);
        self.goal.iter_mut().for_each(|v| *v *= gain);
    }

    fn silence(&mut self) {
        self.samples.clear();
        self.goal.clear();
        self.peak = 0.0;
    }

    /// Подвинуть линию к цели на долю `part`; вернуть, насколько она отходит.
    fn step(&mut self, part: f32) -> f32 {
        let mut top = 0.0f32;
        for (i, now) in self.now.iter_mut().enumerate() {
            *now += (self.goal.get(i).copied().unwrap_or(0.0) - *now) * part;
            top = top.max(now.abs());
        }
        top
    }
}

/// Скользящее среднее по `width` отсчётам, дважды: без изломов.
fn smooth(samples: &[f32], width: usize) -> Vec<f32> {
    let mut out = samples.to_vec();
    if width < 2 {
        return out;
    }
    for _ in 0..2 {
        let mut sum = 0.0f64;
        let source = out;
        out = Vec::with_capacity(source.len());
        for (i, v) in source.iter().enumerate() {
            sum += f64::from(*v);
            if i >= width {
                sum -= f64::from(source[i - width]);
            }
            out.push((sum / width as f64) as f32);
        }
    }
    out
}

/// Волна всех панелей: у них один звук и одна форма.
#[derive(Default)]
pub struct Wave {
    meter: Option<Meter>,
    form: Rc<RefCell<Form>>,
    scope: Scope,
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
                self.scope.silence();
            }
            _ => {}
        }
    }

    pub fn form(&self) -> Rc<RefCell<Form>> {
        self.form.clone()
    }

    /// Новый кусок звука. `true` — линия стояла, пора завести кадры.
    pub fn heard(&mut self, config: &LineConfig, sound: &Heard, now: Duration) -> bool {
        self.level = sound.level;
        self.heard = now;
        if sound.level <= 0.0 {
            self.scope.silence();
            return false;
        }
        if config.wave_form == WaveForm::Sound {
            (self.scope).hear(&sound.samples, sound.level, config.wave_span);
        }
        if self.running {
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
        if now.saturating_sub(self.heard) > STALE {
            self.level = 0.0;
            self.scope.silence();
        }
        // За длительность слоя волна проходит почти весь путь (e⁻⁴).
        let slow = motion.length().as_secs_f64() / 4.0;
        let part = |slow: f64| 1.0 - (-dt / slow).exp();
        let full = config.wave_height.clamp(0.0, 100.0);
        let length = config.wave_length.max(8.0);
        let mut form = self.form.borrow_mut();
        form.length = length;
        form.phase = (form.phase + dt * config.wave_speed / length) % 2.0;
        let height = if slow <= 0.0 {
            0.0
        } else if config.wave_form == WaveForm::Sound {
            self.now = 0.0;
            // Втрое живее тихой волны: иначе за звуком не успеть.
            let top = self.scope.step(part(slow / 3.0) as f32);
            form.trace.clone_from(&self.scope.now);
            form.height = full;
            full * f64::from(top)
        } else {
            form.trace.clear();
            self.now += (self.level - self.now) * part(slow);
            form.height = full * self.now;
            form.height
        };
        self.running = slow > 0.0 && (self.level > 0.0 || height >= FLAT);
        if !self.running {
            self.now = 0.0;
            self.scope.now.clear();
            form.trace.clear();
            form.height = 0.0;
        }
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
            wave_form: WaveForm::Calm,
            wave_span: 40.0,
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

    fn loud(level: f64) -> Heard {
        let samples = Vec::new();
        Heard { level, samples }
    }

    /// Кусок тона `hz` с отсчёта `from` (прореженного).
    fn tone(hz: f64, from: usize, level: f64) -> Heard {
        let samples = (from..from + CHUNK / THIN)
            .map(|i| (TAU * hz * i as f64 / PER_MS / 1000.0).sin() as f32 * 0.2)
            .collect();
        Heard { level, samples }
    }

    /// Проиграть тон секунду; что на линии в конце.
    fn play(wave: &mut Wave, config: &LineConfig, hz: f64) -> Form {
        for n in 0..25 {
            let now = MS(n as u64 * 40);
            wave.heard(config, &tone(hz, n * CHUNK / THIN, 1.0), now);
            assert!(wave.step(config, &motion(600), now + MS(20)));
        }
        wave.form().borrow().clone()
    }

    /// Сколько раз линия пересекла середину снизу вверх.
    fn waves(form: &Form) -> usize {
        (form.trace.windows(2))
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count()
    }

    #[test]
    fn sound_form_draws_the_waves_of_the_sound() {
        let config = LineConfig {
            wave_form: WaveForm::Sound,
            ..config()
        };
        // На линии 40 мс: у 100 Гц это 4 волны, у 200 Гц — 8.
        for (hz, count) in [(100.0, 4), (200.0, 8)] {
            let form = play(&mut Wave::default(), &config, hz);
            assert!(waves(&form).abs_diff(count) <= 1, "{hz}: {}", waves(&form));
            let area = Rect::new(0.0, 0.0, 1000.0, 40.0);
            let bounds = form.path(area, 20.5).unwrap().bounding_box();
            assert_eq!((bounds.x0, bounds.x1), (0.0, 1000.0));
            assert!(bounds.height() > 9.0 && bounds.height() <= 12.0);
        }
    }

    #[test]
    fn steady_tone_stands_still_and_silence_straightens_the_line() {
        let config = LineConfig {
            wave_form: WaveForm::Sound,
            ..config()
        };
        let mut wave = Wave::default();
        // 130 Гц не делится на куски нацело: без подгонки линия прыгала бы.
        let was = play(&mut wave, &config, 130.0);
        let mut t = 1000;
        wave.heard(&config, &tone(130.0, 25 * CHUNK / THIN, 1.0), MS(t));
        wave.step(&config, &motion(600), MS(t + 20));
        let now = wave.form().borrow().clone();
        let moved = (was.trace.iter().zip(&now.trace))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(moved < 0.2, "ровный тон прыгает: {moved}");
        wave.heard(&config, &loud(0.0), MS(t));
        let mut frames = 0;
        while wave.step(&config, &motion(600), MS(t)) {
            t += 33;
            frames += 1;
            assert!(frames < 60, "линия не успокаивается");
        }
        let form = wave.form();
        assert_eq!((form.borrow().height, form.borrow().trace.len()), (0.0, 0));
    }

    #[test]
    fn thinning_keeps_the_low_and_drops_the_high() {
        let bytes = |hz: f64| -> Vec<u8> {
            (0..CHUNK)
                .map(|i| (TAU * hz * i as f64 / RATE as f64).sin() * 16384.0)
                .flat_map(|v| (v as i16).to_ne_bytes())
                .collect()
        };
        let top = |hz| thin(&bytes(hz)).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert_eq!(thin(&bytes(100.0)).len(), CHUNK / THIN);
        assert!(top(100.0) > 0.45);
        assert!(top(12000.0) < 0.05);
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
        assert!(
            !wave.heard(&config, &loud(0.0), MS(0)),
            "тишина кадров не просит"
        );
        assert!(wave.heard(&config, &loud(1.0), MS(1000)));
        assert!(!wave.heard(&config, &loud(1.0), MS(1040)), "кадры уже идут");
        let mut t = 1000;
        while t < 2000 {
            t += 40;
            wave.heard(&config, &loud(1.0), MS(t));
            assert!(wave.step(&config, &motion, MS(t)));
        }
        let area = Rect::new(0.0, 0.0, 1000.0, 40.0);
        let bounds = wave
            .form()
            .borrow()
            .path(area, 20.5)
            .unwrap()
            .bounding_box();
        assert_eq!((bounds.x0, bounds.x1), (0.0, 1000.0));
        assert!(bounds.height() > 6.0 && bounds.height() <= 12.0);
        // `pw-cat` замолчал, нуля не прислав: выход уснул.
        let mut frames = 0;
        while wave.step(&config, &motion, MS(t)) {
            t += 33;
            frames += 1;
            assert!(frames < 60, "линия не успокаивается");
        }
        assert_eq!(wave.form().borrow().path(area, 20.5), None);
        assert!(
            wave.heard(&config, &loud(0.5), MS(t)),
            "снова звук — снова кадры"
        );
    }

    #[test]
    fn disabled_motion_keeps_the_line_straight() {
        let off = Motion {
            enabled: false,
            ..motion(600)
        };
        let mut wave = Wave::default();
        wave.heard(&config(), &loud(1.0), MS(0));
        assert!(!wave.step(&config(), &off, MS(33)));
        assert_eq!(wave.form().borrow().height, 0.0);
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
