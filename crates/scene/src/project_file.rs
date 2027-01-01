//! Project files on disk: the binary container and safe replacement.
//!
//! A container is a header, the arrays of the document one after the other, a table
//! describing them, and the document as JSON, where `{"blob": n}` stands for array
//! `n`. All numbers are little-endian. Arrays are cut into blocks that are
//! compressed on their own, so writing and reading use all processors.
//! `docs/project-format-v4.md` describes every field, and `docs/project-format-v5.md` what
//! a file may leave out.

use painting::block_codec::{
    BLOCK_BYTES, StoredBlock, block_size, compress, decompress, shuffle, unshuffle,
};
use painting::pixel_codec::{BlobReader, BlobWriter, with_blob_reader, with_blob_writer};
use rayon::prelude::*;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use web_time::{Duration, Instant};

/// Neither text nor any other project file starts like this, and a transfer that
/// converts line ends damages it.
pub(crate) const MAGIC: [u8; 8] = *b"\x89PNTM\r\n\x1a";
/// Versions of documents that containers hold. An editor reads the number before
/// anything else, so an older one refuses what it would show wrongly.
pub(crate) const CONTAINER_VERSIONS: std::ops::RangeInclusive<u32> = 4..=5;
const HEADER_BYTES: usize = 72;
#[path = "project_staging.rs"]
mod staging;
const ENTRY_BYTES: usize = 64;
/// Set in a block's length if the block is stored as it is.
const PLAIN: u32 = 1 << 31;
/// Blocks worked on together, which bounds the memory for packed data.
// The browser runs one worker. Keeping 64 packed blocks there would raise
// peak memory without adding any parallel work.
const BATCH: usize = if cfg!(target_arch = "wasm32") { 1 } else { 64 };

/// Largest standalone JSON file. The binary writer puts arrays outside the
/// metadata, so large scenes can have a larger index without expanding runs.
pub(crate) const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;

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
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn digest(self) -> [u8; 32] {
        *self.hash.as_bytes()
    }

    /// Identity of an open file, read from its start.
    pub fn of(file: &mut File) -> std::io::Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        let mut hasher = blake3::Hasher::new();
        let bytes = file.metadata()?.len().clamp(1, 16 << 20) as usize;
        let mut buffer = vec![0; bytes];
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

/// Lock a file that no other editor holds. A program that this one is just starting has
/// copies of all open files for a moment, and with them locks that were already given up.
pub(crate) fn lock_soon(file: &File) -> Result<(), std::fs::TryLockError> {
    const PATIENCE: Duration = Duration::from_millis(250);
    let begun = Instant::now();
    loop {
        let result = file.try_lock();
        let held = matches!(result, Err(std::fs::TryLockError::WouldBlock));
        if !held || cfg!(target_arch = "wasm32") || begun.elapsed() > PATIENCE {
            return result;
        }
        std::thread::sleep(Duration::from_millis(5));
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

/// Limit concurrent encoding and decoding by the room for their scratch
/// arrays. The format and block boundaries are independent of this choice.
fn batch_size(bytes: usize, available: Option<u64>) -> Result<usize, String> {
    // Per worker allow one packed block, its shuffled bytes, and compressor
    // scratch. Small arrays never occupy more than one batch.
    let scratch = 4 * BLOCK_BYTES;
    let mut batch = BATCH.min(bytes.div_ceil(BLOCK_BYTES).max(1));
    if let Some(free) = available {
        if free < scratch as u64 && bytes >= BLOCK_BYTES {
            return Err(painting::memory::Shortage {
                needed: scratch as u64,
                free,
            }
            .to_string());
        }
        batch = batch.min((free / scratch as u64).max(1) as usize);
    }
    Ok(batch)
}

fn batch_for(bytes: usize) -> Result<usize, String> {
    let available = if bytes > 8 * BLOCK_BYTES {
        painting::memory::room()
    } else {
        None
    };
    batch_size(bytes, available)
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

struct ArrayWriter<W> {
    file: W,
    position: u64,
    entries: Vec<Entry>,
}

impl<W: Write> ArrayWriter<W> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.position = self
            .position
            .checked_add(bytes.len() as u64)
            .ok_or("Project exceeds the file offset range")?;
        self.file
            .write_all(bytes)
            .map_err(|e| format!("Project write failed: {e}"))
    }
}

impl<W: Write + Seek> BlobWriter for ArrayWriter<W> {
    fn write(&mut self, bytes: &[u8], stride: usize) -> Result<u32, String> {
        self.store(Payload::Raw(bytes), bytes.len(), stride)
    }

    fn write_blocks(&mut self, blocks: &[StoredBlock], stride: usize) -> Result<u32, String> {
        let mut bytes = 0usize;
        for (i, block) in blocks.iter().enumerate() {
            if block.stride() != stride
                || i + 1 < blocks.len() && block.byte_len() != block_size(stride)
            {
                return Err("Invalid project block shape".into());
            }
            bytes = bytes
                .checked_add(block.byte_len())
                .ok_or("Project array length overflow")?;
        }
        self.store(Payload::Packed(blocks), bytes, stride)
    }
}

enum Payload<'a> {
    Raw(&'a [u8]),
    Packed(&'a [StoredBlock]),
}

impl<W: Write + Seek> ArrayWriter<W> {
    fn store(&mut self, source: Payload<'_>, bytes: usize, stride: usize) -> Result<u32, String> {
        if stride == 0 || stride > BLOCK_BYTES || !bytes.is_multiple_of(stride) {
            return Err("Invalid project array dimensions".into());
        }
        let number =
            u32::try_from(self.entries.len()).map_err(|_| "Too many arrays in the project")?;
        if number == u32::MAX {
            return Err("Too many arrays in the project".into());
        }
        reserve_metadata(&mut self.entries, 1).map_err(|e| e.to_string())?;
        let mut entry = Entry {
            offset: self.position,
            stored: 0,
            unpacked: bytes as u64,
            stride: stride as u32,
            hash: [0; 32],
        };
        // The block lengths come first and are filled in at the end.
        let mut lengths = vec![0u32; entry.block_count() as usize];
        self.put(bytemuck::cast_slice(&lengths))?;
        let mut hasher = blake3::Hasher::new();
        let mut put = |length: &mut u32, data: &[u8], plain: bool| {
            *length = data.len() as u32 | if plain { PLAIN } else { 0 };
            hasher.update_rayon(data);
            self.put(data)
        };
        match source {
            Payload::Raw(bytes) => {
                let size = block_size(stride);
                let batch = batch_for(bytes.len())?;
                for (group, lengths) in bytes.chunks(size * batch).zip(lengths.chunks_mut(batch)) {
                    let packed: Vec<_> = group
                        .par_chunks(size)
                        .map(|block| compress(&shuffle(block, stride)))
                        .collect();
                    for ((block, packed), length) in group.chunks(size).zip(&packed).zip(lengths) {
                        put(length, packed.as_deref().unwrap_or(block), packed.is_none())?;
                    }
                }
            }
            Payload::Packed(blocks) => {
                for (block, length) in blocks.iter().zip(&mut lengths) {
                    let (data, plain) = block.stored();
                    put(length, data, plain)?;
                }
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

/// Check the memory for a new allocation only when the buffer has to grow.
fn reserve_metadata<T>(buffer: &mut Vec<T>, extra: usize) -> std::io::Result<()> {
    if extra <= buffer.capacity() - buffer.len() {
        return Ok(());
    }
    let overflow = || std::io::Error::other("Project metadata size overflow");
    let target = buffer
        .len()
        .checked_add(extra)
        .ok_or_else(overflow)?
        .max(buffer.capacity().saturating_mul(2))
        .max(8);
    let needed = target.checked_mul(size_of::<T>()).ok_or_else(overflow)?;
    painting::memory::room_for(needed as u64).map_err(std::io::Error::other)?;
    buffer
        .try_reserve_exact(target - buffer.len())
        .map_err(std::io::Error::other)
}

struct Metadata(Vec<u8>);

impl Write for Metadata {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        reserve_metadata(&mut self.0, bytes.len())?;
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Write a document into an empty file.
pub(crate) fn encode<W: Write + Seek + 'static>(
    file: W,
    version: u32,
    document: &impl Serialize,
) -> Result<W, String> {
    let mut writer = ArrayWriter {
        file,
        position: 0,
        entries: Vec::new(),
    };
    writer.put(&staging::unfinished())?;
    let mut json = Metadata(Vec::new());
    let (result, mut writer) =
        with_blob_writer(writer, || serde_json::to_writer(&mut json, document));
    result.map_err(|e| format!("Cannot write project: {e}"))?;
    let index_offset = writer.position;
    // Stream the table and document into the same hash without making a
    // second complete copy of the index.
    let entries = std::mem::take(&mut writer.entries);
    let count = u32::try_from(entries.len()).map_err(|_| "Too many arrays in the project")?;
    let mut hash = blake3::Hasher::new();
    let mut table = Vec::new();
    for chunk in entries.chunks(BLOCK_BYTES / ENTRY_BYTES) {
        table.clear();
        table.extend(chunk.iter().copied().flat_map(Entry::to_bytes));
        hash.update(&table);
        writer.put(&table)?;
    }
    hash.update(&json.0);
    writer.put(&json.0)?;
    let mut header = Vec::with_capacity(HEADER_BYTES);
    header.extend(MAGIC);
    header.extend(version.to_le_bytes());
    header.extend(count.to_le_bytes());
    header.extend(index_offset.to_le_bytes());
    header.extend((json.0.len() as u64).to_le_bytes());
    header.extend(writer.position.to_le_bytes());
    header.extend(hash.finalize().as_bytes());
    let mut file = writer.file;
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&header))
        .map_err(|e| format!("Project write failed: {e}"))?;
    Ok(file)
}

struct ArrayReader<R> {
    file: R,
    entries: Vec<Entry>,
    /// Bytes that may still be unpacked, which is what the memory has free. An array can
    /// be referred to repeatedly.
    budget: u64,
}

pub(crate) const DAMAGED: &str = "Project file is damaged";

impl<R: Read + Seek> BlobReader for ArrayReader<R> {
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
        let entry = *self.entries.get(blob as usize).ok_or(DAMAGED)?;
        let stride = entry.stride as usize;
        if bytes.len() as u64 != entry.unpacked {
            return Err(DAMAGED.into());
        }
        self.groups(entry, |offset, parts| {
            let intact = bytes[offset..]
                .par_chunks_mut(block_size(stride))
                .zip(parts)
                .all(|(block, part)| {
                    if part.plain {
                        block.copy_from_slice(part.data);
                        return true;
                    }
                    let mut shuffled = vec![0; block.len()];
                    if !decompress(part.data, &mut shuffled) {
                        return false;
                    }
                    unshuffle(&shuffled, block, stride);
                    true
                });
            if !intact {
                return Err(DAMAGED.into());
            }
            Ok(())
        })
    }

    fn read_blocks(
        &mut self,
        blob: u32,
        stride: usize,
    ) -> Result<Option<Vec<StoredBlock>>, String> {
        let entry = *self.entries.get(blob as usize).ok_or(DAMAGED)?;
        if entry.unpacked < painting::plane::PACK_FROM_BYTES as u64
            || entry.stride as usize != stride
        {
            return Ok(None);
        }
        // One full plane must fit for editing. Later planes can reuse that
        // space, except for the verified bytes kept by the resting planes.
        let size = self.size(blob)?;
        if size > isize::MAX as usize {
            return Err("Paint layer exceeds the address space".into());
        }
        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(entry.block_count() as usize)
            .map_err(|e| format!("Cannot allocate the paint layer index. {e}"))?;
        self.groups(entry, |_, parts| {
            let checked: Option<Vec<_>> = parts
                .par_iter()
                .map(|part| StoredBlock::checked(part.data, part.plain, part.length, stride))
                .collect();
            blocks.extend(checked.ok_or(DAMAGED)?);
            Ok(())
        })?;
        let retained = blocks.iter().fold(0u64, |sum, b| {
            sum.saturating_add((b.held() + size_of::<StoredBlock>()) as u64)
        });
        let free = self.budget + entry.unpacked;
        self.budget = free.checked_sub(retained).ok_or_else(|| {
            painting::memory::Shortage {
                needed: retained,
                free,
            }
            .to_string()
        })?;
        Ok(Some(blocks))
    }
}

struct Part<'a> {
    data: &'a [u8],
    plain: bool,
    length: usize,
}

impl<R: Read + Seek> ArrayReader<R> {
    /// Plain arrays and resting planes share all table, length and hash checks.
    fn groups(
        &mut self,
        entry: Entry,
        mut consume: impl FnMut(usize, &[Part<'_>]) -> Result<(), String>,
    ) -> Result<(), String> {
        let size = block_size(entry.stride as usize);
        let bytes = usize::try_from(entry.unpacked).map_err(|_| DAMAGED)?;
        let batch = batch_for(bytes)?;
        let failed = |e| format!("Project read failed: {e}");
        self.file
            .seek(SeekFrom::Start(entry.offset))
            .map_err(failed)?;
        let mut lengths = Vec::new();
        lengths
            .try_reserve_exact(entry.block_count() as usize)
            .map_err(|e| format!("Cannot allocate the project block index. {e}"))?;
        lengths.resize(entry.block_count() as usize, 0u32);
        self.file
            .read_exact(bytemuck::cast_slice_mut(&mut lengths))
            .map_err(failed)?;
        let mut rest = entry
            .stored
            .checked_sub(lengths.len() as u64 * 4)
            .ok_or(DAMAGED)?;
        let mut hasher = blake3::Hasher::new();
        let mut packed = Vec::new();
        for (index, group) in lengths.chunks(batch).enumerate() {
            let offset = index * batch * size;
            let length = |i: usize| (bytes - offset - i * size).min(size);
            let mut total = 0;
            for (i, &word) in group.iter().enumerate() {
                let stored = (word & !PLAIN) as usize;
                if stored == 0 || stored > length(i) || (word & PLAIN != 0 && stored != length(i)) {
                    return Err(DAMAGED.into());
                }
                total += stored;
            }
            rest = rest.checked_sub(total as u64).ok_or(DAMAGED)?;
            packed
                .try_reserve_exact(total.saturating_sub(packed.len()))
                .map_err(|e| format!("Cannot allocate space to read project blocks. {e}"))?;
            packed.resize(total, 0);
            self.file.read_exact(&mut packed).map_err(failed)?;
            hasher.update_rayon(&packed);
            let mut remaining = &packed[..];
            let mut parts = Vec::with_capacity(group.len());
            for (i, &word) in group.iter().enumerate() {
                let (data, after) = remaining.split_at((word & !PLAIN) as usize);
                remaining = after;
                parts.push(Part {
                    data,
                    plain: word & PLAIN != 0,
                    length: length(i),
                });
            }
            consume(offset, &parts)?;
        }
        hasher.update_rayon(bytemuck::cast_slice(&lengths));
        if rest != 0 || *hasher.finalize().as_bytes() != entry.hash {
            return Err(DAMAGED.into());
        }
        Ok(())
    }
}

/// Read the document of a container, or `None` if the file is none.
pub(crate) fn decode<T: DeserializeOwned>(file: &mut File) -> Result<Option<(u32, T)>, String> {
    decode_stream(file.try_clone().map_err(|e| e.to_string())?)
}

pub(crate) fn decode_stream<T: DeserializeOwned>(
    mut file: impl Read + Seek + 'static,
) -> Result<Option<(u32, T)>, String> {
    let failed = |e| format!("Project read failed: {e}");
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    let mut start = Vec::new();
    (&mut file)
        .take(HEADER_BYTES as u64)
        .read_to_end(&mut start)
        .map_err(failed)?;
    if start == staging::unfinished() {
        return Err("This project write was interrupted. Open the last complete save.".into());
    }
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
    let actual = file.seek(SeekFrom::End(0)).map_err(failed)?;
    let index_size = table.checked_add(json).ok_or(DAMAGED)?;
    if length != actual
        || offset < HEADER_BYTES as u64
        || offset.checked_add(index_size) != Some(length)
    {
        return Err(DAMAGED.into());
    }
    // The decoded table and the checked index coexist during parsing.
    let decoded = u64::from(count)
        .checked_mul(size_of::<Entry>() as u64)
        .ok_or(DAMAGED)?;
    let needed = index_size.checked_add(decoded).ok_or(DAMAGED)?;
    painting::memory::room_for(needed)
        .map_err(|e| format!("The project index is too large to open now. {e}"))?;
    let index_size = usize::try_from(index_size).map_err(|_| DAMAGED)?;
    let mut index = Vec::new();
    index
        .try_reserve_exact(index_size)
        .map_err(|e| format!("Cannot allocate project index: {e}"))?;
    index.resize(index_size, 0);
    file.seek(SeekFrom::Start(offset)).map_err(failed)?;
    file.read_exact(&mut index).map_err(failed)?;
    if blake3::hash(&index).as_bytes() != &header[40..] {
        return Err(DAMAGED.into());
    }
    let (table, json) = index.split_at(usize::try_from(table).map_err(|_| DAMAGED)?);
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(table.len() / ENTRY_BYTES)
        .map_err(|e| format!("Cannot allocate project table: {e}"))?;
    entries.extend(
        table
            .as_chunks::<ENTRY_BYTES>()
            .0
            .iter()
            .map(|entry| Entry::from_bytes(entry)),
    );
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
        file,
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
    let lock_path = parent.join(format!(".{name}.lock"));
    if lock_path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err("The project lock is not a regular file".into());
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("Cannot lock project save: {e}"))?;
    lock_soon(&lock).map_err(|e| format!("Project is being saved elsewhere: {e}"))?;
    let changed = || {
        "Project changed outside this editor or destination already exists. Open it again or save to a new path.".to_string()
    };
    // Editors and synchronization tools can preserve both file size and mtime.
    let unchanged = || match expected {
        Some(expected) => {
            open_regular(path)
                .and_then(|mut file| FileIdentity::of(&mut file).map_err(|e| e.to_string()))
                .as_ref()
                == Ok(expected)
        }
        None => path
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
    };
    if !unchanged() {
        return Err(changed());
    }
    let permissions = expected
        .map(|_| std::fs::metadata(path).map(|metadata| metadata.permissions()))
        .transpose()
        .map_err(|e| format!("Cannot read owned project permissions: {e}"))?;
    let (stage, file) = staging::Stage::create(path)?;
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
        if !unchanged() {
            return Err(changed());
        }
        drop(file);
        if !stage.current() {
            return Err("The project temporary file changed during the save.".into());
        }
        if expected.is_some() {
            std::fs::rename(&stage.path, path)
                .map_err(|e| format!("Project replacement failed: {e}"))?;
        } else {
            publish_new(&stage.path, path).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => changed(),
                _ => format!("Cannot create the project without replacing an existing file: {e}"),
            })?;
        }
        sync_directory(parent)?;
        Ok(identity)
    })();
    if result.is_err() {
        let _ = stage.remove();
    }
    result
}

/// Give a finished file its final name in one step, unless something has that name.
/// This works on memory cards and USB sticks too: FAT and exFAT have no hard links.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn publish_new(staged: &Path, path: &Path) -> std::io::Result<()> {
    let mut staged = tempfile::TempPath::try_from_path(staged)?;
    // Its owner decides what happens to the file if this fails.
    staged.disable_cleanup(true);
    staged.persist_noclobber(path).map_err(|e| e.error)
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn publish_new(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Make a completed rename durable on filesystems with directory fsync.
pub(crate) fn sync_directory(directory: &Path) -> Result<(), String> {
    #[cfg(unix)]
    File::open(directory)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("Cannot sync directory {}: {e}", directory.display()))?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(test)]
#[path = "project_file_tests.rs"]
mod tests;
