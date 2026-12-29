//! PLY files: scans and point clouds with faces.

use super::polygon::triangulate;
use super::surface::Surface;
use super::text::words;
use super::{Draft, Part, check_indices, room_for, upright};
use bevy::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Text,
    Little,
    Big,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Kind {
    fn parse(word: &[u8]) -> Option<Self> {
        Some(match word {
            b"char" | b"int8" => Self::I8,
            b"uchar" | b"uint8" => Self::U8,
            b"short" | b"int16" => Self::I16,
            b"ushort" | b"uint16" => Self::U16,
            b"int" | b"int32" => Self::I32,
            b"uint" | b"uint32" => Self::U32,
            b"float" | b"float32" => Self::F32,
            b"double" | b"float64" => Self::F64,
            _ => return None,
        })
    }
    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

struct Property {
    name: Vec<u8>,
    kind: Kind,
    /// The type of the length, if this is a list.
    list: Option<Kind>,
}

struct Element {
    name: Vec<u8>,
    count: usize,
    properties: Vec<Property>,
}

struct Values<'a> {
    rest: &'a [u8],
    encoding: Encoding,
}

impl Values<'_> {
    /// PLY lists and indices are integers. Never truncate floating-point
    /// text or let a negative count turn into an empty list.
    fn index(&mut self, kind: Kind) -> Option<usize> {
        if matches!(kind, Kind::F32 | Kind::F64) {
            return None;
        }
        let value = self.next(kind)?;
        (value >= 0.).then_some(value as usize)
    }

    /// Each ASCII token needs at least one byte and adjacent tokens
    /// need a separator. Binary values have the declared width.
    fn fits(&self, count: usize, width: usize) -> bool {
        let available = match self.encoding {
            Encoding::Text => self.rest.len().div_ceil(2),
            _ => self.rest.len() / width,
        };
        count <= available
    }

    fn next(&mut self, kind: Kind) -> Option<f64> {
        if self.encoding == Encoding::Text {
            self.rest = self.rest.trim_ascii_start();
            let end = self.rest.iter().position(u8::is_ascii_whitespace);
            let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
            self.rest = rest;
            // Parse integer text at its declared width first. Parsing it as
            // f64 would round a nearly integral token into a valid corner.
            let word = std::str::from_utf8(word).ok()?;
            return Some(match kind {
                Kind::I8 => word.parse::<i8>().ok()? as f64,
                Kind::U8 => word.parse::<u8>().ok()? as f64,
                Kind::I16 => word.parse::<i16>().ok()? as f64,
                Kind::U16 => word.parse::<u16>().ok()? as f64,
                Kind::I32 => word.parse::<i32>().ok()? as f64,
                Kind::U32 => word.parse::<u32>().ok()? as f64,
                Kind::F32 | Kind::F64 => word.parse().ok()?,
            });
        }
        let (bytes, rest) = self.rest.split_at_checked(kind.size())?;
        self.rest = rest;
        macro_rules! value {
            ($kind:ty) => {{
                let bytes = bytes.try_into().unwrap();
                match self.encoding {
                    Encoding::Big => <$kind>::from_be_bytes(bytes) as f64,
                    _ => <$kind>::from_le_bytes(bytes) as f64,
                }
            }};
        }
        Some(match kind {
            Kind::I8 => value!(i8),
            Kind::U8 => value!(u8),
            Kind::I16 => value!(i16),
            Kind::U16 => value!(u16),
            Kind::I32 => value!(i32),
            Kind::U32 => value!(u32),
            Kind::F32 => value!(f32),
            Kind::F64 => value!(f64),
        })
    }
}

/// The description at the start of a file, and the data after it.
fn header(bytes: &[u8]) -> Option<(Encoding, Vec<Element>, &[u8])> {
    let mut encoding = None;
    let mut elements: Vec<Element> = Vec::new();
    let mut rest = bytes;
    loop {
        let end = rest.iter().position(|c| *c == b'\n')?;
        let mut line = words(&rest[..end]);
        rest = &rest[end + 1..];
        match line.next() {
            Some(b"format") => {
                encoding = Some(match line.next()? {
                    b"ascii" => Encoding::Text,
                    b"binary_little_endian" => Encoding::Little,
                    b"binary_big_endian" => Encoding::Big,
                    _ => return None,
                });
            }
            Some(b"element") => elements.push(Element {
                name: line.next()?.to_vec(),
                count: std::str::from_utf8(line.next()?).ok()?.parse().ok()?,
                properties: Vec::new(),
            }),
            Some(b"property") => {
                let first = line.next()?;
                let (list, kind) = if first == b"list" {
                    (Some(Kind::parse(line.next()?)?), line.next()?)
                } else {
                    (None, first)
                };
                elements.last_mut()?.properties.push(Property {
                    kind: Kind::parse(kind)?,
                    name: line.next()?.to_vec(),
                    list,
                });
            }
            Some(b"end_header") => return Some((encoding?, elements, rest)),
            _ => {}
        }
    }
}

pub(super) fn read(bytes: &[u8], name: &str) -> Result<Draft<'static>, String> {
    let damaged = || "This PLY file is damaged or incomplete.".to_string();
    if !bytes.starts_with(b"ply") {
        return Err(damaged());
    }
    let (encoding, elements, rest) = header(bytes).ok_or_else(damaged)?;
    let mut values = Values { rest, encoding };
    let mut surface = Surface::default();
    let mut incomplete_color = false;
    for element in &elements {
        match &element.name[..] {
            b"vertex" => {
                read_vertices(&mut values, element, &mut surface)?;
                incomplete_color = element.properties.iter().any(|p| p.name == b"red")
                    && surface.colors.is_empty();
            }
            b"face" => read_faces(&mut values, element, &mut surface)?,
            b"tristrips" => {
                return Err("This PLY file stores triangle strips. Export it with faces.".into());
            }
            _ => skip(&mut values, element).ok_or_else(damaged)?,
        }
    }
    if surface.triangles.is_empty() {
        return Err("This PLY file has points but no faces, so there is nothing to show.".into());
    }
    let mut draft = Draft {
        parts: vec![Part {
            name: name.into(),
            place: upright(),
            surface,
            material: None,
        }],
        ..Default::default()
    };
    if incomplete_color {
        draft.note(super::VERTEX_COLORS);
    }
    Ok(draft)
}

fn skip(values: &mut Values, element: &Element) -> Option<()> {
    // Without properties a huge count would take no data and much time.
    let count = match element.properties.is_empty() {
        true => 0,
        false => element.count,
    };
    for _ in 0..count {
        for p in &element.properties {
            let length = match p.list {
                Some(kind) => values.index(kind)?,
                None => 1,
            };
            for _ in 0..length {
                values.next(p.kind)?;
            }
        }
    }
    Some(())
}

fn read_vertices(
    values: &mut Values,
    element: &Element,
    surface: &mut Surface,
) -> Result<(), String> {
    let places: Vec<Option<usize>> = element
        .properties
        .iter()
        .map(|p| {
            let names: [&[&[u8]]; 12] = [
                &[b"x"],
                &[b"y"],
                &[b"z"],
                &[b"nx"],
                &[b"ny"],
                &[b"nz"],
                &[b"u", b"s", b"texture_u"],
                &[b"v", b"t", b"texture_v"],
                &[b"red"],
                &[b"green"],
                &[b"blue"],
                &[b"alpha"],
            ];
            names.iter().position(|names| names.contains(&&p.name[..]))
        })
        .collect();
    let has = |range: std::ops::Range<usize>| range.into_iter().all(|i| places.contains(&Some(i)));
    if !has(0..3) || element.properties.iter().any(|p| p.list.is_some()) {
        return Err("This PLY file has vertices without positions.".into());
    }
    let width = match values.encoding {
        Encoding::Text => element.properties.len(),
        _ => element.properties.iter().map(|p| p.kind.size()).sum(),
    };
    let available = match values.encoding {
        Encoding::Text => values.rest.len().div_ceil(2),
        _ => values.rest.len(),
    };
    if element.count > available / width {
        return Err("This PLY file ends before all its vertices.".into());
    }
    let count = surface.positions.len().saturating_add(element.count);
    check_indices(count, 0)?;
    room_for(element.count, 0)?;
    let (normals, uvs, colors) = (has(3..6), has(6..8), has(8..11));
    let shortage = |e| format!("Not enough memory for the PLY vertices. {e}");
    surface
        .positions
        .try_reserve_exact(element.count)
        .map_err(shortage)?;
    if colors {
        surface
            .colors
            .try_reserve_exact(element.count)
            .map_err(shortage)?;
    }
    if normals {
        surface
            .normals
            .try_reserve_exact(element.count)
            .map_err(shortage)?;
    }
    if uvs {
        surface
            .uvs
            .try_reserve_exact(element.count)
            .map_err(shortage)?;
    }
    for _ in 0..element.count {
        let mut v = [0.0f32; 12];
        v[11] = 1.;
        for (p, place) in element.properties.iter().zip(&places) {
            let value = values
                .next(p.kind)
                .ok_or("This PLY file ends too early or has a damaged vertex.")?;
            if let Some(i) = place {
                let scale = if *i < 8 {
                    1.
                } else {
                    match p.kind {
                        Kind::U8 => 255.,
                        Kind::U16 => 65535.,
                        Kind::U32 => u32::MAX as f64,
                        _ => 1.,
                    }
                };
                v[*i] = (value / scale) as f32;
            }
        }
        surface.positions.push([v[0], v[1], v[2]]);
        if colors {
            surface.colors.push([v[8], v[9], v[10], v[11]]);
        }
        if normals {
            surface.normals.push([v[3], v[4], v[5]]);
        }
        if uvs {
            surface.uvs.push([v[6], 1.0 - v[7]]);
        }
    }
    Ok(())
}

fn read_faces(values: &mut Values, element: &Element, surface: &mut Surface) -> Result<(), String> {
    const DAMAGED: &str = "This PLY file ends too early or has a damaged face.";
    let is_corners = |p: &Property| {
        p.list.is_some() && [&b"vertex_indices"[..], b"vertex_index"].contains(&&p.name[..])
    };
    if !element.properties.iter().any(is_corners) {
        return Err("This PLY file has faces without corners.".into());
    }
    // Every face needs at least the list length and three indices.
    if !values.fits(element.count.saturating_mul(4), 1) {
        return Err(DAMAGED.into());
    }
    let shortage = |e| format!("Not enough memory for the PLY faces. {e}");
    let minimum = surface.triangles.len().saturating_add(element.count);
    check_indices(0, minimum)?;
    room_for(surface.positions.len(), minimum)?;
    surface
        .triangles
        .try_reserve_exact(element.count)
        .map_err(shortage)?;
    let mut face: Vec<u32> = Vec::new();
    let mut at: Vec<Vec3> = Vec::new();
    for _ in 0..element.count {
        for p in &element.properties {
            let length = match p.list {
                Some(kind) => values.index(kind).ok_or(DAMAGED)?,
                None => 1,
            };
            if !is_corners(p) {
                for _ in 0..length {
                    values.next(p.kind).ok_or(DAMAGED)?;
                }
                continue;
            }
            if length < 3 || !values.fits(length, p.kind.size()) {
                return Err(DAMAGED.into());
            }
            let extra = length - 2;
            let count = surface.triangles.len().saturating_add(extra);
            check_indices(0, count)?;
            if count > surface.triangles.capacity() {
                room_for(surface.positions.len(), count)?;
                surface.triangles.try_reserve(extra).map_err(shortage)?;
            }
            face.clear();
            at.clear();
            if length > face.capacity() || length > at.capacity() {
                let per_corner = size_of::<u32>() + size_of::<Vec3>();
                super::check_memory(length as u64 * per_corner as u64)?;
                face.try_reserve_exact(length).map_err(shortage)?;
                at.try_reserve_exact(length).map_err(shortage)?;
            }
            for _ in 0..length {
                let corner = values.index(p.kind).ok_or(DAMAGED)?;
                let place = surface
                    .positions
                    .get(corner)
                    .ok_or("This PLY file has a face with a missing vertex.")?;
                face.push(corner as u32);
                at.push(Vec3::from(*place));
            }
            triangulate(&at, |t| surface.triangles.push(t.map(|i| face[i])))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "element vertex 4\nproperty float x\nproperty double y\nproperty float z\n\
        property uchar red\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n";
    const CORNERS: [[f32; 3]; 4] = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];

    fn binary(big: bool) -> Vec<u8> {
        let kind = if big { "big" } else { "little" };
        let mut bytes = format!("ply\nformat binary_{kind}_endian 1.0\n{HEAD}").into_bytes();
        for [x, y, z] in CORNERS {
            if big {
                bytes.extend(x.to_be_bytes());
                bytes.extend((y as f64).to_be_bytes());
                bytes.extend(z.to_be_bytes());
            } else {
                bytes.extend(x.to_le_bytes());
                bytes.extend((y as f64).to_le_bytes());
                bytes.extend(z.to_le_bytes());
            }
            bytes.push(200);
        }
        bytes.push(4);
        for i in 0..4i32 {
            bytes.extend(if big {
                i.to_be_bytes()
            } else {
                i.to_le_bytes()
            });
        }
        bytes
    }

    #[test]
    fn every_encoding_gives_the_same_faces() {
        let mut text = format!("ply\nformat ascii 1.0\ncomment made by hand\n{HEAD}");
        for [x, y, z] in CORNERS {
            text += &format!("{x} {y} {z} 200\n");
        }
        text += "4 0 1 2 3\n";
        for bytes in [text.into_bytes(), binary(false), binary(true)] {
            let draft = read(&bytes, "scan").unwrap();
            let surface = &draft.parts[0].surface;
            assert_eq!(surface.positions, CORNERS);
            assert_eq!(surface.triangles, [[0, 1, 2], [0, 2, 3]]);
            assert_eq!(draft.notes.len(), 1, "colours are mentioned");
        }
    }

    #[test]
    fn malformed_face_counts_and_indices_never_truncate_or_wrap() {
        let mut text = format!("ply\nformat ascii 1.0\n{HEAD}");
        for [x, y, z] in CORNERS {
            text += &format!("{x} {y} {z} 200\n");
        }
        for face in [
            "4.5 0 1 2 3",
            "-1",
            "4294967295 0",
            "4 0 1.25 2 3",
            "4 0 1.00000000000000000001 2 3",
            "4.0000000000000000001 0 1 2 3",
            "4 0 1e0 2 3",
            "4 0 -1 2 3",
            "4 0 NaN 2 3",
            "4 0 inf 2 3",
        ] {
            assert!(
                read(format!("{text}{face}\n").as_bytes(), "").is_err(),
                "{face}"
            );
        }
    }

    #[test]
    fn damaged_files_are_refused() {
        let good = binary(false);
        for cut in [0, 3, 40, good.len() - 20, good.len() - 1] {
            assert!(read(&good[..cut], "").is_err(), "{cut}");
        }
        let mut wrong = good.clone();
        let last = wrong.len() - 4;
        wrong[last] = 77;
        assert!(read(&wrong, "").unwrap_err().contains("missing vertex"));
        let huge = "ply\nformat ascii 1.0\nelement nothing 99999999999\nelement vertex \
                    99999999999\nproperty float x\nproperty float y\nproperty float z\nend_header\n";
        assert!(read(huge.as_bytes(), "").is_err());
        let points = "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\n\
                      property float y\nproperty float z\nend_header\n1 2 3\n";
        assert!(
            read(points.as_bytes(), "")
                .unwrap_err()
                .contains("no faces")
        );
    }
}
