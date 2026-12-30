//! Local, persistent headless renderer. No files, sockets or project UI.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use pentimento_renderer::agent::{API_VERSION, Session};
    use std::io::{self, Write};

    let mut stdout = io::stdout().lock();
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => Session::default().serve(io::stdin().lock(), stdout),
        (Some(arg), None) if arg == "--version" => {
            writeln!(
                stdout,
                "pentimento-render-agent {} (API v{API_VERSION})",
                env!("CARGO_PKG_VERSION")
            )
        }
        (Some(arg), None) if arg == "--help" || arg == "-h" => {
            writeln!(
                stdout,
                "Send UTF-8 JSON lines on stdin. Start with {{\"version\":{API_VERSION},\"request_id\":\"1\",\"command\":{{\"op\":\"describe\"}}}}."
            )
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: pentimento-render-agent [--version | --help]",
        )),
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    eprintln!("The rendering agent requires native stdin and stdout");
}
