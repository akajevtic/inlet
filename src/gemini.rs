use std::ffi::c_void;

use windows::Data::Json::{JsonObject, JsonValue};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

const MODEL: &str = "gemini-flash-latest";
const RESOLVE_MS: i32 = 10_000;
const ANSWER_MS: i32 = 60_000;

pub struct Server {
    pub host: &'static str,
    pub port: u16,
    pub secure: bool,
}

const GOOGLE: Server =
    Server { host: "generativelanguage.googleapis.com", port: 443, secure: true };

pub fn server() -> Server {
    #[cfg(debug_assertions)]
    if let Some(port) = std::env::var("INLET_TEST_PORT").ok().and_then(|port| port.parse().ok()) {
        return Server { host: "127.0.0.1", port, secure: false };
    }
    GOOGLE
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

pub fn check(server: &Server, key: &str) -> std::result::Result<(), String> {
    let mut reply = Vec::new();
    let status = send(server, "GET", "/v1beta/models?pageSize=1", key, "", &mut |bytes| {
        reply.extend_from_slice(bytes);
    })
    .map_err(|_| offline())?;
    if status == 200 { Ok(()) } else { Err(explain(status, &String::from_utf8_lossy(&reply))) }
}

pub fn stream(
    server: &Server,
    key: &str,
    body: &str,
    on_text: &mut dyn FnMut(String),
) -> std::result::Result<(), String> {
    let path = format!("/v1beta/models/{MODEL}:streamGenerateContent?alt=sse");
    let mut events = Events::default();
    let mut raw = Vec::new();
    let mut answered = false;
    let mut declined = false;
    let status = send(server, "POST", &path, key, body, &mut |bytes| {
        if raw.len() < 8192 {
            raw.extend_from_slice(bytes);
        }
        for event in events.push(bytes) {
            let part = read_event(&event);
            declined |= part.declined;
            if !part.text.is_empty() {
                answered = true;
                on_text(part.text);
            }
        }
    })
    .map_err(|_| offline())?;
    if status != 200 {
        return Err(explain(status, &String::from_utf8_lossy(&raw)));
    }
    match (answered, declined) {
        (true, _) => Ok(()),
        (false, true) => Err("Gemini declined to answer this.".into()),
        (false, false) => Err("Gemini sent an empty answer. Try again.".into()),
    }
}

pub fn body(system: &str, turns: &[(&str, &str)]) -> String {
    let contents: Vec<String> = turns
        .iter()
        .map(|(role, text)| {
            format!(r#"{{"role":{},"parts":[{{"text":{}}}]}}"#, quote(role), quote(text))
        })
        .collect();
    format!(
        r#"{{"systemInstruction":{{"parts":[{{"text":{}}}]}},"contents":[{}],"generationConfig":{{"thinkingConfig":{{"thinkingLevel":"LOW"}}}}}}"#,
        quote(system),
        contents.join(",")
    )
}

fn quote(text: &str) -> String {
    JsonValue::CreateStringValue(&HSTRING::from(text))
        .and_then(|value| value.Stringify())
        .map(|quoted| quoted.to_string_lossy())
        .unwrap_or_else(|_| "\"\"".into())
}

fn offline() -> String {
    "No connection to Gemini. Check the internet and try again.".into()
}

fn explain(status: u32, reply: &str) -> String {
    match status {
        400 if reply.contains("API_KEY_INVALID") => "Gemini does not accept this key.".into(),
        401 | 403 => "This key has no access to Gemini.".into(),
        400 if reply.contains("location") => "Gemini is not available in this region.".into(),
        429 => "The Gemini limit is used up. Try again later.".into(),
        500..=599 => "Gemini is busy. Try again in a moment.".into(),
        _ => format!("Gemini returned error {status}."),
    }
}

#[derive(Default)]
struct Events {
    pending: Vec<u8>,
}

impl Events {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            if let Some(data) = String::from_utf8_lossy(&line).trim_end().strip_prefix("data:") {
                events.push(data.trim_start().to_string());
            }
        }
        events
    }
}

#[derive(Default, Debug, PartialEq)]
struct Part {
    text: String,
    declined: bool,
}

fn read_event(event: &str) -> Part {
    let read = || -> Result<Part> {
        let event = JsonObject::Parse(&HSTRING::from(event))?;
        if event.HasKey(&HSTRING::from("promptFeedback"))? {
            let feedback = event.GetNamedObject(&HSTRING::from("promptFeedback"))?;
            if feedback.HasKey(&HSTRING::from("blockReason"))? {
                return Ok(Part { declined: true, ..Default::default() });
            }
        }
        let candidate = event.GetNamedArray(&HSTRING::from("candidates"))?.GetObjectAt(0)?;
        let reason = candidate
            .GetNamedString(&HSTRING::from("finishReason"))
            .unwrap_or_default()
            .to_string_lossy();
        let mut part = Part {
            declined: !matches!(reason.as_str(), "" | "STOP" | "MAX_TOKENS"),
            ..Default::default()
        };
        if let Ok(parts) = candidate
            .GetNamedObject(&HSTRING::from("content"))
            .and_then(|content| content.GetNamedArray(&HSTRING::from("parts")))
        {
            for index in 0..parts.Size()? {
                let piece = parts.GetObjectAt(index)?;
                if !piece.GetNamedBoolean(&HSTRING::from("thought")).unwrap_or(false) {
                    let text = piece.GetNamedString(&HSTRING::from("text")).unwrap_or_default();
                    part.text += &text.to_string_lossy();
                }
            }
        }
        Ok(part)
    };
    read().unwrap_or_default()
}

fn send(
    server: &Server,
    method: &str,
    path: &str,
    key: &str,
    body: &str,
    on_bytes: &mut dyn FnMut(&[u8]),
) -> Result<u32> {
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Inlet"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, RESOLVE_MS, RESOLVE_MS, RESOLVE_MS, ANSWER_MS)?;
        let host = HSTRING::from(server.host);
        let connection = Handle::new(WinHttpConnect(session.0, &host, server.port, 0))?;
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
        let headers = format!("x-goog-api-key: {key}\r\nContent-Type: application/json\r\n");
        let headers: Vec<u16> = headers.encode_utf16().collect();
        WinHttpAddRequestHeaders(request.0, &headers, WINHTTP_ADDREQ_FLAG_ADD)?;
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
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    fn event(text: &str) -> String {
        format!(
            "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"text\":{}}}]}}}}]}}\r\n\r\n",
            quote(text)
        )
    }

    fn serve(status: &'static str, parts: Vec<Vec<u8>>) -> (Server, JoinHandle<String>) {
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
    fn answers_arrive_in_pieces() {
        let all = [event("Good "), event("day 😀")].concat().into_bytes();
        let cut = all.len() - 12;
        let (server, seen) =
            serve("200 OK", vec![all[..30].to_vec(), all[30..cut].to_vec(), all[cut..].to_vec()]);
        let mut answer = Vec::new();
        let body = body("Be brief", &[("user", "Say \"hi\"\n")]);
        assert_eq!(stream(&server, "test-key", &body, &mut |text| answer.push(text)), Ok(()));
        assert_eq!(answer, ["Good ", "day 😀"]);
        let request = seen.join().unwrap();
        assert!(request.contains("x-goog-api-key: test-key"));
        assert!(!request.lines().next().unwrap().contains("test-key"));
        assert!(request.contains(r#"{"text":"Say \"hi\"\n"}"#));
    }

    #[test]
    fn rejected_key_is_explained() {
        let reply = br#"{"error":{"details":[{"reason":"API_KEY_INVALID"}]}}"#.to_vec();
        let (server, _) = serve("400 Bad Request", vec![reply]);
        assert_eq!(check(&server, "x"), Err("Gemini does not accept this key.".into()));
    }

    #[test]
    fn used_up_limit_is_explained() {
        let (server, _) = serve("429 Too Many Requests", vec![b"{}".to_vec()]);
        let result = stream(&server, "x", "{}", &mut |_| {});
        assert_eq!(result, Err("The Gemini limit is used up. Try again later.".into()));
    }

    #[test]
    fn no_server_means_offline() {
        let server = Server { host: "127.0.0.1", port: 1, secure: false };
        assert_eq!(check(&server, "x"), Err(offline()));
    }

    #[test]
    fn blocked_prompt_is_declined() {
        let part = read_event(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#);
        assert!(part.declined);
        let part = read_event(r#"{"candidates":[{"finishReason":"SAFETY"}]}"#);
        assert!(part.declined);
    }

    #[test]
    fn thoughts_and_garbage_are_ignored() {
        let part = read_event(
            r#"{"candidates":[{"content":{"parts":[{"text":"hm","thought":true},{"text":"yes"}]},"finishReason":"STOP"}]}"#,
        );
        assert_eq!(part, Part { text: "yes".into(), declined: false });
        assert_eq!(read_event("not json"), Part::default());
    }
}
