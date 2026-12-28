//! Decode SSE as bytes because WinHTTP can split a UTF-8 character or CRLF.
//! Some compatible servers ignore "stream", returning one JSON object instead.
use super::{FAILED, Result, Value};

const INTERRUPTED: &str = "连接提前结束，回答可能不完整，请手动重试";
const LIMIT: &str = "回答达到模型长度限制";
const FILTERED: &str = "服务未能提供完整回答";

#[derive(Default)]
pub(super) struct Answer {
    buf: Vec<u8>,
    data: Vec<u8>,
    plain: bool,
    started: bool,
    content: bool,
    done: bool,
}

impl Answer {
    pub(super) fn feed(&mut self, bytes: &[u8], emit: &mut impl FnMut(&str)) -> Result<bool> {
        self.buf.extend_from_slice(bytes);
        if !self.started {
            if self.buf.len() < 3 {
                return Ok(false);
            }
            if self.buf.starts_with(&[0xef, 0xbb, 0xbf]) {
                self.buf.drain(..3);
            }
            let Some(first) = self.buf.iter().find(|b| !b.is_ascii_whitespace()) else {
                self.buf.clear();
                return Ok(false);
            };
            self.plain = *first == b'{';
            self.started = true;
        }
        if self.plain {
            return Ok(false);
        }

        let mut offset = 0;
        while let Some(at) = self.buf[offset..].iter().position(|b| *b == b'\n') {
            let end = offset + at;
            let line = &self.buf[offset..end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                self.event(emit)?;
                if self.done {
                    break;
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            }
            offset = end + 1;
        }
        self.buf.drain(..offset);
        Ok(self.done)
    }

    fn event(&mut self, emit: &mut impl FnMut(&str)) -> Result<()> {
        let bytes = std::mem::take(&mut self.data);
        let frame = bytes.trim_ascii();
        if frame.is_empty() {
            return Ok(());
        }
        if frame == b"[DONE]" {
            self.done = true;
            return Ok(());
        }
        let value: Value = serde_json::from_slice(frame).map_err(|_| FAILED)?;
        let choices = value["choices"].as_array().ok_or(FAILED)?;
        let Some(first) = choices.first() else {
            return Ok(());
        };
        let message = if self.plain { "message" } else { "delta" };
        if let Some(text) = first[message]["content"]
            .as_str()
            .filter(|text| !text.is_empty())
        {
            self.content |= !text.trim().is_empty();
            emit(text);
        }
        match first["finish_reason"].as_str() {
            None | Some("") => (),
            Some("stop") => self.done = true,
            Some("length") => return Err(LIMIT),
            Some(_) => return Err(FILTERED),
        }
        Ok(())
    }

    pub(super) fn finish(mut self, emit: &mut impl FnMut(&str)) -> Result<()> {
        if self.plain {
            self.data = std::mem::take(&mut self.buf);
            self.event(emit)?;
        } else if !self.done {
            self.feed(b"\n\n", emit)?;
        }
        if !self.content {
            // An explicit [DONE] or finish_reason=stop means the model
            // terminated cleanly. It can still have produced no usable text.
            Err(if self.done {
                "模型未返回文字"
            } else {
                FAILED
            })
        } else if !self.plain && !self.done {
            Err(INTERRUPTED)
        } else {
            Ok(())
        }
    }
}
