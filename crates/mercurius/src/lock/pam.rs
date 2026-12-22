//! Проверка пароля через PAM: своя тонкая обвязка libpam — пять функций и
//! функция разговора, без крейтов. Служба — `mercurius-lock`
//! (`/etc/pam.d/mercurius-lock`, в NixOS её заводит модуль Mercurius).
//!
//! Каждая проверка — свой `pam_start` … `pam_end`: состояние модулей не
//! переходит от попытки к попытке. Пароль PAM получает в функции
//! разговора копией в памяти от `malloc`: так велит его договор, освобождает
//! её сам PAM (Linux-PAM перед этим затирает). Наш [`Secret`] стирается
//! сразу после ответа — это делает поток проверки.
//!
//! В журнал уходят только коды PAM, ни пароля, ни сообщений модулей.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    mem, ptr,
};

use anyhow::{Result, bail};
use tracing::{info, warn};

use super::auth::{Authenticator, Secret, Verdict, wipe};

/// Имя службы PAM.
pub const SERVICE: &str = "mercurius-lock";
const SERVICE_C: &CStr = c"mercurius-lock";

// Из <security/_pam_types.h>.
const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_PERM_DENIED: c_int = 6;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CRED_INSUFFICIENT: c_int = 8;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_NEW_AUTHTOK_REQD: c_int = 12;
const PAM_ACCT_EXPIRED: c_int = 13;
const PAM_CONV_ERR: c_int = 19;
const PAM_DISALLOW_NULL_AUTHTOK: c_int = 0x0001;
const PAM_REFRESH_CRED: c_int = 0x0010;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
/// Больше сообщений за раз PAM не шлёт (`PAM_MAX_NUM_MSG`).
const MAX_MESSAGES: c_int = 32;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type Converse = unsafe extern "C" fn(
    c_int,
    *mut *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<Converse>,
    appdata_ptr: *mut c_void,
}

#[repr(C)]
struct PamHandle {
    _opaque: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        handle: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_authenticate(handle: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_acct_mgmt(handle: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_setcred(handle: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_end(handle: *mut PamHandle, status: c_int) -> c_int;
    fn pam_strerror(handle: *mut PamHandle, code: c_int) -> *const c_char;
}

/// Что нужно функции разговора: пароль и куда сложить сообщения модулей.
struct Talk<'a> {
    secret: &'a [u8],
    notes: Vec<String>,
}

/// Стереть и освободить первые `filled` ответов и сам массив.
///
/// # Safety
/// `replies` — от `calloc` на не меньше чем `filled` ответов.
unsafe fn drop_replies(replies: *mut PamResponse, filled: usize) {
    for i in 0..filled {
        // SAFETY: i < filled — внутри массива.
        let reply = unsafe { &mut *replies.add(i) };
        if !reply.resp.is_null() {
            // SAFETY: строка — наша, от malloc, с нулём на конце.
            unsafe {
                let len = libc::strlen(reply.resp);
                wipe(std::slice::from_raw_parts_mut(reply.resp.cast::<u8>(), len));
                libc::free(reply.resp.cast());
            }
        }
    }
    // SAFETY: массив — от calloc.
    unsafe { libc::free(replies.cast()) };
}

/// Функция разговора: на просьбу пароля — его копия, сообщения модулей —
/// в `Talk::notes`. Паниковать нельзя: паника сквозь C — падение программы.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    replies_out: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if !(1..=MAX_MESSAGES).contains(&count)
        || messages.is_null()
        || replies_out.is_null()
        || data.is_null()
    {
        return PAM_CONV_ERR;
    }
    // SAFETY: `data` — наш `Talk`, живой всё время pam_start … pam_end.
    let talk = unsafe { &mut *data.cast::<Talk>() };
    let n = count as usize;
    // SAFETY: calloc от libc; PAM освободит массив сам через free.
    let replies = unsafe { libc::calloc(n, mem::size_of::<PamResponse>()) }.cast::<PamResponse>();
    if replies.is_null() {
        return PAM_BUF_ERR;
    }
    for i in 0..n {
        // Linux-PAM: `messages` — массив указателей на сообщения.
        // SAFETY: i < count — PAM дал столько указателей.
        let message = unsafe { *messages.add(i) };
        if message.is_null() {
            // SAFETY: заполнены первые i.
            unsafe { drop_replies(replies, i) };
            return PAM_CONV_ERR;
        }
        // SAFETY: не ноль — сообщение PAM, живое на время вызова.
        let message = unsafe { &*message };
        match message.msg_style {
            PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                let len = talk.secret.len();
                // SAFETY: свой буфер на len + 1 байт; копируем len и ноль.
                let copy = unsafe { libc::malloc(len + 1) }.cast::<u8>();
                if copy.is_null() {
                    // SAFETY: заполнены первые i.
                    unsafe { drop_replies(replies, i) };
                    return PAM_BUF_ERR;
                }
                // SAFETY: в `copy` len + 1 байт, `secret` — len байт.
                unsafe {
                    ptr::copy_nonoverlapping(talk.secret.as_ptr(), copy, len);
                    *copy.add(len) = 0;
                    (*replies.add(i)).resp = copy.cast();
                }
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => {
                if !message.msg.is_null() {
                    // SAFETY: строка PAM с нулём на конце.
                    let text = unsafe { CStr::from_ptr(message.msg) };
                    talk.notes.push(text.to_string_lossy().into_owned());
                }
            }
            _ => {
                // SAFETY: заполнены первые i.
                unsafe { drop_replies(replies, i) };
                return PAM_CONV_ERR;
            }
        }
    }
    // SAFETY: PAM дал, куда положить ответ.
    unsafe { *replies_out = replies };
    PAM_SUCCESS
}

/// Проверка через PAM для того, кто запустил программу.
pub struct Pam {
    user: CString,
}

impl Pam {
    /// Узнать своего пользователя и что служба PAM есть: без неё PAM
    /// берёт службу `other`, а она обычно запрещает всё — сеанс заперся
    /// бы насовсем. Поэтому без службы не запираем вовсе.
    pub fn new() -> Result<Self> {
        let installed = ["/etc/pam.d", "/usr/lib/pam.d", "/usr/share/pam.d"]
            .iter()
            .any(|dir| std::path::Path::new(dir).join(SERVICE).exists());
        if !installed {
            bail!(
                "нет службы PAM {SERVICE} (/etc/pam.d/{SERVICE}): без неё пароль не \
                 проверить, сеанс не запираю. В NixOS — custom.mercurius.lock.enable = true"
            );
        }
        Ok(Self { user: user_name()? })
    }
}

/// Имя пользователя по uid процесса.
fn user_name() -> Result<CString> {
    // SAFETY: getuid не может не сработать.
    let uid = unsafe { libc::getuid() };
    // SAFETY: passwd — простая структура, getpwuid_r заполняет её целиком.
    let mut pwd: libc::passwd = unsafe { mem::zeroed() };
    let mut buf = vec![0 as c_char; 16 * 1024];
    let mut found = ptr::null_mut();
    // SAFETY: буфер и его длина — наши; `found` — куда положить ответ.
    let code = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut found) };
    if code != 0 || found.is_null() || pwd.pw_name.is_null() {
        bail!("не узнать имя пользователя {uid}: без него PAM пароль не проверит");
    }
    // SAFETY: pw_name указывает в наш `buf`, строка с нулём на конце.
    Ok(unsafe { CStr::from_ptr(pwd.pw_name) }.to_owned())
}

fn describe(handle: *mut PamHandle, code: c_int) -> String {
    // SAFETY: pam_strerror отдаёт статическую строку или ноль.
    let text = unsafe { pam_strerror(handle, code) };
    if text.is_null() {
        return format!("код {code}");
    }
    // SAFETY: не ноль — строка с нулём на конце.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    format!("{text} (код {code})")
}

impl Authenticator for Pam {
    fn check(&mut self, secret: &Secret) -> Verdict {
        let mut talk = Talk {
            secret: secret.as_bytes(),
            notes: Vec::new(),
        };
        let conv = PamConv {
            conv: Some(converse),
            appdata_ptr: (&raw mut talk).cast(),
        };
        let mut handle = ptr::null_mut();
        // SAFETY: строки с нулём на конце; `conv` и `talk` живы до pam_end.
        let code = unsafe { pam_start(SERVICE_C.as_ptr(), self.user.as_ptr(), &conv, &mut handle) };
        if code != PAM_SUCCESS || handle.is_null() {
            warn!("блокировка: PAM не запустился: код {code}");
            return Verdict::Broken("PAM не запустился".into());
        }
        // SAFETY: `handle` — от pam_start.
        let mut code = unsafe { pam_authenticate(handle, PAM_DISALLOW_NULL_AUTHTOK) };
        if code == PAM_SUCCESS {
            // SAFETY: то же.
            code = unsafe { pam_acct_mgmt(handle, 0) };
            if code == PAM_NEW_AUTHTOK_REQD {
                // Пароль пора сменить, но сменить его здесь негде: пароль
                // верный — отпираем, а сменить попросит вход в систему.
                info!("блокировка: PAM просит сменить пароль — отпираю");
                code = PAM_SUCCESS;
            }
        }
        if code == PAM_SUCCESS {
            // Освежить билеты (Kerberos и т. п.), как делают все
            // блокировщики; не вышло — не беда.
            // SAFETY: то же.
            let refresh = unsafe { pam_setcred(handle, PAM_REFRESH_CRED) };
            if refresh != PAM_SUCCESS {
                info!(
                    "блокировка: PAM не освежил билеты: {}",
                    describe(handle, refresh)
                );
            }
        }
        let verdict = match code {
            PAM_SUCCESS => Verdict::Open,
            PAM_AUTH_ERR
            | PAM_MAXTRIES
            | PAM_PERM_DENIED
            | PAM_ACCT_EXPIRED
            | PAM_USER_UNKNOWN
            | PAM_CRED_INSUFFICIENT => {
                info!("блокировка: пароль не подошёл ({})", describe(handle, code));
                Verdict::Wrong {
                    note: talk.notes.last().cloned(),
                }
            }
            _ => {
                let why = describe(handle, code);
                warn!("блокировка: PAM не проверил пароль: {why}");
                Verdict::Broken(
                    talk.notes
                        .last()
                        .cloned()
                        .unwrap_or_else(|| "проверить не вышло".into()),
                )
            }
        };
        // SAFETY: тот же `handle`; после — не трогаем. pam_end стирает
        // копию пароля, которую держал PAM.
        unsafe { pam_end(handle, code) };
        verdict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Разговор без PAM: зовём функцию сами, как звал бы модуль.
    #[test]
    fn converse_answers_prompts_and_keeps_notes() {
        let secret = b"tajna".to_vec();
        let mut talk = Talk {
            secret: &secret,
            notes: Vec::new(),
        };
        let prompt = PamMessage {
            msg_style: PAM_PROMPT_ECHO_OFF,
            msg: c"Password: ".as_ptr(),
        };
        let note = PamMessage {
            msg_style: PAM_ERROR_MSG,
            msg: c"(2 minutes left to unlock)".as_ptr(),
        };
        let mut list = [&raw const prompt, &raw const note];
        let mut replies: *mut PamResponse = ptr::null_mut();
        // SAFETY: всё живое, как у настоящего PAM.
        let code = unsafe { converse(2, list.as_mut_ptr(), &mut replies, (&raw mut talk).cast()) };
        assert_eq!(code, PAM_SUCCESS);
        assert!(!replies.is_null());
        // SAFETY: два ответа от calloc.
        unsafe {
            let answer = CStr::from_ptr((*replies).resp);
            assert_eq!(answer.to_bytes(), b"tajna");
            assert!((*replies.add(1)).resp.is_null());
            drop_replies(replies, 2);
        }
        assert_eq!(talk.notes, ["(2 minutes left to unlock)"]);
    }

    #[test]
    fn converse_refuses_nonsense() {
        let mut talk = Talk {
            secret: b"",
            notes: Vec::new(),
        };
        let odd = PamMessage {
            msg_style: 99,
            msg: ptr::null(),
        };
        let mut list = [&raw const odd];
        let mut replies: *mut PamResponse = ptr::null_mut();
        let data = (&raw mut talk).cast();
        // SAFETY: как у PAM, только стиль незнакомый.
        let code = unsafe { converse(1, list.as_mut_ptr(), &mut replies, data) };
        assert_eq!(code, PAM_CONV_ERR);
        assert!(replies.is_null());
        // SAFETY: ноль сообщений — отказ, ничего не трогается.
        let code = unsafe { converse(0, list.as_mut_ptr(), &mut replies, data) };
        assert_eq!(code, PAM_CONV_ERR);
    }
}
