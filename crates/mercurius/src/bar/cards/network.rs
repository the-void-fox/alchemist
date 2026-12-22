//! Карточка сети: поднятые подключения — кабель, Wi-Fi, туннели — с
//! адресом, скоростью сейчас и переданным с загрузки, у Wi-Fi — ещё имя
//! сети. Всё локально: /sys/class/net, /proc/net/route, getifaddrs и
//! nl80211; в сеть и к NetworkManager не обращается.

use std::{
    collections::HashMap,
    fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    time::Instant,
};

use mercurius::{layout::Group, ui::Ui, widget::Response};

use super::{
    Ask, Facts, Source, nl80211,
    parts::{Fact, rule},
};
use crate::bar::{Config, cell::Ink, sys};

/// Что за подключение; порядок — как на карточке.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Cable,
    Wireless,
    Modem,
    Tunnel,
    Bridge,
    /// Остальное без железа: пары контейнеров, VLAN.
    Virtual,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Cable => "кабель",
            Kind::Wireless => "wi-fi",
            Kind::Modem => "модем",
            Kind::Tunnel => "туннель",
            Kind::Bridge => "мост",
            Kind::Virtual => "виртуальная",
        }
    }
}

/// Поднятое подключение.
#[derive(Clone, Debug, PartialEq)]
struct Link {
    name: String,
    kind: Kind,
    /// Имя беспроводной сети; в журнал не пишется.
    ssid: Option<String>,
    /// Первый адрес и сколько ещё.
    address: Option<String>,
    /// Через него — маршрут по умолчанию.
    default: bool,
    /// Байт с загрузки: принято и отдано.
    received: u64,
    sent: u64,
    /// Байт в секунду; `None` — замер пока один.
    speed: Option<(f64, f64)>,
}

type Addresses = HashMap<String, Vec<IpAddr>>;

/// Подключения из `sys` (`/sys/class/net`) и `route` (`/proc/net/route`) —
/// параметры, чтобы проверить на подставных; `ssid` — имя сети по имени
/// беспроводного интерфейса. Скорости — у [`Meter`].
fn links(
    sys: &Path,
    route: &Path,
    addresses: &Addresses,
    ssid: impl Fn(&str) -> Option<String>,
) -> Vec<Link> {
    let default = (fs::read_to_string(route).ok()).and_then(|t| sys::default_route(&t));
    let Ok(dir) = fs::read_dir(sys) else {
        return Vec::new();
    };
    let mut found: Vec<Link> = dir
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let default = default.as_deref() == Some(name.as_str());
            let own = addresses.get(&name).map_or(&[][..], Vec::as_slice);
            link(&entry.path(), name, own, default)
        })
        .collect();
    for l in found.iter_mut().filter(|l| l.kind == Kind::Wireless) {
        l.ssid = ssid(&l.name);
    }
    found.sort_by(|a, b| {
        let key = |l: &Link| (!l.default, l.kind, l.name.clone());
        key(a).cmp(&key(b))
    });
    found
}

/// Интерфейс, если это поднятое подключение. Железное — раз есть связь
/// (адрес может ещё не прийти), остальное — только с адресом: иначе это
/// служебные концы пар и мостов.
fn link(dir: &Path, name: String, addresses: &[IpAddr], default: bool) -> Option<Link> {
    const UP: u32 = 1;
    const LOOPBACK: u32 = 8;
    let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap_or_default();
    let flags = u32::from_str_radix(read("flags").trim().trim_start_matches("0x"), 16).ok()?;
    if flags & UP == 0 || flags & LOOPBACK != 0 {
        return None;
    }
    let kind = kind(dir, &read("uevent"), read("type").trim());
    let address = shown_address(addresses);
    let state = read("operstate");
    let there = match kind {
        Kind::Cable | Kind::Wireless | Kind::Modem => {
            matches!(state.trim(), "up" | "unknown")
        }
        _ => state.trim() != "down" && address.is_some(),
    };
    if !there {
        return None;
    }
    let bytes =
        |file: &str| (read(&format!("statistics/{file}")).trim().parse()).unwrap_or_default();
    Some(Link {
        name,
        kind,
        ssid: None,
        address,
        default,
        received: bytes("rx_bytes"),
        sent: bytes("tx_bytes"),
        speed: None,
    })
}

fn kind(dir: &Path, uevent: &str, link_type: &str) -> Kind {
    let device = (uevent.lines()).find_map(|l| l.trim().strip_prefix("DEVTYPE="));
    let has = |file: &str| dir.join(file).exists();
    match device {
        Some("wlan") => Kind::Wireless,
        _ if has("wireless") || has("phy80211") => Kind::Wireless,
        Some("wwan") => Kind::Modem,
        Some("wireguard") => Kind::Tunnel,
        // TUN и TAP; PPP, IPIP, SIT, GRE и прочие без канального уровня.
        _ if has("tun_flags") => Kind::Tunnel,
        _ if matches!(
            link_type,
            "512" | "768" | "769" | "776" | "778" | "823" | "65534"
        ) =>
        {
            Kind::Tunnel
        }
        Some("bridge") => Kind::Bridge,
        _ if has("bridge") => Kind::Bridge,
        _ if has("device") || has("bonding") => Kind::Cable,
        _ => Kind::Virtual,
    }
}

/// Адрес для показа: IPv4 раньше IPv6, местные для канала (fe80::) — не в
/// счёт; остальные — числом.
fn shown_address(addresses: &[IpAddr]) -> Option<String> {
    let mut seen: Vec<&IpAddr> = addresses
        .iter()
        .filter(|a| match a {
            IpAddr::V4(_) => true,
            IpAddr::V6(v6) => !v6.is_unicast_link_local(),
        })
        .collect();
    seen.sort_by_key(|a| a.is_ipv6());
    let first = seen.first()?;
    let more = seen
        .iter()
        .filter(|a| a.is_ipv4() == first.is_ipv4())
        .count()
        - 1;
    Some(match more {
        0 => first.to_string(),
        _ => format!("{first} +{more}"),
    })
}

/// Адреса интерфейсов от ядра, без разрешения имён и запросов в сеть.
fn addresses() -> Addresses {
    let mut found = Addresses::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs кладёт в `list` список, который живёт до
    // freeifaddrs; ниже он читается только между ними, а каждый указатель
    // проверяется на ноль. Адрес читается как тот тип, который назван в
    // `sa_family`; выравнивание не предполагается (read_unaligned).
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut at = list;
        while let Some(item) = at.as_ref() {
            at = item.ifa_next;
            if item.ifa_addr.is_null() || item.ifa_name.is_null() {
                continue;
            }
            let ip = match i32::from((*item.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let a = item.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)))
                }
                libc::AF_INET6 => {
                    let a = item.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                    IpAddr::V6(Ipv6Addr::from(a.sin6_addr.s6_addr))
                }
                _ => continue,
            };
            let name = std::ffi::CStr::from_ptr(item.ifa_name).to_string_lossy();
            found.entry(name.into_owned()).or_default().push(ip);
        }
        libc::freeifaddrs(list);
    }
    found
}

/// Замеряет скорости между чтениями.
pub struct Meter {
    sys: PathBuf,
    route: PathBuf,
    last: HashMap<String, (u64, u64)>,
    at: Option<Instant>,
}

impl Meter {
    pub fn new() -> Self {
        Self {
            sys: "/sys/class/net".into(),
            route: "/proc/net/route".into(),
            last: HashMap::new(),
            at: None,
        }
    }

    /// Новые подключения — со скоростью за `elapsed` секунд с прошлых.
    fn measure(&mut self, mut links: Vec<Link>, elapsed: f64) -> Vec<Link> {
        for l in &mut links {
            if let Some((received, sent)) = self.last.get(&l.name) {
                let rate = |now: u64, was: u64| now.saturating_sub(was) as f64 / elapsed;
                l.speed = Some((rate(l.received, *received), rate(l.sent, *sent)));
            }
        }
        self.last = (links.iter())
            .map(|l| (l.name.clone(), (l.received, l.sent)))
            .collect();
        links
    }
}

impl Source for Meter {
    fn read(&mut self, _: Vec<Ask>) -> Box<dyn Facts> {
        let links = links(&self.sys, &self.route, &addresses(), nl80211::ssid);
        let now = Instant::now();
        let elapsed = (self.at.replace(now)).map_or(1.0, |at| (now - at).as_secs_f64());
        Box::new(Net(self.measure(links, elapsed.max(0.001))))
    }
    /// Скорость — со второго замера: он — скоро, а не через весь срок.
    fn hurry(&self) -> bool {
        true
    }
}

/// Байты по-русски: «512 Б», «3,4 ГБ», «210 МБ».
fn amount(bytes: f64) -> String {
    let mut value = bytes.max(0.0);
    let mut units = ["Б", "КБ", "МБ", "ГБ", "ТБ"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    for next in units {
        // 1023,6 округлилось бы до 1024 — это уже следующая.
        if value.round() < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit != "Б" && value < 9.95 {
        format!("{value:.1} {unit}").replace('.', ",")
    } else {
        format!("{value:.0} {unit}")
    }
}

/// Что на карточке.
struct Net(Vec<Link>);

impl Facts for Net {
    fn shape(&self) -> String {
        (self.0.iter())
            .map(|l| {
                let named = l.ssid.is_some();
                format!("{} {} {} {named}\n", l.name, l.kind.name(), l.default)
            })
            .collect()
    }

    fn build(&self, ui: &mut Ui, _: &Config) {
        if self.0.is_empty() {
            ui.push(Fact::new("none", "сеть"));
        }
        for (n, l) in self.0.iter().enumerate() {
            if n > 0 {
                rule(ui);
            }
            let name = &l.name;
            // Через что идёт всё остальное — ярче.
            let ink = if l.default { Ink::Strong } else { Ink::Full };
            ui.group(Group::column().gap(0.0), |ui| {
                ui.push(Fact::named(&format!("name:{name}"), name, l.kind.name()).ink(ink));
                if l.ssid.is_some() {
                    // Строкой, а не в метке типа: та — прописными.
                    ui.push(Fact::new(&format!("ssid:{name}"), ""));
                }
                for row in ["address", "speed", "total"] {
                    ui.push(Fact::new(&format!("{row}:{name}"), ""));
                }
            });
        }
    }

    fn fill(&self, ui: &mut Ui, _: &Config) -> bool {
        let mut changed = false;
        let mut set = |id: String, label: &str, value: &str| {
            if let Some(fact) = ui.get_mut::<Fact>(&id) {
                changed |= fact.set(label, value);
            }
        };
        if self.0.is_empty() {
            set("none".into(), "сеть", "подключений нет");
        }
        for l in &self.0 {
            let name = &l.name;
            if let Some(ssid) = &l.ssid {
                set(format!("ssid:{name}"), "сеть", ssid);
            }
            let address = l.address.as_deref().unwrap_or("ещё нет");
            set(format!("address:{name}"), "адрес", address);
            let speed = match l.speed {
                Some((down, up)) => format!("↓ {}/с  ↑ {}/с", amount(down), amount(up)),
                None => "…".into(),
            };
            set(format!("speed:{name}"), "сейчас", &speed);
            let (received, sent) = (amount(l.received as f64), amount(l.sent as f64));
            let total = format!("↓ {received}  ↑ {sent}");
            set(format!("total:{name}"), "с загрузки", &total);
        }
        changed
    }

    fn respond(&mut self, _: &str, _: &Response, _: &Config) -> Vec<Ask> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Подставные /sys/class/net и /proc/net/route во временном каталоге.
    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Self {
            let root = format!("mercurius-net-{name}-{}", std::process::id());
            let root = std::env::temp_dir().join(root);
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("net")).unwrap();
            Self(root)
        }
        fn iface(&self, name: &str, files: &[(&str, &str)]) {
            let dir = self.0.join("net").join(name);
            fs::create_dir_all(dir.join("statistics")).unwrap();
            for (file, text) in files {
                match file.strip_suffix('/') {
                    Some(sub) => fs::create_dir_all(dir.join(sub)).unwrap(),
                    None => fs::write(dir.join(file), text).unwrap(),
                }
            }
        }
        fn links(&self, addresses: &Addresses) -> Vec<Link> {
            let ssid = |name: &str| Some(format!("сеть у {name}"));
            links(&self.0.join("net"), &self.0.join("route"), addresses, ssid)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const UP: (&str, &str) = ("flags", "0x1003\n");
    const LINKED: (&str, &str) = ("operstate", "up\n");

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|a| a.parse().unwrap()).collect()
    }

    #[test]
    fn links_from_a_fake_root() {
        let root = Fake::new("links");
        root.iface("lo", &[("flags", "0x9\n"), ("type", "772\n")]);
        root.iface(
            "eth0",
            &[
                UP,
                LINKED,
                ("type", "1\n"),
                ("device/", ""),
                ("statistics/rx_bytes", "3650722202\n"),
                ("statistics/tx_bytes", "1024\n"),
            ],
        );
        let wifi = [("type", "1\n"), ("device/", ""), ("wireless/", "")];
        root.iface("wlan0", &[&[UP, LINKED][..], &wifi].concat());
        root.iface(
            "wlan1",
            &[&[UP, ("operstate", "down\n")][..], &wifi].concat(),
        );
        let unknown = ("operstate", "unknown\n");
        let guard = ("uevent", "INTERFACE=wg0\nDEVTYPE=wireguard\n");
        root.iface(
            "wg0",
            &[("flags", "0x80d1\n"), unknown, guard, ("type", "65534\n")],
        );
        root.iface("wg1", &[("flags", "0x80d0\n"), unknown, guard]);
        root.iface(
            "tun0",
            &[("flags", "0x11d1\n"), unknown, ("tun_flags", "0x1\n")],
        );
        root.iface("br0", &[UP, LINKED, ("type", "1\n"), ("bridge/", "")]);
        root.iface("veth1", &[UP, LINKED, ("type", "1\n")]);
        root.iface("мусор", &[("flags", "не число\n")]);
        let route = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
                     wlan0\t00000000\t010200C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        fs::write(root.0.join("route"), route).unwrap();
        let addresses = Addresses::from([
            ("eth0".into(), ips(&["fe80::1", "192.0.2.17", "192.0.2.18"])),
            ("wg0".into(), ips(&["fd00::2", "10.0.0.2"])),
            ("tun0".into(), ips(&["2001:db8::7"])),
            ("br0".into(), ips(&["198.51.100.1"])),
            ("veth1".into(), ips(&["fe80::2"])),
        ]);
        let found = root.links(&addresses);
        let shown: Vec<_> = (found.iter())
            .map(|l| (l.name.as_str(), l.kind, l.address.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                // Маршрут по умолчанию — первым; адрес ещё не пришёл.
                ("wlan0", Kind::Wireless, None),
                ("eth0", Kind::Cable, Some("192.0.2.17 +1")),
                ("tun0", Kind::Tunnel, Some("2001:db8::7")),
                ("wg0", Kind::Tunnel, Some("10.0.0.2")),
                ("br0", Kind::Bridge, Some("198.51.100.1")),
            ]
        );
        // Имя сети спрашивается только у беспроводных.
        let named: Vec<_> = found.iter().filter_map(|l| l.ssid.as_deref()).collect();
        assert_eq!(named, ["сеть у wlan0"]);
        assert!(found[0].default && !found[1].default);
        assert_eq!((found[1].received, found[1].sent), (3_650_722_202, 1024));
        // Ни интерфейсов, ни маршрутов — пусто.
        let none = root.0.join("нет");
        assert!(links(&none, &none, &addresses, |_| None).is_empty());
    }

    #[test]
    fn speed_is_measured_between_reads() {
        let link = |received, sent| Link {
            name: "eth0".into(),
            kind: Kind::Cable,
            ssid: None,
            address: None,
            default: true,
            received,
            sent,
            speed: None,
        };
        let mut meter = Meter::new();
        assert_eq!(meter.measure(vec![link(1000, 50)], 1.0)[0].speed, None);
        let speed = meter.measure(vec![link(5000, 150)], 2.0)[0].speed;
        assert_eq!(speed, Some((2000.0, 50.0)));
        // Счётчик начался заново (интерфейс переподняли) — не отрицательная.
        let speed = meter.measure(vec![link(10, 250)], 1.0)[0].speed;
        assert_eq!(speed, Some((0.0, 100.0)));
        meter.measure(Vec::new(), 1.0);
        assert_eq!(meter.measure(vec![link(9, 9)], 1.0)[0].speed, None);
    }

    #[test]
    fn amounts() {
        assert_eq!(amount(0.0), "0 Б");
        assert_eq!(amount(512.0), "512 Б");
        assert_eq!(amount(1023.7), "1,0 КБ");
        assert_eq!(amount(1234.0 * 1024.0), "1,2 МБ");
        assert_eq!(amount(9.96 * 1024.0), "10 КБ");
        assert_eq!(amount(3.4 * 1024f64.powi(3)), "3,4 ГБ");
        assert_eq!(amount(5000.0 * 1024f64.powi(4)), "5000 ТБ");
    }

    #[test]
    fn own_addresses_are_read() {
        let found = addresses();
        // Петля есть и в песочнице сборки; нет её — нет и списка.
        if let Some(lo) = found.get("lo") {
            assert!(lo.iter().any(|a| a.is_loopback()), "{lo:?}");
        }
    }
}
