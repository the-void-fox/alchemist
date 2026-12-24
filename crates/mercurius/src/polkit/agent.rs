//! Агент на системной шине: polkitd зовёт `BeginAuthentication`, когда кому-то
//! из сеанса нужно разрешение, и ждёт ответа на сам вызов. Зовут из потока
//! zbus, окно — в главном: между ними — [`Request`] и [`Verdict`].

use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use anyhow::{Context as _, Result};
use mercurius::shell::Sender;
use zbus::{
    blocking::{Connection, connection::Builder, fdo::DBusProxy},
    names::BusName,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const PATH: &str = "/org/mercurius/PolicyKit1/AuthenticationAgent";
const LOGIN: &str = "org.freedesktop.login1";

/// Просьба polkitd.
pub struct Request {
    pub cookie: String,
    /// Что разрешают, словами.
    pub message: String,
    /// И точно: `org.freedesktop.udisks2.filesystem-mount`.
    pub action: String,
    /// Чей пароль подойдёт.
    pub users: Vec<u32>,
    pub verdict: Verdict,
}

/// Просьбу отозвали: программа закрылась или передумала.
pub struct Withdrawn(pub String);

/// Чем кончилось.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Помощник ответил polkitd сам: подошло или нет, знает он.
    Answered,
    Cancelled,
}

/// Ответ на вызов `BeginAuthentication`. Выбросили без ответа — отказ.
pub struct Verdict(Arc<Mutex<Slot>>);

#[derive(Default)]
struct Slot {
    outcome: Option<Outcome>,
    waker: Option<Waker>,
}

struct Waiting(Arc<Mutex<Slot>>);

fn verdict() -> (Verdict, Waiting) {
    let slot = Arc::new(Mutex::new(Slot::default()));
    (Verdict(slot.clone()), Waiting(slot))
}

impl Verdict {
    /// Первый ответ — окончательный.
    pub fn set(&self, outcome: Outcome) {
        let Ok(mut slot) = self.0.lock() else { return };
        slot.outcome.get_or_insert(outcome);
        if let Some(waker) = slot.waker.take() {
            waker.wake();
        }
    }
}

impl Drop for Verdict {
    fn drop(&mut self) {
        self.set(Outcome::Cancelled);
    }
}

impl Future for Waiting {
    type Output = Outcome;
    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Outcome> {
        let Ok(mut slot) = self.0.lock() else {
            return Poll::Ready(Outcome::Cancelled);
        };
        match slot.outcome {
            Some(outcome) => Poll::Ready(outcome),
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
}

struct Agent {
    sender: Sender,
    /// Настоящий polkitd: просьбы от других — не просьбы.
    owner: Arc<Mutex<Option<String>>>,
}

impl Agent {
    fn check(&self, header: &zbus::message::Header<'_>) -> Result<(), Error> {
        let from = header.sender().map(|name| name.as_str());
        let owner = self.owner.lock().map(|o| o.clone()).unwrap_or_default();
        if from.is_some() && from == owner.as_deref() {
            Ok(())
        } else {
            Err(Error::Failed("просить может только polkitd".into()))
        }
    }
}

type Identity = (String, HashMap<String, OwnedValue>);

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments)]
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<Identity>,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> Result<(), Error> {
        self.check(&header)?;
        let (verdict, waiting) = verdict();
        let request = Request {
            cookie,
            message,
            action: action_id,
            users: users(&identities),
            verdict,
        };
        // Окна уже нет — выброшенный `verdict` сам ответит отказом.
        let _ = self.sender.send(Box::new(request));
        match waiting.await {
            Outcome::Answered => Ok(()),
            Outcome::Cancelled => Err(Error::Cancelled("человек отказался".into())),
        }
    }

    fn cancel_authentication(
        &self,
        cookie: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> Result<(), Error> {
        self.check(&header)?;
        let _ = self.sender.send(Box::new(Withdrawn(cookie)));
        Ok(())
    }
}

/// Люди из списка; группы и прочее помощник не проверяет.
fn users(identities: &[Identity]) -> Vec<u32> {
    (identities.iter())
        .filter(|(kind, _)| kind == "unix-user")
        .filter_map(|(_, details)| u32::try_from(details.get("uid")?).ok())
        .collect()
}

/// Встать агентом сеанса. Соединение держать, пока агент нужен.
pub fn serve(sender: Sender) -> Result<Connection> {
    let owner = Arc::new(Mutex::new(None));
    let agent = Agent {
        sender,
        owner: owner.clone(),
    };
    let bus = Builder::system()?
        .serve_at(PATH, agent)?
        .build()
        .context("системная шина")?;
    // Слушать раньше, чем вставать: перезапуск polkitd между ними не
    // потеряется.
    let changes = DBusProxy::new(&bus)?.receive_name_owner_changed_with_args(&[(0, POLKIT)])?;
    register(&bus, &owner)?;
    let again = bus.clone();
    std::thread::Builder::new()
        .name("polkit-watch".into())
        .spawn(move || {
            for change in changes {
                let started = change.args().is_ok_and(|args| args.new_owner.is_some());
                if !started {
                    continue;
                }
                // polkitd начался заново и агентов забыл.
                if let Err(e) = register(&again, &owner) {
                    tracing::warn!("polkit перезапущен, агентом снова не встать: {e:#}");
                }
            }
        })?;
    Ok(bus)
}

fn register(bus: &Connection, owner: &Mutex<Option<String>>) -> Result<()> {
    let session = session(bus).context("свой сеанс у logind")?;
    let details = HashMap::from([("session-id", Value::from(session))]);
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "C".into());
    // Звонок же и разбудит polkitd, если он спит.
    bus.call_method(
        Some(POLKIT),
        AUTHORITY,
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &(("unix-session", details), locale, PATH),
    )
    .context("polkit не принял агента: может быть, в сеансе уже есть другой")?;
    let name = DBusProxy::new(bus)?.get_name_owner(BusName::try_from(POLKIT)?)?;
    if let Ok(mut owner) = owner.lock() {
        *owner = Some(name.to_string());
    }
    Ok(())
}

/// Номер нашего сеанса. Служба systemd пользователя ни в каком сеансе не
/// состоит — тогда графический сеанс человека.
fn session(bus: &Connection) -> Result<String> {
    let manager = "org.freedesktop.login1.Manager";
    let pid = std::process::id();
    let own = bus.call_method(
        Some(LOGIN),
        "/org/freedesktop/login1",
        Some(manager),
        "GetSessionByPID",
        &(pid),
    );
    let get = |path: ObjectPath, interface: &str, name: &str| -> Result<OwnedValue> {
        let reply = bus.call_method(
            Some(LOGIN),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, name),
        )?;
        Ok(reply.body().deserialize()?)
    };
    if let Ok(reply) = own {
        let path: OwnedObjectPath = reply.body().deserialize()?;
        let id = get(path.into_inner(), "org.freedesktop.login1.Session", "Id")?;
        return Ok(String::try_from(id)?);
    }
    let user = ObjectPath::try_from("/org/freedesktop/login1/user/self")?;
    let display = get(user, "org.freedesktop.login1.User", "Display")?;
    let (id, _) = <(String, OwnedObjectPath)>::try_from(display)?;
    anyhow::ensure!(!id.is_empty(), "графического сеанса нет");
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_can_answer() {
        let of = |kind: &str, key: &str, id: u32| {
            let details = HashMap::from([(key.to_owned(), OwnedValue::from(id))]);
            (kind.to_owned(), details)
        };
        let list = [
            of("unix-group", "gid", 1),
            of("unix-user", "uid", 1000),
            of("unix-user", "gid", 7),
            of("unix-user", "uid", 0),
        ];
        assert_eq!(users(&list), [1000, 0]);
    }

    #[test]
    fn verdict_is_given_once_and_dropped_means_no() {
        let (verdict, waiting) = verdict();
        verdict.set(Outcome::Answered);
        verdict.set(Outcome::Cancelled);
        drop(verdict);
        assert_eq!(zbus::block_on(waiting), Outcome::Answered);

        let (verdict, waiting) = super::verdict();
        let thread = std::thread::spawn(move || zbus::block_on(waiting));
        drop(verdict);
        assert_eq!(thread.join().unwrap(), Outcome::Cancelled);
    }
}
