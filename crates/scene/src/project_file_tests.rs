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
fn binary_metadata_can_exceed_the_standalone_text_budget() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("metadata.pentimento");
    let data = "a".repeat(MAX_TEXT_BYTES as usize + 1);
    encode(File::create(&path).unwrap(), 4, &data).unwrap();
    let loaded = decode::<String>(&mut open_regular(&path).unwrap()).unwrap();
    assert_eq!(loaded.as_ref().map(|p| &p.1), Some(&data));
}

#[test]
fn repeated_array_references_spend_the_available_memory_each_time() {
    let directory = OwnedDirectory::new();
    let mut reader = ArrayReader {
        file: File::create(directory.0.join("empty")).unwrap(),
        entries: vec![Entry {
            offset: HEADER_BYTES as u64,
            stored: 12,
            unpacked: 8,
            stride: 4,
            hash: [0; 32],
        }],
        budget: 15,
    };
    assert_eq!(reader.size(0).unwrap(), 8);
    assert!(reader.size(0).unwrap_err().contains("memory"));
    assert_eq!(reader.budget, 7);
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
    let mut overflow = good.clone();
    overflow[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
    refused(&overflow, "overflowing index size");
    let mut impossible = good.clone();
    impossible[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    refused(&impossible, "table longer than file");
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

#[test]
fn a_rewrite_with_the_same_length_and_timestamp_cannot_be_overwritten() {
    let directory = OwnedDirectory::new();
    let path = directory.0.join("outside.pentimento");
    std::fs::write(&path, b"first").unwrap();
    let mut old = open_regular(&path).unwrap();
    let expected = FileIdentity::of(&mut old).unwrap();
    let time = old.metadata().unwrap().modified().unwrap();
    drop(old);
    let result = replace(&path, Some(&expected), |mut temp| {
        temp.write_all(b"mine").unwrap();
        let mut changed = File::create(&path).unwrap();
        changed.write_all(b"other").unwrap();
        changed.set_modified(time).unwrap();
        Ok(temp)
    });
    assert!(result.unwrap_err().contains("outside this editor"));
    assert_eq!(std::fs::read(&path).unwrap(), b"other");
    assert_eq!(std::fs::read_dir(directory.0.as_path()).unwrap().count(), 2);
}

fn small_project(name: &str) -> Document {
    Document {
        name: name.into(),
        pixels: vec![[1., 0.25, 0.5, 1.]; 32],
        bytes: vec![1, 2, 3, 4],
        plane: None,
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_killed_writer_leaves_the_owned_project_and_retry_reclaims_only_its_partial_file() {
    const CHILD: &str = "PENTIMENTO_TEST_EXIT_IN_PROJECT_WRITE";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = PathBuf::from(path);
        let old = FileIdentity::of(&mut open_regular(&path).unwrap()).unwrap();
        struct ExitDuringMetadata;
        impl Serialize for ExitDuringMetadata {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                std::process::exit(86)
            }
        }
        let result = replace(&path, Some(&old), |file| {
            let image = small_project("not published");
            encode(file, 5, &(image, ExitDuringMetadata))
        });
        panic!("The writer failed before encoding its arrays: {result:?}");
    }
    let folder = OwnedDirectory::new();
    let path = folder.0.join("ébauche.pentimento");
    let neighbor = folder.0.join("unrelated.tmp");
    std::fs::write(&neighbor, b"keep this").unwrap();
    let original = small_project("first");
    let old = save(&path, &original, None);
    let before = std::fs::read(&path).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("a_killed_writer_leaves_the_owned_project")
        .env(CHILD, &path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(86));
    let partial = staging::path_for(&path);
    assert!(partial.metadata().unwrap().len() > HEADER_BYTES as u64);
    assert!(load(&partial).unwrap_err().contains("interrupted"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(load(&path).unwrap(), Some(original));
    let revised = small_project("second");
    save(&path, &revised, Some(&old));
    assert_eq!(load(&path).unwrap(), Some(revised));
    assert!(!partial.exists());
    assert_eq!(std::fs::read(neighbor).unwrap(), b"keep this");
}

#[test]
fn a_completed_or_unrelated_staging_file_is_preserved_for_inspection() {
    let folder = OwnedDirectory::new();
    let path = folder.0.join("destination.pentimento");
    let stage = staging::path_for(&path);
    let first = small_project("recover me");
    save(&path, &first, None);
    std::fs::rename(&path, &stage).unwrap();
    let refused = || replace(&path, None, |f| encode(f, 4, &small_project("new"))).unwrap_err();
    assert!(refused().contains("unpublished"));
    assert_eq!(load(&stage).unwrap(), Some(first));
    std::fs::write(&stage, b"another program").unwrap();
    assert!(refused().contains("unpublished"));
    assert_eq!(std::fs::read(stage).unwrap(), b"another program");
    assert!(!path.exists());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn replacing_the_stage_during_a_save_neither_publishes_nor_removes_the_new_file() {
    let folder = OwnedDirectory::new();
    let path = folder.0.join("painting.pentimento");
    let stage = staging::path_for(&path);
    let first = small_project("unchanged");
    let old = save(&path, &first, None);
    let result = replace(&path, Some(&old), |file| {
        let file = encode(file, 4, &small_project("unpublished"))?;
        std::fs::rename(&stage, folder.0.join("moved")).unwrap();
        std::fs::write(&stage, b"keep this file").unwrap();
        Ok(file)
    });
    assert!(result.unwrap_err().contains("temporary file changed"));
    assert_eq!(load(&path).unwrap(), Some(first));
    assert_eq!(std::fs::read(stage).unwrap(), b"keep this file");
}

#[test]
#[cfg(all(feature = "mesh_painting", feature = "atmosphere", target_os = "linux"))]
#[ignore = "measures memory and time of a 4096 by 4096 paint layer"]
fn benchmark_packed_plane() {
    use crate::project_cost::{forget_peak, memory};
    use painting::plane::Plane;
    type Paint = Plane<[f32; 4]>;
    fn measured<T>(step: &str, work: impl FnOnce() -> T) -> T {
        forget_peak();
        let before = memory()[0];
        let start = std::time::Instant::now();
        let result = work();
        let elapsed = start.elapsed().as_micros();
        let [after, peak] = memory();
        println!("{step} us={elapsed} start={before} finish={after} peak={peak}");
        result
    }
    let folder = OwnedDirectory::new();
    let path = folder.0.join("plane.pentimento");
    const SIZE: usize = 4096;
    let mut paint = Paint::even([0., 0., 0., 0.], SIZE * SIZE);
    if std::env::var_os("EVEN_ONLY").is_none() {
        for i in 0..SIZE {
            for k in 0..32 {
                paint[i * SIZE + (i + k) % SIZE] = [i as f32 / SIZE as f32, 0.5, -0., 1.];
            }
        }
        paint.pack();
        assert!(paint.rest());
    }
    assert!(!paint.is_open());
    let write = |plane: &Paint, expected: Option<&FileIdentity>| {
        replace(&path, expected, |file| encode(file, 4, plane)).unwrap()
    };
    let identity = measured("save", || write(&paint, None));
    assert!(!paint.is_open());
    let (_, restored) = measured("open", || {
        decode::<Paint>(&mut open_regular(&path).unwrap())
            .unwrap()
            .unwrap()
    });
    assert!(!restored.is_open());
    assert_eq!(paint.len(), restored.len());
    let again = measured("resave", || write(&restored, Some(&identity)));
    assert_eq!(identity, again);
    assert_eq!(paint, restored);
    println!(
        "container={} bytes packed={} bytes",
        identity.length,
        restored.held()
    );
}

#[test]
fn packed_and_open_paint_have_identical_project_bytes_and_editable_pixels() {
    use painting::plane::Plane;
    use std::io::Cursor;
    type Pixel = [f32; 4];
    type Paint = Plane<Pixel>;
    #[derive(Serialize, Deserialize)]
    struct Expanded(#[serde(with = "painting::pixel_codec")] Vec<Pixel>);
    let count = 2 * BLOCK_BYTES / size_of::<Pixel>() + 5;
    let values = (0..count)
        .map(|i| [i as f32, -0.0, f32::from_bits(0x7fc00000 | i as u32), 0.25])
        .collect::<Vec<_>>();
    let expanded = Expanded(values.clone());
    let mut plane = Paint::from(values.clone());
    for version in CONTAINER_VERSIONS {
        let file = encode(Cursor::new(Vec::new()), version, &expanded)
            .unwrap()
            .into_inner();
        let original = encode(Cursor::new(Vec::new()), version, &plane)
            .unwrap()
            .into_inner();
        assert_eq!(original, file);
        plane.pack();
        assert!(plane.rest());
        let packed = encode(Cursor::new(Vec::new()), version, &plane)
            .unwrap()
            .into_inner();
        assert_eq!(packed, file);
        assert!(!plane.is_open());
        let (_, legacy) = decode_stream::<Expanded>(Cursor::new(packed))
            .unwrap()
            .unwrap();
        let (_, mut current) = decode_stream::<Paint>(Cursor::new(file.clone()))
            .unwrap()
            .unwrap();
        assert!(!current.is_open());
        let bytes = |v: &[Pixel]| blake3::hash(bytemuck::cast_slice(v));
        assert_eq!(bytes(&legacy.0), bytes(&values));
        assert_eq!(current.peek(bytes), bytes(&values));
        assert!(!current.is_open());
        let old = current.clone();
        current[count - 1] = [0.25; 4];
        assert_eq!(current[count - 1], [0.25; 4]);
        assert_eq!(old.peek(bytes), bytes(&values));
        let mut damaged = file;
        damaged[HEADER_BYTES + 3 * 4 + 3] ^= 1;
        assert!(decode_stream::<Paint>(Cursor::new(damaged)).is_err());
    }
}

#[test]
fn resting_planes_charge_their_stored_blocks_and_leave_room_for_the_next_layer() {
    use painting::plane::Plane;
    use std::io::Cursor;
    let count = BLOCK_BYTES / 4 + 23;
    let value = Plane::even(-0.0f32, count);
    let bytes = encode(Cursor::new(Vec::new()), 5, &value)
        .unwrap()
        .into_inner();
    let offset = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
    let entry = Entry::from_bytes(bytes[offset..offset + ENTRY_BYTES].try_into().unwrap());
    let raw = entry.unpacked;
    let mut reader = ArrayReader {
        file: Cursor::new(bytes.clone()),
        entries: vec![entry],
        budget: raw + 4096,
    };
    for _ in 0..2 {
        assert!(reader.read_blocks(0, 4).unwrap().is_some());
        assert!(reader.budget >= raw);
    }
    assert!(reader.budget < raw + 4096);
    reader.budget = raw - 1;
    assert!(reader.read_blocks(0, 4).err().unwrap().contains("memory"));
    let (_, restored) = decode_stream::<Plane<f32>>(Cursor::new(bytes))
        .unwrap()
        .unwrap();
    assert_eq!(
        restored.known_even().map(f32::to_bits),
        Some((-0.0f32).to_bits())
    );
    assert_eq!(restored.held(), 4);
}

#[test]
fn small_memory_budgets_reduce_parallelism_without_changing_the_format() {
    assert!(batch_size(BLOCK_BYTES * 50, Some(1024)).is_err());
    assert_eq!(batch_size(BLOCK_BYTES * 50, Some(5 << 20)).unwrap(), 1);
    assert_eq!(
        batch_size(BLOCK_BYTES * 50, Some(12 << 20)).unwrap(),
        3.min(BATCH)
    );
}

#[test]
fn a_lock_that_is_about_to_be_given_up_is_waited_for() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lock");
    let held = File::create(&path).unwrap();
    held.lock().unwrap();
    let other = File::open(&path).unwrap();
    assert!(matches!(
        lock_soon(&other),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let waits = std::thread::spawn(move || lock_soon(&other).is_ok());
    std::thread::sleep(Duration::from_millis(20));
    held.unlock().unwrap();
    assert!(waits.join().unwrap());
}
