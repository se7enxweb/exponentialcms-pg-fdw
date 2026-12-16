//! A small blocking client for the content REST API of Exponential (`/api/content/v1`).
//!
//! Only the read operations of the core contract are used: `/locations/{id}/children`, `/search`,
//! `/content/{id}`, `/content/remote/{remoteId}`, `/resolve`, `/classes` and `/version`.

use std::time::Duration;

use serde_json::Value;

/// What went wrong with a request.
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// The server answered with an error status; `code` and `detail` come from its problem document (RFC 9457).
    Status {
        status: u16,
        code: String,
        detail: String,
        url: String,
    },
    /// The request did not reach the server, or the answer could not be read.
    Transport(String),
    /// The answer was not the JSON the contract describes.
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Status {
                status,
                code,
                detail,
                url,
            } => write!(f, "{url} answered {status} {code}: {detail}"),
            ApiError::Transport(m) => write!(f, "request failed: {m}"),
            ApiError::Decode(m) => write!(f, "unexpected answer: {m}"),
        }
    }
}

/// One page of a list (`ContentPage`).
#[derive(Debug, Clone, Default)]
pub struct Page {
    pub items: Vec<Value>,
    pub total: Option<i64>,
    pub next_cursor: Option<String>,
}

/// The connection settings of a foreign server and the token of the user mapping.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    token: Option<String>,
    agent: ureq::Agent,
    /// How often a 429 or 503 answer is retried, waiting for `Retry-After` (at most `max_wait` each).
    retries: u32,
    max_wait: Duration,
}

impl Client {
    pub fn new(base_url: &str, token: Option<String>, timeout_secs: u64) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(timeout_secs.max(1)))
            .user_agent(concat!("exponential_fdw/", env!("CARGO_PKG_VERSION")))
            .build();
        Client {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.filter(|t| !t.is_empty()),
            agent,
            retries: 3,
            max_wait: Duration::from_secs(30),
        }
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// GET `path` (relative to the base URL) with the query parameters, as JSON.
    pub fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ApiError> {
        let url = format!("{}{}", self.base_url, path);
        let mut attempt = 0;
        loop {
            let mut req = self.agent.get(&url).set("Accept", "application/json");
            if let Some(t) = &self.token {
                req = req.set("Authorization", &format!("Bearer {t}"));
            }
            for (k, v) in query {
                req = req.query(k, v);
            }
            match req.call() {
                Ok(resp) => {
                    let body = resp
                        .into_string()
                        .map_err(|e| ApiError::Transport(e.to_string()))?;
                    return serde_json::from_str(&body)
                        .map_err(|e| ApiError::Decode(e.to_string()));
                }
                Err(ureq::Error::Status(status, resp)) => {
                    if (status == 429 || status == 503) && attempt < self.retries {
                        attempt += 1;
                        let wait = resp
                            .header("Retry-After")
                            .and_then(|v| v.trim().parse::<u64>().ok())
                            .map(Duration::from_secs)
                            .unwrap_or(Duration::from_secs(1 << attempt))
                            .min(self.max_wait);
                        std::thread::sleep(wait);
                        continue;
                    }
                    let body = resp.into_string().unwrap_or_default();
                    return Err(problem(status, &body, &url));
                }
                Err(ureq::Error::Transport(t)) => return Err(ApiError::Transport(t.to_string())),
            }
        }
    }

    /// One page of a list operation.
    pub fn page(&self, path: &str, query: &[(&str, String)]) -> Result<Page, ApiError> {
        let v = self.get(path, query)?;
        parse_page(v)
    }
}

/// The problem document of an error answer, or what is known without one.
pub fn problem(status: u16, body: &str, url: &str) -> ApiError {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|p| p.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("http_error")
        .to_string();
    let detail = parsed
        .as_ref()
        .and_then(|p| p.get("detail").or_else(|| p.get("title")))
        .and_then(Value::as_str)
        .unwrap_or("no problem document")
        .to_string();
    ApiError::Status {
        status,
        code,
        detail,
        url: url.to_string(),
    }
}

/// A `ContentPage` answer as a [`Page`].
pub fn parse_page(v: Value) -> Result<Page, ApiError> {
    let items = match v.get("items") {
        Some(Value::Array(a)) => a.clone(),
        _ => return Err(ApiError::Decode("a page without items".into())),
    };
    Ok(Page {
        items,
        total: v.get("total").and_then(Value::as_i64),
        next_cursor: v
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// Microseconds since 1970-01-01 UTC of an RFC 3339 time as the API writes it (`2022-10-19T02:14:25-07:00`).
pub fn parse_time_micros(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp_micros())
}

/// Percent-encodes a path segment (a remote id).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_page() {
        let v: Value = serde_json::from_str(
            r#"{"items":[{"id":1}],"total":5,"limit":1,"offset":0,"nextCursor":"ZXhwOjA=","links":{"self":"x","next":null,"prev":null}}"#,
        )
        .unwrap();
        let p = parse_page(v).unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.total, Some(5));
        assert_eq!(p.next_cursor.as_deref(), Some("ZXhwOjA="));
    }

    #[test]
    fn last_page_has_no_cursor() {
        let v: Value = serde_json::from_str(
            r#"{"items":[],"total":0,"limit":1,"offset":0,"nextCursor":null}"#,
        )
        .unwrap();
        assert_eq!(parse_page(v).unwrap().next_cursor, None);
    }

    #[test]
    fn reads_a_problem_document() {
        let e = problem(
            403,
            r#"{"type":"urn:exponential:problem:forbidden","title":"Forbidden","status":403,"detail":"signed-in only","code":"forbidden"}"#,
            "http://x/classes",
        );
        assert_eq!(
            e,
            ApiError::Status {
                status: 403,
                code: "forbidden".into(),
                detail: "signed-in only".into(),
                url: "http://x/classes".into()
            }
        );
    }

    #[test]
    fn parses_api_times() {
        assert_eq!(
            parse_time_micros("2022-10-19T02:14:25-07:00"),
            Some(1_666_170_865_000_000)
        );
        assert_eq!(parse_time_micros("not a time"), None);
    }

    #[test]
    fn encodes_segments() {
        assert_eq!(encode_segment("media-o-1178"), "media-o-1178");
        assert_eq!(encode_segment("a b/c"), "a%20b%2Fc");
    }
}
