//! Pictures in a few large buffers. The buffers of a device are limited in size and
//! number, so pictures share them.
use super::*;
use exr::prelude::f16;
use glam::Vec4;

pub(super) const SRGB: u32 = 1;
pub(super) const REPEATS: u32 = 2;
pub(super) const REC709: u32 = 4;

/// How a texel is stored, in the order of scene.wgsl.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Bytes,
    Halves,
    Floats,
    Numbers,
}

impl Kind {
    fn words(self) -> u64 {
        match self {
            Self::Bytes | Self::Numbers => 1,
            Self::Halves => 2,
            Self::Floats => 4,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Image {
    page: u32,
    first: u32,
    width: u32,
    height: u32,
    kind: u32,
    flags: u32,
    padding: [u32; 2],
}

/// Fill pages one after another. Each is made when the size of the last is known, so the
/// data waits on the host until then.
pub(super) struct Pages {
    first: u32,
    most: usize,
    limit: u64,
    pages: Vec<Vec<u8>>,
    pub images: Vec<Image>,
}

impl Pages {
    /// Use at most `most` pages from `first` on.
    pub fn new(first: u32, most: usize, limits: &Limits) -> Self {
        Self {
            first,
            most,
            limit: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size),
            pages: Vec::new(),
            images: Vec::new(),
        }
    }

    pub fn add(
        &mut self,
        size: [u32; 2],
        kind: Kind,
        flags: u32,
        data: &[u8],
    ) -> Result<(), String> {
        let texels = u64::from(size[0]) * u64::from(size[1]);
        if data.len() as u64 != texels * kind.words() * 4 || texels == 0 {
            return Err("A picture does not have the size it tells".into());
        }
        let fits = |page: &Vec<u8>| (page.len() + data.len()) as u64 <= self.limit;
        let at = match self.pages.iter().position(fits) {
            Some(at) => at,
            None if self.pages.len() < self.most && data.len() as u64 <= self.limit => {
                self.pages.push(Vec::new());
                self.pages.len() - 1
            }
            None => return Err("The textures do not fit into the buffers of the GPU".into()),
        };
        let page = &mut self.pages[at];
        self.images.push(Image {
            page: self.first + at as u32,
            first: (page.len() / 4) as u32,
            width: size[0],
            height: size[1],
            kind: kind as u32,
            flags,
            padding: [0; 2],
        });
        page.try_reserve(data.len())
            .map_err(|e| format!("Cannot copy the textures: {e}"))?;
        page.extend_from_slice(data);
        Ok(())
    }

    /// One buffer for each page, with a small one for those that are not used.
    pub fn upload(self, gpu: &Gpu) -> Result<(Vec<Buffer>, Vec<Image>), String> {
        let mut pages = self.pages;
        pages.resize(self.most, vec![0; 4]);
        let buffers = pages
            .into_iter()
            .map(|page| gpu.storage("Texture page", &page))
            .collect::<Result<_, _>>()?;
        Ok((buffers, self.images))
    }
}

/// Pictures of up to this many texels keep all bits of their numbers.
const PRECISE: usize = 1 << 21;

/// Store numbers of large pictures with half the bits where their range allows it.
pub(super) fn half4(
    pages: &mut Pages,
    size: [u32; 2],
    flags: u32,
    pixels: Vec<Vec4>,
) -> Result<(), String> {
    if pixels.len() <= PRECISE || pixels.par_iter().any(|p| p.abs().max_element() > 65504.) {
        let floats: Vec<[f32; 4]> = pixels.par_iter().map(|p| p.to_array()).collect();
        return pages.add(size, Kind::Floats, flags, bytemuck::cast_slice(&floats));
    }
    let halves: Vec<[u16; 4]> = pixels
        .par_iter()
        .map(|p| p.to_array().map(|v| f16::from_f32(v).to_bits()))
        .collect();
    pages.add(size, Kind::Halves, flags, bytemuck::cast_slice(&halves))
}

pub(super) fn picture(pages: &mut Pages, picture: &table::Picture) -> Result<(), String> {
    use table::Pixels;
    let size = [picture.width, picture.height];
    let flags = u32::from(picture.repeats) * REPEATS;
    match &picture.pixels {
        Pixels::Linear(v) => half4(
            pages,
            size,
            flags,
            v.par_iter().map(|v| v.extend(1.)).collect(),
        ),
        Pixels::Extended(v) => half4(pages, size, flags, v.clone()),
        Pixels::Gray(v) => pages.add(size, Kind::Numbers, flags, bytemuck::cast_slice(v)),
        Pixels::Bytes { rgba, srgb } => {
            pages.add(size, Kind::Bytes, flags | (u32::from(*srgb) * SRGB), rgba)
        }
    }
}
