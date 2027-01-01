//! Redraw a detached material in a new sculpt atlas without changing its siblings.
use super::*;
use crate::{mesh_edit::detached::Moved, texture_sampling::Pixels};

impl ImageDocument {
    fn moved(&self, movement: &Moved, size: (u32, u32)) -> Self {
        let srgb = matches!(self.format, ImageFormat::Rgba8Srgb | ImageFormat::Bgra8Srgb);
        let image = Pixels {
            width: self.width,
            height: self.height,
            srgb,
            rgba: &self.data,
            half: matches!(self.format, ImageFormat::Rgba16Linear),
            repeats: self.repeats,
        };
        let data = if image.half {
            let sample = |uv: Vec2| {
                if uv.is_finite() {
                    crate::paint_pixels::encode(image.sample(uv).to_array())
                } else {
                    [0; 8]
                }
            };
            self.redraw(movement, size, sample)
        } else {
            self.redraw(movement, size, |uv: Vec2| {
                if !uv.is_finite() {
                    return [0; 4];
                }
                let v = image.sample(uv);
                let rgb = if srgb {
                    v.truncate().map(Srgba::gamma_function_inverse)
                } else {
                    v.truncate()
                };
                rgb.extend(v.w).to_array().map(|c| (c * 255.).round() as u8)
            })
        };
        Self {
            width: size.0,
            height: size.1,
            data: data.into(),
            format: self.format,
            repeats: self.repeats && matches!(movement, Moved::Few(_)),
        }
    }

    fn redraw<const N: usize>(
        &self,
        movement: &Moved,
        size: (u32, u32),
        sample: impl Fn(Vec2) -> [u8; N],
    ) -> Vec<u8> {
        match movement {
            Moved::All(_, places) => places.iter().copied().flat_map(sample).collect(),
            Moved::Few(moves) => {
                let (w, h) = size;
                let mut data: Vec<u8> = if (self.width, self.height) == size {
                    self.data.as_ref().clone()
                } else {
                    // A material map can use a different size from the paint atlas.
                    let extent = Vec2::new(w as f32, h as f32);
                    (0..h)
                        .flat_map(|y| (0..w).map(move |x| (x, y)))
                        .flat_map(|(x, y)| sample((Vec2::new(x as f32, y as f32) + 0.5) / extent))
                        .collect()
                };
                for &(index, uv) in moves {
                    let offset = index as usize * N;
                    data[offset..offset + N].copy_from_slice(&sample(uv));
                }
                data
            }
        }
    }
}
impl MaterialDocument {
    /// Restore just this material's textures into a temporary asset store.
    /// Unrelated project images may be much larger than the surface being edited.
    pub(crate) fn local_material(
        &self,
        textures: &[ImageDocument],
        images: &mut Assets<Image>,
    ) -> Result<StandardMaterial, String> {
        let mut material = self.clone();
        let mut local = HashMap::new();
        let mut handles = Vec::new();
        for index in material.texture_indices_mut() {
            if let Some(&i) = local.get(index) {
                *index = i;
                continue;
            }
            let next = handles.len() as u32;
            let image = textures
                .get(*index as usize)
                .ok_or("Missing material texture")?;
            handles.push(images.add(image.clone().restore()));
            local.insert(*index, next);
            *index = next;
        }
        Ok(material.restore(images, &handles))
    }

    /// The new textures belong to this surface alone. Existing indices are
    /// retained until publication reclaims any no longer in use.
    pub(crate) fn capture_local(
        material: &StandardMaterial,
        images: &Assets<Image>,
        textures: &mut Vec<ImageDocument>,
    ) -> Result<Self, String> {
        let mut table = TextureTable {
            documents: std::mem::take(textures),
            ..Default::default()
        };
        let count = table.documents.len();
        let captured = Self::capture(material, images, &mut table);
        if captured.is_err() {
            table.documents.truncate(count);
        }
        *textures = table.documents;
        captured
    }

    /// The base image lies under the object's paint, one source pixel per
    /// texel. Resizing this object must leave other texture users intact.
    pub(crate) fn resize_color(
        &mut self,
        textures: &[ImageDocument],
        (width, height): (u32, u32),
    ) -> Result<(), String> {
        if let Some(source) = self.color_image(textures) {
            let resized =
                crate::uv_layer_scene::resized_image(&source.clone().restore(), width, height)
                    .ok_or("Cannot resize the original base color image")?;
            self.texture = Some(ImageDocument::capture(&resized)?);
            self.more.color_texture = None;
        }
        Ok(())
    }

    pub(crate) fn texture_size(&self, textures: &[ImageDocument]) -> Option<(u32, u32)> {
        self.texture
            .iter()
            .chain(
                self.more
                    .textures()
                    .filter_map(|i| textures.get(i as usize)),
            )
            .map(|image| (image.width, image.height))
            .max_by_key(|&(w, h)| u64::from(w) * u64::from(h))
    }

    pub(crate) fn carry_textures(
        &mut self,
        textures: &mut Vec<ImageDocument>,
        movement: &Moved,
        size: (u32, u32),
    ) -> Result<(), String> {
        if let Some(image) = &mut self.texture {
            *image = image.moved(movement, size);
        }
        let mut done = std::collections::HashMap::new();
        for index in self.texture_indices_mut() {
            if let Some(&next) = done.get(index) {
                *index = next;
                continue;
            }
            let image = textures
                .get(*index as usize)
                .ok_or("Missing texture for this material")?;
            let next =
                u32::try_from(textures.len()).map_err(|_| "No texture identifiers remain")?;
            textures.push(image.moved(movement, size));
            done.insert(*index, next);
            *index = next;
        }
        Ok(())
    }

    /// The material was captured against a separate table. Append that table
    /// once and keep sharing between all imported objects.
    pub(crate) fn offset_textures(&mut self, prior: usize) -> Result<(), String> {
        let prior = u32::try_from(prior).map_err(|_| "Too many material textures")?;
        for index in self.texture_indices_mut() {
            *index = index
                .checked_add(prior)
                .ok_or("Too many material textures")?;
        }
        Ok(())
    }

    fn texture_indices_mut(&mut self) -> impl Iterator<Item = &mut u32> {
        let m = &mut self.more;
        [
            &mut m.color_texture,
            &mut m.surface_texture,
            &mut m.normal_texture,
            &mut m.occlusion_texture,
            &mut m.emissive_texture,
        ]
        .into_iter()
        .flatten()
    }

    /// Reclaim images after object deletion or a layout change. Preserve
    /// shared indices and original order so another object's texture stays put.
    /// Return only materials whose indices changed. Reading a texture table
    /// must not detach every painted object from its previous revision.
    pub(crate) fn retain_textures<'a>(
        materials: impl Iterator<Item = &'a MaterialDocument> + Clone,
        textures: &mut Vec<ImageDocument>,
    ) -> Result<Vec<(usize, MaterialDocument)>, String> {
        if textures.is_empty() {
            return Ok(Vec::new());
        }
        let mut remap = vec![None; textures.len()];
        for material in materials.clone() {
            for index in material.more.textures() {
                *remap
                    .get_mut(index as usize)
                    .ok_or("Missing material image")? = Some(0);
            }
        }
        let mut next = 0usize;
        for index in remap.iter_mut().flatten() {
            *index = u32::try_from(next).map_err(|_| "Too many distinct material images")?;
            next += 1;
        }
        if next == textures.len() {
            return Ok(Vec::new());
        }
        let mut keep = remap.iter();
        textures.retain(|_| keep.next().unwrap().is_some());
        let mut updates = Vec::new();
        for (object, material) in materials.enumerate() {
            if material
                .more
                .textures()
                .all(|i| remap[i as usize] == Some(i))
            {
                continue;
            }
            let mut changed = material.clone();
            for index in changed.texture_indices_mut() {
                *index = remap[*index as usize].expect("marked above");
            }
            updates.push((object, changed));
        }
        Ok(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn material(index: u32) -> MaterialDocument {
        let mut m = MaterialDocument::capture(
            &StandardMaterial::default(),
            &Assets::default(),
            &mut TextureTable::default(),
        )
        .unwrap();
        m.more.surface_texture = Some(index);
        m.more.occlusion_texture = Some(index);
        m
    }

    #[test]
    fn shared_maps_survive_sparse_moves_history_and_compaction() {
        let data: Vec<_> = (0..97 * 63).flat_map(|i| [i as u8, 50, 70, 255]).collect();
        let mut images = vec![ImageDocument {
            width: 97,
            height: 63,
            data: Arc::new(data),
            format: ImageFormat::Rgba8,
            repeats: true,
        }];
        let history = images.clone();
        assert!(Arc::ptr_eq(&history[0].data, &images[0].data));
        let mut objects = [material(0), material(0)];
        let transfer = Moved::Few(vec![(1, Vec2::new(0.5 / 97., 0.5 / 63.))]);
        objects[1]
            .carry_textures(&mut images, &transfer, (97, 63))
            .unwrap();
        assert!(
            MaterialDocument::retain_textures(objects.iter(), &mut images)
                .unwrap()
                .is_empty()
        );
        assert_eq!(images.len(), 2);
        assert_eq!(objects[0].more.surface_texture, Some(0));
        assert_eq!(objects[1].more.occlusion_texture, Some(1));
        assert_eq!(objects[1].more.surface_texture, Some(1));
        assert_eq!(images[0].data, history[0].data);
        let mut expected = history[0].data.as_ref().clone();
        expected.copy_within(0..4, 4);
        assert_eq!(*images[1].data, expected);
        assert!(images[1].repeats);
        let mut updates =
            MaterialDocument::retain_textures(objects[1..].iter(), &mut images).unwrap();
        assert_eq!(updates.len(), 1);
        let (index, material) = updates.pop().unwrap();
        assert_eq!(index, 0);
        objects[1] = material;
        assert_eq!(images.len(), 1);
        assert_eq!(objects[1].more.surface_texture, Some(0));
        assert_eq!(objects[1].more.occlusion_texture, Some(0));
        assert_eq!(*images[0].data, expected);
        assert_ne!(*history[0].data, expected);
        let json = serde_json::to_string(&images).unwrap();
        let reopened: Vec<ImageDocument> = serde_json::from_str(&json).unwrap();
        assert_eq!(*reopened[0].data, expected);
    }
}
