use super::{Code, Failure, MAX_REQUEST_BYTES, Session};
use std::io::{self, BufRead, Read, Write};

impl Session {
    /// Serve serial JSON lines until EOF or a transport error. A malformed,
    /// non-UTF-8 or oversized frame fails only that request. Replies are
    /// flushed before reading another request, providing pipe backpressure.
    pub fn serve(&mut self, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            // Include space for a possible CRLF. Drain any tail directly
            // from the reader rather than retaining an over-limit request.
            let bytes = input
                .by_ref()
                .take((MAX_REQUEST_BYTES + 2) as u64)
                .read_until(b'\n', &mut buffer)?;
            if bytes == 0 {
                return Ok(());
            }
            if buffer.last() == Some(&b'\n') {
                buffer.pop();
                if buffer.last() == Some(&b'\r') {
                    buffer.pop();
                }
            } else if bytes > MAX_REQUEST_BYTES {
                input.skip_until(b'\n')?;
            }
            let reply = if buffer.len() > MAX_REQUEST_BYTES {
                Failure::limit().reply(None)
            } else if let Ok(line) = std::str::from_utf8(&buffer) {
                self.request_json(line)
            } else {
                Failure::new(Code::InvalidRequest, "Expected a UTF-8 request").reply(None)
            };
            output.write_all(reply.as_bytes())?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn frame_limits_drain_to_newline_and_recover_without_losing_the_next_request() {
        let ok = br#"{"version":1,"request_id":"ok","command":{"op":"clear"}}"#;
        let mut lines = ok.to_vec();
        lines.resize(MAX_REQUEST_BYTES, b' ');
        lines.extend_from_slice(b"\r\n");
        lines.extend(std::iter::repeat_n(b' ', MAX_REQUEST_BYTES + 2));
        lines.extend_from_slice(ok);
        lines.extend_from_slice(b"\n\xff\n");
        lines.extend_from_slice(ok); // EOF with no trailing LF
        let mut replies = Vec::new();
        Session::default()
            .serve(lines.as_slice(), &mut replies)
            .unwrap();
        let replies: Vec<Value> = serde_json::Deserializer::from_slice(&replies)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["loaded"], false);
        assert_eq!(replies[1]["error"]["code"], "limit_exceeded");
        assert_eq!(replies[2]["error"]["code"], "invalid_request");
        assert_eq!(replies[0], replies[3]);
    }
}
