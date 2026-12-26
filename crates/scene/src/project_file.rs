//! Project files on disk: the binary container and safe replacement.
//!
//! A container is a header, the arrays of the document one after the other, a table
//! describing them, and the document as JSON, where `{"blob": n}` stands for array
//! `n`. All numbers are little-endian. Arrays are cut into blocks that are
//! compressed on their own, so writing and reading use all processors.
//! `docs/project-format-v4.md` describes every field, and `docs/project-format-v5.md` what
//! a file may leave out.

use painting::pixel_codec::{BlobReader, BlobWriter, with_blob_reader, with_blob_writer};
use rayon::prelude::*;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::SystemTime;

/// Neither text nor any other project file starts like this, and a transfer that
/// converts line ends damages it.
const MAGIC: [u8; 8] = *b"\x89PNTM\r\n\x1a";
/// Versions of documents that containers hold. An editor reads the number before
/// anything else, so an older one refuses what it would show wrongly.
pub(crate) const CONTAINER_VERSIONS: std::ops::RangeInclusive<u32> = 4..=5;
const HEADER_BYTES: usize = 72;
const ENTRY_BYTES: usize = 64;
const BLOCK_BYTES: usize = 1 << 20;
/// Set in a block's length if the block is stored as it is.
const PLAIN: u32 = 1 << 31;
/// Blocks worked on together, which bounds the memory for packed data.
const BATCH: usize = 64;

/// Largest JSON part, and largest file without a container.
pub(crate) const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;
/// Most arrays of a document. A large sculpted object has some for each of its chunks.
const MAX_BLOBS: u32 = 1 << 22;

pub(crate) fn unsupported_version(version: u32) -> String {
    format!("Unsupported Pentimento project version {version} (supported: 1,2,3,4,5)")
}

/// Contents of a file as last read or written by this editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    length: u64,
    hash: blake3::Hash,
}

impl FileIdentity {
    /// Identity of an open file, read from its start.
    pub fn of(file: &mut File) -> std::io::Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0; 16 << 20];
        let mut length = 0;
        loop {
            let mut filled = 0;
            while filled < buffer.len() {
                match file.read(&mut buffer[filled..])? {
                    0 => break,
                    count => filled += count,
                }
            }
            hasher.update_rayon(&buffer[..filled]);
            length += filled as u64;
            if filled < buffer.len() {
                let hash = hasher.finalize();
                return Ok(Self { length, hash });
            }
        }
    }
}

/// Open an existing project file, refusing links and special files.
pub(crate) fn open_regular(path: &Path) -> Result<File, String> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|e| format!("Cannot inspect project file: {e}"))?;
    if !metadata.is_file() {
        return Err("Project path is not a regular file".into());
    }
    let file = File::open(path).map_err(|e| format!("Cannot open project: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Project path is not a regular file".into());
    }
    Ok(file)
}

#[cfg(not(target_arch = "wasm32"))]
fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    let packed = zstd::bulk::compress(bytes, 1).ok()?;
    (packed.len() < bytes.len()).then_some(packed)
}

#[cfg(not(target_arch = "wasm32"))]
fn decompress(packed: &[u8], bytes: &mut [u8]) -> bool {
    zstd::bulk::decompress_to_buffer(packed, bytes).is_ok_and(|size| size == bytes.len())
}

#[cfg(target_arch = "wasm32")]
fn compress(_: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(target_arch = "wasm32")]
fn decompress(_: &[u8], _: &mut [u8]) -> bool {
    false
}

/// Order bytes by their place within an element. Neighboring floats share their
/// high bytes, so this is what makes them compress.
fn shuffle(bytes: &[u8], stride: usize) -> Vec<u8> {
    let count = bytes.len() / stride;
    let mut shuffled = vec![0; bytes.len()];
    for (lane, output) in shuffled.chunks_exact_mut(count.max(1)).enumerate() {
        for (value, element) in output.iter_mut().zip(bytes.chunks_exact(stride)) {
            *value = element[lane];
        }
    }
    shuffled
}

fn unshuffle(shuffled: &[u8], bytes: &mut [u8], stride: usize) {
    let count = bytes.len() / stride;
    for (lane, input) in shuffled.chunks_exact(count.max(1)).enumerate() {
        for (value, element) in input.iter().zip(bytes.chunks_exact_mut(stride)) {
            element[lane] = *value;
        }
    }
}

/// Bytes per block for elements of `stride` bytes.
fn block_size(stride: usize) -> usize {
    (BLOCK_BYTES / stride).max(1) * stride
}

/// Place and size of one array in the file.
#[derive(Clone, Copy)]
struct Entry {
    offset: u64,
    stored: u64,
    unpacked: u64,
    stride: u32,
    hash: [u8; 32],
}

impl Entry {
    fn to_bytes(self) -> [u8; ENTRY_BYTES] {
        let mut bytes = [0; ENTRY_BYTES];
        bytes[..8].copy_from_slice(&self.offset.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.stored.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.unpacked.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.stride.to_le_bytes());
        bytes[32..].copy_from_slice(&self.hash);
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let long = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        Self {
            offset: long(0),
            stored: long(8),
            unpacked: long(16),
            stride: u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            hash: bytes[32..64].try_into().unwrap(),
        }
    }

    fn block_count(&self) -> u64 {
        self.unpacked
            .div_ceil(block_size(self.stride as usize) as u64)
    }
}

struct ArrayWriter {
    file: File,
    position: u64,
    entries: Vec<Entry>,
}

impl ArrayWriter {
    fn put(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.position += bytes.len() as u64;
        self.file
            .write_all(bytes)
            .map_err(|e| format!("Project write failed: {e}"))
    }
}

impl BlobWriter for ArrayWriter {
    fn write(&mut self, bytes: &[u8], stride: usize) -> Result<u32, String> {
        let number = self.entries.len() as u32;
        if number >= MAX_BLOBS {
            return Err("Too many arrays in the project".into());
        }
        let mut entry = Entry {
            offset: self.position,
            stored: 0,
            unpacked: bytes.len() as u64,
            stride: stride as u32,
            hash: [0; 32],
        };
        // The block lengths come first and are filled in at the end.
        let mut lengths = vec![0u32; entry.block_count() as usize];
        self.put(bytemuck::cast_slice(&lengths))?;
        let mut hasher = blake3::Hasher::new();
        let size = block_size(stride);
        for (group, lengths) in bytes.chunks(size * BATCH).zip(lengths.chunks_mut(BATCH)) {
            let packed: Vec<_> = group
                .par_chunks(size)
                .map(|block| compress(&shuffle(block, stride)))
                .collect();
            for ((block, packed), length) in group.chunks(size).zip(&packed).zip(lengths) {
                let (data, flag) = match packed {
                    Some(packed) => (&packed[..], 0),
                    None => (block, PLAIN),
                };
                *length = data.len() as u32 | flag;
                hasher.update_rayon(data);
                self.put(data)?;
            }
        }
        hasher.update_rayon(bytemuck::cast_slice(&lengths));
        entry.hash = hasher.finalize().into();
        entry.stored = self.position - entry.offset;
        let failed = |e| format!("Project write failed: {e}");
        self.file
            .seek(SeekFrom::Start(entry.offset))
            .map_err(failed)?;
        self.file
            .write_all(bytemuck::cast_slice(&lengths))
            .map_err(failed)?;
        self.file
            .seek(SeekFrom::Start(self.position))
            .map_err(failed)?;
        self.entries.push(entry);
        Ok(number)
    }
}

struct JsonLimit(Vec<u8>);

impl Write for JsonLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if (self.0.len() + bytes.len()) as u64 > MAX_TEXT_BYTES {
            return Err(std::io::Error::other(
                "the project has too many small parts",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Write a document of the given version into an empty file.
pub(crate) fn encode(file: File, version: u32, document: &impl Serialize) -> Result<File, String> {
    let mut writer = ArrayWriter {
        file,
        position: 0,
        entries: Vec::new(),
    };
    writer.put(&[0; HEADER_BYTES])?;
    let mut json = JsonLimit(Vec::new());
    let (result, mut writer) =
        with_blob_writer(writer, || serde_json::to_writer(&mut json, document));
    result.map_err(|e| format!("Cannot write project: {e}"))?;
    let index_offset = writer.position;
    let mut index = Vec::with_capacity(writer.entries.len() * ENTRY_BYTES + json.0.len());
    for entry in &writer.entries {
        index.extend(entry.to_bytes());
    }
    index.extend(&json.0);
    writer.put(&index)?;
    let mut header = Vec::with_capacity(HEADER_BYTES);
    header.extend(MAGIC);
    header.extend(version.to_le_bytes());
    header.extend((writer.entries.len() as u32).to_le_bytes());
    header.extend(index_offset.to_le_bytes());
    header.extend((json.0.len() as u64).to_le_bytes());
    header.extend(writer.position.to_le_bytes());
    header.extend(blake3::hash(&index).as_bytes());
    let mut file = writer.file;
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&header))
        .map_err(|e| format!("Project write failed: {e}"))?;
    Ok(file)
}

struct ArrayReader {
    file: File,
    entries: Vec<Entry>,
    /// Bytes that may still be unpacked, which is what the memory has free. An array can
    /// be referred to repeatedly.
    budget: u64,
}

pub(crate) const DAMAGED: &str = "Project file is damaged";

impl BlobReader for ArrayReader {
    fn size(&mut self, blob: u32) -> Result<usize, String> {
        let entry = self.entries.get(blob as usize).ok_or(DAMAGED)?;
        // Told by the reader of the file and by the system, so that a small file which
        // claims to hold a lot is refused before memory is taken for it.
        self.budget = self.budget.checked_sub(entry.unpacked).ok_or_else(|| {
            let (needed, free) = (entry.unpacked, self.budget);
            let shortage = painting::memory::Shortage { needed, free };
            format!("The project is too large to open now. {shortage}")
        })?;
        usize::try_from(entry.unpacked).map_err(|_| "Project is too large to open".into())
    }

    fn read(&mut self, blob: u32, bytes: &mut [u8]) -> Result<(), String> {
        let entry = self.entries[blob as usize];
        let stride = entry.stride as usize;
        let failed = |e| format!("Project read failed: {e}");
        self.file
            .seek(SeekFrom::Start(entry.offset))
            .map_err(failed)?;
        let mut lengths = vec![0u32; entry.block_count() as usize];
        self.file
            .read_exact(bytemuck::cast_slice_mut(&mut lengths))
            .map_err(failed)?;
        let mut rest = entry.stored - lengths.len() as u64 * 4;
        let mut hasher = blake3::Hasher::new();
        let size = block_size(stride);
        let mut packed = Vec::new();
        for (group, lengths) in bytes.chunks_mut(size * BATCH).zip(lengths.chunks(BATCH)) {
            let total = lengths.iter().map(|l| u64::from(l & !PLAIN)).sum::<u64>();
            rest = rest.checked_sub(total).ok_or(DAMAGED)?;
            packed.resize(total as usize, 0);
            self.file.read_exact(&mut packed).map_err(failed)?;
            hasher.update_rayon(&packed);
            let mut packed = &packed[..];
            let mut blocks = Vec::with_capacity(lengths.len());
            for (block, &length) in group.chunks_mut(size).zip(lengths) {
                let (data, after) = packed.split_at((length & !PLAIN) as usize);
                packed = after;
                blocks.push((block, data, length & PLAIN != 0));
            }
            let intact = blocks.into_par_iter().all(|(block, data, plain)| {
                if plain {
                    if data.len() == block.len() {
                        block.copy_from_slice(data);
                    }
                    return data.len() == block.len();
                }
                let mut shuffled = vec![0; block.len()];
                let complete = decompress(data, &mut shuffled);
                unshuffle(&shuffled, block, stride);
                complete
            });
            if !intact {
                return Err(DAMAGED.into());
            }
        }
        hasher.update_rayon(bytemuck::cast_slice(&lengths));
        if rest != 0 || *hasher.finalize().as_bytes() != entry.hash {
            return Err(DAMAGED.into());
        }
        Ok(())
    }
}

/// Read the version and the document of a container, or `None` if the file is none.
pub(crate) fn decode<T: DeserializeOwned>(file: &mut File) -> Result<Option<(u32, T)>, String> {
    let failed = |e| format!("Project read failed: {e}");
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    let mut start = Vec::new();
    file.take(HEADER_BYTES as u64)
        .read_to_end(&mut start)
        .map_err(failed)?;
    if !start.starts_with(&MAGIC) {
        return Ok(None);
    }
    let Ok(header) = <[u8; HEADER_BYTES]>::try_from(start) else {
        return Err(DAMAGED.into());
    };
    let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let long = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    if !CONTAINER_VERSIONS.contains(&word(8)) {
        return Err(unsupported_version(word(8)));
    }
    let (count, offset, json, length) = (word(12), long(16), long(24), long(32));
    let table = u64::from(count) * ENTRY_BYTES as u64;
    let actual = file.metadata().map_err(failed)?.len();
    if count > MAX_BLOBS
        || json > MAX_TEXT_BYTES
        || length != actual
        || offset < HEADER_BYTES as u64
        || offset.checked_add(table + json) != Some(length)
    {
        return Err(DAMAGED.into());
    }
    let mut index = vec![0; (table + json) as usize];
    file.seek(SeekFrom::Start(offset)).map_err(failed)?;
    file.read_exact(&mut index).map_err(failed)?;
    if blake3::hash(&index).as_bytes() != &header[40..] {
        return Err(DAMAGED.into());
    }
    let (table, json) = index.split_at(table as usize);
    let entries: Vec<_> = table
        .as_chunks::<ENTRY_BYTES>()
        .0
        .iter()
        .map(|entry| Entry::from_bytes(entry))
        .collect();
    for entry in &entries {
        let stride = entry.stride as u64;
        if stride == 0
            || stride > BLOCK_BYTES as u64
            || entry.unpacked % stride != 0
            || entry.offset < HEADER_BYTES as u64
            || entry
                .offset
                .checked_add(entry.stored)
                .is_none_or(|end| end > offset)
            || entry.stored < entry.block_count() * 4
        {
            return Err(DAMAGED.into());
        }
    }
    let reader = ArrayReader {
        file: file.try_clone().map_err(failed)?,
        entries,
        budget: painting::memory::room().unwrap_or(u64::MAX),
    };
    with_blob_reader(reader, || serde_json::from_slice(json))
        .map(|document| Some((word(8), document)))
        .map_err(|e| format!("Invalid project schema: {e}"))
}

/// Replace `path`, or create it if `expected` is `None`, with what `write` puts into
/// a new file. The old file stays untouched unless everything succeeds.
pub(crate) fn replace(
    path: &Path,
    expected: Option<&FileIdentity>,
    write: impl FnOnce(File) -> Result<File, String>,
) -> Result<FileIdentity, String> {
    if !path.is_absolute()
        || path
            .extension()
            .is_none_or(|e| e != "json" && e != "pentimento")
    {
        return Err("Use an absolute local path ending in .pentimento or .json.".into());
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Project save refuses symbolic-link destinations".into());
    }
    let parent = path.parent().ok_or("Missing project directory")?;
    let name = path
        .file_name()
        .ok_or("Missing project filename")?
        .to_string_lossy();
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(format!(".{name}.lock")))
        .map_err(|e| format!("Cannot lock project save: {e}"))?;
    lock.try_lock()
        .map_err(|e| format!("Project is being saved elsewhere: {e}"))?;
    let changed = || {
        "Project changed outside this editor or destination already exists. Open it again or save to a new path.".to_string()
    };
    let state = |path: &Path| -> Option<(u64, SystemTime)> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        Some((metadata.len(), metadata.modified().ok()?))
    };
    // Compare the contents once. While the new file is written, size and time tell
    // whether somebody touched the old one.
    let before = state(path);
    match expected {
        Some(expected) => {
            let current = open_regular(path)
                .and_then(|mut file| FileIdentity::of(&mut file).map_err(|e| e.to_string()));
            if current.as_ref() != Ok(expected) {
                return Err(changed());
            }
        }
        None if path.exists() => return Err(changed()),
        None => {}
    }
    let permissions = expected
        .map(|_| std::fs::metadata(path).map(|metadata| metadata.permissions()))
        .transpose()
        .map_err(|e| format!("Cannot read owned project permissions: {e}"))?;
    let mut temporary = None;
    for i in 0..32u32 {
        let candidate = parent.join(format!(".{name}.{}.{i}.tmp", std::process::id()));
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&candidate);
        match file {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Cannot create project temporary file: {e}")),
        }
    }
    let (temporary, file) = temporary.ok_or("Project temporary paths unavailable")?;
    let result = (|| {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)
                .map_err(|e| format!("Cannot preserve owned project permissions: {e}"))?;
        }
        let mut file = write(file)?;
        file.sync_all()
            .map_err(|e| format!("Project sync failed: {e}"))?;
        let identity =
            FileIdentity::of(&mut file).map_err(|e| format!("Project check failed: {e}"))?;
        if state(path) != before {
            return Err(changed());
        }
        std::fs::rename(&temporary, path)
            .map_err(|e| format!("Project replacement failed: {e}"))?;
        Ok(identity)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
#[path = "project_file_tests.rs"]
mod tests;
