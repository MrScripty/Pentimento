//! Wavefront OBJ files. Large files are read in pieces by all processors.

use super::mtl::{self, Library};
use super::polygon::triangulate;
use super::source::Source;
use super::surface::Surface;
use super::text::{number, pieces, words};
use super::{Draft, MOST_TRIANGLES, MOST_VERTICES, Part, too_large};
use bevy::prelude::*;
use rayon::prelude::*;
use std::collections::HashMap;

/// Text read by one task.
const PIECE: usize = 1 << 20;
/// Faces cut into triangles by one task.
const FACES: usize = 1 << 14;
/// A texture coordinate or normal that a corner does not have.
const NONE: i32 = i32::MIN;

enum Change {
    Object(String),
    Group(String),
    Material(String),
}

/// One piece of the file. Numbers of corners count from zero over the whole file.
#[derive(Default)]
struct Piece {
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    normals: Vec<[f32; 3]>,
    /// Position, texture coordinate and normal of each corner.
    corners: Vec<[i32; 3]>,
    /// Corners and which of their numbers count from the start of this piece.
    relative: Vec<(u32, u8)>,
    /// Where the corners of each face end.
    faces: Vec<u32>,
    /// Changes that begin at a face.
    changes: Vec<(u32, Change)>,
    libraries: Vec<String>,
    colored: bool,
}

fn numbers<'a, const N: usize>(mut words: impl Iterator<Item = &'a [u8]>) -> Option<[f32; N]> {
    let mut values = [0.0; N];
    for value in &mut values {
        *value = number(words.next()?)?;
    }
    Some(values)
}

fn integer(word: &[u8]) -> Option<i32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

impl Piece {
    fn read(text: &[u8]) -> Result<Self, String> {
        let mut piece = Self::default();
        for line in text.split(|c| *c == b'\n') {
            if piece.line(line).is_none() {
                let line = String::from_utf8_lossy(&line[..line.len().min(60)]);
                let line = line.trim();
                return Err(format!("This OBJ file has a damaged line: {line:?}."));
            }
        }
        Ok(piece)
    }

    fn line(&mut self, line: &[u8]) -> Option<()> {
        let mut words = words(line);
        let Some(first) = words.next() else {
            return Some(());
        };
        let name = |line: &[u8]| {
            let rest = line.trim_ascii_start().get(first.len()..);
            let rest = rest.unwrap_or_default().trim_ascii();
            String::from_utf8_lossy(rest).into_owned()
        };
        let face = self.faces.len() as u32;
        match first {
            b"v" => {
                self.positions.push(numbers(&mut words)?);
                self.colored |= words.count() >= 3;
            }
            b"vt" => {
                let u = number(words.next()?)?;
                // The second number is optional.
                let v = words.next().map_or(Some(0.0), number)?;
                self.uvs.push([u, 1.0 - v]);
            }
            b"vn" => self.normals.push(numbers(words)?),
            b"f" => {
                for corner in words {
                    self.corner(corner)?;
                }
                self.faces.push(self.corners.len() as u32);
            }
            b"o" => self.changes.push((face, Change::Object(name(line)))),
            b"g" => self.changes.push((face, Change::Group(name(line)))),
            b"usemtl" => self.changes.push((face, Change::Material(name(line)))),
            b"mtllib" => self.libraries.push(name(line)),
            _ => {}
        }
        Some(())
    }

    fn corner(&mut self, word: &[u8]) -> Option<()> {
        let mut corner = [NONE; 3];
        let counts = [self.positions.len(), self.uvs.len(), self.normals.len()];
        for (i, part) in word.split(|c| *c == b'/').enumerate() {
            if part.is_empty() && i > 0 {
                continue;
            }
            let value = integer(part)?;
            *corner.get_mut(i)? = match value {
                0 | NONE => return None,
                1.. => value - 1,
                _ => {
                    self.relative.push((self.corners.len() as u32, i as u8));
                    i32::try_from(counts[i]).ok()?.checked_add(value)?
                }
            };
        }
        self.corners.push(corner);
        Some(())
    }
}

/// Faces of one piece that belong together.
struct Run {
    piece: usize,
    faces: std::ops::Range<usize>,
}

pub(super) fn read(bytes: &[u8], source: &Source, name: &str) -> Result<Draft<'static>, String> {
    // A backslash at the end of a line continues it.
    let joined = bytes
        .par_windows(2)
        .any(|w| w == b"\\\n")
        .then(|| join_lines(bytes));
    let bytes = joined.as_deref().unwrap_or(bytes);
    let mut read = pieces(bytes, PIECE)
        .into_par_iter()
        .map(Piece::read)
        .collect::<Result<Vec<_>, _>>()?;
    number_corners(&mut read)?;

    let mut draft = Draft::default();
    let mut library = Library::default();
    for file in read.iter().flat_map(|p| &p.libraries) {
        match source.read_image(file) {
            Ok(text) => library.read(&text),
            Err(problem) => draft.note(problem),
        }
    }
    if read.iter().any(|p| p.colored) {
        draft.note(super::VERTEX_COLORS);
    }
    let groups = groups(&read, name);
    let mut materials: HashMap<&str, Option<usize>> = HashMap::new();
    for (_, material, _) in &groups {
        if let Some(material) = material {
            materials.entry(*material).or_insert_with(|| {
                library
                    .get(material)
                    .map(|m| mtl::add(&mut draft, m, source))
            });
        }
    }
    let mut file = Joined::new(&read);
    for (name, material, runs) in &groups {
        draft.parts.push(Part {
            name: (*name).to_owned(),
            place: Mat4::IDENTITY,
            surface: file.surface(runs)?,
            material: material.and_then(|m| materials[m]),
        });
    }
    Ok(draft)
}

fn join_lines(bytes: &[u8]) -> Vec<u8> {
    let mut joined = bytes.to_vec();
    for i in 1..joined.len() {
        if joined[i - 1] == b'\\' && joined[i] == b'\n' {
            joined[i - 1..=i].fill(b' ');
        }
    }
    joined
}

/// Make all corners count from the start of the file, and check them.
fn number_corners(pieces: &mut [Piece]) -> Result<(), String> {
    let mut starts = Vec::with_capacity(pieces.len());
    let mut total = [0usize; 3];
    let mut triangles = 0;
    for piece in &*pieces {
        starts.push(total);
        total[0] += piece.positions.len();
        total[1] += piece.uvs.len();
        total[2] += piece.normals.len();
        triangles += piece.corners.len().saturating_sub(piece.faces.len() * 2);
    }
    if triangles > MOST_TRIANGLES || total.iter().any(|n| *n > MOST_VERTICES) {
        return Err(too_large());
    }
    let sound = pieces.par_iter_mut().zip(starts).all(|(piece, start)| {
        for (corner, i) in &piece.relative {
            // Both numbers are below the limit on vertices, or fail the check.
            let value = &mut piece.corners[*corner as usize][*i as usize];
            *value = value.saturating_add(start[*i as usize] as i32);
        }
        piece.corners.iter().all(|corner| {
            (0..total[0] as i32).contains(&corner[0])
                && (1..3).all(|i| corner[i] == NONE || (0..total[i] as i32).contains(&corner[i]))
        })
    });
    if sound {
        Ok(())
    } else {
        Err("The model refers to vertices it does not have.".into())
    }
}

type Group<'a> = (&'a str, Option<&'a str>, Vec<Run>);

/// The faces of each object and material, in the order of the file.
fn groups<'a>(pieces: &'a [Piece], file: &'a str) -> Vec<Group<'a>> {
    let changes = || pieces.iter().flat_map(|p| &p.changes);
    // Groups name parts of an object, so they only count without objects.
    let objects = changes().any(|(_, c)| matches!(c, Change::Object(_)));
    let mut groups: Vec<Group> = Vec::new();
    let mut known: HashMap<(&str, Option<&str>), usize> = HashMap::new();
    let (mut name, mut material) = (file, None);
    for (i, piece) in pieces.iter().enumerate() {
        let mut from = 0;
        let mut add = |name, material, faces: std::ops::Range<usize>| {
            if faces.is_empty() {
                return;
            }
            let at = *known.entry((name, material)).or_insert_with(|| {
                groups.push((name, material, Vec::new()));
                groups.len() - 1
            });
            groups[at].2.push(Run { piece: i, faces });
        };
        for (face, change) in &piece.changes {
            add(name, material, from..*face as usize);
            from = *face as usize;
            match change {
                Change::Object(n) => name = if n.is_empty() { file } else { n },
                Change::Group(n) if !objects => name = if n.is_empty() { file } else { n },
                Change::Group(_) => {}
                Change::Material(m) => material = Some(&m[..]),
            }
        }
        add(name, material, from..piece.faces.len());
    }
    groups
}

/// The vertex data of all pieces, and room to number the vertices of a part.
struct Joined<'a> {
    pieces: &'a [Piece],
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    normals: Vec<[f32; 3]>,
    /// The last vertex made at each position.
    last: Vec<u32>,
}

const EMPTY: u32 = u32::MAX;
/// Vertices at one position that are compared before another one is made.
const MOST_COMPARED: usize = 256;

impl<'a> Joined<'a> {
    fn new(pieces: &'a [Piece]) -> Self {
        fn join<T: Copy>(parts: impl Iterator<Item = impl AsRef<[T]>>) -> Vec<T> {
            let mut all = Vec::new();
            parts.for_each(|part| all.extend_from_slice(part.as_ref()));
            all
        }
        let positions = join(pieces.iter().map(|p| &p.positions));
        Self {
            pieces,
            last: vec![EMPTY; positions.len()],
            positions,
            uvs: join(pieces.iter().map(|p| &p.uvs)),
            normals: join(pieces.iter().map(|p| &p.normals)),
        }
    }

    /// The triangles of some faces, corner by corner.
    fn triangles(&self, runs: &[Run]) -> Vec<[[i32; 3]; 3]> {
        let parts: Vec<_> = runs
            .iter()
            .flat_map(|run| {
                let part = |from| (run.piece, from..run.faces.end.min(from + FACES));
                run.faces.clone().step_by(FACES).map(part)
            })
            .collect();
        let cut = |(piece, faces): (usize, std::ops::Range<usize>)| {
            let piece = &self.pieces[piece];
            let mut triangles = Vec::with_capacity(faces.len() * 2);
            let mut at = Vec::new();
            for face in faces {
                let start = face.checked_sub(1).map_or(0, |f| piece.faces[f]) as usize;
                let corners = &piece.corners[start..piece.faces[face] as usize];
                let place = |c: &[i32; 3]| Vec3::from(self.positions[c[0] as usize]);
                at.clear();
                at.extend(corners.iter().map(place));
                triangulate(&at, |t| triangles.push(t.map(|i| corners[i])));
            }
            triangles
        };
        parts.into_par_iter().flat_map_iter(cut).collect()
    }

    fn surface(&mut self, runs: &[Run]) -> Result<Surface, String> {
        let triangles = self.triangles(runs);
        let corners = triangles.as_flattened();
        let has = |i: usize| corners.par_iter().any(|c| c[i] != NONE);
        let textured = has(1);
        let shaded = !corners.is_empty() && corners.par_iter().all(|c| c[2] != NONE);
        let mut surface = Surface::default();
        // The vertex made before another one at the same position.
        let mut before: Vec<u32> = Vec::new();
        let mut indices = Vec::with_capacity(corners.len());
        for corner in corners {
            let p = corner[0] as usize;
            let value = |i: usize| (corner[i] != NONE).then_some(corner[i] as usize);
            let uv = value(1)
                .filter(|_| textured)
                .map_or([0.0; 2], |i| self.uvs[i]);
            let normal = value(2)
                .filter(|_| shaded)
                .map_or([0.0; 3], |i| self.normals[i]);
            // Exporters often repeat equal values under different numbers.
            let mut vertex = self.last[p];
            let mut looked_at = 0;
            while vertex != EMPTY {
                let v = vertex as usize;
                looked_at += 1;
                if looked_at > MOST_COMPARED {
                    vertex = EMPTY;
                    break;
                }
                if (!textured || surface.uvs[v] == uv) && (!shaded || surface.normals[v] == normal)
                {
                    break;
                }
                vertex = before[v];
            }
            if vertex == EMPTY {
                vertex = surface.positions.len() as u32;
                surface.positions.push(self.positions[p]);
                if textured {
                    surface.uvs.push(uv);
                }
                if shaded {
                    surface.normals.push(normal);
                }
                before.push(self.last[p]);
                self.last[p] = vertex;
            }
            indices.push(vertex);
        }
        for corner in corners {
            self.last[corner[0] as usize] = EMPTY;
        }
        surface.triangles = indices.as_chunks::<3>().0.to_vec();
        Ok(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Folder;
    use super::*;

    fn parse(text: &str) -> Result<Draft<'static>, String> {
        let folder = Folder::new();
        let path = folder.0.join("model.obj");
        std::fs::write(&path, text).unwrap();
        let (source, bytes) = Source::open(&path)?;
        read(&bytes, &source, "model")
    }

    #[test]
    fn objects_and_materials_become_parts_with_shared_corners() {
        let text = "mtllib none.mtl\no body\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\n\
                    vt 1 1\nvt 0 1\nvn 0 0 1\nvn 0.0 0.0 1.0\nusemtl red\nf 1/1/1 2/2/1 3/3/1\n\
                    f 1/1/2 3/3/2 4/4/2\nusemtl blue\nf -4/-4/-2 -3/-3/-2 \\\n -2/-2/-2 -1/-1/-2\n\
                    o lid\nf 1 2 4\n";
        let draft = parse(text).unwrap();
        let names: Vec<_> = draft.parts.iter().map(|p| &p.name[..]).collect();
        assert_eq!(names, ["body", "body", "lid"]);
        let red = &draft.parts[0].surface;
        assert_eq!(red.positions.len(), 4, "equal normals join the corners");
        assert_eq!(red.triangles, [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(red.uvs[2], [1.0, 0.0], "the image's top is zero");
        assert_eq!(draft.parts[1].surface.triangles.len(), 2);
        let lid = &draft.parts[2].surface;
        assert!(lid.uvs.is_empty() && lid.normals.is_empty());
        assert!(draft.notes[0].contains("missing"), "{:?}", draft.notes);
    }

    #[test]
    fn groups_name_parts_of_files_without_objects() {
        let corners = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
        let draft = parse(&format!("{corners}g left\nf 1 2 3\ng right arm\nf 1 3 2\n")).unwrap();
        let names: Vec<_> = draft.parts.iter().map(|p| &p.name[..]).collect();
        assert_eq!(names, ["left", "right arm"]);
        let draft = parse(&format!("{corners}g a\nf 1 2 3\ng b\nf 1 3 2\no x\n")).unwrap();
        assert_eq!(draft.parts.len(), 1);
        assert_eq!(draft.parts[0].name, "model");
    }

    #[test]
    fn damaged_faces_are_refused() {
        let corners = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
        for face in [
            "f 1 2 4",
            "f 1 2 0",
            "f 1 2 -4",
            "f 1/1 2/1 3/1",
            "f 1 2 x",
            "f 1/1/1/1 2 3",
            "f 1 2 99999999999",
            "f -2147483648 1 2",
            "v 1 2",
            "v 1 nothing 2",
        ] {
            assert!(parse(&format!("{corners}{face}\n")).is_err(), "{face}");
        }
        // Fewer than three corners make no face, which is harmless.
        assert!(parse(&format!("{corners}f 1 2\nf 1 2 3\n")).is_ok());
    }

    #[test]
    fn numbers_from_the_end_work_across_pieces_of_a_large_file() {
        let mut text = String::new();
        let row = 200;
        for i in 0..60_000 {
            text += &format!("v {} {} 0.123456789\n", i % row, i / row);
            if i >= row && i % row > 0 {
                text += &format!("f -1 -2 {} {}\n", i - row, i - row + 1);
            }
        }
        assert!(text.len() > PIECE * 2);
        let draft = parse(&text).unwrap();
        let surface = &draft.parts[0].surface;
        assert_eq!(surface.triangles.len(), 299 * 199 * 2);
        for t in &surface.triangles {
            let [a, b, c] = t.map(|v| Vec3::from(surface.positions[v as usize]));
            assert_eq!((b - a).cross(c - a).length(), 1.0);
        }
    }
}
