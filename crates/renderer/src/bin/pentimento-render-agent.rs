//! Local, persistent headless renderer. Only the host can select an archive at startup.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use pentimento_renderer::agent::{API_VERSION, Session};
    use std::io::{self, Read, Write};

    let mut stdout = io::stdout().lock();
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => Session::default().serve(io::stdin().lock(), stdout),
        (Some(arg), Some(path)) if arg == "--lightmap" && args.next().is_none() => {
            let file = std::fs::File::open(path)?;
            const LIMIT: u64 = 1024 * 1024 * 1024;
            if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected a light map file up to 1 GiB",
                ));
            }
            let mut bytes = Vec::new();
            file.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Light map grew past the file limit",
                ));
            }
            let map = pentimento_renderer::FrameLightmap::from_archive(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            drop(bytes);
            Session::from_lightmap(map).serve(io::stdin().lock(), stdout)
        }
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
                "Use --lightmap FILE to resume an editable EXR. Send UTF-8 JSON lines on stdin. Start with {{\"version\":{API_VERSION},\"request_id\":\"1\",\"command\":{{\"op\":\"describe\"}}}}."
            )
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: pentimento-render-agent [--version | --help | --lightmap FILE]",
        )),
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    eprintln!("The rendering agent requires native stdin and stdout");
}
