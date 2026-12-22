//! The AI assistant's conversation with Claude or OpenAI over their own HTTP
//! APIs, streamed. Each keeps its transcript in its own form, so what a
//! model returned goes back to it unchanged; the app runs the tools.

mod claude;
mod openai;
mod sse;

use std::fmt;
use std::io::BufReader;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    Claude,
    OpenAi,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::OpenAi];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude (Anthropic)",
            Provider::OpenAi => "OpenAI",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Provider::Claude => "claude-opus-5-5",
            Provider::OpenAi => "gpt-6-astra",
        }
    }

    /// WDS_AI_BASE_URL points both at a test server.
    fn base_url(self) -> String {
        std::env::var("WDS_AI_BASE_URL").unwrap_or_else(|_| {
            match self {
                Provider::Claude => "https://api.anthropic.com",
                Provider::OpenAi => "https://api.openai.com",
            }
            .to_owned()
        })
    }
}

/// A tool the model may call, its input described by a JSON schema.
#[derive(Clone, Debug)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// A call the model made; the input is an error when it was not JSON.
#[derive(Clone, Debug)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Result<Value, String>,
}

/// What streams in while the model answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Text(String),
    /// The model has begun a call of this tool.
    Calling(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    Done,
    Tools,
    /// Cut off at the output limit.
    Limit,
    Refused,
}

/// One answer: its text, the calls it made, and the items it goes back as.
#[derive(Clone, Debug)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
    pub stop: Stop,
    items: Vec<Value>,
}

#[derive(Debug)]
pub enum Error {
    Cancelled,
    Http {
        status: u16,
        message: String,
    },
    Network(String),
    /// The stream said something it should not have.
    Protocol(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Cancelled => write!(f, "Stopped."),
            Error::Http { status, message } => write!(f, "HTTP {status}: {message}"),
            Error::Network(message) | Error::Protocol(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// A request ready to send from another thread.
#[derive(Clone, Debug)]
pub struct Request {
    provider: Provider,
    url: String,
    headers: Vec<(&'static str, String)>,
    body: Value,
}

impl Request {
    pub fn body(&self) -> &Value {
        &self.body
    }
}

/// A conversation: what was said, in the provider's own form.
#[derive(Clone, Debug)]
pub struct Chat {
    provider: Provider,
    model: String,
    system: String,
    tools: Vec<Tool>,
    items: Vec<Value>,
    /// The transcript's length before the last question.
    asked_at: usize,
}

impl Chat {
    pub fn new(
        provider: Provider,
        model: impl Into<String>,
        system: impl Into<String>,
        tools: Vec<Tool>,
    ) -> Self {
        Self {
            provider,
            model: model.into(),
            system: system.into(),
            tools,
            items: Vec::new(),
            asked_at: 0,
        }
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn ask(&mut self, text: &str) {
        self.asked_at = self.items.len();
        self.items.push(match self.provider {
            Provider::Claude => claude::user(text),
            Provider::OpenAi => openai::user(text),
        });
    }

    /// The tools' results, by call id; an error result tells of a failure.
    pub fn answer(&mut self, results: &[(String, Result<String, String>)]) {
        match self.provider {
            Provider::Claude => self.items.push(claude::results(results)),
            Provider::OpenAi => self.items.extend(openai::results(results)),
        }
    }

    pub fn take(&mut self, reply: &Reply) {
        self.items.extend(reply.items.iter().cloned());
    }

    /// Back to before the last question, which got no usable answer.
    pub fn retract(&mut self) {
        self.items.truncate(self.asked_at);
    }

    pub fn request(&self, key: &str) -> Request {
        match self.provider {
            Provider::Claude => claude::request(self, key),
            Provider::OpenAi => openai::request(self, key),
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        // A stalled stream would never see Stop; the APIs ping well within this.
        .timeout_per_read(Some(Duration::from_secs(120)))
        .build()
        .into()
}

/// The message of an API's error body, else the body.
fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|json| Some(json.pointer("/error/message")?.as_str()?.to_owned()))
        .unwrap_or_else(|| body.chars().take(500).collect())
}

/// Sends `request`, streaming the answer to `on`; `cancel` stops it at the
/// next event.
pub fn send(
    request: &Request,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(Event),
) -> Result<Reply, Error> {
    let mut post = agent().post(&request.url);
    for (name, value) in &request.headers {
        post = post.header(*name, value);
    }
    let response = post
        .send_json(&request.body)
        .map_err(|err| Error::Network(err.to_string()))?;
    let status = response.status().as_u16();
    let mut body = response.into_body();
    if status != 200 {
        let text = body.read_to_string().unwrap_or_default();
        return Err(Error::Http {
            status,
            message: error_message(&text),
        });
    }
    let reader = BufReader::new(body.into_reader());
    match request.provider {
        Provider::Claude => claude::read(reader, cancel, on),
        Provider::OpenAi => openai::read(reader, cancel, on),
    }
}

/// The models `key` may use, for picking one.
pub fn models(provider: Provider, key: &str) -> Result<Vec<String>, Error> {
    let url = format!("{}/v1/models?limit=1000", provider.base_url());
    let mut get = agent().get(&url);
    for (name, value) in match provider {
        Provider::Claude => claude::headers(key, false),
        Provider::OpenAi => openai::headers(key),
    } {
        get = get.header(name, value);
    }
    let response = get.call().map_err(|err| Error::Network(err.to_string()))?;
    let status = response.status().as_u16();
    let text = response
        .into_body()
        .read_to_string()
        .map_err(|err| Error::Network(err.to_string()))?;
    if status != 200 {
        return Err(Error::Http {
            status,
            message: error_message(&text),
        });
    }
    let json: Value =
        serde_json::from_str(&text).map_err(|err| Error::Protocol(err.to_string()))?;
    let mut ids: Vec<String> = json["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["id"].as_str())
        .filter(|id| provider != Provider::OpenAi || openai::chats(id))
        .map(str::to_owned)
        .collect();
    if provider == Provider::OpenAi {
        ids.sort();
    }
    Ok(ids)
}
