//! Runs the shared vectors of `testdata/vectors/` against the private codec and line splitter.

use serde_json::Value;

use crate::framing::{LineSplitter, Overflow};
use crate::protocol::{DEFAULT_MAX_FRAME_BYTES, decode_frame, encode_value, read_message};

fn vectors(name: &str) -> Value {
    let path = format!(
        "{}/../../testdata/vectors/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn base64(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0_u32, 0);
    for character in text.bytes().take_while(|&byte| byte != b'=') {
        let value = match character {
            b'A'..=b'Z' => character - b'A',
            b'a'..=b'z' => character - b'a' + 26,
            b'0'..=b'9' => character - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("not base64: {text}"),
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    bytes
}

#[test]
fn decode() {
    for case in vectors("protocol.json")["decode"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let line = match case["line"].as_str() {
            Some(line) => line.as_bytes().to_vec(),
            None => base64(case["lineBase64"].as_str().unwrap()),
        };
        match case.get("error") {
            Some(error) => assert_eq!(
                decode_frame(&line).map_err(|failure| failure.code()),
                Err(error.as_str().unwrap()),
                "{name}"
            ),
            None => assert_eq!(
                decode_frame(&line),
                read_message(case["message"].clone()),
                "{name}"
            ),
        }
    }
}

#[test]
fn encode() {
    for case in vectors("protocol.json")["encode"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let encoded = encode_value(case["message"].clone(), DEFAULT_MAX_FRAME_BYTES);
        match case.get("error") {
            Some(error) => assert_eq!(
                encoded.map_err(|failure| failure.code()),
                Err(error.as_str().unwrap()),
                "{name}"
            ),
            None => assert_eq!(
                decode_frame(&encoded.unwrap()),
                read_message(case["message"].clone()),
                "{name}"
            ),
        }
    }
}

#[test]
fn framing() {
    for case in vectors("framing.json").as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let max = usize::try_from(case["maxFrameBytes"].as_u64().unwrap()).unwrap();
        let mut splitter = LineSplitter::new(max, Overflow::Fail);
        let mut frames = Vec::new();
        let mut failure = None;
        'chunks: for chunk in case["chunksBase64"].as_array().unwrap() {
            let bytes = base64(chunk.as_str().unwrap());
            let mut rest = bytes.as_slice();
            loop {
                match splitter.next_line(&mut rest) {
                    Ok(Some(line)) => frames.push(String::from_utf8(line).unwrap()),
                    Ok(None) => break,
                    Err(error) => {
                        failure = Some(error.code());
                        break 'chunks;
                    }
                }
            }
        }
        let expected: Vec<&str> = case["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame.as_str().unwrap())
            .collect();
        assert_eq!(frames, expected, "{name}");
        assert_eq!(failure, case["error"].as_str(), "{name}");
    }
}
