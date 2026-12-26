use super::*;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct OwnedDirectory(PathBuf);

impl OwnedDirectory {
    fn new() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "pentimento-container-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for OwnedDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Document {
    name: String,
    #[serde(with = "painting::pixel_codec")]
    pixels: Vec<[f32; 4]>,
    #[serde(with = "painting::pixel_codec")]
    bytes: Vec<u8>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    plane: Option<Vec<f32>>,
}

fn document() -> Document {
    // More than one batch of blocks, noise that does not compress, and less than
    // one element per block.
    let mut state = 1u32;
    let mut noise = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state
    };
    Document {
        name: "container".into(),
        pixels: (0..5_000_000)
            .map(|i| [i as f32, 0.5, (i / 1000) as f32, 1.0])
            .collect(),
        bytes: (0..3_000_001).map(|_| (noise() >> 24) as u8).collect(),
        plane: Some(Vec::new()),
    }
}

fn save(path: &Path, document: &Document, expected: Option<&FileIdentity>) -> FileIdentity {
    replace(path, expected, |file| encode(file, 5, document)).unwrap()
}

fn load(path: &Path) -> Result<Option<Document>, String> {
    let read = decode(&mut open_regular(path).unwrap())?;
    Ok(read.map(|(_, document)| document))
}

#[test]
fn a_container_restores_its_document_and_is_replaced_only_by_its_owner() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("a.pentimento");
    let mut written = document();
    let first = save(&path, &written, None);
    assert_eq!(load(&path).unwrap().as_ref(), Some(&written));
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size < 20_000_000, "{size}");

    written.name = "second".into();
    let second = save(&path, &written, Some(&first));
    assert_ne!(first, second);
    assert_eq!(load(&path).unwrap().unwrap().name, "second");
    // A stale owner, or a new file in place of an existing one.
    for expected in [Some(&first), None] {
        let result = replace(&path, expected, |file| encode(file, 5, &written));
        assert!(result.unwrap_err().contains("outside this editor"));
    }
    // A change while the new file is being written.
    let result = replace(&path, Some(&second), |file| {
        std::fs::write(&path, "external").unwrap();
        encode(file, 5, &written)
    });
    assert!(result.unwrap_err().contains("outside this editor"));
    assert_eq!(std::fs::read(&path).unwrap(), b"external");
    let files = std::fs::read_dir(&directory.0).unwrap();
    assert_eq!(files.count(), 2, "the file and its lock");
}

#[test]
fn a_container_of_a_later_version_is_refused_before_anything_is_read_from_it() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("later.pentimento");
    let written = document();
    for version in CONTAINER_VERSIONS {
        std::fs::remove_file(&path).ok();
        replace(&path, None, |file| encode(file, version, &written)).unwrap();
        assert_eq!(load(&path).unwrap().as_ref(), Some(&written));
    }
    std::fs::remove_file(&path).unwrap();
    replace(&path, None, |file| encode(file, 6, &written)).unwrap();
    let refusal = "Unsupported Pentimento project version 6 (supported: 1,2,3,4,5)";
    assert_eq!(load(&path).unwrap_err(), refusal);
}

#[test]
fn text_files_are_not_containers() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("text.json");
    for text in [
        "",
        "{}",
        "{\"format\":\"pentimento-project\",\"version\":3}",
    ] {
        std::fs::write(&path, text).unwrap();
        assert_eq!(load(&path), Ok(None));
    }
}

#[test]
fn damaged_containers_are_refused() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("good.pentimento");
    let mut small = document();
    small.pixels.truncate(100_000);
    small.bytes.truncate(2000);
    save(&path, &small, None);
    let good = std::fs::read(&path).unwrap();
    assert!(load(&path).unwrap().is_some());
    let refused = |bytes: &[u8], what: &str| {
        std::fs::write(&path, bytes).unwrap();
        let result = std::panic::catch_unwind(|| load(&path));
        assert!(result.expect(what).is_err(), "{what}");
    };
    for length in [8, 50, HEADER_BYTES, 1000, good.len() - 1] {
        refused(&good[..length], &format!("cut to {length}"));
    }
    let longer = [&good[..], b"x"].concat();
    refused(&longer, "longer");
    // One flipped bit anywhere, including the header, every array and the index.
    let step = good.len() / 97;
    for at in (8..HEADER_BYTES).chain((HEADER_BYTES..good.len()).step_by(step)) {
        let mut bytes = good.clone();
        bytes[at] ^= 0x10;
        refused(&bytes, &format!("changed at {at}"));
    }

    // Consistent hashes do not make impossible sizes acceptable.
    let index = u64::from_le_bytes(good[16..24].try_into().unwrap()) as usize;
    let forge = |entry: usize, field: usize, value: u64| {
        let mut bytes = good.clone();
        let at = index + entry * ENTRY_BYTES + field;
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        let hash = blake3::hash(&bytes[index..]);
        bytes[40..HEADER_BYTES].copy_from_slice(hash.as_bytes());
        bytes
    };
    for (field, value, what) in [
        (0, u64::MAX, "offset"),
        (0, 0, "offset in the header"),
        (8, u64::MAX, "stored size"),
        (8, 3, "stored size below the block lengths"),
        (16, u64::MAX, "size"),
        (16, (1 << 46) - 16, "size far beyond the data"),
        (16, 1_600_016, "one more element"),
        (24, 0, "stride 0"),
        (24, 7, "stride"),
    ] {
        refused(&forge(0, field, value), what);
    }
}
