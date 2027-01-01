//! Cryptomatte 1.2.0. Six ranks in three full-float RGBA layers per type.
//! <https://github.com/Psyop/Cryptomatte/blob/master/specification/cryptomatte_specification.pdf>
use exr::prelude::{AnyChannel, AttributeValue, FlatSamples, LayerAttributes, Text};
use std::collections::BTreeMap;

const RANKS: usize = 6;
const PLANES: usize = 2 * RANKS;

/// Names are resolved before rendering. No strings or hashes are needed on rays.
pub(crate) struct MatteNames {
    layers: [Matte; 3],
}

struct Matte {
    name: &'static str,
    prefix: String,
    /// Converted float bits indexed by the renderer's geometry index.
    ids: Vec<u32>,
    manifest: Text,
}

impl MatteNames {
    pub(crate) fn new(objects: &[(String, String, String)]) -> Result<Self, String> {
        Ok(Self {
            layers: [
                Matte::new("CryptoObject", objects.iter().map(|o| o.0.as_str()))?,
                Matte::new("CryptoMaterial", objects.iter().map(|o| o.1.as_str()))?,
                Matte::new("CryptoAsset", objects.iter().map(|o| o.2.as_str()))?,
            ],
        })
    }

    /// Coverages have already been divided by the total camera sample count,
    /// including misses. Keep uncovered regions and discarded ranks transparent.
    pub(crate) fn append<I: Iterator<Item = (u32, f32)>>(
        &self,
        count: usize,
        pixel: impl Fn(usize) -> I,
        channels: &mut Vec<AnyChannel<FlatSamples>>,
        attributes: &mut LayerAttributes,
    ) -> Result<(), String> {
        let bytes = count
            .checked_mul(size_of::<f32>() * PLANES * self.layers.len())
            .ok_or("Cryptomatte image size overflow")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let mut added = Vec::with_capacity(PLANES * self.layers.len());
        for layer in &self.layers {
            layer.channels(count, &pixel, &mut added)?;
        }
        for layer in &self.layers {
            layer.metadata(attributes);
        }
        channels.extend(added);
        Ok(())
    }
}

impl Matte {
    fn new<'a>(
        name: &'static str,
        names: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<Self, String> {
        let mut ids = Vec::new();
        ids.try_reserve_exact(names.len())
            .map_err(|e| e.to_string())?;
        let mut unique = BTreeMap::new();
        for label in names {
            let id = float_bits(murmur(label)?);
            if let Some(previous) = unique.insert(id, label)
                && previous != label
            {
                return Err(format!(
                    "{name} ID collision between {previous:?} and {label:?}"
                ));
            }
            ids.push(id);
        }
        let manifest: BTreeMap<_, _> = unique
            .into_iter()
            .map(|(id, label)| (label, format!("{id:08x}")))
            .collect();
        let json = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
        i32::try_from(json.len()).map_err(|_| "Cryptomatte manifest exceeds EXR attribute size")?;
        // EXR Text::from(&str) converts each code point to one byte. Preserve
        // the JSON serializer's UTF-8 bytes directly, including escaped names.
        let manifest = Text::from_bytes_unchecked(json.into());
        let prefix = format!("cryptomatte/{:07x}", murmur(name)? >> 4);
        Ok(Self {
            name,
            prefix,
            ids,
            manifest,
        })
    }

    fn metadata(&self, attributes: &mut LayerAttributes) {
        for (suffix, value) in [
            ("name", Text::from(self.name)),
            ("hash", Text::from("MurmurHash3_32")),
            ("conversion", Text::from("uint32_to_float32")),
            ("manifest", self.manifest.clone()),
        ] {
            let key = format!("{}/{suffix}", self.prefix);
            attributes
                .other
                .insert(Text::from(key.as_str()), AttributeValue::Text(value));
        }
    }

    fn channels<I: Iterator<Item = (u32, f32)>>(
        &self,
        count: usize,
        pixel: impl Fn(usize) -> I,
        channels: &mut Vec<AnyChannel<FlatSamples>>,
    ) -> Result<(), String> {
        let mut planes: [Vec<f32>; PLANES] = std::array::from_fn(|_| Vec::new());
        for plane in &mut planes {
            plane
                .try_reserve_exact(count)
                .map_err(|e| format!("Cannot allocate Cryptomatte plane: {e}"))?;
            plane.resize(count, 0.);
        }

        // Reuse one list for the entire image. Aggregate all contributions
        // before truncation so a material on many small objects can rank first.
        let mut ranks = Vec::new();
        for (i, contributions) in (0..count).map(pixel).enumerate() {
            ranks.clear();
            let mut total = 0.;
            for (object, weight) in contributions {
                let id = self
                    .ids
                    .get(object as usize)
                    .ok_or("Invalid Cryptomatte object index")?;
                if !(0. ..=1.).contains(&weight) {
                    return Err("Invalid Cryptomatte coverage".into());
                }
                if weight > 0. {
                    ranks.push((*id, f64::from(weight)));
                    total += f64::from(weight);
                }
            }
            // Allow for rounding when normalizing individual f32 coverages.
            if total > 1. + f64::from(f32::EPSILON) {
                return Err("Cryptomatte coverage exceeds one".into());
            }
            ranks.sort_unstable_by_key(|&(id, _)| id);
            ranks.dedup_by(|next, prev| {
                if next.0 != prev.0 {
                    return false;
                }
                prev.1 += next.1;
                true
            });
            ranks.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            for (rank, &(id, weight)) in ranks.iter().take(RANKS).enumerate() {
                planes[2 * rank][i] = f32::from_bits(id);
                planes[2 * rank + 1][i] = weight.min(1.) as f32;
            }
        }
        for (index, plane) in planes.into_iter().enumerate() {
            let component = ['R', 'G', 'B', 'A'][index % 4];
            let name = format!("{}{:02}.{component}", self.name, index / 4);
            channels.push(AnyChannel::new(name.as_str(), FlatSamples::F32(plane)));
        }
        Ok(())
    }
}

/// Keep IDs normalized and finite while preserving sign and all mantissa bits.
fn float_bits(hash: u32) -> u32 {
    match (hash >> 23) & 0xff {
        0 | 255 => hash ^ (1 << 23),
        _ => hash,
    }
}

/// MurmurHash3_x86_32, seed zero, little-endian, modulo 2^32.
/// <https://github.com/aappleby/smhasher/blob/master/src/MurmurHash3.cpp>
fn murmur(name: &str) -> Result<u32, String> {
    let len = u32::try_from(name.len()).map_err(|_| "Cryptomatte name too long")?;
    let mix = |word: u32| {
        word.wrapping_mul(0xcc9e_2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b87_3593)
    };
    let mut h = 0u32;
    let (blocks, tail) = name.as_bytes().as_chunks::<4>();
    for &block in blocks {
        h ^= mix(u32::from_le_bytes(block));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    let mut last = [0; 4];
    last[..tail.len()].copy_from_slice(tail);
    h ^= mix(u32::from_le_bytes(last)) ^ len;
    h = (h ^ (h >> 16)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    Ok(h ^ (h >> 16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use exr::prelude::{
        AnyChannels, Encoding, Image, Layer, ReadChannels, ReadLayers, WritableImage, read,
    };
    use std::io::Cursor;

    #[test]
    fn cryptomatte_reference_vectors() {
        // Cryptomatte 1.2.0 manifest and UTF-8 examples, pages 3 and 7.
        assert_eq!(murmur("torus").unwrap(), 4_053_562_365);
        assert_eq!(murmur("равнина").unwrap(), 2_518_896_926);
        assert_eq!(murmur("bunny").unwrap(), 0x1385_1a76);
        assert_eq!(murmur("default").unwrap(), 0x42c9_679f);
        assert_eq!(murmur("bunny_porcelain_mat").unwrap(), 0xb24b_26d4);
        // Additional MurmurHash3 values from imurmurhash, seed zero.
        assert_eq!(float_bits(murmur("box26").unwrap()), 0x0099_dc55);
        assert_eq!(float_bits(murmur("box390").unwrap()), 0xff04_ac3a);
    }

    #[test]
    fn exr_preserves_ids_manifests_grouping_and_partial_coverage() {
        let objects = ["box26", "bunny", "c", "d", "e", "равнина", "torus"].map(|name| {
            let material = if matches!(name, "box26" | "torus") {
                "bunny"
            } else {
                "default"
            };
            (name.into(), material.into(), "bunny_porcelain_mat".into())
        });
        let names = MatteNames::new(&objects).unwrap();
        let pixels = [
            (0..7).map(|i| (i, (i + 1) as f32 / 32.)).collect(),
            vec![(0, 0.25), (0, 0.25)],
            Vec::new(),
        ];
        let mut attrs = LayerAttributes::default();
        let mut channels = vec![AnyChannel::new("R", FlatSamples::F32(vec![0.75; 3]))];
        names
            .append(
                pixels.len(),
                |i| pixels[i].iter().copied(),
                &mut channels,
                &mut attrs,
            )
            .unwrap();
        let layer = Layer::new(
            (3, 1),
            attrs,
            Encoding::SMALL_LOSSLESS,
            AnyChannels::sort(channels.into()),
        );
        let mut bytes = Cursor::new(Vec::new());
        Image::from_layer(layer)
            .write()
            .to_buffered(&mut bytes)
            .unwrap();
        bytes.set_position(0);
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(bytes)
            .unwrap();
        let layer = &image.layer_data;
        assert_eq!(layer.channel_data.list.len(), 37);
        let value = |name: &str, i: usize| {
            let channel = layer
                .channel_data
                .list
                .iter()
                .find(|c| c.name.as_slice() == name.as_bytes())
                .unwrap();
            let FlatSamples::F32(values) = &channel.sample_data else {
                panic!("Expected full precision")
            };
            values[i]
        };
        assert_eq!(value("R", 0), 0.75);
        assert_eq!(value("CryptoObject00.R", 0).to_bits(), 4_053_562_365);
        assert_eq!(value("CryptoObject00.G", 0), 7. / 32.);
        assert_eq!(value("CryptoObject00.B", 0).to_bits(), 2_518_896_926);
        assert_eq!(value("CryptoObject00.A", 0), 6. / 32.);
        assert_eq!(value("CryptoObject02.B", 0).to_bits(), 0x1385_1a76);
        assert_eq!(value("CryptoObject02.A", 0), 2. / 32.);
        // The seventh object's contribution still belongs in both groups.
        assert_eq!(value("CryptoMaterial00.R", 0).to_bits(), 0x42c9_679f);
        assert_eq!(value("CryptoMaterial00.G", 0), 20. / 32.);
        assert_eq!(value("CryptoMaterial00.A", 0), 8. / 32.);
        assert_eq!(value("CryptoAsset00.R", 0).to_bits(), 0xb24b_26d4);
        assert_eq!(value("CryptoAsset00.G", 0), 28. / 32.);
        assert_eq!(value("CryptoObject00.R", 1).to_bits(), 0x0099_dc55);
        assert_eq!(value("CryptoObject00.G", 1), 0.5);
        assert_eq!(value("CryptoObject00.B", 1), 0.);
        assert_eq!(value("CryptoObject00.R", 2), 0.);
        assert_eq!(value("CryptoObject00.G", 2), 0.);

        for (key, name, example, id) in [
            ("3ae39a5", "CryptoObject", "равнина", "9623511e"),
            ("be359d6", "CryptoMaterial", "default", "42c9679f"),
            ("f42029d", "CryptoAsset", "bunny_porcelain_mat", "b24b26d4"),
        ] {
            let field = |suffix: &str| {
                let key = format!("cryptomatte/{key}/{suffix}");
                let AttributeValue::Text(text) = &layer.attributes.other[key.as_bytes()] else {
                    panic!("Expected text metadata")
                };
                std::str::from_utf8(text.as_slice()).unwrap()
            };
            assert_eq!(field("name"), name);
            assert_eq!(field("hash"), "MurmurHash3_32");
            assert_eq!(field("conversion"), "uint32_to_float32");
            let manifest: BTreeMap<String, String> =
                serde_json::from_str(field("manifest")).unwrap();
            assert_eq!(manifest[example], id);
            if name == "CryptoObject" {
                assert_eq!(manifest["box26"], "0099dc55");
            }
        }
    }

    #[test]
    fn malformed_coverage_does_not_publish_partial_layers() {
        let names = MatteNames::new(&[("x".into(), "y".into(), "z".into())]).unwrap();
        for (pixel, expected) in [
            (vec![(1, 1.)], "Invalid Cryptomatte object index"),
            (vec![(0, f32::NAN)], "Invalid Cryptomatte coverage"),
            (vec![(0, 0.8), (0, 0.4)], "Cryptomatte coverage exceeds one"),
        ] {
            let mut attrs = LayerAttributes::default();
            let mut channels = Vec::new();
            let error = names
                .append(1, |_| pixel.iter().copied(), &mut channels, &mut attrs)
                .unwrap_err();
            assert_eq!(error, expected);
            assert!(channels.is_empty() && attrs.other.is_empty());
        }
    }
}
