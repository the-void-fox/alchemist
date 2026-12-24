//! Подставной polkit для проверки `mercurius polkit`: polkitd, logind и
//! помощник с паролем `test` на отдельной шине. Настоящей системы не касается:
//!
//! ```bash
//! export DBUS_SYSTEM_BUS_ADDRESS=$(dbus-daemon --session --fork --print-address)
//! export MERCURIUS_POLKIT_HELPER=$XDG_RUNTIME_DIR/helper.socket
//! cargo run -p mercurius --example fake-polkit &
//! cargo run -p mercurius --features polkit-fake-helper -- polkit
//! ```
//!
//! Просит разрешение по очереди для каждого аргумента (или одно) и печатает,
//! чем кончилось. `отзыв` вместо просьбы — отозвать её через две секунды.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::mpsc,
    time::Duration,
};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";

struct Authority(mpsc::Sender<(String, String)>);

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    fn register_authentication_agent(
        &self,
        subject: (String, HashMap<String, OwnedValue>),
        locale: String,
        path: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) {
        println!("агент: {} {:?} {locale} {path}", subject.0, subject.1);
        let name = header.sender().map(|n| n.to_string()).unwrap_or_default();
        let _ = self.0.send((name, path));
    }
}

struct User;

#[zbus::interface(name = "org.freedesktop.login1.User")]
impl User {
    #[zbus(property)]
    fn display(&self) -> (String, OwnedObjectPath) {
        let path = OwnedObjectPath::try_from("/org/freedesktop/login1/session/_31");
        ("1".into(), path.expect("путь верный"))
    }
}

/// Как настоящий: имя, просьба, вопрос, ответ.
fn helper(stream: UnixStream) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let mut out = stream;
    let user = lines.next().transpose()?.unwrap_or_default();
    let cookie = lines.next().transpose()?.unwrap_or_default();
    writeln!(out, "PAM_PROMPT_ECHO_OFF Password: ")?;
    let Some(password) = lines.next().transpose()? else {
        println!("помощник: {cookie}: разговор оборван");
        return Ok(());
    };
    std::thread::sleep(Duration::from_millis(1500));
    let fits = password == "test";
    println!("помощник: {cookie}: {user}, подошёл: {fits}");
    writeln!(out, "{}", if fits { "SUCCESS" } else { "FAILURE" })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::var("MERCURIUS_POLKIT_HELPER")?;
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || helper(stream));
        }
    });

    let (send, agents) = mpsc::channel();
    let bus = zbus::blocking::connection::Builder::system()?
        .name("org.freedesktop.PolicyKit1")?
        .name("org.freedesktop.login1")?
        .serve_at("/org/freedesktop/PolicyKit1/Authority", Authority(send))?
        .serve_at("/org/freedesktop/login1/user/self", User)?
        .build()?;
    let (agent, path) = agents.recv()?;

    let mut asks: Vec<String> = std::env::args().skip(1).collect();
    if asks.is_empty() {
        asks.push("Нужен пароль, чтобы смонтировать диск".into());
    }
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&socket)?);
    let threads: Vec<_> = asks
        .into_iter()
        .enumerate()
        .map(|(i, message)| {
            let (bus, agent, path) = (bus.clone(), agent.clone(), path.clone());
            std::thread::spawn(move || {
                let cookie = format!("просьба-{i}");
                if message == "отзыв" {
                    let (bus, agent, path, cookie) =
                        (bus.clone(), agent.clone(), path.clone(), cookie.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        let _ = bus.call_method(
                            Some(agent.as_str()),
                            path.as_str(),
                            Some(AGENT),
                            "CancelAuthentication",
                            &(cookie),
                        );
                    });
                }
                let who = [("unix-user", HashMap::from([("uid", Value::from(uid))]))];
                let reply = bus.call_method(
                    Some(agent.as_str()),
                    path.as_str(),
                    Some(AGENT),
                    "BeginAuthentication",
                    &(
                        "org.freedesktop.udisks2.filesystem-mount-system",
                        &message,
                        "drive-harddisk",
                        HashMap::<&str, &str>::new(),
                        &cookie,
                        &who[..],
                    ),
                );
                match reply {
                    Ok(_) => println!("{cookie}: агент ответил"),
                    Err(e) => println!("{cookie}: отказ: {e}"),
                }
            })
        })
        .collect();
    for thread in threads {
        let _ = thread.join();
    }
    Ok(())
}
