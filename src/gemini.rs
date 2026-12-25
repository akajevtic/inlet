use windows::Data::Json::{JsonObject, JsonValue};
use windows::core::{HSTRING, Result};

use crate::http::{self, Server};

pub struct Model {
    name: &'static str,
    thinking: &'static str,
}

pub const CAREFUL: Model = Model { name: "gemini-flash-latest", thinking: "LOW" };
pub const FAST: Model = Model { name: "gemini-3.5-flash-lite", thinking: "MINIMAL" };
const HOST: &str = "generativelanguage.googleapis.com";

pub fn server() -> Server {
    http::server(HOST)
}

fn headers(key: &str) -> String {
    format!("x-goog-api-key: {key}\r\nContent-Type: application/json\r\n")
}

pub fn check(server: &Server, key: &str) -> std::result::Result<(), String> {
    let mut reply = Vec::new();
    let status =
        http::send(server, "GET", "/v1beta/models?pageSize=1", &headers(key), "", &mut |bytes| {
            reply.extend_from_slice(bytes);
        })
        .map_err(|_| offline())?;
    if status == 200 { Ok(()) } else { Err(explain(status, &String::from_utf8_lossy(&reply))) }
}

pub fn stream(
    server: &Server,
    model: &Model,
    key: &str,
    body: &str,
    on_text: &mut dyn FnMut(String),
) -> std::result::Result<(), String> {
    let path = format!("/v1beta/models/{}:streamGenerateContent?alt=sse", model.name);
    let mut events = Events::default();
    let mut raw = Vec::new();
    let mut answered = false;
    let mut declined = false;
    let status = http::send(server, "POST", &path, &headers(key), body, &mut |bytes| {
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

pub fn body(model: &Model, system: &str, turns: &[(&str, &str)]) -> String {
    let contents: Vec<String> = turns
        .iter()
        .map(|(role, text)| {
            format!(r#"{{"role":{},"parts":[{{"text":{}}}]}}"#, quote(role), quote(text))
        })
        .collect();
    format!(
        r#"{{"systemInstruction":{{"parts":[{{"text":{}}}]}},"contents":[{}],"generationConfig":{{"thinkingConfig":{{"thinkingLevel":{}}}}}}}"#,
        quote(system),
        contents.join(","),
        quote(model.thinking)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::serve;

    fn event(text: &str) -> String {
        format!(
            "data: {{\"candidates\":[{{\"content\":{{\"parts\":[{{\"text\":{}}}]}}}}]}}\r\n\r\n",
            quote(text)
        )
    }

    #[test]
    fn answers_arrive_in_pieces() {
        let all = [event("Good "), event("day 😀")].concat().into_bytes();
        let cut = all.len() - 12;
        let (server, seen) =
            serve("200 OK", vec![all[..30].to_vec(), all[30..cut].to_vec(), all[cut..].to_vec()]);
        let mut answer = Vec::new();
        let body = body(&FAST, "Be brief", &[("user", "Say \"hi\"\n")]);
        assert_eq!(
            stream(&server, &FAST, "test-key", &body, &mut |text| answer.push(text)),
            Ok(())
        );
        assert_eq!(answer, ["Good ", "day 😀"]);
        let request = seen.join().unwrap();
        assert!(request.contains("x-goog-api-key: test-key"));
        assert!(!request.lines().next().unwrap().contains("test-key"));
        assert!(request.starts_with("POST /v1beta/models/gemini-3.5-flash-lite:stream"));
        assert!(request.contains(r#""thinkingLevel":"MINIMAL""#));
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
        let result = stream(&server, &CAREFUL, "x", "{}", &mut |_| {});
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
