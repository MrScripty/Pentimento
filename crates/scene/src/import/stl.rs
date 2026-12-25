//! STL files: loose triangles, as printers and CAD programs use them.

use super::surface::Surface;
use super::text::{number, words};
use super::{Draft, MOST, Part, room_for, too_large, upright};
use rayon::prelude::*;

const HEADER: usize = 84;
const RECORD: usize = 50;

pub(super) fn read(bytes: &[u8], name: &str) -> Result<Draft<'static>, String> {
    let count = bytes
        .get(80..HEADER)
        .map(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize);
    // Some programs begin binary files with the word that marks text.
    let binary = count.filter(|n| bytes.len() == HEADER + n * RECORD);
    let solids = match binary {
        Some(count) => vec![(name.to_owned(), read_binary(bytes, count)?)],
        None if bytes.trim_ascii_start().starts_with(b"solid") => read_text(bytes, name)?,
        None => return Err("This STL file is damaged or incomplete.".into()),
    };
    let parts = solids.into_iter().map(|(name, positions)| Part {
        name,
        place: upright(),
        surface: Surface {
            triangles: (0..positions.len() as u32 / 3)
                .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
                .collect(),
            positions,
            ..Default::default()
        },
        material: None,
    });
    Ok(Draft {
        parts: parts.collect(),
        ..Default::default()
    })
}

fn read_binary(bytes: &[u8], count: usize) -> Result<Vec<[f32; 3]>, String> {
    room_for(count.saturating_mul(3), count)?;
    let corner = |record: &[u8], at: usize| {
        [0, 4, 8].map(|i| {
            let at = 12 + at * 12 + i;
            f32::from_le_bytes(record[at..at + 4].try_into().unwrap())
        })
    };
    let records = bytes[HEADER..].par_chunks_exact(RECORD);
    Ok(records
        .flat_map_iter(|record| (0..3).map(move |i| corner(record, i)))
        .collect())
}

type Solid = (String, Vec<[f32; 3]>);

fn read_text(bytes: &[u8], name: &str) -> Result<Vec<Solid>, String> {
    // A facet takes about 200 letters, and hardly less than 100.
    room_for(bytes.len() / 100 * 3, bytes.len() / 100)?;
    let mut solids: Vec<Solid> = Vec::new();
    // Corners of the triangle being read.
    let mut open = Vec::new();
    let mut total = 0;
    for line in bytes.split(|c| *c == b'\n') {
        let mut words = words(line);
        match words.next() {
            Some(b"solid") => {
                let own = words.map(String::from_utf8_lossy).collect::<Vec<_>>();
                let own = own.join(" ");
                let own = if own.is_empty() { name.into() } else { own };
                solids.push((own, Vec::new()));
            }
            Some(b"vertex") => {
                let mut value = || words.next().and_then(number);
                match (value(), value(), value()) {
                    (Some(x), Some(y), Some(z)) => open.push([x, y, z]),
                    _ => return Err("This STL file has a damaged corner.".into()),
                }
            }
            Some(b"endloop") => {
                let (Some((_, corners)), 3) = (solids.last_mut(), open.len()) else {
                    return Err("This STL file has a facet that is no triangle.".into());
                };
                corners.append(&mut open);
                total += 1;
                if total > MOST {
                    return Err(too_large());
                }
            }
            _ => {}
        }
    }
    if !open.is_empty() {
        return Err("This STL file ends too early.".into());
    }
    Ok(solids)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn binary(triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
        let mut bytes = b"solid but binary".to_vec();
        bytes.resize(80, 0);
        bytes.extend((triangles.len() as u32).to_le_bytes());
        for t in triangles {
            bytes.extend([0; 12]);
            for v in t.as_flattened() {
                bytes.extend(v.to_le_bytes());
            }
            bytes.extend([0; 2]);
        }
        bytes
    }

    #[test]
    fn both_kinds_of_file_give_the_same_corners() {
        let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.5, -2.0]];
        let file = read(&binary(&[corners]), "part").unwrap();
        assert_eq!(file.parts[0].name, "part");
        assert_eq!(file.parts[0].surface.positions, corners);
        let text = "solid left wing\n facet normal 0 0 1\n  outer loop\n   vertex 0 0 0\r\n   \
                    vertex 1e0 0 0\n   vertex 0 1.5 -2\n  endloop\n endfacet\nendsolid\n\
                    solid\nendsolid";
        let file = read(text.as_bytes(), "part").unwrap();
        assert_eq!(file.parts[0].name, "left wing");
        assert_eq!(file.parts[0].surface.positions, corners);
        assert_eq!(file.parts[1].name, "part");
    }

    #[test]
    fn damaged_files_are_refused() {
        let mut cut = binary(&[[[0.0; 3]; 3]; 4]);
        cut.truncate(cut.len() - 1);
        cut[0] = 0;
        assert!(read(&cut, "").is_err());
        assert!(read(b"", "").is_err());
        assert!(read(&[0; 84][..83], "").is_err());
        for text in [
            "solid\nvertex 0 0\n",
            "solid\nvertex 0 0 0\nvertex 0 0 0\nendloop",
            "solid\nvertex 0 0 0\n",
            "solid\nvertex a b c\n",
        ] {
            assert!(read(text.as_bytes(), "").is_err(), "{text}");
        }
    }
}
