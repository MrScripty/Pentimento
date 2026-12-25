//! Reads the numbers of a glTF file. Nothing is taken from outside its buffers.

use gltf::accessor::{Accessor, DataType};
use gltf::buffer::View;
use rayon::prelude::*;
use std::borrow::Cow;

const DAMAGED: &str = "This glTF file is damaged: its data ends too early.";

/// The binary data of a file.
pub(super) struct Buffers<'a>(pub Vec<Cow<'a, [u8]>>);

/// Equally spaced elements of a buffer.
struct Elements<'a> {
    bytes: &'a [u8],
    stride: usize,
    size: usize,
}

impl<'a> Elements<'a> {
    fn new(bytes: &'a [u8], stride: usize, size: usize, count: usize) -> Result<Self, String> {
        let end = count
            .checked_sub(1)
            .map_or(Some(0), |last| last.checked_mul(stride)?.checked_add(size));
        if stride < size || end.is_none_or(|end| end > bytes.len()) {
            return Err(DAMAGED.into());
        }
        Ok(Self {
            bytes,
            stride,
            size,
        })
    }
    fn at(&self, i: usize) -> &'a [u8] {
        &self.bytes[i * self.stride..][..self.size]
    }
}

fn bytes_of(kind: DataType) -> usize {
    match kind {
        DataType::I8 | DataType::U8 => 1,
        DataType::I16 | DataType::U16 => 2,
        DataType::U32 | DataType::F32 => 4,
    }
}

fn number(bytes: &[u8], kind: DataType, normalized: bool) -> f32 {
    let (value, whole) = match kind {
        DataType::I8 => (bytes[0] as i8 as f32, i8::MAX as f32),
        DataType::U8 => (bytes[0] as f32, u8::MAX as f32),
        DataType::I16 => (
            i16::from_le_bytes([bytes[0], bytes[1]]) as f32,
            i16::MAX as f32,
        ),
        DataType::U16 => (
            u16::from_le_bytes([bytes[0], bytes[1]]) as f32,
            u16::MAX as f32,
        ),
        DataType::U32 => (
            u32::from_le_bytes(bytes.try_into().unwrap()) as f32,
            u32::MAX as f32,
        ),
        DataType::F32 => return f32::from_le_bytes(bytes.try_into().unwrap()),
    };
    if normalized {
        (value / whole).max(-1.0)
    } else {
        value
    }
}

fn integer(bytes: &[u8]) -> u32 {
    match *bytes {
        [a] => a.into(),
        [a, b] => u16::from_le_bytes([a, b]).into(),
        [a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

impl Buffers<'_> {
    pub fn view(&self, view: &View) -> Result<&[u8], String> {
        let buffer = self.0.get(view.buffer().index()).ok_or(DAMAGED)?;
        let end = view.offset().checked_add(view.length()).ok_or(DAMAGED)?;
        Ok(buffer.get(view.offset()..end).ok_or(DAMAGED)?)
    }

    fn after(&self, view: &View, offset: usize) -> Result<&[u8], String> {
        Ok(self.view(view)?.get(offset..).ok_or(DAMAGED)?)
    }

    /// Read vectors of `N` numbers.
    pub fn read<const N: usize>(&self, accessor: &Accessor) -> Result<Vec<[f32; N]>, String> {
        let (kind, normalized) = (accessor.data_type(), accessor.normalized());
        let width = bytes_of(kind);
        let vector = |bytes: &[u8]| {
            let mut values = [0.0; N];
            for (value, bytes) in values.iter_mut().zip(bytes.chunks_exact(width)) {
                *value = number(bytes, kind, normalized);
            }
            values
        };
        self.elements(accessor, N, [0.0; N], vector)
    }

    /// Read whole numbers, such as indices.
    pub fn read_integers(&self, accessor: &Accessor) -> Result<Vec<u32>, String> {
        if matches!(
            accessor.data_type(),
            DataType::F32 | DataType::I8 | DataType::I16
        ) {
            return Err("This glTF file has indices that are no whole numbers.".into());
        }
        self.elements(accessor, 1, 0, integer)
    }

    /// Read groups of four whole numbers, which name the joints of a vertex.
    pub fn read_joints(&self, accessor: &Accessor) -> Result<Vec<[u32; 4]>, String> {
        let width = bytes_of(accessor.data_type());
        self.elements(accessor, 4, [0; 4], |bytes| {
            let mut values = [0; 4];
            for (value, bytes) in values.iter_mut().zip(bytes.chunks_exact(width)) {
                *value = integer(bytes);
            }
            values
        })
    }

    fn elements<T: Copy + Send + Sync>(
        &self,
        accessor: &Accessor,
        width: usize,
        empty: T,
        read: impl Fn(&[u8]) -> T + Sync,
    ) -> Result<Vec<T>, String> {
        if accessor.dimensions().multiplicity() != width {
            return Err("This glTF file has vertex data of the wrong kind.".into());
        }
        let count = accessor.count();
        super::room_for(count, 0)?;
        // Zeros without any data. Something else has data for each vertex, so there are
        // not more of them than bytes.
        let bytes: usize = self.0.iter().map(|buffer| buffer.len()).sum();
        if accessor.view().is_none() && count > bytes {
            return Err(DAMAGED.into());
        }
        let size = bytes_of(accessor.data_type()) * width;
        let mut values: Vec<T> = match accessor.view() {
            Some(view) => {
                let bytes = self.after(&view, accessor.offset())?;
                let stride = view.stride().unwrap_or(size);
                let elements = Elements::new(bytes, stride, size, count)?;
                let all = (0..count).into_par_iter();
                all.map(|i| read(elements.at(i))).collect()
            }
            None => vec![empty; count],
        };
        // Changes to some elements, stored apart.
        if let Some(sparse) = accessor.sparse() {
            let (places, changes) = (sparse.indices(), sparse.values());
            let width = match places.index_type() {
                gltf::accessor::sparse::IndexType::U8 => 1,
                gltf::accessor::sparse::IndexType::U16 => 2,
                gltf::accessor::sparse::IndexType::U32 => 4,
            };
            let at = self.after(&places.view(), places.offset())?;
            let at = Elements::new(at, width, width, sparse.count())?;
            let new = self.after(&changes.view(), changes.offset())?;
            let new = Elements::new(new, size, size, sparse.count())?;
            for i in 0..sparse.count() {
                let place = integer(at.at(i)) as usize;
                *values.get_mut(place).ok_or(DAMAGED)? = read(new.at(i));
            }
        }
        Ok(values)
    }
}
