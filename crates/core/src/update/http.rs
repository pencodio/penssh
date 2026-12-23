//! The HTTPS client of the updater: every WinHTTP call, the redirect rules and the size limits
//! (docs/spec.md, Milestone 19, "HTTP rules").
//!
//! It can ask for two things only: GitHub's answer about the latest release, and the zip of a
//! [`Release`] that passed the rules. It sends no cookie, token, login or data about this PC.

use std::ffi::c_void;
use std::ops::ControlFlow;

use thiserror::Error;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_AUTODETECTION_FAILED, ERROR_WINHTTP_CANNOT_CONNECT,
    ERROR_WINHTTP_CONNECTION_ERROR, ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_FAILURE,
    ERROR_WINHTTP_TIMEOUT, ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, WINHTTP_OPTION_SECURE_PROTOCOLS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};

use super::release::Release;
use crate::secrets::wide;

const USER_AGENT: &str = "PenSSH";
const API_ADDRESS: &str = "https://api.github.com/repos/pencodio/penssh/releases/latest";
const API_HEADERS: &str = "Accept: application/vnd.github+json\r\n";

/// The most bytes read of GitHub's answer about the latest release.
const MAX_ANSWER_SIZE: u64 = 1024 * 1024;

const MAX_REDIRECTS: usize = 3;

/// Milliseconds to resolve, to connect and to send, each.
const CONNECT_TIMEOUT: u16 = 10_000;
/// Milliseconds without data.
const RECEIVE_TIMEOUT: u16 = 30_000;

const READ_SIZE: usize = 64 * 1024;

/// The longest redirect address read, in UTF-16 units; GitHub's have about 1,000.
const MAX_LOCATION_LENGTH: usize = 8 * 1024;

const U32_SIZE: u32 = u32::BITS / 8;

/// Called before a request and between reads with the bytes received so far; `Break` cancels.
pub type Watch<'a> = dyn FnMut(u64) -> ControlFlow<()> + 'a;

/// Why a request failed. The text is the one of the Updates dialog (screen 1.12e).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HttpError {
    /// The watch stopped it; the dialog shows no error then.
    #[error("Cancelled.")]
    Cancelled,
    /// Holds the reason, with a small first letter and no full stop.
    #[error("GitHub could not be reached: {0}. Check the internet connection and try again.")]
    Unreachable(String),
    /// Any status that is not 200, also a proxy's 407.
    #[error("GitHub answered with HTTP {0}. Try again later.")]
    Status(u16),
    /// A redirect to a place the rules do not allow, or one too many.
    #[error("The download was sent to an unexpected address.")]
    UnexpectedAddress,
    /// The connection ended before the last byte.
    #[error("The download was cut off.")]
    CutOff,
    /// One byte more than allowed arrived.
    #[error("The download is larger than GitHub says.")]
    TooLarge,
}

/// An `https` address on the default port.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    host: String,
    /// The path and the query, with the `/` at the start.
    path: String,
}

impl Address {
    /// Reads an address. A user name, a port, a relative address and any character outside
    /// printable ASCII are refused: GitHub sends none of them, and programs disagree on what
    /// they mean.
    ///
    /// @param text the address.
    /// @return the address, or None when it is refused.
    fn parse(text: &str) -> Option<Address> {
        let rest = text.strip_prefix("https://")?;
        let (host, path) = rest.split_at(rest.find('/')?);
        let host = host.to_ascii_lowercase();
        let host_is_plain = host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
        let path = path.split('#').next()?;
        let path_is_plain = path
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'\\');
        (host_is_plain && path_is_plain).then(|| Address {
            host,
            path: path.to_owned(),
        })
    }

    /// Whether a download may go to this address.
    fn may_serve_the_download(&self) -> bool {
        self.host == "github.com" || self.host.ends_with(".githubusercontent.com")
    }
}

/// Where a request for an address is sent.
struct Endpoint<'a> {
    host: &'a str,
    port: u16,
    flags: u32,
}

impl Endpoint<'_> {
    fn of(address: &Address) -> Endpoint<'_> {
        #[cfg(feature = "update-test")]
        if let Some(port) = super::local_test::server_port() {
            return Endpoint {
                host: "127.0.0.1",
                port,
                flags: 0,
            };
        }
        Endpoint {
            host: &address.host,
            port: INTERNET_DEFAULT_HTTPS_PORT,
            flags: WINHTTP_FLAG_SECURE,
        }
    }
}

/// The answer to one request, before its body is read.
enum Reply<Body> {
    Ok(Body),
    /// The address of the redirect; None when it is missing or cannot be read.
    Redirect(Option<String>),
}

/// Follows the redirects of the download.
///
/// @param start the address of the zip.
/// @param get sends one request.
/// @return the answer that is not a redirect.
fn follow_redirects<Body>(
    start: &str,
    get: &mut dyn FnMut(&Address) -> Result<Reply<Body>, HttpError>,
) -> Result<Body, HttpError> {
    let mut next = Some(start.to_owned());
    for _request in 0..=MAX_REDIRECTS {
        let address = next
            .as_deref()
            .and_then(Address::parse)
            .filter(Address::may_serve_the_download)
            .ok_or(HttpError::UnexpectedAddress)?;
        match get(&address)? {
            Reply::Ok(body) => return Ok(body),
            Reply::Redirect(location) => next = location,
        }
    }
    Err(HttpError::UnexpectedAddress)
}

/// Reads a body, stopping at the first byte over the limit.
///
/// @param limit the most bytes to accept.
/// @param read fills the start of the buffer and gives the number of bytes; 0 is the end.
/// @param watch called before each read.
/// @return the body.
fn read_limited(
    limit: u64,
    read: &mut dyn FnMut(&mut [u8]) -> Result<usize, HttpError>,
    watch: &mut Watch<'_>,
) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    let mut buffer = vec![0_u8; READ_SIZE];
    let mut received = 0_u64;
    loop {
        go_on(watch, received)?;
        let up_to_one_too_many = usize::try_from(limit - received)
            .unwrap_or(READ_SIZE)
            .saturating_add(1)
            .min(READ_SIZE);
        let count = read(buffer.get_mut(..up_to_one_too_many).unwrap_or_default())?;
        if count == 0 {
            return Ok(body);
        }
        received = received.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        if received > limit {
            return Err(HttpError::TooLarge);
        }
        body.extend_from_slice(buffer.get(..count).unwrap_or_default());
    }
}

/// Reads the zip: exactly the size GitHub gives.
///
/// @param size the size of the zip.
/// @param read as in [`read_limited`].
/// @param watch called before each read.
/// @return the zip.
fn read_exactly(
    size: u64,
    read: &mut dyn FnMut(&mut [u8]) -> Result<usize, HttpError>,
    watch: &mut Watch<'_>,
) -> Result<Vec<u8>, HttpError> {
    let body = read_limited(size, read, watch).map_err(|error| match error {
        HttpError::Unreachable(_) => HttpError::CutOff,
        other => other,
    })?;
    if u64::try_from(body.len()) == Ok(size) {
        Ok(body)
    } else {
        Err(HttpError::CutOff)
    }
}

/// Asks the watch whether to go on.
///
/// @param watch the watch.
/// @param received the bytes received so far.
/// @return [`HttpError::Cancelled`] when the watch says stop.
fn go_on(watch: &mut Watch<'_>, received: u64) -> Result<(), HttpError> {
    match watch(received) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(HttpError::Cancelled),
    }
}

/// The HTTPS client. It blocks, and stays on the thread that made it.
pub struct Client {
    session: Handle,
}

impl Client {
    /// Opens a WinHTTP session with the system proxy, TLS 1.2 or newer and the timeouts. No
    /// request is sent.
    ///
    /// @return the client, or [`HttpError::Unreachable`] when Windows refuses a setting.
    pub fn new() -> Result<Client, HttpError> {
        let agent = wide(USER_AGENT);
        // SAFETY: agent ends with a zero and lives for the whole call; null proxy names are what
        // the automatic proxy asks for.
        let session = Handle::new(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        })?;
        let tls_1_2 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
        let tls_1_2_and_1_3 = tls_1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        // Older Windows 10 refuses the TLS 1.3 flag.
        session
            .set_option(WINHTTP_OPTION_SECURE_PROTOCOLS, tls_1_2_and_1_3)
            .or_else(|_| session.set_option(WINHTTP_OPTION_SECURE_PROTOCOLS, tls_1_2))?;
        session.set_option(
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
            u32::from(RECEIVE_TIMEOUT),
        )?;
        let connect = i32::from(CONNECT_TIMEOUT);
        let receive = i32::from(RECEIVE_TIMEOUT);
        // SAFETY: the session handle is open; the other values are plain numbers.
        succeeded(unsafe { WinHttpSetTimeouts(session.0, connect, connect, connect, receive) })?;
        Ok(Client { session })
    }

    /// Asks GitHub for the latest release. A redirect is not followed.
    ///
    /// @param watch called before the request and between reads.
    /// @return the body of the answer, at most 1 MiB.
    pub fn latest_release(&self, watch: &mut Watch<'_>) -> Result<Vec<u8>, HttpError> {
        let address = Address::parse(API_ADDRESS).ok_or(HttpError::UnexpectedAddress)?;
        go_on(watch, 0)?;
        let response = self.get(&address, API_HEADERS)?;
        match response.status()? {
            200 => read_limited(MAX_ANSWER_SIZE, &mut |buffer| response.read(buffer), watch),
            status => Err(HttpError::Status(status)),
        }
    }

    /// Downloads the zip of a release into memory. The caller still has to check its SHA-256.
    ///
    /// @param release the release.
    /// @param watch called before each request and between reads.
    /// @return the zip, exactly as long as the release says.
    pub fn download(&self, release: &Release, watch: &mut Watch<'_>) -> Result<Vec<u8>, HttpError> {
        let response = follow_redirects(release.zip_url(), &mut |address| {
            go_on(watch, 0)?;
            let response = self.get(address, "")?;
            match response.status()? {
                200 => Ok(Reply::Ok(response)),
                301 | 302 | 303 | 307 | 308 => Ok(Reply::Redirect(response.location())),
                status => Err(HttpError::Status(status)),
            }
        })?;
        read_exactly(release.size(), &mut |buffer| response.read(buffer), watch)
    }

    /// Sends a GET request and waits for the status and the headers.
    ///
    /// @param address the address.
    /// @param headers more header lines, each with its line end; "" for none.
    /// @return the response.
    fn get(&self, address: &Address, headers: &str) -> Result<Response, HttpError> {
        let endpoint = Endpoint::of(address);
        let host = wide(endpoint.host);
        // SAFETY: the session handle is open; host ends with a zero and lives for the whole call.
        let connection = Handle::new(unsafe {
            WinHttpConnect(self.session.0, host.as_ptr(), endpoint.port, 0)
        })?;
        let method = wide("GET");
        let path = wide(&address.path);
        // SAFETY: the connection handle is open; method and path end with a zero and live for the
        // whole call; null means HTTP/1.1, no referrer and no list of accepted types.
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                method.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                endpoint.flags,
            )
        })?;
        request.set_option(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION,
        )?;
        let headers = wide(headers);
        // SAFETY: the request handle is open; headers ends with a zero, which the length u32::MAX
        // tells WinHTTP to look for, and lives for the whole call; there is no body.
        succeeded(unsafe {
            WinHttpSendRequest(
                request.0,
                headers.as_ptr(),
                u32::MAX,
                std::ptr::null(),
                0,
                0,
                0,
            )
        })?;
        // SAFETY: the request handle is open and its request was sent; the second parameter is
        // reserved and must be null.
        succeeded(unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) })?;
        Ok(Response {
            request,
            _connection: connection,
        })
    }
}

/// A response whose headers have arrived.
struct Response {
    // Fields are dropped from top to bottom: the request closes before its connection.
    request: Handle,
    _connection: Handle,
}

impl Response {
    /// Reads the HTTP status.
    ///
    /// @return the status.
    fn status(&self) -> Result<u16, HttpError> {
        let mut status = 0_u32;
        let mut length = U32_SIZE;
        // SAFETY: the request handle is open; status is a u32, as WINHTTP_QUERY_FLAG_NUMBER asks
        // for, length holds its size, and both live for the whole call.
        succeeded(unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut status).cast(),
                &raw mut length,
                std::ptr::null_mut(),
            )
        })?;
        u16::try_from(status)
            .map_err(|_| HttpError::Unreachable(format!("it answered with HTTP {status}")))
    }

    /// Reads the address of a redirect.
    ///
    /// @return the address, or None when it is missing, too long or not text.
    fn location(&self) -> Option<String> {
        let mut text = vec![0_u16; MAX_LOCATION_LENGTH];
        let mut length = u32::try_from(size_of_val(text.as_slice())).ok()?;
        // SAFETY: the request handle is open; text is writable for length bytes, and both live
        // for the whole call.
        succeeded(unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                WINHTTP_QUERY_LOCATION,
                std::ptr::null(),
                text.as_mut_ptr().cast(),
                &raw mut length,
                std::ptr::null_mut(),
            )
        })
        .ok()?;
        let units = usize::try_from(length).ok()? / size_of::<u16>();
        String::from_utf16(text.get(..units)?).ok()
    }

    /// Reads the next bytes of the body.
    ///
    /// @param buffer where they go.
    /// @return the number of bytes; 0 at the end.
    fn read(&self, buffer: &mut [u8]) -> Result<usize, HttpError> {
        let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let mut count = 0_u32;
        // SAFETY: the request handle is open; buffer is writable for size bytes, count is a u32,
        // and both live for the whole call, which is synchronous for this session.
        succeeded(unsafe {
            WinHttpReadData(
                self.request.0,
                buffer.as_mut_ptr().cast(),
                size,
                &raw mut count,
            )
        })?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }
}

/// An open WinHTTP handle, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    /// Takes over the result of a WinHTTP call that opens a handle. Nothing may run between that
    /// call and this one, or the error is lost.
    ///
    /// @param handle the result; null when the call failed.
    /// @return the handle, or the call's error.
    fn new(handle: *mut c_void) -> Result<Handle, HttpError> {
        if handle.is_null() {
            return Err(last_error());
        }
        Ok(Handle(handle))
    }

    /// Sets an option whose value is a number.
    ///
    /// @param option the option.
    /// @param value its value.
    /// @return the call's error.
    fn set_option(&self, option: u32, value: u32) -> Result<(), HttpError> {
        // SAFETY: the handle is open; value is a u32 of the given size and lives for the whole
        // call.
        succeeded(unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), U32_SIZE) })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, this is its only owner, and it is not used again.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Turns the result of a WinHTTP call into an error. Nothing may run between that call and this
/// one, or the error is lost.
///
/// @param result the result; 0 when the call failed.
/// @return the call's error.
fn succeeded(result: windows_sys::core::BOOL) -> Result<(), HttpError> {
    if result == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

/// The error of the WinHTTP call that just failed.
///
/// @return the error.
fn last_error() -> HttpError {
    // SAFETY: GetLastError only reads a value of this thread.
    let code = unsafe { GetLastError() };
    HttpError::Unreachable(reason(code))
}

/// The reason for "GitHub could not be reached: <reason>."
///
/// @param code the error code of WinHTTP or Windows.
/// @return the reason, with a small first letter and no full stop.
fn reason(code: u32) -> String {
    let text = match code {
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "its address was not found",
        ERROR_WINHTTP_TIMEOUT => "the connection timed out",
        ERROR_WINHTTP_CANNOT_CONNECT => "no connection could be made",
        ERROR_WINHTTP_CONNECTION_ERROR => "the connection was cut off",
        ERROR_WINHTTP_SECURE_FAILURE => "the connection is not secure",
        ERROR_WINHTTP_AUTODETECTION_FAILED | ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT => {
            "the proxy settings could not be read"
        }
        _ => return format!("Windows error {code}"),
    };
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        API_ADDRESS, Address, Endpoint, HttpError, READ_SIZE, Reply, WINHTTP_FLAG_SECURE,
        follow_redirects, read_exactly, read_limited, reason,
    };
    use std::ops::ControlFlow;

    const ZIP: &str = "https://github.com/pencodio/penssh/releases/download/v0.6.0/a.zip";
    const ASSETS: &str = "https://release-assets.githubusercontent.com/x?sig=a%2Fb&sp=r";

    fn never_cancel(_received: u64) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    /// Follows the redirects of a server that sends the given addresses one after the other and
    /// then answers.
    ///
    /// @return the result and the hosts that were asked.
    fn follow(locations: &[Option<&str>]) -> (Result<(), HttpError>, Vec<String>) {
        let mut asked = Vec::new();
        let result = follow_redirects(ZIP, &mut |address| {
            let reply = match locations.get(asked.len()) {
                Some(location) => Reply::Redirect(location.map(str::to_owned)),
                None => Reply::Ok(()),
            };
            asked.push(address.host.clone());
            Ok(reply)
        });
        (result, asked)
    }

    /// A body of the given length, as the `read` of a response gives it.
    fn body_of(length: usize) -> impl FnMut(&mut [u8]) -> Result<usize, HttpError> {
        let mut left = length;
        move |buffer| {
            let count = left.min(buffer.len());
            left -= count;
            Ok(count)
        }
    }

    #[test]
    fn the_download_may_go_to_github_and_its_file_hosts() {
        let (result, asked) = follow(&[Some(ASSETS)]);
        assert_eq!(result, Ok(()));
        assert_eq!(
            asked,
            ["github.com", "release-assets.githubusercontent.com"]
        );
        let (result, asked) = follow(&[Some(ZIP), Some(ASSETS), Some(ASSETS)]);
        assert_eq!(result, Ok(()));
        assert_eq!(asked.len(), 4);
    }

    #[test]
    fn a_fourth_redirect_is_not_followed() {
        let (result, asked) = follow(&[Some(ASSETS); 4]);
        assert_eq!(result, Err(HttpError::UnexpectedAddress));
        assert_eq!(asked.len(), 4);
    }

    #[test]
    fn a_redirect_to_another_place_is_never_asked() {
        for location in [
            None,
            Some(""),
            Some("/other"),
            Some("//github.com/a.zip"),
            Some("http://github.com/a.zip"),
            Some("ftp://github.com/a.zip"),
            Some("https://github.com.evil.example/a.zip"),
            Some("https://evil.example/github.com/a.zip"),
            Some("https://evilgithub.com/a.zip"),
            Some("https://api.github.com/a.zip"),
            Some("https://githubusercontent.com/a.zip"),
            Some("https://.githubusercontent.com/a.zip"),
            Some("https://evilgithubusercontent.com/a.zip"),
            Some("https://x.githubusercontent.com.evil.example/a.zip"),
            Some("https://github.com@evil.example/a.zip"),
            Some("https://evil.example\\.githubusercontent.com/a.zip"),
            Some("https://evil.example?.githubusercontent.com/a.zip"),
            Some("https://evil.example#.githubusercontent.com/a.zip"),
            Some("https://evil.example%00.githubusercontent.com/a.zip"),
            Some("https://github.com:8443/a.zip"),
            Some("https://github.com./a.zip"),
            Some("https://github.com"),
            Some("https://github.com/a b"),
            Some("https://github.com/a\r\nX: y"),
            Some("https://github.com/a\0b"),
            Some("https://github.com/\u{e9}"),
        ] {
            let (result, asked) = follow(&[location]);
            assert_eq!(result, Err(HttpError::UnexpectedAddress), "{location:?}");
            assert_eq!(asked, ["github.com"], "{location:?}");
        }
    }

    #[test]
    fn an_address_keeps_its_query_and_loses_its_fragment() {
        let address = Address::parse("https://GitHub.com/a%2Fb?c=d#e").unwrap();
        assert_eq!(address.host, "github.com");
        assert_eq!(address.path, "/a%2Fb?c=d");
        let api = Address::parse(API_ADDRESS).unwrap();
        assert_eq!(api.host, "api.github.com");
        assert!(!api.may_serve_the_download());
    }

    #[test]
    fn a_body_stops_at_the_first_byte_too_many() {
        let limit = 100_000;
        let whole = read_limited(limit, &mut body_of(100_000), &mut never_cancel);
        assert_eq!(whole.map(|body| body.len()), Ok(100_000));

        let mut taken = 0;
        let mut endless = |buffer: &mut [u8]| {
            taken += buffer.len();
            Ok(buffer.len())
        };
        let error = read_limited(limit, &mut endless, &mut never_cancel);
        assert_eq!(error, Err(HttpError::TooLarge));
        assert_eq!(taken, 100_001);
    }

    #[test]
    fn a_download_has_exactly_the_size_github_gives() {
        let size = READ_SIZE + 10;
        let read = |length: usize| {
            read_exactly(
                u64::try_from(size).unwrap(),
                &mut body_of(length),
                &mut never_cancel,
            )
            .map(|body| body.len())
        };
        assert_eq!(read(size), Ok(size));
        assert_eq!(read(size - 1), Err(HttpError::CutOff));
        assert_eq!(read(size + 1), Err(HttpError::TooLarge));

        let mut broken = |_: &mut [u8]| Err(HttpError::Unreachable("gone".to_owned()));
        assert_eq!(
            read_exactly(10, &mut broken, &mut never_cancel),
            Err(HttpError::CutOff)
        );
    }

    #[test]
    fn cancel_stops_before_the_next_read() {
        let mut seen = Vec::new();
        let mut cancel_after_some = |received: u64| {
            seen.push(received);
            if received >= 20 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let mut ten_at_a_time = |_: &mut [u8]| Ok(10);
        let result = read_limited(100, &mut ten_at_a_time, &mut cancel_after_some);
        assert_eq!(result, Err(HttpError::Cancelled));
        assert_eq!(seen, [0, 10, 20]);
    }

    #[test]
    fn a_request_goes_to_its_own_host_over_https() {
        let address = Address::parse(ZIP).unwrap();
        let endpoint = Endpoint::of(&address);
        assert_eq!(endpoint.host, "github.com");
        assert_eq!(endpoint.port, 443);
        assert_eq!(endpoint.flags, WINHTTP_FLAG_SECURE);
    }

    #[test]
    fn a_failed_connection_has_a_reason_that_fits_the_sentence() {
        assert_eq!(reason(12007), "its address was not found");
        assert_eq!(reason(12999), "Windows error 12999");
    }
}
