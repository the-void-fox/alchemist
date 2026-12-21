//! История буфера обмена: `"` и слово — что копировали раньше; Enter
//! возвращает в буфер, Shift+Delete забывает одну запись, последняя строка —
//! всё, с переспросом.
//!
//! Слушает демон лаунчера (`mercurius launcher --daemon`) по
//! ext-data-control-v1 — своим соединением с композитором и в своём потоке:
//! чужая программа, которая не отдаёт скопированное или не закрывает трубу,
//! не задержит ни лаунчер, ни следующую запись.
//!
//! Что с записями:
//! - предложение с пометкой менеджера паролей ([`SECRET`]) не читается и не
//!   хранится вовсе, какая бы ни была у пометки ценность;
//! - только текст, не больше `max-kib`; больше `limit` записей — старые
//!   забываются;
//! - живут в памяти демона; `persist = true` — ещё и в файле, который
//!   читает только владелец; `persist = false` этот файл стирает;
//! - ничего в сеть, и текст записей никогда не попадает в журнал: у [`Clip`]
//!   и [`Copied`] нарочно нет `Debug`.

use std::{
    cell::RefCell,
    fs,
    io::{self, PipeReader, PipeWriter, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use mercurius::{dnd::TEXT_MIMES, shell::Sender};
use serde::{Deserialize, Serialize};
use smithay_client_toolkit::reexports::{
    client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
    },
    protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
        ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
    },
};
use tracing::{debug, info, warn};

use super::{
    Provider, history,
    item::{Action, Icon, Item, find_text, score},
};

/// Пометка менеджеров паролей (KeePassXC, Bitwarden, приватные окна
/// браузеров): это не хранить. Значение у неё одно — `secret`; его не
/// спрашиваем, хватает самой пометки.
const SECRET: &str = "x-kde-passwordManagerHint";
/// Сколько ждать данных от программы: дольше — считаем, что не отдаст.
const PATIENCE: Duration = Duration::from_secs(3);
/// Сколько символов записи показывать в строке.
const SHOWN: usize = 160;
/// Знак записи: кавычка, как у префикса.
const SIGN: &str = "❞";

/// Настройки источника, `[clipboard]`.
pub type Config = super::ClipboardConfig;

impl Config {
    fn max_bytes(&self) -> usize {
        self.max_kib.saturating_mul(1024)
    }
}

/// Одна запись. Без `Debug`: в журнал ей нельзя.
#[derive(Clone, Deserialize, Serialize)]
pub struct Clip {
    #[serde(skip)]
    id: u64,
    text: String,
    /// Когда скопировано, секунды Unix.
    at: u64,
}

/// Записи, новые — первыми.
pub struct Store {
    clips: Vec<Clip>,
    next: u64,
    limit: usize,
    max_bytes: usize,
    /// Файл, если история переживает перезапуск.
    path: Option<PathBuf>,
}

impl Store {
    /// Прочитать с диска, если так настроено; если нет — стереть, что
    /// осталось от прежней настройки.
    pub fn open(config: &Config) -> Self {
        let path = history::state_dir().map(|d| d.join("mercurius/clipboard.json"));
        Self::at(config, path)
    }

    fn at(config: &Config, path: Option<PathBuf>) -> Self {
        let mut store = Self {
            clips: Vec::new(),
            next: 0,
            limit: config.limit,
            max_bytes: config.max_bytes(),
            path: path.clone().filter(|_| config.persist),
        };
        let Some(path) = path else { return store };
        if !config.persist {
            erase(&path);
            return store;
        }
        let clips: Vec<Clip> = fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        for clip in clips.into_iter().rev() {
            store.put(clip.text, clip.at);
        }
        store
    }

    /// Новая запись. Такая уже есть — поднимается наверх, а не
    /// повторяется: так же и своё, возвращённое из истории.
    pub fn add(&mut self, text: String) {
        if self.put(text, history::now()) {
            self.save();
        }
    }

    fn put(&mut self, text: String, at: u64) -> bool {
        if self.limit == 0 || text.trim().is_empty() || text.len() > self.max_bytes {
            return false;
        }
        self.clips.retain(|c| c.text != text);
        self.clips.insert(
            0,
            Clip {
                id: self.next,
                text,
                at,
            },
        );
        self.next += 1;
        self.clips.truncate(self.limit);
        true
    }

    /// Настройки поменялись: те же записи с новым пределом и хранением.
    /// Хранение выключили — файл стирается, включили — пишется.
    pub fn reconfigure(&mut self, config: &Config) {
        self.limit = config.limit;
        self.max_bytes = config.max_bytes();
        self.clips.truncate(self.limit);
        let path = history::state_dir().map(|d| d.join("mercurius/clipboard.json"));
        self.repath(config.persist, path);
    }

    fn repath(&mut self, persist: bool, path: Option<PathBuf>) {
        if persist {
            self.path = path;
            self.save();
        } else if let Some(old) = self.path.take().or(path) {
            erase(&old);
        }
    }

    pub fn text(&self, id: u64) -> Option<&str> {
        let clip = self.clips.iter().find(|c| c.id == id)?;
        Some(&clip.text)
    }

    pub fn remove(&mut self, id: u64) {
        self.clips.retain(|c| c.id != id);
        self.save();
    }

    pub fn clear(&mut self) {
        self.clips.clear();
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if self.clips.is_empty() {
            erase(path);
            return;
        }
        let written = serde_json::to_vec(&self.clips)
            .map_err(io::Error::from)
            .and_then(|data| write_private(path, &data));
        if let Err(e) = written {
            warn!("история буфера: {}: {e}", path.display());
        }
    }
}

fn erase(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        warn!("историю буфера не стереть: {}: {e}", path.display());
    }
}

/// Записать так, чтобы прочитал только владелец: права — с создания, а не
/// после, и подмена целиком.
fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    // Остался от оборванной записи — права у него могли быть любые.
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(data)?;
    fs::rename(&tmp, path)
}

/// История одна на лаунчер: её пополняет он, а показывает источник.
pub type Shared = Rc<RefCell<Store>>;

/// Включённая история: записи и, у демона, поток, который их собирает.
pub struct Keeper {
    pub config: Config,
    pub store: Shared,
    _listener: Option<Listener>,
}

impl Keeper {
    /// Привести историю `keeper` к настройкам `config`: включить, выключить
    /// (записи в памяти забываются, поток перестаёт слушать) или
    /// перенастроить, не теряя записей.
    pub fn update(keeper: &mut Option<Self>, config: &Config, daemon: bool, sender: Sender) {
        match keeper {
            Some(k) if config.enable => {
                k.store.borrow_mut().reconfigure(config);
                if k.config.max_kib != config.max_kib && daemon {
                    // Новый предел — новому потоку; старый кончится сам.
                    k._listener = None;
                    k._listener = Listener::start(sender, config.max_bytes())
                        .inspect_err(|e| warn!("буфер обмена не слушать: {e:#}"))
                        .ok();
                }
                k.config = config.clone();
            }
            _ => *keeper = Self::start(config, daemon, sender),
        }
    }

    /// `None` — истории нет: выключена, композитор не умеет
    /// ext-data-control-v1 или это не демон, а на диске её не держат.
    fn start(config: &Config, daemon: bool, sender: Sender) -> Option<Self> {
        if !config.enable || !(daemon || config.persist) {
            return None;
        }
        let listener = if daemon {
            match Listener::start(sender, config.max_bytes()) {
                Ok(listener) => Some(listener),
                Err(e) => {
                    info!("истории буфера не будет: {e:#}");
                    return None;
                }
            }
        } else {
            None
        };
        Some(Self {
            config: config.clone(),
            store: Rc::new(RefCell::new(Store::open(config))),
            _listener: listener,
        })
    }
}

/// Скопировали текст: сообщение лаунчеру. Без `Debug` — см. начало файла.
pub struct Copied(pub String);

/// Поток, который слушает буфер. Уронили — поток кончается: выключенный
/// источник ничего больше не читает.
struct Listener {
    /// Закроется вместе с нами — поток это увидит.
    _stop: PipeWriter,
}

impl Listener {
    fn start(sender: Sender, max_bytes: usize) -> Result<Self> {
        let conn = Connection::connect_to_env().context("нет Wayland-дисплея")?;
        let (globals, queue) = registry_queue_init::<Ears>(&conn).context("реестр Wayland")?;
        let qh = queue.handle();
        let manager: Manager = globals.bind(&qh, 1..=1, ()).context(
            "композитор не даёт ext-data-control-v1: не умеет или не разрешил \
                 (в Alchemist — [permissions] clipboard)",
        )?;
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).context("нет wl_seat")?;
        manager.get_data_device(&seat, &qh, ());
        let (stopped, stop) = io::pipe().context("труба")?;
        let ears = Ears {
            sender,
            max_bytes,
            transfer: None,
            finished: false,
        };
        std::thread::Builder::new()
            .name("launcher-clipboard".into())
            .spawn(move || {
                if let Err(e) = listen(&conn, queue, ears, &stopped) {
                    warn!("буфер обмена больше не слушаю: {e:#}");
                }
            })?;
        debug!("буфер обмена: слушаю");
        Ok(Self { _stop: stop })
    }
}

/// Состояние потока.
struct Ears {
    sender: Sender,
    max_bytes: usize,
    /// Что сейчас читаем: одно, последнее — новое скопированное важнее.
    transfer: Option<Transfer>,
    /// Места (мыши и клавиатуры) больше нет.
    finished: bool,
}

/// Чужая труба: читаем, сколько дают, но не дольше и не больше
/// положенного.
struct Transfer {
    pipe: PipeReader,
    data: Vec<u8>,
    max: usize,
    until: Instant,
}

/// Чем кончилось очередное чтение.
enum Pumped {
    More,
    Done(String),
    /// Не текст, слишком много или труба сломалась: записи не будет.
    Dropped,
}

impl Transfer {
    fn new(pipe: PipeReader, max: usize) -> Self {
        Self {
            pipe,
            data: Vec::new(),
            max,
            until: Instant::now() + PATIENCE,
        }
    }

    /// Труба готова — взять из неё один кусок. Читает только этот поток, и
    /// только после `poll`, так что чтение не ждёт.
    fn pump(&mut self) -> Pumped {
        let mut chunk = [0; 16 * 1024];
        match self.pipe.read(&mut chunk) {
            Ok(0) => match String::from_utf8(std::mem::take(&mut self.data)) {
                Ok(text) => Pumped::Done(text),
                Err(_) => {
                    debug!("скопированное — не UTF-8, не храню");
                    Pumped::Dropped
                }
            },
            Ok(n) if self.data.len() + n > self.max => {
                debug!("скопированное больше {} байт — не храню", self.max);
                Pumped::Dropped
            }
            Ok(n) => {
                self.data.extend_from_slice(&chunk[..n]);
                Pumped::More
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Pumped::More,
            Err(e) => {
                debug!("скопированное не прочитать: {e}");
                Pumped::Dropped
            }
        }
    }
}

/// Ждать композитор, конец работы и трубу сразу; без событий поток спит.
fn listen(
    conn: &Connection,
    mut queue: EventQueue<Ears>,
    mut ears: Ears,
    stopped: &PipeReader,
) -> Result<()> {
    loop {
        queue.dispatch_pending(&mut ears)?;
        if ears.finished {
            bail!("композитор убрал устройство ввода");
        }
        conn.flush().context("соединение")?;
        let Some(guard) = conn.prepare_read() else {
            continue;
        };
        let left = |t: &Transfer| t.until.saturating_duration_since(Instant::now());
        let ready = wait(
            [
                Some(guard.connection_fd()),
                Some(stopped.as_fd()),
                ears.transfer.as_ref().map(|t| t.pipe.as_fd()),
            ],
            ears.transfer.as_ref().map(left),
        )?;
        if ready[1] {
            return Ok(());
        }
        if ready[0] {
            match guard.read() {
                Ok(_) => {}
                Err(smithay_client_toolkit::reexports::client::backend::WaylandError::Io(e))
                    if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("соединение"),
            }
        } else {
            drop(guard);
        }
        let Some(transfer) = &mut ears.transfer else {
            continue;
        };
        let pumped = if ready[2] {
            transfer.pump()
        } else if transfer.until <= Instant::now() {
            debug!("программа не отдала скопированное за {PATIENCE:?}");
            Pumped::Dropped
        } else {
            continue;
        };
        match pumped {
            Pumped::More => {
                // Дают по капле — предел времени тот же, на всё сразу.
                if transfer.until <= Instant::now() {
                    debug!("скопированное идёт слишком медленно — не храню");
                    ears.transfer = None;
                }
            }
            Pumped::Dropped => ears.transfer = None,
            Pumped::Done(text) => {
                ears.transfer = None;
                debug!(bytes = text.len(), "скопировано — в историю");
                if ears.sender.send(Box::new(Copied(text))).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// `poll` на чтение: какие из дескрипторов готовы (или закрыты с той
/// стороны); `timeout` — не дольше.
fn wait<const N: usize>(
    fds: [Option<BorrowedFd<'_>>; N],
    timeout: Option<Duration>,
) -> io::Result<[bool; N]> {
    let mut polled = fds.map(|fd| libc::pollfd {
        // Отрицательный poll пропускает.
        fd: fd.map_or(-1, |fd| fd.as_raw_fd()),
        events: libc::POLLIN,
        revents: 0,
    });
    // С запасом в миллисекунду: не проснуться чуть раньше срока.
    let ms = timeout.map_or(-1, |t| t.as_millis().min(60_000) as i32 + 1);
    // SAFETY: указатель и длина — от одного массива, дескрипторы открыты,
    // пока живы ссылки в `fds`.
    let n = unsafe { libc::poll(polled.as_mut_ptr(), N as libc::nfds_t, ms) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
        return Ok([false; N]);
    }
    Ok(polled.map(|p| p.revents != 0))
}

/// Какой тип попросить у предложенного: `None` — не текст или секрет.
fn wanted(mimes: &[String]) -> Option<&'static str> {
    let has = |want: &str| mimes.iter().any(|m| m.eq_ignore_ascii_case(want));
    if has(SECRET) {
        return None;
    }
    TEXT_MIMES.into_iter().find(|want| has(want))
}

/// Типы, что предлагает программа: приходят по одному, до самого выбора.
type Mimes = Mutex<Vec<String>>;

impl Ears {
    /// В буфер положили новое: попросить текст, если его можно хранить.
    fn selected(&mut self, offer: &Offer) {
        // Прежнее ещё не дочитано — уже не важно.
        self.transfer = None;
        let Some(mimes) = offer.data::<Mimes>() else {
            return;
        };
        let mimes = mimes.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(mime) = wanted(&mimes) else {
            debug!("в буфере не текст или секрет — не читаю");
            return;
        };
        match io::pipe() {
            // Свой конец для записи закрываем сразу: иначе не увидеть, что
            // программа дописала.
            Ok((pipe, theirs)) => {
                offer.receive(mime.into(), theirs.as_fd());
                self.transfer = Some(Transfer::new(pipe, self.max_bytes));
            }
            Err(e) => warn!("труба для буфера обмена: {e}"),
        }
    }
}

impl Dispatch<Device, ()> for Ears {
    fn event(
        ears: &mut Self,
        _: &Device,
        event: device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            device::Event::Selection { id: Some(offer) } => {
                ears.selected(&offer);
                offer.destroy();
            }
            // Выделенное мышью в историю не идёт.
            device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            device::Event::Finished => ears.finished = true,
            _ => {}
        }
    }

    event_created_child!(Ears, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, Mimes::default()),
    ]);
}

impl Dispatch<Offer, Mimes> for Ears {
    fn event(
        _: &mut Self,
        _: &Offer,
        event: offer::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let offer::Event::Offer { mime_type } = event {
            (mimes.lock().unwrap_or_else(PoisonError::into_inner)).push(mime_type);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Ears {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Ears: Manager);
delegate_noop!(Ears: ignore WlSeat);

/// Источник строк.
pub struct Clips {
    prefix: String,
    store: Shared,
}

impl Clips {
    pub fn new(prefix: &str, store: Shared) -> Self {
        Self {
            prefix: prefix.into(),
            store,
        }
    }
}

impl Provider for Clips {
    fn name(&self) -> &'static str {
        "clipboard"
    }

    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }

    fn nothing(&self) -> &'static str {
        "История буфера пуста"
    }

    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        // Среди программ чужому глазу её не показывать: только по префиксу.
        if !exclusive {
            return;
        }
        let store = self.store.borrow();
        let now = history::now();
        let query = query.trim();
        for (i, clip) in store.clips.iter().enumerate() {
            let found = find_text(&clip.text, query);
            if !query.is_empty() && found.is_none() {
                continue;
            }
            out.push(
                Item::new(
                    preview(&clip.text, found.unwrap_or(0)),
                    "буфер",
                    Action::Clip(clip.id),
                )
                .subtitle(about(clip, now))
                .icon(Icon::Glyph(SIGN.into()))
                // Порядок — по времени, что ни набрано.
                .score(1.0 - i as f64 / 1e4),
            );
        }
        let all = ["очистить историю", "забыть удалить всё", "clear"];
        let asked = query.is_empty() || all.iter().any(|words| score(query, words) >= 0.6);
        if asked && !store.clips.is_empty() {
            let place = if store.path.is_some() {
                "и на диске"
            } else {
                "только в памяти"
            };
            out.push(
                Item::new("Очистить историю", "буфер", Action::ClearClips)
                    .subtitle(format!("Записей — {}, {place}", store.clips.len()))
                    .icon(Icon::Glyph("🜂".into()))
                    .confirm(),
            );
        }
    }
}

/// Текст одной строкой: переводы строк — знаком ↵, пробелы по краям строк
/// и пустые строки — долой. Совпавшее с запросом (`at`, номер символа)
/// далеко от начала — показать с него.
fn preview(text: &str, at: usize) -> String {
    let start = if at > SHOWN / 3 { at - SHOWN / 8 } else { 0 };
    let rest: String = text.chars().skip(start).take(SHOWN * 8).collect();
    let line = rest
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ↵ ");
    let mut out: String = if start > 0 {
        "…".into()
    } else {
        String::new()
    };
    let mut chars = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .peekable();
    out.extend(chars.by_ref().take(SHOWN));
    if chars.peek().is_some() {
        out.push('…');
    }
    out
}

/// «5 мин назад · 3 строки · 214 знаков»: когда и сколько.
fn about(clip: &Clip, now: u64) -> String {
    let mut parts = vec![ago(now.saturating_sub(clip.at))];
    let lines = clip.text.trim().lines().count();
    if lines > 1 {
        parts.push(format!(
            "{lines} {}",
            plural(lines, ["строка", "строки", "строк"])
        ));
    }
    let chars = clip.text.chars().count();
    parts.push(format!(
        "{chars} {}",
        plural(chars, ["знак", "знака", "знаков"])
    ));
    parts.join(" · ")
}

/// Сколько прошло, словами.
fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "Только что".into(),
        60..3600 => format!("{} мин назад", seconds / 60),
        3600..86_400 => format!("{} ч назад", seconds / 3600),
        _ => {
            let days = (seconds / 86_400) as usize;
            format!("{days} {} назад", plural(days, ["день", "дня", "дней"]))
        }
    }
}

/// Один знак, два знака, пять знаков.
fn plural(n: usize, forms: [&'static str; 3]) -> &'static str {
    match (n % 10, n % 100) {
        (1, r) if r != 11 => forms[0],
        (2..=4, r) if !(12..=14).contains(&r) => forms[1],
        _ => forms[2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn config() -> Config {
        super::super::ClipboardConfig {
            enable: true,
            prefix: "\"".into(),
            limit: 3,
            max_kib: 1,
            persist: false,
        }
    }

    fn texts(store: &Store) -> Vec<&str> {
        store.clips.iter().map(|c| c.text.as_str()).collect()
    }

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn old_clips_are_forgotten() {
        let mut s = Store::at(&config(), None);
        for t in ["а", "б", "в", "г"] {
            s.add(t.into());
        }
        assert_eq!(texts(&s), ["г", "в", "б"]);
        let mut none = Store::at(
            &Config {
                limit: 0,
                ..config()
            },
            None,
        );
        none.add("а".into());
        assert!(none.clips.is_empty());
    }

    #[test]
    fn repeat_rises_instead_of_doubling() {
        let mut s = Store::at(&config(), None);
        for t in ["а", "б", "в", "а"] {
            s.add(t.into());
        }
        assert_eq!(texts(&s), ["а", "в", "б"]);
    }

    #[test]
    fn too_big_and_blank_are_not_kept() {
        let mut s = Store::at(&config(), None);
        s.add("я".repeat(512));
        s.add("я".repeat(513));
        s.add(" \n\t".into());
        s.add(String::new());
        assert_eq!(s.clips.len(), 1);
        assert_eq!(s.clips[0].text.len(), 1024);
    }

    #[test]
    fn remove_one_and_clear() {
        let mut s = Store::at(&config(), None);
        for t in ["а", "б", "в"] {
            s.add(t.into());
        }
        let id = s.clips[1].id;
        assert_eq!(s.text(id), Some("б"));
        s.remove(id);
        assert_eq!(texts(&s), ["в", "а"]);
        assert_eq!(s.text(id), None);
        s.clear();
        assert!(s.clips.is_empty());
    }

    #[test]
    fn secrets_are_never_asked_for() {
        let text = "text/plain;charset=utf-8";
        assert_eq!(
            wanted(&mimes(&["text/html", "text/plain", text])),
            Some(text)
        );
        assert_eq!(wanted(&mimes(&["text/plain"])), Some("text/plain"));
        assert_eq!(wanted(&mimes(&["image/png"])), None);
        assert_eq!(wanted(&[]), None);
        for hint in ["x-kde-passwordManagerHint", "X-KDE-PasswordManagerHint"] {
            assert_eq!(wanted(&mimes(&[text, "text/plain", hint])), None);
            assert_eq!(wanted(&mimes(&[hint, text])), None);
        }
    }

    #[test]
    fn file_only_on_demand_and_only_for_the_owner() {
        let dir = std::env::temp_dir().join(format!("mercurius-clips-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("mercurius/clipboard.json");
        // По умолчанию на диске ничего не появляется.
        let mut s = Store::at(&config(), Some(path.clone()));
        s.add("а".into());
        assert!(!path.exists());

        let keep = Config {
            persist: true,
            ..config()
        };
        let mut s = Store::at(&keep, Some(path.clone()));
        s.add("а".into());
        s.add("б\n«в»".into());
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Чужие права у недописанного файла не наследуются.
        fs::write(path.with_extension("json.tmp"), "").unwrap();
        s.add("г".into());
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let mut s = Store::at(&keep, Some(path.clone()));
        assert_eq!(texts(&s), ["г", "б\n«в»", "а"]);
        // Предел поменьше — старое не читается.
        let fewer = Config {
            limit: 1,
            ..keep.clone()
        };
        assert_eq!(texts(&Store::at(&fewer, Some(path.clone()))), ["г"]);
        // Очистили — файла нет; выключили хранение — тоже.
        s.clear();
        assert!(!path.exists());
        s.add("д".into());
        assert!(path.exists());
        assert!(Store::at(&config(), Some(path.clone())).clips.is_empty());
        assert!(!path.exists());
        // То же на ходу: записи остаются в памяти, файл — по настройке.
        let mut s = Store::at(&config(), Some(path.clone()));
        s.add("е".into());
        s.repath(true, Some(path.clone()));
        assert!(path.exists());
        s.repath(false, Some(path.clone()));
        assert!(!path.exists());
        assert_eq!(texts(&s), ["е"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn transfer_stops_at_the_limit_and_takes_only_text() {
        let send = |data: &[u8], max: usize| {
            let (pipe, mut theirs) = io::pipe().unwrap();
            theirs.write_all(data).unwrap();
            drop(theirs);
            let mut t = Transfer::new(pipe, max);
            loop {
                match t.pump() {
                    Pumped::More => {}
                    Pumped::Done(text) => return Some(text),
                    Pumped::Dropped => return None,
                }
            }
        };
        assert_eq!(send("привет".as_bytes(), 100).as_deref(), Some("привет"));
        assert_eq!(send(&[b'a'; 100], 100).map(|t| t.len()), Some(100));
        assert_eq!(send(&[b'a'; 101], 100), None);
        assert_eq!(send(&[0xff, 0xfe], 100), None);
    }

    #[test]
    fn silent_pipe_does_not_hang() {
        // Труба открыта, но в неё не пишут: ждём ровно срок.
        let (pipe, theirs) = io::pipe().unwrap();
        let start = Instant::now();
        let ready = wait([Some(pipe.as_fd()), None], Some(Duration::from_millis(30)));
        assert_eq!(ready.unwrap(), [false, false]);
        assert!(start.elapsed() >= Duration::from_millis(30));
        // Закрыли — видно сразу.
        drop(theirs);
        assert_eq!(
            wait([Some(pipe.as_fd()), None], None).unwrap(),
            [true, false]
        );
    }

    #[test]
    fn rows_show_text_in_one_line() {
        assert_eq!(preview("  одна\n\n\tдве\r\nтри  ", 0), "одна ↵ две ↵ три");
        assert_eq!(preview("a\u{1b}[0m", 0), "a [0m");
        let long = "я".repeat(500);
        let shown = preview(&long, 0);
        assert_eq!(shown.chars().count(), SHOWN + 1);
        assert!(shown.ends_with('…'));
        // Совпало далеко — строка начинается недалеко от него.
        let far = format!("{}игла{}", "сено ".repeat(100), " сено".repeat(100));
        let shown = preview(&far, find_text(&far, "игла").unwrap());
        assert!(shown.starts_with('…') && shown.contains("игла"));
    }

    #[test]
    fn search_filters_and_clear_asks() {
        let store = Rc::new(RefCell::new(Store::at(&config(), None)));
        let mut source = Clips::new("\"", store.clone());
        let mut find = |q: &str, exclusive| {
            let mut out = Vec::new();
            source.query(q, exclusive, &mut out);
            out
        };
        assert!(find("", true).is_empty(), "пусто — и чистить нечего");
        store.borrow_mut().add("Ёлка\nзелёная".into());
        store.borrow_mut().add("cargo build".into());
        assert!(find("cargo", false).is_empty(), "без префикса — молчит");
        let all = find("", true);
        assert_eq!(all[0].title, "cargo build");
        assert!(all.iter().all(|i| i.key.is_none()), "в частое не попадает");
        let last = all.last().unwrap();
        assert!(last.action == Action::ClearClips && last.confirm);
        let found = find("елка", true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Ёлка ↵ зелёная");
        let clear = find("очист", true);
        assert_eq!(clear.len(), 1);
        assert_eq!(clear[0].action, Action::ClearClips);
    }

    #[test]
    fn age_and_size_in_words() {
        let clip = Clip {
            id: 0,
            text: "раз\nдва".into(),
            at: 1000,
        };
        assert_eq!(about(&clip, 1010), "Только что · 2 строки · 7 знаков");
        assert_eq!(ago(61), "1 мин назад");
        assert_eq!(ago(7200), "2 ч назад");
        assert_eq!(ago(86_400), "1 день назад");
        assert_eq!(ago(86_400 * 12), "12 дней назад");
        assert_eq!(plural(21, ["знак", "знака", "знаков"]), "знак");
        assert_eq!(plural(111, ["знак", "знака", "знаков"]), "знаков");
    }
}
