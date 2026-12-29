//! Compact, exact text form for large pixel arrays in saved documents.
//!
//! Paint surfaces are mostly empty or repeat one color, so runs are stored once.
//! Values keep all their bits. Small arrays stay ordinary JSON lists, and lists
//! of any size are still read, so earlier documents open unchanged.
//!
//! Text is `runs:` followed by base64 of little-endian records. Each record is a
//! `u32`, whose top bit marks a repeat and whose other bits count elements, then
//! one repeated element or that many literal ones.
//!
//! A binary container can take the arrays instead: inside [`with_blob_writer`]
//! every array goes to the writer as raw little-endian bytes, and the document
//! keeps `{"blob": n}` in its place. [`with_blob_reader`] resolves it again.

use crate::block_codec::StoredBlock;
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;

#[cfg(target_endian = "big")]
compile_error!("saved pixel data is little-endian");

const PREFIX: &str = "runs:";
const REPEAT: u32 = 1 << 31;
/// Arrays up to this length stay readable lists.
const LIST_LIMIT: usize = 4096;
/// Largest array accepted outside `with_budget`, in elements.
const DEFAULT_BUDGET: usize = 4_194_304;

/// Receives the arrays of a document while it is serialized.
pub trait BlobWriter {
    /// Store an array of elements of `stride` bytes and return its number.
    fn write(&mut self, bytes: &[u8], stride: usize) -> Result<u32, String>;

    /// Store a resting plane directly. Existing writers can keep consuming
    /// ordinary slices. The project writer and revision hasher stream blocks.
    fn write_blocks(&mut self, blocks: &[StoredBlock], stride: usize) -> Result<u32, String> {
        let mut bytes = Vec::new();
        for block in blocks {
            let start = bytes.len();
            bytes
                .try_reserve(block.byte_len())
                .map_err(|e| format!("Cannot expand a paint layer. {e}"))?;
            bytes.resize(start + block.byte_len(), 0);
            if block.stride() != stride || !block.unpack(&mut bytes[start..]) {
                return Err("Invalid paint layer block".into());
            }
        }
        self.write(&bytes, stride)
    }
}

/// Supplies the arrays of a document while it is deserialized.
pub trait BlobReader {
    /// Size of an array in bytes. It must be checked against the file and its
    /// limits, because it is allocated next.
    fn size(&mut self, blob: u32) -> Result<usize, String>;
    fn read(&mut self, blob: u32, bytes: &mut [u8]) -> Result<(), String>;

    /// Return verified stored blocks, or None to use the ordinary size/read
    /// path. On success the reader charges its budget for the retained data.
    fn read_blocks(
        &mut self,
        _blob: u32,
        _stride: usize,
    ) -> Result<Option<Vec<StoredBlock>>, String> {
        Ok(None)
    }
}

type Shared<T> = RefCell<Option<Rc<RefCell<T>>>>;

thread_local! {
    static WRITER: Shared<dyn BlobWriter> = const { RefCell::new(None) };
    static READER: Shared<dyn BlobReader> = const { RefCell::new(None) };
    static BUDGET: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Install `value` in `slot` while `f` runs, also if `f` panics.
fn installed<T: ?Sized + 'static, R>(
    slot: &'static std::thread::LocalKey<Shared<T>>,
    value: Rc<RefCell<T>>,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore<T: ?Sized + 'static>(
        &'static std::thread::LocalKey<Shared<T>>,
        Option<Rc<RefCell<T>>>,
    );
    impl<T: ?Sized + 'static> Drop for Restore<T> {
        fn drop(&mut self) {
            self.0.replace(self.1.take());
        }
    }
    let _restore = Restore(slot, slot.replace(Some(value)));
    f()
}

/// Give the arrays serialized by `f` on this thread to `writer`.
pub fn with_blob_writer<W: BlobWriter + 'static, T>(writer: W, f: impl FnOnce() -> T) -> (T, W) {
    let writer = Rc::new(RefCell::new(writer));
    let result = installed(&WRITER, writer.clone(), f);
    let writer = Rc::into_inner(writer).expect("no serializer keeps the writer");
    (result, writer.into_inner())
}

/// Take the arrays deserialized by `f` on this thread from `reader`.
pub fn with_blob_reader<R: BlobReader + 'static, T>(reader: R, f: impl FnOnce() -> T) -> T {
    installed(&READER, Rc::new(RefCell::new(reader)), f)
}

fn read_blob<T: bytemuck::Pod>(blob: u32) -> Result<Vec<T>, String> {
    let reader = READER.with_borrow(Clone::clone);
    let reader = reader.ok_or("this document has no binary data")?;
    let mut reader = reader.borrow_mut();
    let size = reader.size(blob)?;
    if size % size_of::<T>() != 0 {
        return Err("binary data of the wrong size".into());
    }
    let count = size / size_of::<T>();
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|e| format!("Cannot allocate {size} bytes for a project array: {e}"))?;
    values.resize(count, T::zeroed());
    reader.read(blob, bytemuck::cast_slice_mut(&mut values))?;
    Ok(values)
}

/// Limit how many elements all arrays read by `f` may expand to together. A short
/// text can describe a huge run, so file size alone does not bound memory.
pub fn with_budget<T>(elements: usize, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BUDGET.set(self.0);
        }
    }
    let _restore = Restore(BUDGET.replace(Some(elements)));
    f()
}

fn spend(elements: usize) -> Result<(), &'static str> {
    const MESSAGE: &str = "pixel data exceeds the document limit";
    match BUDGET.get() {
        Some(left) => {
            BUDGET.set(Some(left.checked_sub(elements).ok_or(MESSAGE)?));
            Ok(())
        }
        None => (elements <= DEFAULT_BUDGET).then_some(()).ok_or(MESSAGE),
    }
}

/// Use with `#[serde(with = "painting::pixel_codec")]` on a pixel array.
pub fn serialize<T, S>(pixels: &[T], serializer: S) -> Result<S::Ok, S::Error>
where
    T: bytemuck::Pod + Serialize,
    S: Serializer,
{
    if let Some(writer) = WRITER.with_borrow(Clone::clone) {
        let blob = writer
            .borrow_mut()
            .write(bytemuck::cast_slice(pixels), size_of::<T>())
            .map_err(serde::ser::Error::custom)?;
        return serializer.collect_map([("blob", blob)]);
    }
    if pixels.len() <= LIST_LIMIT {
        return pixels.serialize(serializer);
    }
    serializer.serialize_str(&encode(pixels))
}

pub(crate) fn store_blocks<'a>(
    stride: usize,
    blocks: impl FnOnce() -> std::borrow::Cow<'a, [StoredBlock]>,
) -> Option<Result<u32, String>> {
    let writer = WRITER.with_borrow(Clone::clone)?;
    Some(writer.borrow_mut().write_blocks(&blocks(), stride))
}

pub(crate) enum Array<T> {
    Values(Vec<T>),
    Packed(Vec<StoredBlock>),
}

pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    T: bytemuck::Pod + Deserialize<'de>,
    D: Deserializer<'de>,
{
    match decode_array(deserializer, false)? {
        Array::Values(values) => Ok(values),
        Array::Packed(_) => Err(D::Error::custom("expected an expanded array")),
    }
}

pub(crate) fn decode_array<'de, T, D>(deserializer: D, packed: bool) -> Result<Array<T>, D::Error>
where
    T: bytemuck::Pod + Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct Pixels<T>(PhantomData<T>, bool);
    impl<'de, T: bytemuck::Pod + Deserialize<'de>> Visitor<'de> for Pixels<T> {
        type Value = Array<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of pixels, their run-length text or a binary reference")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            match (map.next_entry::<String, u32>()?, map.next_key::<String>()?) {
                (Some((key, blob)), None) if key == "blob" => {
                    if self.1
                        && let Some(reader) = READER.with_borrow(Clone::clone)
                    {
                        let blocks = reader
                            .borrow_mut()
                            .read_blocks(blob, size_of::<T>())
                            .map_err(A::Error::custom)?;
                        if let Some(blocks) = blocks {
                            return Ok(Array::Packed(blocks));
                        }
                    }
                    read_blob(blob).map(Array::Values).map_err(A::Error::custom)
                }
                _ => Err(A::Error::custom("malformed binary reference")),
            }
        }
        fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
            decode(text).map(Array::Values).map_err(E::custom)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut pixels = Vec::new();
            while let Some(pixel) = seq.next_element()? {
                spend(1).map_err(A::Error::custom)?;
                pixels.push(pixel);
            }
            Ok(Array::Values(pixels))
        }
    }
    deserializer.deserialize_any(Pixels(PhantomData, packed))
}

/// Numeric arrays shared between a public JSON API and a binary project.
/// JSON clients always receive ordinary lists and never need the pixel codec.
pub mod array {
    use super::*;

    pub fn serialize<T: bytemuck::Pod + Serialize, S: Serializer>(
        values: &[T],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if WRITER.with_borrow(Option::is_some) {
            super::serialize(values, serializer)
        } else {
            values.serialize(serializer)
        }
    }

    pub fn deserialize<'de, T: bytemuck::Pod + Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<T>, D::Error> {
        if READER.with_borrow(Option::is_some) {
            super::deserialize(deserializer)
        } else {
            Vec::deserialize(deserializer)
        }
    }
}

/// The same encoding for an array that may be absent.
pub mod optional {
    use super::*;

    pub fn serialize<T, S>(pixels: &Option<Vec<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: bytemuck::Pod + Serialize,
        S: Serializer,
    {
        pixels.as_ref().map(|p| PixelsRef(p)).serialize(serializer)
    }
    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
    where
        T: bytemuck::Pod + Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Ok(Option::<Pixels<T>>::deserialize(deserializer)?.map(|p| p.0))
    }
}

/// The same encoding for arrays keyed by an id.
pub mod keyed {
    use super::*;

    pub fn serialize<T, S>(items: &[(u32, Vec<T>)], serializer: S) -> Result<S::Ok, S::Error>
    where
        T: bytemuck::Pod + Serialize,
        S: Serializer,
    {
        serializer.collect_seq(items.iter().map(|(id, p)| (*id, PixelsRef(p))))
    }
    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Vec<(u32, Vec<T>)>, D::Error>
    where
        T: bytemuck::Pod + Deserialize<'de>,
        D: Deserializer<'de>,
    {
        let items = Vec::<(u32, Pixels<T>)>::deserialize(deserializer)?;
        Ok(items.into_iter().map(|(id, p)| (id, p.0)).collect())
    }
}

struct PixelsRef<'a, T>(&'a [T]);
impl<T: bytemuck::Pod + Serialize> Serialize for PixelsRef<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}
struct Pixels<T>(Vec<T>);
impl<'de, T: bytemuck::Pod + Deserialize<'de>> Deserialize<'de> for Pixels<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize(deserializer).map(Self)
    }
}

fn encode<T: bytemuck::Pod>(pixels: &[T]) -> String {
    let same = |a: &T, b: &T| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
    let mut bytes = Vec::new();
    let mut literal = 0;
    let mut at = 0;
    let flush = |bytes: &mut Vec<u8>, range: std::ops::Range<usize>| {
        if !range.is_empty() {
            bytes.extend((range.len() as u32).to_le_bytes());
            bytes.extend_from_slice(bytemuck::cast_slice(&pixels[range]));
        }
    };
    while at < pixels.len() {
        let run = pixels[at..]
            .iter()
            .take((REPEAT - 1) as usize)
            .take_while(|p| same(p, &pixels[at]))
            .count();
        // A record header costs less than one repeated element saves from two on.
        if run >= 3 {
            flush(&mut bytes, literal..at);
            bytes.extend((run as u32 | REPEAT).to_le_bytes());
            bytes.extend_from_slice(bytemuck::bytes_of(&pixels[at]));
            literal = at + run;
        }
        at += run;
    }
    flush(&mut bytes, literal..pixels.len());
    let mut text = String::with_capacity(PREFIX.len() + bytes.len().div_ceil(3) * 4);
    text.push_str(PREFIX);
    to_base64(&bytes, &mut text);
    text
}

fn decode<T: bytemuck::Pod>(text: &str) -> Result<Vec<T>, &'static str> {
    const MALFORMED: &str = "malformed pixel data";
    let bytes = from_base64(text.strip_prefix(PREFIX).ok_or(MALFORMED)?).ok_or(MALFORMED)?;
    let size = std::mem::size_of::<T>();
    let mut pixels: Vec<T> = Vec::new();
    let mut rest = &bytes[..];
    while !rest.is_empty() {
        let (header, after) = rest.split_first_chunk::<4>().ok_or(MALFORMED)?;
        let header = u32::from_le_bytes(*header);
        let count = (header & !REPEAT) as usize;
        let stored = if header & REPEAT != 0 { 1 } else { count };
        let length = stored.checked_mul(size).ok_or(MALFORMED)?;
        let (data, after) = after.split_at_checked(length).ok_or(MALFORMED)?;
        spend(count)?;
        if header & REPEAT != 0 {
            pixels.resize(pixels.len() + count, bytemuck::pod_read_unaligned(data));
        } else {
            pixels.extend(
                data.chunks_exact(size)
                    .map(bytemuck::pod_read_unaligned::<T>),
            );
        }
        rest = after;
    }
    Ok(pixels)
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Append bytes as base64 text.
pub fn to_base64(bytes: &[u8], text: &mut String) {
    for chunk in bytes.chunks(3) {
        let mut word = [0; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let word = u32::from_be_bytes(word);
        for i in 0..4 {
            text.push(if i <= chunk.len() {
                DIGITS[(word >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let digits = text.trim_end_matches('=');
    if text.len() - digits.len() > 2 {
        return None;
    }
    let mut bytes = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.as_bytes().chunks(4) {
        let mut word = 0;
        for i in 0..4 {
            word = word << 6 | chunk.get(i).map_or(Some(0), |c| digit(*c))?;
        }
        bytes.extend_from_slice(&word.to_be_bytes()[1..chunk.len()]);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Document {
        #[serde(with = "super")]
        pixels: Vec<[f32; 4]>,
        #[serde(default, with = "super::optional")]
        mask: Option<Vec<f32>>,
        #[serde(with = "super::keyed")]
        layers: Vec<(u32, Vec<[f32; 4]>)>,
    }

    fn painted(count: usize) -> Vec<[f32; 4]> {
        (0..count)
            .map(|i| match i % 1000 {
                0..300 => [0.0; 4],
                300..305 => [i as f32 / 7.0, -0.0, f32::MIN_POSITIVE, 1.0],
                _ => [0.25, 0.5, 0.1, 0.5],
            })
            .collect()
    }

    #[test]
    fn large_arrays_round_trip_exactly_and_small() {
        for count in [LIST_LIMIT + 1, 100_000, 100_001, 100_002] {
            let document = Document {
                pixels: painted(count),
                mask: Some((0..count).map(|i| (i / 50) as f32 * 0.001).collect()),
                layers: vec![(3, painted(count)), (9, vec![[0.0; 4]; count])],
            };
            let text = serde_json::to_string(&document).unwrap();
            assert!(text.len() < count, "{} bytes for {count}", text.len());
            let read: Document = serde_json::from_str(&text).unwrap();
            let bits = |p: &[[f32; 4]]| bytemuck::cast_slice::<_, u32>(p).to_vec();
            assert_eq!(bits(&read.pixels), bits(&document.pixels));
            assert_eq!(read.mask, document.mask);
            assert_eq!(read.layers.len(), 2);
            assert_eq!(read.layers[1], document.layers[1]);
        }
    }

    #[test]
    fn plain_lists_still_open_and_small_arrays_stay_lists() {
        let text = r#"{"pixels":[[0,0.5,0,1]],"layers":[[2,[[1,1,1,1]]]]}"#;
        let document: Document = serde_json::from_str(text).unwrap();
        assert_eq!(document.pixels, [[0.0, 0.5, 0.0, 1.0]]);
        assert!(document.mask.is_none());
        assert!(
            serde_json::to_string(&document)
                .unwrap()
                .contains("[[0.0,0.5,0.0,1.0]]")
        );
        let list = serde_json::to_string(&painted(LIST_LIMIT * 2)).unwrap();
        let text = format!(r#"{{"pixels":{list},"layers":[]}}"#);
        let document: Document = serde_json::from_str(&text).unwrap();
        assert_eq!(document.pixels.len(), LIST_LIMIT * 2);
    }

    #[test]
    fn a_container_takes_and_returns_every_array() {
        #[derive(Default)]
        struct Memory(Vec<Vec<u8>>);
        impl BlobWriter for Memory {
            fn write(&mut self, bytes: &[u8], stride: usize) -> Result<u32, String> {
                assert_eq!(bytes.len() % stride, 0);
                self.0.push(bytes.to_vec());
                Ok(self.0.len() as u32 - 1)
            }
        }
        impl BlobReader for Memory {
            fn size(&mut self, blob: u32) -> Result<usize, String> {
                Ok(self.0.get(blob as usize).ok_or("unknown")?.len())
            }
            fn read(&mut self, blob: u32, bytes: &mut [u8]) -> Result<(), String> {
                bytes.copy_from_slice(&self.0[blob as usize]);
                Ok(())
            }
        }
        let document = Document {
            pixels: painted(5000),
            mask: Some(vec![0.5; 3]),
            layers: vec![(3, painted(7))],
        };
        let (text, memory) =
            with_blob_writer(Memory::default(), || serde_json::to_string(&document));
        let text = text.unwrap();
        assert_eq!(memory.0.len(), 3);
        assert!(text.len() < 100, "{text}");
        assert!(serde_json::from_str::<Document>(&text).is_err());
        let mut short = Memory(memory.0.clone());
        let read: Document = with_blob_reader(memory, || serde_json::from_str(&text)).unwrap();
        assert_eq!(read.pixels, document.pixels);
        assert_eq!(read.mask, document.mask);
        assert_eq!(read.layers, document.layers);
        short.0[0].pop();
        assert!(with_blob_reader(short, || serde_json::from_str::<Document>(&text)).is_err());
        // Outside a container nothing changed.
        assert!(serde_json::to_string(&document).unwrap().contains("runs:"));
    }

    #[test]
    fn damaged_or_oversized_text_is_refused() {
        let read = |pixels: &str| {
            serde_json::from_str::<Document>(&format!(r#"{{"pixels":"{pixels}","layers":[]}}"#))
        };
        let good = encode(&painted(10_000));
        assert!(read(&good).is_ok());
        for bad in [
            "",
            "runs",
            "runs:?",
            "runs:AAA",
            &good[..good.len() - 4],
            "runs:====",
        ] {
            assert!(read(bad).is_err(), "{bad:.20}");
        }
        // A few bytes that claim two billion pixels.
        let mut bytes = Vec::from((REPEAT | (REPEAT - 1)).to_le_bytes());
        bytes.extend([0; 16]);
        let mut text = String::from(PREFIX);
        to_base64(&bytes, &mut text);
        assert!(read(&text).is_err());
        assert!(with_budget(9_999, || read(&good)).is_err());
        assert!(with_budget(10_000, || read(&good)).is_ok());
    }
}
