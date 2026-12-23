//! Подставной logind для проверки `mercurius sleep-lock` на отдельной шине.
//! Компьютер не засыпает:
//!
//! ```bash
//! export DBUS_SYSTEM_BUS_ADDRESS=$(dbus-daemon --session --fork --print-address)
//! cargo run -p mercurius --example fake-logind &
//! cargo run -p mercurius -- sleep-lock
//! ```
//!
//! Дождавшись отсрочки, два раза «засыпает»: печатает, через сколько её
//! отпустили, и «просыпается».

use std::{
    io::Read,
    os::{fd::OwnedFd as Fd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant},
};

use zbus::zvariant::OwnedFd;

const PATH: &str = "/org/freedesktop/login1";

struct Manager(mpsc::Sender<UnixStream>);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn inhibit(
        &self,
        what: String,
        who: String,
        why: String,
        mode: String,
    ) -> zbus::fdo::Result<OwnedFd> {
        println!("отсрочка: {what} {mode} — {who}: {why}");
        let failed = |e: std::io::Error| zbus::fdo::Error::Failed(e.to_string());
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        let _ = self.0.send(ours);
        Ok(Fd::from(theirs).into())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (sender, holds) = mpsc::channel();
    let bus = zbus::blocking::connection::Builder::system()?
        .name("org.freedesktop.login1")?
        .serve_at(PATH, Manager(sender))?
        .build()?;
    let sleep = |falling: bool| {
        bus.emit_signal(
            None::<&str>,
            PATH,
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            &falling,
        )
    };
    for _ in 0..2 {
        let mut hold = holds.recv()?;
        std::thread::sleep(Duration::from_secs(1));
        let start = Instant::now();
        sleep(true)?;
        // Отпустили — другой конец закрылся.
        hold.set_read_timeout(Some(Duration::from_secs(5)))?;
        match hold.read(&mut [0]) {
            Ok(_) => println!("сон: отпустили через {:?}", start.elapsed()),
            Err(_) => println!("сон: не дождался за 5 секунд"),
        }
        std::thread::sleep(Duration::from_secs(2));
        println!("проснулся");
        sleep(false)?;
    }
    holds.recv()?;
    Ok(())
}
