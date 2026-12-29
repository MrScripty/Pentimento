//! Native shell and file-manager entry points. The editor owns project loading.

use crate::config::CompositeMode;
use std::ffi::OsString;
use std::path::PathBuf;

pub const HELP: &str = "Usage: pentimento [--open] [PROJECT.pentimento]

Open one editable project, or launch the editor with a new scene.
Use pentimento-agent for the headless JSON interface.

  -h, --help       Print this help
  -V, --version    Print the installed version";

#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    Help,
    Version,
    Editor(Option<PathBuf>),
}

impl Startup {
    pub fn parse(
        args: impl IntoIterator<Item = OsString>,
        mode: CompositeMode,
    ) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut project = None;
        while let Some(arg) = args.next() {
            let path = match arg.to_str() {
                Some("-h" | "--help") => return Ok(Self::Help),
                Some("-V" | "--version") => return Ok(Self::Version),
                Some("--open" | "--") => args.next().ok_or("Supply a project path.")?,
                // CEF reads Chromium switches directly from the process command line.
                Some(option) if option.starts_with("--") && mode == CompositeMode::Cef => continue,
                Some(option) if option.starts_with('-') => {
                    return Err(format!("Unknown option {option}"));
                }
                _ => arg,
            };
            if path.is_empty() || project.is_some() {
                return Err("Open one project at a time.".into());
            }
            let path = std::path::absolute(path)
                .map_err(|e| format!("Cannot resolve project path. {e}"))?;
            project = Some(path);
        }
        Ok(Self::Editor(project))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_native_hosts_resolve_one_project_before_creating_the_window() {
        let filename = "Artwork with spaces/Ébauche.pentimento";
        let expected = Startup::Editor(Some(std::path::absolute(filename).unwrap()));
        for mode in [
            CompositeMode::Egui,
            CompositeMode::Dioxus,
            CompositeMode::Cef,
        ] {
            assert_eq!(Startup::parse([filename.into()], mode).unwrap(), expected);
            assert_eq!(
                Startup::parse(["--open".into(), filename.into()], mode).unwrap(),
                expected
            );
            assert!(Startup::parse(["--open".into()], mode).is_err());
            assert!(Startup::parse([filename.into(), filename.into()], mode).is_err());
            assert_eq!(Startup::parse([], mode).unwrap(), Startup::Editor(None));
        }
        let launch = Startup::parse(
            ["--disable-gpu".into(), filename.into()],
            CompositeMode::Cef,
        );
        assert_eq!(launch.unwrap(), expected);
    }
}
