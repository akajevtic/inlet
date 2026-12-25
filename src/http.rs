use std::ffi::c_void;
use std::fmt::Write;
use std::sync::OnceLock;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

const RESOLVE_MS: i32 = 10_000;
const ANSWER_MS: i32 = 60_000;

pub struct Server {
    pub host: &'static str,
    pub port: u16,
    pub secure: bool,
}

pub fn server(host: &'static str) -> Server {
    #[cfg(debug_assertions)]
    if let Some(port) = std::env::var("INLET_TEST_PORT").ok().and_then(|port| port.parse().ok()) {
        return Server { host: "127.0.0.1", port, secure: false };
    }
    Server { host, port: 443, secure: true }
}

pub fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() { Err(Error::from_thread()) } else { Ok(Self(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn session() -> *mut c_void {
    static SESSION: OnceLock<usize> = OnceLock::new();
    let open = || unsafe {
        let session = WinHttpOpen(
            w!("Inlet"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        let _ = WinHttpSetTimeouts(session, RESOLVE_MS, RESOLVE_MS, RESOLVE_MS, ANSWER_MS);
        session as usize
    };
    *SESSION.get_or_init(open) as *mut c_void
}

pub fn send(
    server: &Server,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
    on_bytes: &mut dyn FnMut(&[u8]),
) -> Result<u32> {
    unsafe {
        let session = session();
        let host = HSTRING::from(server.host);
        let connection = Handle::new(WinHttpConnect(session, &host, server.port, 0))?;
        let flags = if server.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            &HSTRING::from(method),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        let headers: Vec<u16> = headers.encode_utf16().collect();
        if !headers.is_empty() {
            WinHttpAddRequestHeaders(request.0, &headers, WINHTTP_ADDREQ_FLAG_ADD)?;
        }
        let length = body.len() as u32;
        let content = (length > 0).then_some(body.as_ptr() as *const c_void);
        WinHttpSendRequest(request.0, None, content, length, length, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut _ as _),
            &mut size,
            std::ptr::null_mut(),
        )?;
        let mut buffer = [0u8; 4096];
        loop {
            let mut count = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr() as _, buffer.len() as u32, &mut count)?;
            if count == 0 {
                return Ok(status);
            }
            on_bytes(&buffer[..count as usize]);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    pub fn serve(status: &'static str, parts: Vec<Vec<u8>>) -> (Server, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let wanted = head
                        .lines()
                        .find_map(|line| line.strip_prefix("Content-Length: "))
                        .map_or(0, |length| length.parse::<usize>().unwrap());
                    if body.len() >= wanted {
                        break;
                    }
                }
            }
            write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n").unwrap();
            for part in parts {
                socket.write_all(&part).unwrap();
                socket.flush().unwrap();
                thread::sleep(std::time::Duration::from_millis(20));
            }
            String::from_utf8_lossy(&request).to_string()
        });
        (Server { host: "127.0.0.1", port, secure: false }, seen)
    }

    #[test]
    #[ignore = "needs the internet"]
    fn the_second_request_reuses_the_connection() {
        let server = Server { host: "generativelanguage.googleapis.com", port: 443, secure: true };
        let times = [(); 3].map(|_| {
            let start = std::time::Instant::now();
            assert_eq!(send(&server, "GET", "/v1beta/models", "", "", &mut |_| {}).unwrap(), 403);
            start.elapsed().as_millis()
        });
        println!("{times:?} ms");
        assert!(times[1] < times[0] && times[2] < times[0], "{times:?}");
    }

    #[test]
    fn encodes_everything_unsafe() {
        assert_eq!(encode("A-b_c.1~"), "A-b_c.1~");
        assert_eq!(encode("a & b=\u{161}/?"), "a%20%26%20b%3D%C5%A1%2F%3F");
    }
}
