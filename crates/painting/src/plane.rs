//! Numbers for every texel of a layer, which need little memory while nobody looks.
//!
//! A scene has many layers, and a person works on one of them. A [`Plane`] that rests
//! keeps its numbers packed, without losing a bit of them. The first look at them opens
//! it again, so that readers need not know. Copies share the numbers until one of them
//! is changed.

use crate::threads;
use bytemuck::Pod;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

use crate::block_codec::{StoredBlock, block_size};
use crate::pixel_codec;
use std::borrow::Cow;

/// Small arrays stay open. Larger planes use the project's 1 MiB blocks.
pub const PACK_FROM_BYTES: usize = 1 << 18;

fn per_block<T>() -> usize {
    let stride = size_of::<T>().max(1);
    block_size(stride) / stride
}

enum Packed<T> {
    Even(T),
    Blocks(Vec<StoredBlock>),
}

impl<T: Pod + Send + Sync> Packed<T> {
    fn pack(values: &[T]) -> Self {
        if let Some(first) = values.first() {
            let first = bytemuck::bytes_of(first);
            if values.iter().all(|v| bytemuck::bytes_of(v) == first) {
                return Self::Even(values[0]);
            }
        }
        let size = per_block::<T>();
        let threads = threads::for_layers(values.len(), size);
        Self::Blocks(threads::in_order(
            threads,
            values.len().div_ceil(size),
            |i| {
                let part = &values[i * size..values.len().min((i + 1) * size)];
                StoredBlock::pack(bytemuck::cast_slice(part), size_of::<T>())
            },
        ))
    }

    fn unpack(&self, count: usize) -> Vec<T> {
        let blocks = match self {
            Self::Even(value) => return vec![*value; count],
            Self::Blocks(blocks) => blocks,
        };
        let mut values = vec![T::zeroed(); count];
        let size = per_block::<T>();
        let threads = threads::for_layers(count, size);
        threads::in_bands(threads, &mut values, size, |i, band| {
            assert!(
                blocks[i].unpack(bytemuck::cast_slice_mut(band)),
                "validated paint block"
            );
        });
        values
    }

    fn stored(&self, count: usize) -> Cow<'_, [StoredBlock]> {
        let value = match self {
            Self::Blocks(blocks) => return Cow::Borrowed(blocks),
            Self::Even(value) => *value,
        };
        // Compress only one whole block and, if needed, the short tail.
        let size = per_block::<T>();
        let fill = |n| StoredBlock::pack(bytemuck::cast_slice(&vec![value; n]), size_of::<T>());
        let mut blocks = if count >= size {
            vec![fill(size); count / size]
        } else {
            Vec::new()
        };
        if !count.is_multiple_of(size) {
            blocks.push(fill(count % size));
        }
        Cow::Owned(blocks)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Even(_) => size_of::<T>(),
            Self::Blocks(blocks) => blocks.iter().map(StoredBlock::held).sum(),
        }
    }
}

/// The two forms of the same numbers. At least one of them is there.
struct Forms<T> {
    open: OnceLock<Vec<T>>,
    packed: OnceLock<Arc<Packed<T>>>,
}

/// See the [module](self).
pub struct Plane<T> {
    count: usize,
    forms: Arc<Forms<T>>,
}

impl<T> Clone for Plane<T> {
    fn clone(&self) -> Self {
        Self {
            count: self.count,
            forms: self.forms.clone(),
        }
    }
}

impl<T: Pod + Send + Sync> Plane<T> {
    fn of(open: Option<Vec<T>>, packed: Option<Arc<Packed<T>>>, count: usize) -> Self {
        let forms = Forms {
            open: open.map_or_else(OnceLock::new, OnceLock::from),
            packed: packed.map_or_else(OnceLock::new, OnceLock::from),
        };
        Self {
            count,
            forms: Arc::new(forms),
        }
    }
    /// The same number everywhere. It takes no room until somebody looks at it.
    pub fn even(value: T, count: usize) -> Self {
        Self::of(None, Some(Arc::new(Packed::Even(value))), count)
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    /// The numbers, for a look that does not leave the plane open behind it.
    pub fn peek<R>(&self, look: impl FnOnce(&[T]) -> R) -> R {
        match (self.forms.open.get(), self.forms.packed.get()) {
            (None, Some(packed)) => look(&packed.unpack(self.count)),
            _ => look(self),
        }
    }
    /// Whether every part of the plane passes. This leaves nothing open either.
    pub fn all(&self, valid: impl Fn(&[T]) -> bool + Sync) -> bool {
        let share = per_block::<T>();
        let threads = threads::for_layers(self.count, share);
        let every = |valid: &(dyn Fn(usize) -> bool + Sync)| {
            let found = threads::in_order(threads, self.count.div_ceil(share), valid);
            found.into_iter().all(|valid| valid)
        };
        let packed = self.forms.packed.get().map(|packed| &**packed);
        match (self.forms.open.get(), packed) {
            (None, Some(Packed::Even(value))) => self.count == 0 || valid(&[*value]),
            (None, Some(Packed::Blocks(blocks))) => every(&|i| {
                let mut part = vec![T::zeroed(); share.min(self.count - i * share)];
                blocks[i].unpack(bytemuck::cast_slice_mut(&mut part)) && valid(&part)
            }),
            _ => {
                let values: &[T] = self;
                every(&|i| valid(&values[i * share..self.count.min((i + 1) * share)]))
            }
        }
    }
    /// The one value of the whole plane, if that is known without looking at all of it.
    pub fn known_even(&self) -> Option<T> {
        match self.forms.packed.get().map(|packed| &**packed) {
            Some(Packed::Even(value)) => Some(*value),
            _ => None,
        }
    }
    /// Make the small form, so that [`Self::rest`] is quick. Any thread can do that for
    /// a copy of the plane.
    pub fn pack(&self) {
        // A plane of bytes may have a length that does not divide.
        let divides = size_of::<T>() > 0 && (self.count * size_of::<T>()).is_multiple_of(4);
        if let Some(open) = self.forms.open.get().filter(|_| divides) {
            let pack = || Arc::new(Packed::pack(open));
            self.forms.packed.get_or_init(pack);
        }
    }
    /// Give the open numbers back, if the small form is there. Returns whether it is.
    pub fn rest(&mut self) -> bool {
        let Some(packed) = self.forms.packed.get() else {
            return self.is_empty();
        };
        if self.forms.open.get().is_some() {
            *self = Self::of(None, Some(packed.clone()), self.count);
        }
        true
    }
    /// Whether the plain numbers take room.
    pub fn is_open(&self) -> bool {
        self.count > 0 && self.forms.open.get().is_some()
    }
    /// The same numbers for a while. If the plane rests, what is opened here is gone
    /// together with this copy, and the plane goes on resting.
    pub fn apart(&self) -> Self {
        match (self.is_open(), self.forms.packed.get()) {
            (false, Some(packed)) => Self::of(None, Some(packed.clone()), self.count),
            _ => self.clone(),
        }
    }
    /// Bytes in memory now. Copies that share them all count them.
    pub fn held(&self) -> usize {
        let open = self
            .forms
            .open
            .get()
            .map_or(0, |v| v.len() * size_of::<T>());
        open + self.forms.packed.get().map_or(0, |packed| packed.bytes())
    }
    /// Whether both have the same numbers in the same memory.
    pub fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.forms, &other.forms)
    }
    /// Decode a resting layer directly into the new owner's storage. An undo
    /// snapshot or background save may share the original packed bytes.
    fn owned_copy(&self) -> Vec<T> {
        match (self.forms.open.get(), self.forms.packed.get()) {
            (Some(values), _) => values.clone(),
            (None, Some(packed)) => packed.unpack(self.count),
            (None, None) => Vec::new(),
        }
    }
    /// The numbers without the plane. They are copied if others share them.
    pub fn into_vec(self) -> Vec<T> {
        match Arc::try_unwrap(self.forms) {
            Ok(forms) => match (forms.open.into_inner(), forms.packed.into_inner()) {
                (Some(open), _) => open,
                (None, Some(packed)) => packed.unpack(self.count),
                (None, None) => Vec::new(),
            },
            Err(forms) => {
                let count = self.count;
                Self { count, forms }.owned_copy()
            }
        }
    }
    /// The numbers without the plane, unless they have to be copied for that.
    pub fn into_spare(self) -> Option<Vec<T>> {
        Arc::into_inner(self.forms)?.open.into_inner()
    }
}

/// What a plane can do whatever it holds.
pub(crate) trait Resting {
    fn held(&self) -> usize;
    fn is_open(&self) -> bool;
    fn pack(&self);
    fn open(&self);
}
impl<T: Pod + Send + Sync> Resting for Plane<T> {
    fn held(&self) -> usize {
        Self::held(self)
    }
    fn is_open(&self) -> bool {
        Self::is_open(self)
    }
    fn pack(&self) {
        Self::pack(self);
    }
    fn open(&self) {
        let _: &[T] = self;
    }
}

impl<T: Pod + Send + Sync> Deref for Plane<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.forms.open.get_or_init(|| {
            let packed = self.forms.packed.get();
            packed.map_or_else(Vec::new, |packed| packed.unpack(self.count))
        })
    }
}

/// Work that changes many numbers takes the slice once and keeps it.
impl<T: Pod + Send + Sync> DerefMut for Plane<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        if Arc::get_mut(&mut self.forms).is_none() {
            // The copy goes straight to where it is changed.
            let open = self.owned_copy();
            *self = Self::of(Some(open), None, self.count);
        } else if !self.is_open() {
            let _: &[T] = self;
        }
        let forms = Arc::get_mut(&mut self.forms).expect("the only one, from above");
        forms.packed.take();
        forms.open.get_mut().expect("opened above")
    }
}

impl<T: Pod + Send + Sync> From<Vec<T>> for Plane<T> {
    fn from(values: Vec<T>) -> Self {
        let count = values.len();
        Self::of(Some(values), None, count)
    }
}

impl<T: Pod + Send + Sync> Default for Plane<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl<T: Pod + Send + Sync + PartialEq> PartialEq for Plane<T> {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count
            && (self.shares(other) || self.peek(|own| other.peek(|other| own == other)))
    }
}

impl<T: Pod + Send + Sync + PartialEq> PartialEq<Vec<T>> for Plane<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        self.peek(|own| own == &other[..])
    }
}

impl<T: Pod + Send + Sync + PartialEq, const N: usize> PartialEq<[T; N]> for Plane<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.peek(|own| own == &other[..])
    }
}

impl<T: Pod + Send + Sync> FromIterator<T> for Plane<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        Vec::from_iter(values).into()
    }
}

impl<'a, T: Pod + Send + Sync> IntoIterator for &'a Plane<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Pod + Send + Sync + PartialEq> PartialEq<Plane<T>> for Vec<T> {
    fn eq(&self, other: &Plane<T>) -> bool {
        other == self
    }
}

/// In files, a plane is an array like any other; see [`crate::pixel_codec`].
impl<T: Pod + Send + Sync + Serialize> Serialize for Plane<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let stride = size_of::<T>();
        if stride > 0
            && self.count.saturating_mul(stride) >= PACK_FROM_BYTES
            && let Some(packed) = self.forms.packed.get()
            && let Some(blob) = pixel_codec::store_blocks(stride, || packed.stored(self.count))
        {
            return serializer.collect_map([("blob", blob.map_err(serde::ser::Error::custom)?)]);
        }
        self.peek(|values| pixel_codec::serialize(values, serializer))
    }
}

/// A large plane rests from the start. A file can hold many more of them than are looked
/// at together.
impl<'de, T: Pod + Send + Sync + Deserialize<'de>> Deserialize<'de> for Plane<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match pixel_codec::decode_array(deserializer, true)? {
            pixel_codec::Array::Values(values) => {
                let mut plane = Self::from(values);
                if plane.len() * size_of::<T>() >= PACK_FROM_BYTES {
                    plane.pack();
                    plane.rest();
                }
                Ok(plane)
            }
            pixel_codec::Array::Packed(blocks) => {
                let stride = size_of::<T>();
                let mut count = 0usize;
                for (i, block) in blocks.iter().enumerate() {
                    if block.stride() != stride
                        || i + 1 < blocks.len() && block.byte_len() != block_size(stride)
                    {
                        return Err(serde::de::Error::custom("wrong paint block size"));
                    }
                    count = count
                        .checked_add(block.byte_len())
                        .filter(|v| *v <= isize::MAX as usize)
                        .ok_or_else(|| {
                            serde::de::Error::custom("paint layer exceeds address space")
                        })?;
                }
                if stride == 0 || count == 0 {
                    return Err(serde::de::Error::custom("empty packed plane"));
                }
                if let Some(value) = blocks[0].uniform()
                    && blocks.iter().all(|b| b.uniform() == Some(value))
                {
                    return Ok(Self::even(
                        bytemuck::pod_read_unaligned(value),
                        count / stride,
                    ));
                }
                Ok(Self::of(
                    None,
                    Some(Arc::new(Packed::Blocks(blocks))),
                    count / stride,
                ))
            }
        }
    }
}

impl<T> std::fmt::Debug for Plane<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Plane of {} texels", self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// More than two blocks, with some numbers that do not compress.
    fn varied() -> Vec<[f32; 4]> {
        let mut bits = 1u32;
        (0..per_block::<[f32; 4]>() * 5 / 2)
            .map(|i| {
                bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let rough = f32::from_bits(bits >> 2);
                [
                    i as f32,
                    -0.0,
                    rough,
                    if i % 7 == 0 { f32::NAN } else { 0.5 },
                ]
            })
            .collect()
    }
    fn bits<T: Pod>(values: &[T]) -> &[u8] {
        bytemuck::cast_slice(values)
    }

    #[test]
    fn a_plane_comes_back_from_rest_with_every_bit() {
        let values = varied();
        let mut plane = Plane::from(values.clone());
        assert!(!plane.rest(), "nothing small is there yet");
        assert!(plane.is_open());
        plane.clone().pack();
        assert!(
            plane.rest(),
            "a copy on any thread makes the small form for all"
        );
        assert!(!plane.is_open());
        assert_eq!(plane.len(), values.len());
        assert!(!plane.is_open(), "asking for the length opens nothing");
        assert!(plane.held() < values.len() * 13);
        assert!(plane.peek(|seen| bits(seen) == bits(&values)));
        assert!(!plane.is_open());
        assert!(bits(&plane) == bits(&values));
        assert!(plane.is_open());
    }

    #[test]
    fn a_plane_rests_while_somebody_looks_at_a_copy_apart() {
        let values = varied();
        let mut plane = Plane::from(values.clone());
        assert!(plane.apart().shares(&plane), "what lies open is shared");
        plane.pack();
        plane.rest();
        let copy = plane.apart();
        assert!(bits(&copy) == bits(&values));
        assert!(copy.is_open() && !plane.is_open());
    }

    #[test]
    fn editing_or_taking_a_shared_resting_plane_leaves_the_snapshot_closed() {
        let mut paint = Plane::from(varied());
        paint.pack();
        assert!(paint.rest());
        let saved = paint.clone();
        let bytes = saved.held();
        let original = paint.clone().into_vec();
        assert!(!saved.is_open());
        paint[7] = [0.75; 4];
        assert!(paint.is_open());
        assert!(!saved.is_open());
        assert_eq!(saved.held(), bytes);
        assert!(saved.peek(|snapshot| bits(snapshot) == bits(&original)));
        assert_eq!(paint[7], [0.75; 4]);
    }

    #[test]
    fn a_change_reaches_no_copy_and_no_old_small_form() {
        let mut plane = Plane::from(vec![1.0f32; 5000]);
        plane.pack();
        let before = plane.clone();
        plane[3] = 7.0;
        assert_eq!((before[3], plane[3]), (1.0, 7.0));
        assert!(!plane.shares(&before));
        assert_ne!(plane, before);
        assert!(
            !plane.rest(),
            "what was packed before the change is out of date"
        );
        plane.pack();
        assert!(plane.rest());
        plane[4] = 8.0;
        assert_eq!(plane[2..6], [1.0, 7.0, 8.0, 1.0]);
        assert!(!plane.rest());
        // The only owner changes its numbers where they are.
        let place = plane.as_ptr();
        plane[5] = 9.0;
        assert_eq!(plane.as_ptr(), place);
        assert_eq!(plane.into_spare().map(|v| v[5]), Some(9.0));
    }

    #[test]
    fn every_part_is_looked_at_open_or_not() {
        let mut values = varied();
        let mut plane = Plane::from(values.clone());
        let finite = |part: &[[f32; 4]]| part.iter().all(|v| v[0] >= 0.0);
        assert!(plane.all(finite));
        plane.pack();
        plane.rest();
        assert!(plane.all(finite) && !plane.is_open());
        *values.last_mut().unwrap() = [-1.0; 4];
        let mut plane = Plane::from(values);
        assert!(!plane.all(finite));
        plane.pack();
        plane.rest();
        assert!(!plane.all(finite));
        assert!(!Plane::even([-1.0; 4], 5).all(finite));
        let odd = Plane::from(vec![1u8; 7]);
        odd.pack();
        assert!(!odd.clone().rest(), "it stays open and whole");
    }

    #[test]
    fn an_even_plane_takes_no_room_until_somebody_looks() {
        let plane = Plane::even([0.0f32; 4], 1 << 20);
        assert_eq!((plane.held(), plane.known_even()), (16, Some([0.0; 4])));
        assert_eq!(plane.peek(<[_]>::len), 1 << 20);
        assert!(!plane.is_open());
        assert_eq!(plane, Plane::from(vec![[0.0; 4]; 1 << 20]));
        let painted = Plane::from(vec![0.25f32; 9]);
        painted.pack();
        assert_eq!(painted.known_even(), Some(0.25));
        assert!(Plane::<f32>::default().is_empty());
    }

    #[test]
    fn a_plane_is_written_like_an_array_and_rests_when_it_is_read() {
        let values: Vec<f32> = (0..100_000).map(|i| (i / 9) as f32).collect();
        let mut plane = Plane::from(values.clone());
        plane.pack();
        plane.rest();
        let text = serde_json::to_string(&plane).unwrap();
        assert!(!plane.is_open(), "writing it leaves nothing open");
        let read: Plane<f32> = serde_json::from_str(&text).unwrap();
        assert!(!read.is_open());
        assert_eq!(read, values);
        assert_eq!(
            serde_json::to_string(&Plane::from(vec![1.5f32; 2])).unwrap(),
            "[1.5,1.5]"
        );
        let small: Plane<f32> = serde_json::from_str("[1.5,2.0]").unwrap();
        assert_eq!(small, [1.5, 2.0]);
    }
}
