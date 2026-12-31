//! Codec for protocol version 1. The rules are in `SPEC.md` in the repository root.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::error::RemoteError;

pub(crate) const DEFAULT_MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

const MAX_PAYLOAD_DEPTH: usize = 64;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameError {
    FrameTooLarge,
    InvalidUtf8,
    InvalidJson,
    InvalidMessage,
    UnsupportedVersion,
    UnknownType,
    Encode,
}

impl FrameError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::FrameTooLarge => "frame_too_large",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::InvalidJson => "invalid_json",
            Self::InvalidMessage => "invalid_message",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnknownType => "unknown_type",
            Self::Encode => "encode_error",
        }
    }
}

/// A validated frame with its known fields only.
#[derive(Debug, PartialEq)]
// The host rejects requests and ignores `helper`, so only the tests read some fields.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Message {
    Ready {
        python: String,
        helper: String,
    },
    Request {
        id: String,
        method: String,
        params: Option<Value>,
    },
    Response {
        id: String,
        outcome: Result<Value, RemoteError>,
    },
    Fatal {
        error: RemoteError,
    },
}

/// Decodes one line, without its line ending.
pub(crate) fn decode_frame(line: &[u8]) -> Result<Message, FrameError> {
    let text = std::str::from_utf8(line).map_err(|_| FrameError::InvalidUtf8)?;
    // `serde_json` rejects a byte order mark, `NaN`, numbers out of range, lone surrogates and
    // more than 127 nested arrays and objects. Its message can quote the frame, so it is dropped.
    let value = serde_json::from_str(text).map_err(|_| FrameError::InvalidJson)?;
    read_message(value)
}

pub(crate) fn read_message(value: Value) -> Result<Message, FrameError> {
    let Value::Object(mut fields) = value else {
        return Err(FrameError::InvalidMessage);
    };
    let version = fields.get("v").ok_or(FrameError::InvalidMessage)?;
    if version.as_f64() != Some(1.0) {
        return Err(FrameError::UnsupportedVersion);
    }
    let kind = take_string(&mut fields, "type")?;
    match kind.as_str() {
        "ready" => Ok(Message::Ready {
            python: take_string(&mut fields, "python")?,
            helper: take_string(&mut fields, "helper")?,
        }),
        "request" => {
            let id = take_id(&mut fields)?;
            let method = take_string(&mut fields, "method")?;
            if !is_method(&method) {
                return Err(FrameError::InvalidMessage);
            }
            Ok(Message::Request {
                id,
                method,
                params: fields.remove("params"),
            })
        }
        "response" => {
            let id = take_id(&mut fields)?;
            let outcome = match (fields.remove("result"), fields.remove("error")) {
                (Some(result), None) => Ok(result),
                (None, Some(error)) => Err(read_error(error)?),
                _ => return Err(FrameError::InvalidMessage),
            };
            Ok(Message::Response { id, outcome })
        }
        "fatal" => {
            let error = fields.remove("error").ok_or(FrameError::InvalidMessage)?;
            Ok(Message::Fatal {
                error: read_error(error)?,
            })
        }
        _ => Err(FrameError::UnknownType),
    }
}

fn take_string(fields: &mut Map<String, Value>, name: &str) -> Result<String, FrameError> {
    match fields.remove(name) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(FrameError::InvalidMessage),
    }
}

/// An id has 1 to 128 code points.
fn take_id(fields: &mut Map<String, Value>) -> Result<String, FrameError> {
    let id = take_string(fields, "id")?;
    if id.is_empty() || id.chars().nth(128).is_some() {
        return Err(FrameError::InvalidMessage);
    }
    Ok(id)
}

fn read_error(value: Value) -> Result<RemoteError, FrameError> {
    let Value::Object(mut fields) = value else {
        return Err(FrameError::InvalidMessage);
    };
    let code = take_string(&mut fields, "code")?;
    let message = take_string(&mut fields, "message")?;
    if !is_error_code(&code) {
        return Err(FrameError::InvalidMessage);
    }
    Ok(RemoteError {
        code,
        message,
        data: fields.remove("data"),
    })
}

/// `^[A-Za-z_][A-Za-z0-9_.-]{0,127}$`
fn is_method(method: &str) -> bool {
    method.len() <= 128
        && method.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && method
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// `^[a-z][a-z0-9_]{0,63}$`
fn is_error_code(code: &str) -> bool {
    code.len() <= 64
        && code.starts_with(|first: char| first.is_ascii_lowercase())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Serializes a payload and applies the protocol's limits to the JSON that would be sent.
///
/// `serde_json` writes a non-finite float as `null`.
pub(crate) fn encode_payload<T: Serialize + ?Sized>(payload: &T) -> Result<Vec<u8>, FrameError> {
    let json = serde_json::to_vec(payload).map_err(|_| FrameError::Encode)?;
    check_payload(&json)?;
    Ok(json)
}

/// Rejects more than 64 nested arrays and objects, integer literals that JavaScript cannot read
/// exactly, and line breaks, which only pre-serialized JSON can contain.
fn check_payload(json: &[u8]) -> Result<(), FrameError> {
    let mut depth = 0_usize;
    let mut index = 0;
    while let Some(&byte) = json.get(index) {
        match byte {
            b'"' => {
                index += 1;
                while let Some(&inner) = json.get(index) {
                    match inner {
                        b'"' => break,
                        b'\\' => index += 2,
                        _ => index += 1,
                    }
                }
            }
            b'[' | b'{' => {
                depth += 1;
                if depth > MAX_PAYLOAD_DEPTH {
                    return Err(FrameError::Encode);
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            b'\n' => return Err(FrameError::Encode),
            b'-' | b'0'..=b'9' => {
                let rest = json.get(index..).unwrap_or_default();
                let length = rest
                    .iter()
                    .position(|byte| {
                        !matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
                    })
                    .unwrap_or(rest.len());
                check_number(rest.get(..length).unwrap_or_default())?;
                index += length;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    Ok(())
}

fn check_number(number: &[u8]) -> Result<(), FrameError> {
    if number.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
        return Ok(());
    }
    std::str::from_utf8(number)
        .ok()
        .and_then(|text| text.parse::<i64>().ok())
        .filter(|integer| integer.unsigned_abs() <= MAX_SAFE_INTEGER)
        .map(|_| ())
        .ok_or(FrameError::Encode)
}

/// Encodes a request as one line, without the LF. `params` comes from [`encode_payload`].
pub(crate) fn encode_request(
    id: &str,
    method: &str,
    params: Option<&[u8]>,
    max_frame_bytes: usize,
) -> Result<Vec<u8>, FrameError> {
    if !is_method(method) {
        return Err(FrameError::InvalidMessage);
    }
    let head = format!(
        r#"{{"v":1,"type":"request","id":{},"method":{}}}"#,
        Value::from(id),
        Value::from(method)
    );
    let mut frame = head.into_bytes();
    if let Some(params) = params {
        append_field(&mut frame, "params", params);
    }
    limit(frame, max_frame_bytes)
}

/// Adds a member to the encoded object `frame`.
fn append_field(frame: &mut Vec<u8>, name: &str, json: &[u8]) {
    frame.pop();
    frame.extend_from_slice(format!(r#","{name}":"#).as_bytes());
    frame.extend_from_slice(json);
    frame.push(b'}');
}

fn limit(frame: Vec<u8>, max_frame_bytes: usize) -> Result<Vec<u8>, FrameError> {
    if frame.len() > max_frame_bytes {
        return Err(FrameError::FrameTooLarge);
    }
    Ok(frame)
}

/// Encodes any message given as a JSON value. The host only sends requests, so this serves the
/// shared vectors.
#[cfg(test)]
pub(crate) fn encode_value(value: Value, max_frame_bytes: usize) -> Result<Vec<u8>, FrameError> {
    use serde_json::json;

    fn error_object(error: &RemoteError) -> Result<Vec<u8>, FrameError> {
        let mut object = json!({ "code": error.code, "message": error.message })
            .to_string()
            .into_bytes();
        if let Some(data) = &error.data {
            append_field(&mut object, "data", &encode_payload(data)?);
        }
        Ok(object)
    }

    let frame = match read_message(value)? {
        Message::Ready { python, helper } => {
            json!({ "v": 1, "type": "ready", "python": python, "helper": helper })
                .to_string()
                .into_bytes()
        }
        Message::Request { id, method, params } => {
            let params = params.as_ref().map(encode_payload).transpose()?;
            return encode_request(&id, &method, params.as_deref(), max_frame_bytes);
        }
        Message::Response { id, outcome } => {
            let mut frame = json!({ "v": 1, "type": "response", "id": id })
                .to_string()
                .into_bytes();
            match outcome {
                Ok(result) => append_field(&mut frame, "result", &encode_payload(&result)?),
                Err(error) => append_field(&mut frame, "error", &error_object(&error)?),
            }
            frame
        }
        Message::Fatal { error } => {
            let mut frame = json!({ "v": 1, "type": "fatal" }).to_string().into_bytes();
            append_field(&mut frame, "error", &error_object(&error)?);
            frame
        }
    };
    limit(frame, max_frame_bytes)
}
