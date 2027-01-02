//! Prompt user and host identity resolution (niubash#1523).

/// Resolve the prompt's user name the way GNU bash's `\u` does
/// (niubash#1523): `$USER`, then `$USERNAME`, then the account
/// database entry for the real uid; `"?"` only when all three fail.
/// The env-only chain this replaces fell through to `"?"` in
/// containers and `su` shells, where neither variable is set.
pub(crate) fn prompt_user() -> String {
    resolve_prompt_user(env_nonempty("USER"), env_nonempty("USERNAME"), os_username)
}

/// Resolve the prompt's host name the way GNU bash's `\h` does
/// (niubash#1523): `$HOSTNAME`, then `$COMPUTERNAME`, then the OS
/// hostname. `HOSTNAME` is normally an unexported shell variable,
/// so the env-only chain fell through to the Windows-flavoured
/// `"winhost"` placeholder on Linux containers.
pub(crate) fn prompt_host() -> String {
    resolve_prompt_host(
        env_nonempty("HOSTNAME"),
        env_nonempty("COMPUTERNAME"),
        os_hostname,
    )
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn resolve_prompt_user<F>(
    env_user: Option<String>,
    env_username: Option<String>,
    os_user: F,
) -> String
where
    F: FnOnce() -> Option<String>,
{
    env_user
        .or(env_username)
        .or_else(os_user)
        .unwrap_or_else(|| "?".to_string())
}

fn resolve_prompt_host<F>(
    env_hostname: Option<String>,
    env_computername: Option<String>,
    os_host: F,
) -> String
where
    F: FnOnce() -> Option<String>,
{
    env_hostname
        .or(env_computername)
        .or_else(os_host)
        .unwrap_or_else(|| prompt_host_fallback().to_string())
}

/// Last-resort host label when even the OS will not name itself.
/// The historical Windows placeholder stays on Windows (where
/// `COMPUTERNAME` is set by the OS at logon, so this is unreachable
/// in practice); anywhere else an honest `"?"` — never `"winhost"`
/// (niubash#1523).
#[cfg(windows)]
fn prompt_host_fallback() -> &'static str {
    "winhost"
}

#[cfg(not(windows))]
fn prompt_host_fallback() -> &'static str {
    "?"
}

/// The account-database name for the real uid (getpwuid), mirroring
/// how GNU bash derives `\u`. Unix only: on Windows the env chain
/// above is the OS contract.
#[cfg(unix)]
fn os_username() -> Option<String> {
    // SAFETY: getpwuid returns a pointer to a static record or NULL;
    // the name is copied out before any other libc call is made.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr((*pw).pw_name);
        name.to_str()
            .ok()
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    }
}

#[cfg(not(unix))]
fn os_username() -> Option<String> {
    None
}

/// The OS hostname (gethostname), mirroring how GNU bash derives
/// `\h`. Unix only, same reasoning as `os_username`.
#[cfg(unix)]
fn os_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer outlives the call; on success the name is
    // NUL-terminated inside it, on failure we return None.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc != 0 {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr() as *const libc::c_char) };
    name.to_str()
        .ok()
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

#[cfg(not(unix))]
fn os_hostname() -> Option<String> {
    None
}

#[cfg(test)]
mod user_host_resolution_tests {
    use super::{resolve_prompt_host, resolve_prompt_user};

    #[test]
    fn user_env_wins_over_os_lazily() {
        assert_eq!(
            resolve_prompt_user(Some("env".to_string()), Some("win".to_string()), || {
                panic!("os_username should not be queried when USER is set")
            }),
            "env"
        );
        assert_eq!(
            resolve_prompt_user(None, Some("win".to_string()), || {
                panic!("os_username should not be queried when USERNAME is set")
            }),
            "win"
        );
    }

    #[test]
    fn user_falls_back_to_os_then_question_mark() {
        assert_eq!(
            resolve_prompt_user(None, None, || Some("os".to_string())),
            "os"
        );
        assert_eq!(resolve_prompt_user(None, None, || None), "?");
    }

    #[test]
    fn host_env_wins_over_os_lazily() {
        assert_eq!(
            resolve_prompt_host(Some("env".to_string()), Some("win".to_string()), || {
                panic!("os_hostname should not be queried when HOSTNAME is set")
            }),
            "env"
        );
        assert_eq!(
            resolve_prompt_host(None, Some("win".to_string()), || {
                panic!("os_hostname should not be queried when COMPUTERNAME is set")
            }),
            "win"
        );
    }

    #[test]
    fn host_falls_back_to_os_and_never_winhost_off_windows() {
        assert_eq!(
            resolve_prompt_host(None, None, || Some("os".to_string())),
            "os"
        );
        let last = resolve_prompt_host(None, None, || None);
        #[cfg(windows)]
        assert_eq!(last, "winhost");
        #[cfg(not(windows))]
        assert_eq!(last, "?");
    }
}
