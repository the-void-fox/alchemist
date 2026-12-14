//! Слежка за файлом Соли: inotify на его папку.

use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

/// Сообщает, что файл поменяли: записали, заменили или удалили.
///
/// Следит за папкой, а не за файлом: Соль и многие редакторы не пишут в
/// файл, а подменяют его новым. Дескриптор можно отдать любому циклу
/// событий (в calloop — `Generic`) и, когда он готов к чтению, спросить
/// [`Watch::changed`].
pub struct Watch {
    fd: OwnedFd,
    name: OsString,
}

impl Watch {
    /// Следить за любым файлом, хоть ещё не созданным. Его папка должна
    /// быть.
    pub fn file(path: &Path) -> io::Result<Self> {
        let not_a_file = || io::Error::new(io::ErrorKind::InvalidInput, "нужен путь к файлу");
        let name = path.file_name().ok_or_else(not_a_file)?;
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        Self::new(dir, name)
    }

    pub(crate) fn new(dir: &Path, name: &OsStr) -> io::Result<Self> {
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let flags = WatchFlags::CLOSE_WRITE
            | WatchFlags::CREATE
            | WatchFlags::MOVED_TO
            | WatchFlags::MOVED_FROM
            | WatchFlags::DELETE
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF;
        inotify::add_watch(&fd, dir, flags)?;
        Ok(Self {
            fd,
            name: name.into(),
        })
    }

    /// Поменяли ли файл с прошлого вопроса. Не ждёт.
    pub fn changed(&self) -> io::Result<bool> {
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut reader = inotify::Reader::new(&self.fd, &mut buf);
        let mut changed = false;
        loop {
            match reader.next() {
                Ok(event) => {
                    let ours = (event.file_name())
                        .is_some_and(|name| name.to_bytes() == self.name.as_bytes());
                    // Папку убрали или очередь переполнилась: лучше
                    // перечитать лишний раз.
                    let lost = event.events().intersects(
                        ReadFlags::DELETE_SELF
                            | ReadFlags::MOVE_SELF
                            | ReadFlags::IGNORED
                            | ReadFlags::QUEUE_OVERFLOW,
                    );
                    changed |= ours || lost;
                }
                Err(Errno::AGAIN) => return Ok(changed),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Ждёт изменения, но не дольше `timeout`. `true` — файл поменяли.
    pub fn wait(&self, timeout: Option<Duration>) -> io::Result<bool> {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            if self.changed()? {
                return Ok(true);
            }
            let left = match deadline {
                Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => Some(left),
                    _ => return Ok(false),
                },
                None => None,
            };
            let left = left.map(|left| Timespec {
                tv_sec: left.as_secs().try_into().unwrap_or(i64::MAX),
                tv_nsec: left.subsec_nanos().into(),
            });
            let mut fds = [PollFd::new(&self.fd, PollFlags::IN)];
            match poll(&mut fds, left.as_ref()) {
                Ok(_) | Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl AsRawFd for Watch {
    fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;

    /// Так NixOS меняет /run/current-system при переключении системы.
    #[test]
    fn sees_a_symlink_swapped() {
        let dir = std::env::temp_dir().join(format!("sal-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let link = dir.join("current-system");
        symlink("old", &link).unwrap();
        let watch = Watch::file(&link).unwrap();
        // Как ln -sfn: новая ссылка рядом и подмена.
        symlink("new", dir.join(".tmp-link")).unwrap();
        fs::rename(dir.join(".tmp-link"), &link).unwrap();
        assert!(watch.wait(Some(Duration::from_secs(5))).unwrap());
        // И сам ln, каким бы способом он ни менял ссылку.
        if let Ok(status) = Command::new("ln")
            .arg("-sfn")
            .arg("newer")
            .arg(&link)
            .status()
        {
            assert!(status.success());
            assert!(watch.wait(Some(Duration::from_secs(5))).unwrap(), "ln -sfn");
        }
        assert_eq!(fs::read_link(&link).unwrap().to_str(), Some("newer"));
        let _ = fs::remove_dir_all(&dir);
    }
}
