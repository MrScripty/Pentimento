//! Reads a model file and the files it names, and nothing outside its folder.

use std::cell::Cell;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(super) struct Source {
    /// The model's folder, with all links followed.
    folder: PathBuf,
    /// Bytes that may still be read for the model: what is free in memory.
    budget: Cell<u64>,
}

impl Source {
    /// Open the model itself. The user chose it, so it may be anywhere.
    pub fn open(path: &Path) -> Result<(Self, Vec<u8>), String> {
        if !path.is_absolute() {
            return Err("Enter the full path of the model, starting with /.".into());
        }
        let missing = |_| format!("There is no file {}.", path.display());
        let folder = path.parent().unwrap_or(path);
        let source = Self {
            folder: folder.canonicalize().map_err(missing)?,
            budget: Cell::new(painting::memory::room().unwrap_or(1 << 36)),
        };
        let bytes = source.load(&path.canonicalize().map_err(missing)?)?;
        Ok((source, bytes))
    }

    /// Read a file that the model names.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.load(&self.locate(name)?)
    }

    /// Read an image that the model names. Programs often write the path of their own
    /// computer; the image may still lie beside the model.
    pub fn read_image(&self, name: &str) -> Result<Vec<u8>, String> {
        let name = name.replace('\\', "/");
        self.read(&name).or_else(|error| {
            let last = name.rsplit('/').next().unwrap_or_default();
            self.read(last).map_err(|_| error)
        })
    }

    fn locate(&self, name: &str) -> Result<PathBuf, String> {
        let outside = || format!("The model refers to {name:?}, which is outside its folder.");
        let relative = Path::new(name);
        let inside = |c| matches!(c, Component::Normal(_) | Component::CurDir);
        if name.is_empty() || name.contains(['\0', ':']) || !relative.components().all(inside) {
            return Err(outside());
        }
        let path = self
            .folder
            .join(relative)
            .canonicalize()
            .map_err(|_| format!("The model needs the file {name:?}, which is missing."))?;
        // A link inside the folder can still lead out of it.
        if path.starts_with(&self.folder) {
            Ok(path)
        } else {
            Err(outside())
        }
    }

    fn load(&self, path: &Path) -> Result<Vec<u8>, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let failed = |e: std::io::Error| format!("Cannot read {name}: {e}");
        // Opening a pipe would wait for its other end.
        if !path.metadata().map_err(failed)?.is_file() {
            return Err(format!("{name} is not a file."));
        }
        let file = File::open(path).map_err(failed)?;
        let length = file.metadata().map_err(failed)?.len();
        if length > self.budget.get() {
            let shortage = painting::memory::Shortage {
                needed: length,
                free: self.budget.get(),
            };
            return Err(format!(
                "The model's files are too large for now. {shortage}"
            ));
        }
        let mut bytes = Vec::with_capacity(length as usize);
        // A file that grows meanwhile is cut off and then found damaged.
        file.take(length).read_to_end(&mut bytes).map_err(failed)?;
        self.budget.set(self.budget.get() - bytes.len() as u64);
        Ok(bytes)
    }
}

/// Undo the `%20` notation of web addresses.
pub(super) fn decode_uri(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = uri.get(at + 1..at + 3);
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) if bytes[at] == b'%' => {
                decoded.push(byte);
                at += 3;
            }
            _ => {
                decoded.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The contents of a `data:` address, if it is one.
pub(super) fn embedded(uri: &str) -> Option<Result<Vec<u8>, String>> {
    let (head, data) = uri.strip_prefix("data:")?.split_once(',')?;
    if !head.ends_with(";base64") {
        return Some(Ok(decode_uri(data).into_bytes()));
    }
    Some(decode_base64(data.as_bytes()).ok_or("The model's embedded data is damaged.".into()))
}

fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0);
    let end = text.iter().rposition(|c| *c != b'=').map_or(0, |i| i + 1);
    for c in &text[..end] {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Folder;
    use super::*;

    #[test]
    fn a_model_reaches_only_its_own_folder() {
        let folder = Folder::new();
        std::fs::create_dir(folder.0.join("model")).unwrap();
        std::fs::write(folder.0.join("secret"), "x").unwrap();
        std::fs::write(folder.0.join("model/a b.png"), "image").unwrap();
        std::fs::write(folder.0.join("model/m.obj"), "obj").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder.0.join("secret"), folder.0.join("model/link")).unwrap();
        let (source, bytes) = Source::open(&folder.0.join("model/m.obj")).unwrap();
        assert_eq!(bytes, b"obj");
        assert_eq!(source.read(&decode_uri("./a%20b.png")).unwrap(), b"image");
        let absolute = folder.0.join("secret");
        for outside in [
            "../secret",
            "sub/../../secret",
            absolute.to_str().unwrap(),
            "file:///etc/passwd",
            "https://example.org/a.png",
            "",
            "link",
        ] {
            let error = source.read(outside).unwrap_err();
            assert!(error.contains("outside its folder"), "{outside}: {error}");
        }
        assert!(source.read("none.png").unwrap_err().contains("missing"));
        assert!(source.read(".").unwrap_err().contains("not a file"));
        let elsewhere = r"C:\Users\someone\a b.png";
        assert_eq!(source.read_image(elsewhere).unwrap(), b"image");
        assert!(Source::open(Path::new("model/m.obj")).is_err());
    }

    #[test]
    fn embedded_data_is_decoded_or_refused() {
        let decoded = |uri| embedded(uri).unwrap();
        assert_eq!(decoded("data:;base64,UGVudGk=").unwrap(), b"Penti");
        assert_eq!(decoded("data:text/plain,a%20b").unwrap(), b"a b");
        assert!(decoded("data:;base64,UG*u").is_err());
        assert!(embedded("model.bin").is_none());
    }
}
