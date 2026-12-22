//! Имя беспроводной сети (SSID) у ядра: nl80211 через generic netlink.
//! Молча: старый ioctl (SIOCGIWESSID) пишет предупреждения в журнал ядра.
//! Любая неудача — имени просто нет; в журнал ничего не пишется.

use std::{
    ffi::CString,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

// Из linux/nl80211.h: в libc этих номеров нет.
const CMD_GET_INTERFACE: u8 = 5;
const CMD_NEW_INTERFACE: u8 = 7;
const ATTR_IFINDEX: u16 = 3;
const ATTR_SSID: u16 = 52;

/// Заголовки: nlmsghdr, genlmsghdr и nlattr.
const NL_HEADER: usize = 16;
const GENL_HEADER: usize = 4;
const ATTR_HEADER: usize = 4;

/// Имя сети, к которой подключён интерфейс `interface`.
pub fn ssid(interface: &str) -> Option<String> {
    let name = CString::new(interface).ok()?;
    // SAFETY: `name` — строка с нулём на конце и живёт во время вызова.
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return None;
    }
    let socket = socket()?;
    let ask = request(
        libc::GENL_ID_CTRL as u16,
        libc::CTRL_CMD_GETFAMILY as u8,
        libc::CTRL_ATTR_FAMILY_NAME as u16,
        b"nl80211\0",
    );
    let family = family_id(&exchange(&socket, &ask)?)?;
    let ask = request(
        family,
        CMD_GET_INTERFACE,
        ATTR_IFINDEX,
        &index.to_ne_bytes(),
    );
    ssid_of(&exchange(&socket, &ask)?, family)
}

/// Сокет generic netlink; ответа ждёт недолго — карточка не должна виснуть.
fn socket() -> Option<OwnedFd> {
    // SAFETY: socket не берёт указателей; неотрицательный дескриптор — новый
    // и ничей, OwnedFd его закроет. setsockopt читает `wait` только во время
    // вызова, и размер назван его же.
    unsafe {
        let raw = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_GENERIC,
        );
        if raw < 0 {
            return None;
        }
        let socket = OwnedFd::from_raw_fd(raw);
        let wait = libc::timeval {
            tv_sec: 0,
            tv_usec: 200_000,
        };
        let set = libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            std::ptr::from_ref(&wait).cast(),
            size_of_val(&wait) as libc::socklen_t,
        );
        (set == 0).then_some(socket)
    }
}

/// Запрос ядру и одна датаграмма в ответ.
fn exchange(socket: &OwnedFd, request: &[u8]) -> Option<Vec<u8>> {
    let mut reply = vec![0u8; 8192];
    // SAFETY: send читает `request`, recv пишет в `reply`; длины — их же,
    // оба буфера живут во время вызовов.
    let got = unsafe {
        let fd = socket.as_raw_fd();
        let sent = libc::send(fd, request.as_ptr().cast(), request.len(), 0);
        if usize::try_from(sent).ok()? != request.len() {
            return None;
        }
        libc::recv(fd, reply.as_mut_ptr().cast(), reply.len(), 0)
    };
    reply.truncate(usize::try_from(got).ok()?);
    Some(reply)
}

/// Выравнивание netlink — по четыре байта.
fn aligned(len: usize) -> usize {
    len.next_multiple_of(4)
}

/// Сообщение с одним атрибутом.
fn request(message: u16, command: u8, kind: u16, data: &[u8]) -> Vec<u8> {
    let attr = ATTR_HEADER + data.len();
    let len = NL_HEADER + GENL_HEADER + aligned(attr);
    let mut out = Vec::with_capacity(len);
    out.extend((len as u32).to_ne_bytes());
    out.extend(message.to_ne_bytes());
    out.extend((libc::NLM_F_REQUEST as u16).to_ne_bytes());
    // Номер и отправитель не нужны: на сокете один разговор по очереди.
    out.extend([0; 8]);
    out.extend([command, 1, 0, 0]);
    out.extend((attr as u16).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(data);
    out.resize(len, 0);
    out
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Атрибут `kind` из сообщения семейства `message` с командой `command`.
/// Обрезанное и битое — `None`: длина короче заголовка дальше не читается,
/// так что каждый шаг продвигается вперёд.
fn attribute(mut reply: &[u8], message: u16, command: u8, kind: u16) -> Option<&[u8]> {
    loop {
        let len = usize::try_from(u32_at(reply, 0)?).ok()?;
        if len < NL_HEADER {
            return None;
        }
        let body = reply.get(NL_HEADER..len)?;
        let found = u16_at(reply, 4)?;
        if i32::from(found) == libc::NLMSG_ERROR {
            return None;
        }
        if found == message && body.first() == Some(&command) {
            let mut rest = body.get(GENL_HEADER..)?;
            loop {
                let len = usize::from(u16_at(rest, 0)?);
                if len < ATTR_HEADER {
                    return None;
                }
                let data = rest.get(ATTR_HEADER..len)?;
                if u16_at(rest, 2)? & libc::NLA_TYPE_MASK as u16 == kind {
                    return Some(data);
                }
                rest = rest.get(aligned(len)..)?;
            }
        }
        reply = reply.get(aligned(len)..)?;
    }
}

/// Номер семейства nl80211 из ответа управляющего.
fn family_id(reply: &[u8]) -> Option<u16> {
    // CTRL_CMD_NEWFAMILY — ответ на CTRL_CMD_GETFAMILY.
    let data = attribute(
        reply,
        libc::GENL_ID_CTRL as u16,
        libc::CTRL_CMD_NEWFAMILY as u8,
        libc::CTRL_ATTR_FAMILY_ID as u16,
    )?;
    u16_at(data, 0)
}

/// Имя сети из ответа про интерфейс. SSID — просто байты: не UTF-8
/// показывается с заменами, управляющие символы выбрасываются.
fn ssid_of(reply: &[u8], family: u16) -> Option<String> {
    let data = attribute(reply, family, CMD_NEW_INTERFACE, ATTR_SSID)?;
    let name: String = String::from_utf8_lossy(data)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILY: u16 = 33;

    fn attr(kind: u16, data: &[u8]) -> Vec<u8> {
        let len = ATTR_HEADER + data.len();
        let mut out = (len as u16).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend(data);
        out.resize(aligned(len), 0);
        out
    }

    fn message(kind: u16, command: u8, attrs: &[Vec<u8>]) -> Vec<u8> {
        let body = attrs.concat();
        let len = NL_HEADER + GENL_HEADER + body.len();
        let mut out = (len as u32).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend([0; 10]);
        out.extend([command, 1, 0, 0]);
        out.extend(body);
        out
    }

    fn interface(attrs: &[Vec<u8>]) -> Vec<u8> {
        message(FAMILY, CMD_NEW_INTERFACE, attrs)
    }

    fn name(ssid: &[u8]) -> Option<String> {
        let index = attr(ATTR_IFINDEX, &3u32.to_ne_bytes());
        ssid_of(&interface(&[index, attr(ATTR_SSID, ssid)]), FAMILY)
    }

    #[test]
    fn ssid_is_found() {
        assert_eq!(name(b"cafe").as_deref(), Some("cafe"));
        assert_eq!(name("Сеть 5".as_bytes()).as_deref(), Some("Сеть 5"));
    }

    #[test]
    fn odd_names() {
        assert_eq!(name(b"a\xffb").as_deref(), Some("a\u{fffd}b"));
        assert_eq!(name(b"a\nb\x1b\0").as_deref(), Some("ab"));
        assert_eq!(name(b""), None);
        assert_eq!(name(&[0; 8]), None);
    }

    #[test]
    fn no_ssid() {
        let index = attr(ATTR_IFINDEX, &3u32.to_ne_bytes());
        assert_eq!(ssid_of(&interface(&[index]), FAMILY), None);
        assert_eq!(ssid_of(&[], FAMILY), None);
        // Чужое семейство и ошибка ядра.
        let reply = interface(&[attr(ATTR_SSID, b"x")]);
        assert_eq!(ssid_of(&reply, FAMILY + 1), None);
        let error = message(libc::NLMSG_ERROR as u16, 0, &[]);
        assert_eq!(ssid_of(&[error, reply].concat(), FAMILY), None);
    }

    #[test]
    fn truncated_and_broken() {
        let whole = interface(&[attr(ATTR_SSID, b"network")]);
        // Последний байт — выравнивание внутри nlmsg_len.
        for cut in 0..whole.len() {
            assert_eq!(ssid_of(&whole[..cut], FAMILY), None, "{cut}");
        }
        // Атрибут длиннее сообщения и с длиной 0.
        for len in [0u16, 3, 200, u16::MAX] {
            let mut broken = whole.clone();
            broken[20..22].copy_from_slice(&len.to_ne_bytes());
            assert_eq!(ssid_of(&broken, FAMILY), None, "{len}");
        }
        // Сообщение с длиной 0 и огромной.
        for len in [0u32, 15, u32::MAX] {
            let mut broken = whole.clone();
            broken[..4].copy_from_slice(&len.to_ne_bytes());
            assert_eq!(ssid_of(&broken, FAMILY), None, "{len}");
        }
    }

    #[test]
    fn family_is_found() {
        let reply = message(
            libc::GENL_ID_CTRL as u16,
            libc::CTRL_CMD_NEWFAMILY as u8,
            &[attr(
                libc::CTRL_ATTR_FAMILY_ID as u16,
                &FAMILY.to_ne_bytes(),
            )],
        );
        assert_eq!(family_id(&reply), Some(FAMILY));
    }

    /// Настоящий запрос: нужен подключённый Wi-Fi. Имя не печатается.
    #[test]
    #[ignore = "нужен подключённый Wi-Fi"]
    fn own_wifi_is_read() {
        let found = std::fs::read_dir("/sys/class/net")
            .unwrap()
            .flatten()
            .filter(|e| e.path().join("wireless").exists())
            .any(|e| ssid(&e.file_name().to_string_lossy()).is_some());
        assert!(found, "имя сети не прочиталось");
    }
}
