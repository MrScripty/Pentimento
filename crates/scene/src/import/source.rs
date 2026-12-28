//! Reads a model file and the files it names, and nothing outside its folder.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::{fs::File, io::Read};

enum Files {
    #[cfg(not(target_arch = "wasm32"))]
    Directory(PathBuf),
    Selected(HashMap<PathBuf, Vec<u8>>),
}

/// Optional images can be absent or unreadable. Running out of room for an
/// image is different. Even a parser that tolerates missing images must
/// leave the document untouched in that case.
pub(super) struct Source {
    files: Files,
    budget: Cell<u64>,
    exhaustion: RefCell<Option<String>>,
}

fn relative(name: &str) -> Result<&Path, String> {
    let relative = Path::new(name);
    let inside = |c| matches!(c, Component::Normal(_) | Component::CurDir);
    if name.is_empty() || name.contains(['\0', ':']) || !relative.components().all(inside) {
        Err(format!(
            "The model refers to {name:?}, which is outside its folder."
        ))
    } else {
        Ok(relative)
    }
}

impl Source {
    fn new(files: Files) -> Self {
        Self {
            files,
            budget: Cell::new(painting::memory::room().unwrap_or(u64::MAX)),
            exhaustion: RefCell::default(),
        }
    }

    /// A virtual directory is entirely independent of the local filesystem.
    pub fn selected(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<Self, String> {
        let mut contents = HashMap::new();
        for (name, bytes) in files {
            let path = name.replace('\\', "/");
            let path = relative(&path)?;
            let key = path.strip_prefix(".").unwrap_or(path);
            if key.file_name().is_none() || contents.insert(key.to_owned(), bytes).is_some() {
                return Err(format!("Choose one companion file for {name:?}."));
            }
        }
        Ok(Self::new(Files::Selected(contents)))
    }

    /// Open the model itself. The user chose it, so it may be anywhere.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(path: &Path) -> Result<(Self, Vec<u8>), String> {
        if !path.is_absolute() {
            return Err("Enter the full path to the model.".into());
        }
        let missing = |_| format!("There is no file {}.", path.display());
        let folder = path.parent().unwrap_or(path);
        let source = Self::new(Files::Directory(folder.canonicalize().map_err(missing)?));
        let bytes = source.load(&path.canonicalize().map_err(missing)?)?;
        Ok((source, bytes))
    }

    pub fn check_space(&self) -> Result<(), String> {
        match self.exhaustion.borrow().as_ref() {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    fn allocate(&self, length: u64) -> Result<Vec<u8>, String> {
        let free = self.budget.get();
        let mut bytes = Vec::new();
        if length > free
            || usize::try_from(length)
                .ok()
                .is_none_or(|n| bytes.try_reserve_exact(n).is_err())
        {
            let shortage = painting::memory::Shortage {
                needed: length,
                free,
            };
            let error = format!("Cannot allocate {length} bytes for the model's files. {shortage}");
            *self.exhaustion.borrow_mut() = Some(error.clone());
            return Err(error);
        }
        self.budget.set(free - length);
        Ok(bytes)
    }

    /// Read a file that the model names.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let path = relative(name)?;
        let missing = || format!("The model needs the file {name:?}, which is missing.");
        match &self.files {
            Files::Selected(files) => {
                // File pickers return base names even for dependencies in a
                // subfolder. Prefer exact relative paths supplied by Rust hosts.
                let data = files
                    .get(path.strip_prefix(".").unwrap_or(path))
                    .or_else(|| files.get(Path::new(path.file_name()?)))
                    .ok_or_else(missing)?;
                let mut bytes = self.allocate(data.len() as u64)?;
                bytes.extend_from_slice(data);
                Ok(bytes)
            }
            #[cfg(not(target_arch = "wasm32"))]
            Files::Directory(folder) => {
                let target = folder.join(path).canonicalize().map_err(|_| missing())?;
                if !target.starts_with(folder) {
                    return Err(format!(
                        "The model refers to {name:?}, which is outside its folder."
                    ));
                }
                self.load(&target)
            }
        }
    }

    /// Read an image that the model names. Programs often write the path of their own
    /// computer. The image may still lie beside the model.
    pub fn read_image(&self, name: &str) -> Result<Vec<u8>, String> {
        let name = name.replace('\\', "/");
        self.read(&name).or_else(|error| {
            let last = name.rsplit('/').next().unwrap_or_default();
            if last == name || self.exhaustion.borrow().is_some() {
                return Err(error);
            }
            self.read(last).map_err(|_| error)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load(&self, path: &Path) -> Result<Vec<u8>, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let failed = |e: std::io::Error| format!("Cannot read {name}: {e}");
        // Opening a pipe would wait for its other end.
        if !path.metadata().map_err(failed)?.is_file() {
            return Err(format!("{name} is not a file."));
        }
        let mut file = File::open(path).map_err(failed)?;
        let length = file.metadata().map_err(failed)?.len();
        let mut bytes = self.allocate(length)?;
        bytes.resize(length as usize, 0);
        file.read_exact(&mut bytes).map_err(failed)?;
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
    fn selected_files_are_unambiguous_and_prefer_exact_paths() {
        let source = Source::selected([
            ("./textures/tile.png".into(), vec![1]),
            ("tile.png".into(), vec![2]),
        ])
        .unwrap();
        assert_eq!(source.read("textures/tile.png").unwrap(), [1]);
        assert_eq!(source.read_image(r".\textures\tile.png").unwrap(), [1]);
        assert_eq!(source.read_image("elsewhere/tile.png").unwrap(), [2]);
        assert!(source.read("../tile.png").is_err());
        assert!(source.read("Cargo.toml").is_err());
        assert!(Source::selected([("a".into(), vec![]), ("./a".into(), vec![])]).is_err());
        for name in [
            "",
            "..",
            "../tile.png",
            "/tile.png",
            r"assets\..\secret",
            "C:/tile.png",
        ] {
            assert!(Source::selected([(name.into(), vec![])]).is_err(), "{name}");
        }
    }

    #[test]
    fn an_optional_image_cannot_hide_resource_exhaustion() {
        let source = Source::selected([
            ("textures/tile.png".into(), vec![1, 2]),
            ("tile.png".into(), vec![3]),
        ])
        .unwrap();
        source.budget.set(1);
        assert!(source.read_image("missing.png").is_err());
        assert_eq!(source.check_space(), Ok(()));
        let error = source.read_image("textures/tile.png").unwrap_err();
        assert!(error.contains("allocate 2 bytes"), "{error}");
        assert_eq!(source.check_space(), Err(error));
    }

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
            #[cfg(unix)]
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
