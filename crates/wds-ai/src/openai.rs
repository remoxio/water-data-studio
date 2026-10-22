//! OpenAI's Responses API, kept stateless: the output items, reasoning and
//! all, go back as the next request's input.

use std::io::BufRead;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::{Call, Chat, Error, Event, Provider, Reply, Request, Stop, sse};

/// Models that reason, and take a reasoning effort.
fn reasons(model: &str) -> bool {
    ["gpt-5", "gpt-6", "o1", "o3", "o4"]
        .iter()
        .any(|prefix| model.starts_with(prefix))
}

/// A model to talk with, not one for images, sound or embeddings.
pub fn chats(id: &str) -> bool {
    const OTHER: &[&str] = &[
        "image",
        "audio",
        "realtime",
        "transcribe",
        "tts",
        "embedding",
        "moderation",
        "search",
        "live",
        "whisper",
        "dall-e",
        "codex",
    ];
    (id.starts_with("gpt-") || reasons(id)) && !OTHER.iter().any(|other| id.contains(other))
}

pub fn headers(key: &str) -> Vec<(&'static str, String)> {
    vec![("authorization", format!("Bearer {key}"))]
}

pub fn user(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

pub fn results(results: &[(String, Result<String, String>)]) -> Vec<Value> {
    results
        .iter()
        .map(|(id, result)| {
            let output = match result {
                Ok(text) => text.clone(),
                Err(text) => format!("Error: {text}"),
            };
            json!({"type": "function_call_output", "call_id": id, "output": output})
        })
        .collect()
}

pub fn request(chat: &Chat, key: &str) -> Request {
    let tools: Vec<Value> = chat
        .tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.schema,
                "strict": false,
            })
        })
        .collect();
    let mut body = json!({
        "model": chat.model,
        "instructions": chat.system,
        "input": chat.items,
        "tools": tools,
        "stream": true,
        "store": false,
    });
    if reasons(&chat.model) {
        body["reasoning"] = json!({"effort": "medium"});
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    Request {
        provider: Provider::OpenAi,
        url: format!("{}/v1/responses", Provider::OpenAi.base_url()),
        headers: headers(key),
        body,
    }
}

pub fn read(
    reader: impl BufRead,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(Event),
) -> Result<Reply, Error> {
    let mut items = Vec::new();
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut stop = None;
    sse::read(reader, cancel, |_, data| {
        let event: Value =
            serde_json::from_str(data).map_err(|err| Error::Protocol(err.to_string()))?;
        match event["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" | "response.refusal.delta" => {
                let more = event["delta"].as_str().unwrap_or_default();
                text.push_str(more);
                on(Event::Text(more.to_owned()));
            }
            "response.output_item.added" if event["item"]["type"] == "function_call" => {
                let name = event["item"]["name"].as_str().unwrap_or_default();
                on(Event::Calling(name.to_owned()));
            }
            "response.output_item.done" => {
                let item = event["item"].clone();
                if item["type"] == "function_call" {
                    let arguments = item["arguments"].as_str().unwrap_or_default();
                    let input = match arguments.trim() {
                        "" => Ok(json!({})),
                        arguments => serde_json::from_str::<Value>(arguments)
                            .map_err(|err| format!("The input was not JSON: {err}")),
                    };
                    calls.push(Call {
                        id: item["call_id"].as_str().unwrap_or_default().to_owned(),
                        name: item["name"].as_str().unwrap_or_default().to_owned(),
                        input,
                    });
                }
                items.push(item);
            }
            "response.completed" => {
                stop = Some(Stop::Done);
                return Ok(false);
            }
            "response.incomplete" => {
                stop = Some(Stop::Limit);
                return Ok(false);
            }
            "response.failed" => {
                let message = event["response"]["error"]["message"].as_str();
                return Err(Error::Protocol(
                    message.unwrap_or("The answer failed.").to_owned(),
                ));
            }
            "error" => {
                let message = event["message"].as_str().unwrap_or(data);
                return Err(Error::Protocol(message.to_owned()));
            }
            _ => {}
        }
        Ok(true)
    })?;
    let stop = match stop {
        None => return Err(Error::Protocol("The answer broke off.".into())),
        Some(Stop::Limit) => {
            calls.clear();
            items.retain(|item| item["type"] != "function_call");
            Stop::Limit
        }
        Some(_) if !calls.is_empty() => Stop::Tools,
        Some(stop) => stop,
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

    const STREAM: &str = r#"event: response.created
data: {"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"id":"rs_1","type":"reasoning","summary":[],"encrypted_content":"enc=="}}

event: response.output_text.delta
data: {"type":"response.output_text.delta","output_index":1,"delta":"Saving "}

event: response.output_text.delta
data: {"type":"response.output_text.delta","output_index":1,"delta":"the file."}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":1,"item":{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"Saving the file."}]}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":2,"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"save_file","arguments":""}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","output_index":2,"delta":"{\"path\":"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":2,"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"save_file","arguments":"{\"path\":\"~/t.sql\"}"}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","status":"completed"}}

"#;

    #[test]
    fn output_items_go_back_as_they_came() {
        let mut events = Vec::new();
        let reply = read(STREAM.as_bytes(), &AtomicBool::new(false), &mut |event| {
            events.push(event)
        })
        .unwrap();
        assert_eq!(reply.text, "Saving the file.");
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls[0].id, "call_1");
        assert_eq!(reply.calls[0].input.as_ref().unwrap()["path"], "~/t.sql");
        assert_eq!(events.last(), Some(&Event::Calling("save_file".into())));
        assert_eq!(reply.items.len(), 3);
        assert_eq!(reply.items[0]["encrypted_content"], "enc==");
    }

    #[test]
    fn the_request_is_stateless() {
        let tool = Tool {
            name: "save_file",
            description: "Saves a file.",
            schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        };
        let mut chat = Chat::new(Provider::OpenAi, "gpt-6-astra", "You help.", vec![tool]);
        chat.ask("Save it");
        chat.answer(&[("call_1".into(), Ok("Saved.".into()))]);
        let body = chat.request("key").body().clone();
        assert_eq!(body["store"], false);
        assert_eq!(body["instructions"], "You help.");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["input"][1]["type"], "function_call_output");
        assert_eq!(body["reasoning"]["effort"], "medium");
    }

    #[test]
    fn only_models_to_talk_with_are_offered() {
        assert!(chats("gpt-6-astra"));
        assert!(chats("o3"));
        assert!(!chats("gpt-image-2"));
        assert!(!chats("gpt-realtime-2.1"));
        assert!(!chats("text-embedding-3-large"));
    }
}
