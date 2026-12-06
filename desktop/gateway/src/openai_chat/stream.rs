use std::collections::BTreeMap;
use std::io::{self, Read};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{
    openai_to_anthropic, replay_as_sse_events, ReasoningSigner, MAX_REASONING_BYTES,
    MAX_TOOL_CALLS, MAX_TOOL_ID_BYTES,
};
use crate::codex_protocol::SseDecoder;

const MAX_CONTENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENTS: usize = 512 * 1024;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Preview {
    Text,
    Thinking,
}

#[derive(Default)]
struct ToolFragments {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

#[derive(Default)]
struct ChatStream {
    id: Option<String>,
    thinking: String,
    text: String,
    tools: BTreeMap<usize, ToolFragments>,
    finish_reason: Option<String>,
    usage: Option<Value>,
    preview: Option<Preview>,
    retained_bytes: usize,
}

#[derive(Debug)]
pub(crate) enum StreamError {
    Protocol,
    UpstreamRead,
    DownstreamWrite,
}

fn field<'a>(value: &'a Value, name: &str) -> Result<Option<&'a str>, StreamError> {
    match value.get(name) {
        Some(Value::String(text)) => Ok(Some(text)),
        Some(Value::Null) | None => Ok(None),
        _ => Err(StreamError::Protocol),
    }
}

fn set_once(slot: &mut Option<String>, value: Option<&str>) -> Result<(), StreamError> {
    if let Some(value) = value {
        if value.is_empty() || value.len() > MAX_TOOL_ID_BYTES {
            return Err(StreamError::Protocol);
        }
        match slot {
            Some(current) if current != value => return Err(StreamError::Protocol),
            Some(_) => {}
            None => *slot = Some(value.into()),
        }
    }
    Ok(())
}

fn append(
    dst: &mut String,
    text: &str,
    limit: usize,
    aggregate: &mut usize,
) -> Result<(), StreamError> {
    let new_total = aggregate.saturating_add(text.len());
    if dst.len().saturating_add(text.len()) > limit || new_total > MAX_CONTENT_BYTES {
        return Err(StreamError::Protocol);
    }
    *aggregate = new_total;
    dst.push_str(text);
    Ok(())
}

impl ChatStream {
    fn apply_chunk(
        &mut self,
        chunk: Value,
        model_id: &str,
        emit: &mut impl FnMut(&str, &Value) -> io::Result<()>,
    ) -> Result<bool, StreamError> {
        if chunk.as_str() == Some("[DONE]") {
            return Ok(true);
        }
        if chunk.get("error").is_some() {
            return Err(StreamError::Protocol);
        }
        set_once(&mut self.id, field(&chunk, "id")?)?;
        if let Some(usage) = chunk.get("usage").filter(|usage| !usage.is_null()) {
            self.usage = Some(usage.clone());
        }
        let choices = chunk["choices"].as_array().ok_or(StreamError::Protocol)?;
        if choices.is_empty() {
            return Ok(false);
        }
        if choices.len() != 1 || self.finish_reason.is_some() {
            return Err(StreamError::Protocol);
        }
        let choice = &choices[0];
        if choice
            .get("index")
            .is_some_and(|index| index.as_u64() != Some(0))
        {
            return Err(StreamError::Protocol);
        }
        let delta = &choice["delta"];
        if !delta.is_object()
            || field(delta, "role")?.is_some_and(|role| role != "assistant")
            || delta.get("refusal").is_some_and(|value| !value.is_null())
        {
            return Err(StreamError::Protocol);
        }
        let thinking = field(delta, "reasoning_content")?.unwrap_or("");
        let text = field(delta, "content")?.unwrap_or("");
        if !thinking.is_empty() && self.preview == Some(Preview::Text) {
            return Err(StreamError::Protocol);
        }
        append(
            &mut self.thinking,
            thinking,
            MAX_REASONING_BYTES,
            &mut self.retained_bytes,
        )?;
        append(
            &mut self.text,
            text,
            MAX_CONTENT_BYTES,
            &mut self.retained_bytes,
        )?;
        if let Some(calls) = delta.get("tool_calls").filter(|value| !value.is_null()) {
            for call in calls.as_array().ok_or(StreamError::Protocol)? {
                let index = call["index"].as_u64().ok_or(StreamError::Protocol)?;
                if index >= MAX_TOOL_CALLS as u64
                    || field(call, "type")?.is_some_and(|kind| kind != "function")
                {
                    return Err(StreamError::Protocol);
                }
                let fragments = self.tools.entry(index as usize).or_default();
                set_once(&mut fragments.id, field(call, "id")?)?;
                if let Some(function) = call.get("function") {
                    if !function.is_object() {
                        return Err(StreamError::Protocol);
                    }
                    set_once(&mut fragments.name, field(function, "name")?)?;
                    if let Some(arguments) = field(function, "arguments")? {
                        append(
                            &mut fragments.arguments,
                            arguments,
                            MAX_REASONING_BYTES,
                            &mut self.retained_bytes,
                        )?;
                    }
                }
            }
        }
        set_once(&mut self.finish_reason, field(choice, "finish_reason")?)?;

        // Buffer tool arguments and signatures until the complete response
        // passes the same validation used by non-streaming inference.
        if self.preview.is_none() && (!thinking.is_empty() || !text.is_empty()) {
            let id = self.id.as_deref().ok_or(StreamError::Protocol)?;
            super::validate_short_token(id, MAX_TOOL_ID_BYTES, "response id")
                .map_err(|_| StreamError::Protocol)?;
            let (preview, block) = if thinking.is_empty() {
                (Preview::Text, json!({"type":"text","text":""}))
            } else {
                (
                    Preview::Thinking,
                    json!({"type":"thinking","thinking":"","signature":""}),
                )
            };
            emit("message_start", &json!({"type":"message_start","message":{
                "id":id,"type":"message","role":"assistant","model":model_id,"content":[],
                "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":0,"output_tokens":0}
            }})).map_err(|_| StreamError::DownstreamWrite)?;
            emit(
                "content_block_start",
                &json!({
                    "type":"content_block_start","index":0,"content_block":block
                }),
            )
            .map_err(|_| StreamError::DownstreamWrite)?;
            self.preview = Some(preview);
        }
        let delta = match self.preview {
            Some(Preview::Thinking) if !thinking.is_empty() => {
                Some(json!({"type":"thinking_delta","thinking":thinking}))
            }
            Some(Preview::Text) if !text.is_empty() => {
                Some(json!({"type":"text_delta","text":text}))
            }
            _ => None,
        };
        if let Some(delta) = delta {
            emit(
                "content_block_delta",
                &json!({
                    "type":"content_block_delta","index":0,"delta":delta
                }),
            )
            .map_err(|_| StreamError::DownstreamWrite)?;
        }
        Ok(false)
    }

    fn complete(
        self,
        model_id: &str,
        target_model: &str,
        signer: &ReasoningSigner,
        emit: &mut impl FnMut(&str, &Value) -> io::Result<()>,
    ) -> Result<(), StreamError> {
        let mut calls = Vec::with_capacity(self.tools.len());
        for (index, fragments) in self.tools {
            if index != calls.len() {
                return Err(StreamError::Protocol);
            }
            calls.push(json!({
                "id":fragments.id,"type":"function",
                "function":{"name":fragments.name,"arguments":fragments.arguments}
            }));
        }
        let finish_reason = self.finish_reason.ok_or(StreamError::Protocol)?;
        let complete = json!({
            "id":self.id,"usage":self.usage,"choices":[{
                "finish_reason":finish_reason,"message":{
                    "role":"assistant","content":self.text,"reasoning_content":self.thinking,
                    "tool_calls":calls
                }
            }]
        });
        let response = openai_to_anthropic(&complete, model_id, target_model, signer)
            .map_err(|_| StreamError::Protocol)?;
        for (event, mut data) in replay_as_sse_events(&response) {
            if self.preview.is_some() {
                let first = data["index"].as_u64() == Some(0);
                if event == "message_start"
                    || (first && event == "content_block_start")
                    || (first
                        && event == "content_block_delta"
                        && data["delta"]["type"].as_str() != Some("signature_delta"))
                {
                    continue;
                }
                if event == "message_delta" {
                    data["usage"]["input_tokens"] = response["usage"]["input_tokens"].clone();
                }
            }
            emit(&event, &data).map_err(|_| StreamError::DownstreamWrite)?;
        }
        Ok(())
    }
}

pub(crate) fn forward(
    mut upstream: impl Read,
    model_id: &str,
    target_model: &str,
    signer: &ReasoningSigner,
    mut emit: impl FnMut(&str, &Value) -> io::Result<()>,
) -> Result<(), StreamError> {
    let mut decoder = SseDecoder::openai_chat();
    let mut state = ChatStream::default();
    let mut buffer = [0; 8192];
    let mut events = 0;
    let mut last_ping = Instant::now();
    loop {
        let count = upstream
            .read(&mut buffer)
            .map_err(|_| StreamError::UpstreamRead)?;
        if count == 0 {
            break;
        }
        let mut offset = 0;
        while offset < count {
            let (event, consumed) = decoder
                .feed_next(&buffer[offset..count])
                .map_err(|_| StreamError::Protocol)?;
            offset += consumed;
            if let Some(event) = event {
                events += 1;
                if events > MAX_EVENTS {
                    return Err(StreamError::Protocol);
                }
                if state.apply_chunk(event, model_id, &mut emit)? {
                    return state.complete(model_id, target_model, signer, &mut emit);
                }
            }
        }
        if last_ping.elapsed() >= HEARTBEAT_INTERVAL {
            emit("ping", &json!({"type":"ping"})).map_err(|_| StreamError::DownstreamWrite)?;
            last_ping = Instant::now();
        }
    }
    for event in decoder.finish().map_err(|_| StreamError::Protocol)? {
        events += 1;
        if events > MAX_EVENTS {
            return Err(StreamError::Protocol);
        }
        if state.apply_chunk(event, model_id, &mut emit)? {
            return state.complete(model_id, target_model, signer, &mut emit);
        }
    }
    Err(StreamError::Protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(parts: &[Value]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for part in parts {
            bytes.extend(format!("data: {part}\r\n\r\n").bytes());
        }
        bytes
    }

    #[test]
    fn text_preview_is_not_replayed_and_truncation_is_not_success() {
        let signer = ReasoningSigner::new("fixture-key", "fixture-route").unwrap();
        let chunks = [
            json!({"id":"chatcmpl_fixture","choices":[{"delta":{"content":"first "}}]}),
            json!({"id":"chatcmpl_fixture","choices":[{"delta":{"content":"second"},"finish_reason":"stop"}]}),
        ];
        for (count, done) in [(1, false), (2, false), (2, true)] {
            let mut raw = sse(&chunks[..count]);
            if done {
                raw.extend_from_slice(b"data: [DONE]\r\n\r\n");
            }
            let mut emitted = Vec::new();
            let result = forward(
                raw.as_slice(),
                "claude-opus-4-8",
                "fixture-model",
                &signer,
                |event, value| {
                    emitted.push((event.to_owned(), value.clone()));
                    Ok(())
                },
            );
            assert_eq!(result.is_ok(), done);
            let deltas: Vec<_> = emitted
                .iter()
                .filter_map(|(_, v)| v["delta"]["text"].as_str())
                .collect();
            assert_eq!(
                deltas,
                if count == 2 {
                    vec!["first ", "second"]
                } else {
                    vec!["first "]
                }
            );
            assert_eq!(emitted.iter().any(|(e, _)| e == "message_stop"), done);
        }
    }
}
