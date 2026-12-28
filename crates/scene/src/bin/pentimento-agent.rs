//! One local agent session per process. The default transport has one reply per
//! line. With --stream, clients can cancel work after a progress event.
use pentimento_scene::agent::{API_VERSION, Cancellation, SchemaKind, Session};
use serde::Serialize;
use std::io::{self, BufRead, Write};
use std::sync::mpsc;

fn send(output: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    writeln!(output)?;
    output.flush()
}

enum Input {
    Request(String),
    Cancel(String),
}

fn classify(line: String) -> Input {
    if let Ok(Cancellation {
        version: API_VERSION,
        cancel,
    }) = serde_json::from_str(&line)
    {
        return Input::Cancel(cancel);
    }
    Input::Request(line)
}

fn stream(session: &mut Session, output: &mut impl Write) -> io::Result<()> {
    // The reader has no access to the document or stdout. Backpressure keeps a
    // pipe full of requests from consuming memory while a long render runs.
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::Builder::new()
        .name("agent-input".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                if tx.send(line.map(classify)).is_err() {
                    break;
                }
            }
        })?;
    let mut pending = None;
    while let Some(input) = pending.take().or_else(|| rx.recv().ok()) {
        let Input::Request(line) = input? else {
            // A cancellation racing an already published result is harmless.
            continue;
        };
        let mut error = None;
        let response = session.request_json_with_progress(&line, |event| {
            if let Err(e) = send(output, &event) {
                error = Some(e);
                return false;
            }
            // Never consume a cancellation meant for a subsequent request.
            while pending.is_none() {
                match rx.try_recv() {
                    Ok(Ok(Input::Cancel(id))) if id == event.request_id => return false,
                    Ok(Ok(Input::Cancel(_))) => continue,
                    Ok(next) => pending = Some(next),
                    Err(_) => break,
                }
            }
            true
        });
        if let Some(e) = error {
            return Err(e);
        }
        send(output, &response)?;
    }
    reader
        .join()
        .map_err(|_| io::Error::other("Input reader failed"))
}

const USAGE: &str = "Usage: pentimento-agent [--stream | --schema [request|response|progress|cancellation] | --version]";

fn main() -> io::Result<()> {
    let mut output = io::stdout().lock();
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(flag), None) if flag == "--stream" => {
            return stream(&mut Session::default(), &mut output);
        }
        (Some(flag), None) if flag == "--version" || flag == "-V" => {
            return writeln!(
                output,
                "pentimento-agent {} (API v{API_VERSION})",
                env!("CARGO_PKG_VERSION")
            );
        }
        (Some(flag), None) if flag == "--help" || flag == "-h" => {
            return writeln!(
                output,
                "{USAGE}\nSend API v{API_VERSION} JSON lines on stdin. Start with {{\"version\":{API_VERSION},\"request_id\":\"1\",\"command\":{{\"op\":\"describe\"}}}}."
            );
        }
        (Some(flag), subject) if flag == "--schema" && args.next().is_none() => {
            let subject = match subject {
                None => SchemaKind::Request,
                Some(name) => serde_json::from_value(serde_json::Value::String(
                    name.to_string_lossy().into_owned(),
                ))
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, USAGE))?,
            };
            return send(&mut output, &subject.document());
        }
        (None, None) => {}
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
    let mut session = Session::default();
    for line in io::stdin().lock().lines() {
        send(&mut output, &session.request_json(&line?))?;
    }
    Ok(())
}
