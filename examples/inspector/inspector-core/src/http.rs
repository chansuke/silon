//! One HTTP/1.1 request to the introspection server, without the IO.

use std::convert::Infallible;
use std::fmt::Write;
use std::io;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use silon_core::{Exchange, Protocol};

use crate::InspectorAction;

/// The largest response read (64 MiB), so that a wrong server cannot fill
/// the memory.
pub const MAX_RESPONSE: usize = 67_108_864;

const MAX_HEADERS: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Request {
    Get(String),
    Post(String, Value),
}

/// Why a request has no answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Failure {
    /// Nothing usable came back from the server.
    Unreachable(String),
    /// The server answered with an error.
    Refused(String),
}

impl Failure {
    pub fn message(&self) -> &str {
        match self {
            Self::Unreachable(message) | Self::Refused(message) => message,
        }
    }
}

/// `name` as one segment of a path.
pub fn encode_segment(name: &str) -> String {
    name.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
        out
    })
}

/// Sends `request` and emits one `Answered` with its `id`.
pub struct Call {
    id: u64,
    host: String,
    request: Request,
    received: Vec<u8>,
}

impl Call {
    pub fn new(id: u64, host: String, request: Request) -> Self {
        Self {
            id,
            host,
            request,
            received: Vec::new(),
        }
    }
}

impl Protocol for Call {
    type Action = InspectorAction;
    type Input = Infallible;

    fn open(&mut self, exchange: &mut Exchange<InspectorAction>) {
        let host = &self.host;
        let text = match &self.request {
            Request::Get(path) => {
                format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
            }
            Request::Post(path, body) => {
                let body = body.to_string();
                format!(
                    "POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
            }
        };
        exchange.write(text.as_bytes());
    }

    fn receive(&mut self, bytes: &[u8], exchange: &mut Exchange<InspectorAction>) {
        self.received.extend_from_slice(bytes);
        if let Some(result) = parse(&self.received, MAX_RESPONSE) {
            let id = self.id;
            exchange.emit(InspectorAction::Answered { id, result });
            exchange.finish();
        }
    }

    fn input(&mut self, input: Infallible, _: &mut Exchange<InspectorAction>) {
        match input {}
    }

    fn closed(self, error: io::Error) -> Option<InspectorAction> {
        Some(InspectorAction::Answered {
            id: self.id,
            result: Err(Failure::Unreachable(error.to_string())),
        })
    }
}

/// The answer in `bytes`, or `None` while it is incomplete.
fn parse(bytes: &[u8], limit: usize) -> Option<Result<Value, Failure>> {
    let unusable = |message: String| Some(Err(Failure::Unreachable(message)));
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut response = httparse::Response::new(&mut headers);
    let start = match response.parse(bytes) {
        Ok(httparse::Status::Complete(start)) => start,
        Ok(httparse::Status::Partial) if bytes.len() > limit => {
            return unusable("the response headers are too large".into());
        }
        Ok(httparse::Status::Partial) => return None,
        Err(err) => return unusable(format!("not an HTTP response: {err}")),
    };
    let length = response
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("content-length"))
        .and_then(|header| {
            std::str::from_utf8(header.value)
                .ok()?
                .parse::<usize>()
                .ok()
        });
    let Some(length) = length else {
        return unusable("the response does not say how long it is".into());
    };
    if length > limit {
        return unusable(format!("the response is too large: {length} bytes"));
    }
    let body = bytes[start..].get(..length)?;
    let status = response.code.unwrap_or_default();
    let body = serde_json::from_slice::<Value>(body);
    Some(match body {
        Ok(body) if (200..300).contains(&status) => Ok(body),
        Err(err) if (200..300).contains(&status) => Err(Failure::Unreachable(format!(
            "the response is not JSON: {err}"
        ))),
        body => {
            let message = body
                .ok()
                .and_then(|body| Some(body.get("error")?.as_str()?.to_owned()));
            Err(Failure::Refused(
                message.unwrap_or_else(|| format!("HTTP status {status}")),
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn response(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn written(request: Request) -> String {
        let mut exchange = Exchange::new();
        Call::new(1, "localhost:3737".into(), request).open(&mut exchange);
        String::from_utf8(exchange.take_written()).unwrap()
    }

    #[test]
    fn requests_are_written_in_full() {
        assert_eq!(
            written(Request::Get("/state/todo".into())),
            "GET /state/todo HTTP/1.1\r\nHost: localhost:3737\r\nConnection: close\r\n\r\n"
        );
        // The length counts bytes, not characters.
        assert_eq!(
            written(Request::Post("/dispatch/todo".into(), json!("日"))),
            "POST /dispatch/todo HTTP/1.1\r\nHost: localhost:3737\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: 5\r\n\r\n\"日\""
        );
    }

    #[test]
    fn a_response_cut_anywhere_is_answered_once_it_is_complete() {
        let bytes = response("200 OK", r#"{"title":"日本"}"#);
        for cut in 0..bytes.len() {
            let mut call = Call::new(7, String::new(), Request::Get("/".into()));
            let mut exchange = Exchange::new();
            call.receive(&bytes[..cut], &mut exchange);
            assert!(!exchange.is_finished(), "answered after {cut} bytes");
            assert_eq!(exchange.take_actions(), []);

            call.receive(&bytes[cut..], &mut exchange);
            assert!(exchange.is_finished());
            assert_eq!(
                exchange.take_actions(),
                [InspectorAction::Answered {
                    id: 7,
                    result: Ok(json!({ "title": "日本" })),
                }]
            );
        }
    }

    #[test]
    fn error_statuses_say_why() {
        let refused = |message: &str| Some(Err(Failure::Refused(message.into())));
        let of = |status, body| parse(&response(status, body), 1000);

        assert_eq!(of("299 Fine", "1"), Some(Ok(json!(1))));
        assert_eq!(
            of("404 Not Found", r#"{"error":"no such"}"#),
            refused("no such")
        );
        assert_eq!(of("300 Choices", "{}"), refused("HTTP status 300"));
        assert_eq!(of("500 Oops", "<html>"), refused("HTTP status 500"));
        assert_eq!(of("199 Early", "1"), refused("HTTP status 199"));
    }

    #[test]
    fn responses_that_cannot_be_used_are_unreachable() {
        let problem = |bytes: &[u8], limit| match parse(bytes, limit) {
            Some(Err(Failure::Unreachable(message))) => message,
            other => panic!("{other:?}"),
        };
        assert!(problem(b"SSH-2.0-OpenSSH\r\n", 1000).starts_with("not an HTTP response"));
        assert!(
            problem(&response("200 OK", "<html>"), 1000).starts_with("the response is not JSON")
        );
        assert!(problem(b"HTTP/1.1 200 OK\r\n\r\n1", 1000).contains("how long"));

        let ten = response("200 OK", "\"12345678\"");
        assert_eq!(parse(&ten, 10), Some(Ok(json!("12345678"))));
        assert!(problem(&ten, 9).contains("too large: 10 bytes"));
        assert_eq!(parse(b"HTTP/1.1", 8), None);
        assert!(problem(b"HTTP/1.1 ", 8).contains("headers are too large"));
    }

    #[test]
    fn a_lost_connection_is_answered_as_unreachable() {
        let call = Call::new(3, String::new(), Request::Get("/".into()));
        assert_eq!(
            call.closed(io::Error::other("refused")),
            Some(InspectorAction::Answered {
                id: 3,
                result: Err(Failure::Unreachable("refused".into())),
            })
        );
        assert_eq!(Failure::Refused("why".into()).message(), "why");
    }

    #[test]
    fn names_are_encoded_as_one_segment() {
        assert_eq!(encode_segment("todo-2_b.c~"), "todo-2_b.c~");
        assert_eq!(encode_segment("a/b ?日"), "a%2Fb%20%3F%E6%97%A5");
    }
}
