use super::HTTP_TIMEOUT_MS;
#[cfg(windows)]
use anyhow::Context;
use anyhow::Result;

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::mem::size_of;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpQueryOption, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_OPTION_URL, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

#[cfg(windows)]
const USER_AGENT: &str = concat!("niubash/", env!("CARGO_PKG_VERSION"));

pub(super) struct HttpResponse {
    pub(super) body: Vec<u8>,
    pub(super) final_url: String,
}

pub(super) fn http_get_bytes(url: &str) -> Result<Vec<u8>> {
    Ok(http_get(url, HTTP_TIMEOUT_MS)?.body)
}

#[cfg(windows)]
pub(super) fn http_get(url: &str, timeout_ms: i32) -> Result<HttpResponse> {
    let parsed = ParsedUrl::parse(url)?;
    let user_agent = wide_null(USER_AGENT);
    let host = wide_null(&parsed.host);
    let path = wide_null(&parsed.path);
    let get = wide_null("GET");

    let session = WinHttpHandle::new(
        unsafe {
            WinHttpOpen(
                user_agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        },
        "WinHttpOpen",
    )?;

    if unsafe {
        WinHttpSetTimeouts(
            session.raw(),
            timeout_ms,
            timeout_ms,
            timeout_ms,
            timeout_ms,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpSetTimeouts"));
    }

    let connect = WinHttpHandle::new(
        unsafe { WinHttpConnect(session.raw(), host.as_ptr(), parsed.port, 0) },
        "WinHttpConnect",
    )?;

    let flags = if parsed.secure {
        WINHTTP_FLAG_SECURE
    } else {
        0
    };
    let request = WinHttpHandle::new(
        unsafe {
            WinHttpOpenRequest(
                connect.raw(),
                get.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
            )
        },
        "WinHttpOpenRequest",
    )?;

    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    if unsafe {
        WinHttpSetOption(
            request.raw(),
            WINHTTP_OPTION_REDIRECT_POLICY,
            &redirect_policy as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpSetOption redirect policy"));
    }

    let headers = wide_null(&request_headers());
    if unsafe {
        WinHttpAddRequestHeaders(
            request.raw(),
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpAddRequestHeaders"));
    }

    if unsafe { WinHttpSendRequest(request.raw(), ptr::null(), 0, ptr::null(), 0, 0, 0) } == 0 {
        return Err(winhttp_error("WinHttpSendRequest"));
    }

    if unsafe { WinHttpReceiveResponse(request.raw(), ptr::null_mut()) } == 0 {
        return Err(winhttp_error("WinHttpReceiveResponse"));
    }

    let status = query_status_code(request.raw())?;
    if !(200..300).contains(&status) {
        let detail = read_response_body(request.raw())
            .map(|body| response_error_detail(&body))
            .unwrap_or_default();
        if detail.is_empty() {
            anyhow::bail!("HTTP status {status} for {url}");
        }
        anyhow::bail!("HTTP status {status} for {url}: {detail}");
    }

    let final_url = query_final_url(request.raw()).unwrap_or_else(|_| url.to_string());
    let body = read_response_body(request.raw())?;
    Ok(HttpResponse { body, final_url })
}

#[cfg(not(windows))]
pub(super) fn http_get(_url: &str, _timeout_ms: i32) -> Result<HttpResponse> {
    anyhow::bail!("self-update downloads require Windows WinHTTP")
}

#[cfg(windows)]
fn query_status_code(request: *mut c_void) -> Result<u32> {
    let mut status = 0_u32;
    let mut status_size = size_of::<u32>() as u32;
    let mut index = 0_u32;
    if unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut status_size,
            &mut index,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpQueryHeaders status"));
    }
    Ok(status)
}

#[cfg(windows)]
fn read_response_body(request: *mut c_void) -> Result<Vec<u8>> {
    let mut data = Vec::new();

    loop {
        let mut available = 0_u32;
        if unsafe { WinHttpQueryDataAvailable(request, &mut available) } == 0 {
            return Err(winhttp_error("WinHttpQueryDataAvailable"));
        }
        if available == 0 {
            break;
        }

        let old_len = data.len();
        data.resize(old_len + available as usize, 0);

        let mut consumed = 0_u32;
        while consumed < available {
            let mut read = 0_u32;
            if unsafe {
                WinHttpReadData(
                    request,
                    data[old_len + consumed as usize..].as_mut_ptr() as *mut c_void,
                    available - consumed,
                    &mut read,
                )
            } == 0
            {
                return Err(winhttp_error("WinHttpReadData"));
            }
            if read == 0 {
                break;
            }
            consumed += read;
        }

        data.truncate(old_len + consumed as usize);
        if consumed == 0 {
            break;
        }
    }

    Ok(data)
}

#[cfg(windows)]
fn query_final_url(request: *mut c_void) -> Result<String> {
    let mut size = 0_u32;
    if unsafe { WinHttpQueryOption(request, WINHTTP_OPTION_URL, ptr::null_mut(), &mut size) } != 0 {
        return Ok(String::new());
    }
    let error = unsafe { GetLastError() };
    if error != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return Err(winhttp_error("WinHttpQueryOption URL"));
    }

    let mut buffer = vec![0_u16; (size as usize + 1) / 2];
    if unsafe {
        WinHttpQueryOption(
            request,
            WINHTTP_OPTION_URL,
            buffer.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpQueryOption URL"));
    }

    let len = (size as usize) / 2;
    buffer.truncate(len);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    Ok(String::from_utf16_lossy(&buffer))
}

#[cfg(windows)]
#[derive(Debug)]
pub(super) struct ParsedUrl {
    pub(super) secure: bool,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) path: String,
}

#[cfg(windows)]
impl ParsedUrl {
    pub(super) fn parse(url: &str) -> Result<Self> {
        let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            anyhow::bail!("unsupported URL scheme in {url}");
        };

        let split_at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..split_at];
        let path_tail = &rest[split_at..];
        let path_tail = path_tail
            .split_once('#')
            .map(|(path, _fragment)| path)
            .unwrap_or(path_tail);
        if authority.is_empty() || authority.contains('@') {
            anyhow::bail!("unsupported URL authority in {url}");
        }

        let (host, port) = split_host_port(authority, secure)?;
        let path = if path_tail.is_empty() {
            "/".to_string()
        } else if path_tail.starts_with('/') {
            path_tail.to_string()
        } else {
            format!("/{path_tail}")
        };

        Ok(Self {
            secure,
            host,
            port,
            path,
        })
    }
}

#[cfg(windows)]
fn split_host_port(authority: &str, secure: bool) -> Result<(String, u16)> {
    let default_port = if secure { 443 } else { 80 };

    if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            anyhow::bail!("invalid IPv6 URL host");
        };
        let host = authority[..=end].to_string();
        let rest = &authority[end + 1..];
        let port = if let Some(raw) = rest.strip_prefix(':') {
            parse_port(raw)?
        } else if rest.is_empty() {
            default_port
        } else {
            anyhow::bail!("invalid URL authority");
        };
        return Ok((host, port));
    }

    if let Some((host, raw_port)) = authority.rsplit_once(':') {
        if raw_port.is_empty() || !raw_port.chars().all(|ch| ch.is_ascii_digit()) {
            anyhow::bail!("invalid URL port '{raw_port}'");
        }
        if host.is_empty() {
            anyhow::bail!("invalid URL host");
        }
        return Ok((host.to_string(), parse_port(raw_port)?));
    }

    Ok((authority.to_string(), default_port))
}

#[cfg(windows)]
fn parse_port(raw: &str) -> Result<u16> {
    raw.parse::<u16>()
        .with_context(|| format!("invalid URL port '{raw}'"))
}

#[cfg(windows)]
pub(super) fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
pub(super) fn request_headers() -> String {
    request_headers_for_token(github_token().as_deref())
}

#[cfg(windows)]
pub(super) fn request_headers_for_token(token: Option<&str>) -> String {
    let mut headers = format!(
        "User-Agent: {USER_AGENT}\r\nAccept: application/octet-stream, text/html;q=0.9, */*;q=0.8\r\n"
    );
    if let Some(token) = token.and_then(clean_header_value) {
        headers.push_str("Authorization: Bearer ");
        headers.push_str(token);
        headers.push_str("\r\n");
    }
    headers
}

#[cfg(windows)]
pub(super) fn github_token() -> Option<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| clean_header_value(value).is_some())
}

#[cfg(windows)]
fn clean_header_value(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.is_empty() || value.contains(['\r', '\n']) {
        None
    } else {
        Some(value)
    }
}

#[cfg(windows)]
pub(super) fn response_error_detail(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect()
}

#[cfg(windows)]
fn winhttp_error(action: &str) -> anyhow::Error {
    let code = unsafe { GetLastError() };
    let message = format_winhttp_message(code);
    anyhow::anyhow!("{action} failed with Windows error {code}: {message}")
}

#[cfg(windows)]
fn format_winhttp_message(code: u32) -> String {
    match code {
        12002 => "the request has timed out".to_string(),
        12005 => "the request was invalid".to_string(),
        12007 => "the server name could not be resolved (DNS/proxy failure)".to_string(),
        12017 => "the request was canceled".to_string(),
        12029 => "the connection to the server failed".to_string(),
        12030 => "the connection was prematurely closed".to_string(),
        12031 => "the connection was reset".to_string(),
        12044 => "client certificate is required (proxy or server)".to_string(),
        12157 => "the secure channel transaction failed (TLS/proxy MITM)".to_string(),
        // ERROR_WINHTTP_SECURE_FAILURE: the observed offline/inspection case
        // (wt82-L01 V5) — the old message table left the reason empty.
        12175 => "the secure connection failed (TLS/certificate error — check your \
                  proxy, antivirus HTTPS scanning, or offline network)"
            .to_string(),
        12169 => "the server certificate is invalid (proxy MITM or cert error)".to_string(),
        12172 => "the server certificate was revoked".to_string(),
        12038 => "the URL scheme is not supported".to_string(),
        12019 => "the handle is not in the correct state".to_string(),
        87 => "the parameter is incorrect".to_string(),
        _ => String::new(),
    }
}

#[cfg(windows)]
struct WinHttpHandle(*mut c_void);

#[cfg(windows)]
impl WinHttpHandle {
    fn new(raw: *mut c_void, action: &str) -> Result<Self> {
        if raw.is_null() {
            Err(winhttp_error(action))
        } else {
            Ok(Self(raw))
        }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
