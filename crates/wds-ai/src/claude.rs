//! Claude's Messages API: content blocks rebuilt from the stream, thinking
//! blocks and all, to go back unchanged.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::{Call, Chat, Error, Event, Provider, Reply, Request, Stop, sse};

/// Models that take an effort and fall back on another when they decline.
fn current(model: &str) -> bool {
    [
        "claude-opus-5",
        "claude-fable-5",
        "claude-mythos-5",
        "claude-sonnet-5-5",
    ]
    .iter()
    .any(|prefix| model.starts_with(prefix))
}

pub fn headers(key: &str, fallbacks: bool) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("x-api-key", key.to_owned()),
        ("anthropic-version", "2023-06-01".to_owned()),
    ];
    if fallbacks {
        headers.push((
            "anthropic-beta",
            "server-side-fallback-2026-07-01".to_owned(),
        ));
    }
    headers
}

pub fn user(text: &str) -> Value {
    json!({"role": "user", "content": [{"type": "text", "text": text}]})
}

pub fn results(results: &[(String, Result<String, String>)]) -> Value {
    let blocks: Vec<Value> = results
        .iter()
        .map(|(id, result)| match result {
            Ok(text) => json!({"type": "tool_result", "tool_use_id": id, "content": text}),
            Err(text) => json!({
                "type": "tool_result", "tool_use_id": id, "content": text, "is_error": true
            }),
        })
        .collect();
    json!({"role": "user", "content": blocks})
}

pub fn request(chat: &Chat, key: &str) -> Request {
    let tools: Vec<Value> = chat
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": tool.schema,
                "eager_input_streaming": true,
            })
        })
        .collect();
    let fallbacks = current(&chat.model);
    let mut body = json!({
        "model": chat.model,
        "max_tokens": 64000,
        "stream": true,
        "system": [{"type": "text", "text": chat.system}],
        "tools": tools,
        "messages": chat.items,
        // Caches the tools, the system prompt and the talk so far.
        "cache_control": {"type": "ephemeral"},
    });
    if fallbacks {
        body["output_config"] = json!({"effort": "medium"});
        body["fallbacks"] = json!("default");
    }
    Request {
        provider: Provider::Claude,
        url: format!("{}/v1/messages", Provider::Claude.base_url()),
        headers: headers(key, fallbacks),
        body,
    }
}

/// Reads the streamed message; its blocks are the reply's one item.
pub fn read(
    reader: impl BufRead,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(Event),
) -> Result<Reply, Error> {
    let mut blocks: BTreeMap<u64, Value> = BTreeMap::new();
    let mut inputs: BTreeMap<u64, String> = BTreeMap::new();
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut stop = None;
    sse::read(reader, cancel, |_, data| {
        let event: Value =
            serde_json::from_str(data).map_err(|err| Error::Protocol(err.to_string()))?;
        let index = event["index"].as_u64().unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "content_block_start" => {
                let block = event["content_block"].clone();
                if block["type"] == "tool_use" {
                    on(Event::Calling(
                        block["name"].as_str().unwrap_or_default().to_owned(),
                    ));
                    inputs.insert(index, String::new());
                }
                blocks.insert(index, block);
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let Some(block) = blocks.get_mut(&index) else {
                    return Ok(true);
                };
                let mut append = |field: &str, more: &Value| {
                    let more = more.as_str().unwrap_or_default();
                    let was = block[field].as_str().unwrap_or_default();
                    block[field] = Value::String(format!("{was}{more}"));
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        append("text", &delta["text"]);
                        let more = delta["text"].as_str().unwrap_or_default();
                        text.push_str(more);
                        on(Event::Text(more.to_owned()));
                    }
                    "thinking_delta" => append("thinking", &delta["thinking"]),
                    "signature_delta" => block["signature"] = delta["signature"].clone(),
                    "input_json_delta" => {
                        if let Some(input) = inputs.get_mut(&index) {
                            input.push_str(delta["partial_json"].as_str().unwrap_or_default());
                        }
                    }
                    "citations_delta" => {
                        let citation = delta["citation"].clone();
                        match block["citations"].as_array_mut() {
                            Some(citations) => citations.push(citation),
                            None => block["citations"] = json!([citation]),
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let (Some(input), Some(block)) = (inputs.remove(&index), blocks.get_mut(&index))
                {
                    let parsed = match input.trim() {
                        "" => Ok(json!({})),
                        input => serde_json::from_str::<Value>(input)
                            .map_err(|err| format!("The input was not JSON: {err}")),
                    };
                    let parsed = parsed.and_then(|input| match input.is_object() {
                        true => Ok(input),
                        false => Err("The input was not an object.".to_owned()),
                    });
                    block["input"] = parsed.clone().unwrap_or_else(|_| json!({}));
                    calls.push(Call {
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        name: block["name"].as_str().unwrap_or_default().to_owned(),
                        input: parsed,
                    });
                }
            }
            "message_delta" => {
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    stop = Some(reason.to_owned());
                }
            }
            "message_stop" => return Ok(false),
            "error" => {
                let message = event["error"]["message"].as_str().unwrap_or(data);
                return Err(Error::Protocol(message.to_owned()));
            }
            _ => {}
        }
        Ok(true)
    })?;
    let stop = match stop.as_deref() {
        Some("tool_use") => Stop::Tools,
        Some("max_tokens") => Stop::Limit,
        Some("refusal") => Stop::Refused,
        Some(_) => Stop::Done,
        None => return Err(Error::Protocol("The answer broke off.".into())),
    };
    // A call cut off at the limit is not made.
    if stop == Stop::Limit {
        calls.clear();
        blocks.retain(|_, block| block["type"] != "tool_use");
    }
    let content: Vec<Value> = blocks.into_values().collect();
    let items = match stop {
        Stop::Refused => Vec::new(),
        _ if content.is_empty() => Vec::new(),
        _ => vec![json!({"role": "assistant", "content": content})],
    };
    Ok(Reply {
        text,
        calls,
        stop,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;

    const STREAM: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[]}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig=="}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Listing "}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"triggers."}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"list_objects","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"server\": \"VM"}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":" PostgreSQL\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}

event: message_stop
data: {"type":"message_stop"}

"#;

    #[test]
    fn a_streamed_message_comes_back_whole() {
        let mut events = Vec::new();
        let reply = read(STREAM.as_bytes(), &AtomicBool::new(false), &mut |event| {
            events.push(event)
        })
        .unwrap();
        assert_eq!(reply.text, "Listing triggers.");
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls.len(), 1);
        assert_eq!(
            reply.calls[0].input.as_ref().unwrap(),
            &json!({"server": "VM PostgreSQL"})
        );
        assert_eq!(events[0], Event::Text("Listing ".into()));
        assert_eq!(events[2], Event::Calling("list_objects".into()));
        let content = &reply.items[0]["content"];
        assert_eq!(content[0]["signature"], "sig==");
        assert_eq!(content[1]["text"], "Listing triggers.");
        assert_eq!(content[2]["input"]["server"], "VM PostgreSQL");
    }

    #[test]
    fn the_request_caches_and_falls_back() {
        let tool = Tool {
            name: "list_servers",
            description: "Lists the servers.",
            schema: json!({"type": "object", "properties": {}}),
        };
        let mut chat = Chat::new(Provider::Claude, "claude-opus-5-5", "You help.", vec![tool]);
        chat.ask("Hi");
        let request = chat.request("key");
        let body = request.body();
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        assert_eq!(body["tools"][0]["eager_input_streaming"], true);
        assert_eq!(body["messages"][0]["content"][0]["text"], "Hi");
        assert!(
            request
                .headers
                .contains(&("anthropic-beta", "server-side-fallback-2026-07-01".into()))
        );
        chat.answer(&[("toolu_1".into(), Err("Declined.".into()))]);
        let request = chat.request("key");
        assert_eq!(
            request.body()["messages"][1]["content"][0]["is_error"],
            true
        );
    }
}
