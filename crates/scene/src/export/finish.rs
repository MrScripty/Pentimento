//! The four finish channels of the object and all visible paint layers.
//! Keep a uniform value for surfaces without a pattern. A painted mask can
//! vary the finish independently of the color and roughness textures.
use super::*;

pub(super) struct Finish {
    pub amounts: [f32; 4],
    pub map: Option<Picture>,
}

impl Finish {
    pub(super) fn capture(world: &World, entity: Entity) -> Result<Self, String> {
        #[cfg(feature = "mesh_painting")]
        {
            use crate::surface_shading::{OwnSurface, ground};
            use painting::shading::{Property, Shades};
            let channels = |s: &Shades| Property::FINISH.map(|p| s[p as usize]);
            let base = ground(world.get::<OwnSurface>(entity), 0.5);
            let layers = world.get::<crate::PaintableMesh>(entity).and_then(|p| {
                world
                    .get_resource::<crate::MeshPaintingResource>()?
                    .uv_layers(p.mesh_id)
            });
            if let Some(layers) = layers {
                let doc = layers.document();
                let stack = doc.stack();
                if let Some(sole) = stack.sole_shading(base) {
                    return Ok(Self {
                        amounts: channels(&sole),
                        map: None,
                    });
                }
                let (width, height) = (doc.width, doc.height);
                let count = width as usize * height as usize;
                painting::memory::room_for(count as u64 * 4).map_err(|e| e.to_string())?;
                let mut rgba = Vec::new();
                rgba.try_reserve_exact(count * 4)
                    .map_err(|e| format!("Cannot allocate a finish texture: {e}"))?;
                rgba.resize(count * 4, 0);
                // Bound scratch space independently of the atlas size.
                let rows = (16384 / width).max(1);
                rgba.par_chunks_mut((width * rows * 4) as usize)
                    .enumerate()
                    .for_each(|(i, out)| {
                        let mut shades = vec![base; out.len() / 4];
                        let region = (0, i as u32 * rows, width, shades.len() as u32 / width);
                        stack.lay_shading(None, None, region, &mut shades);
                        for (pixel, shade) in out.chunks_exact_mut(4).zip(shades) {
                            let amounts =
                                channels(&shade).map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
                            pixel.copy_from_slice(&amounts);
                        }
                    });
                if rgba.chunks_exact(4).all(|p| p == &rgba[..4]) {
                    return Ok(Self {
                        amounts: std::array::from_fn(|i| rgba[i] as f32 / 255.),
                        map: None,
                    });
                }
                let map = Picture {
                    width,
                    height,
                    rgba,
                    srgb: false,
                    repeats: false,
                };
                return Ok(Self {
                    amounts: channels(&base),
                    map: Some(map),
                });
            }
            Ok(Self {
                amounts: channels(&base),
                map: None,
            })
        }
        #[cfg(not(feature = "mesh_painting"))]
        {
            let _ = (world, entity);
            Ok(Self {
                amounts: [0.; 4],
                map: None,
            })
        }
    }

    #[cfg(feature = "atmosphere")]
    pub(super) fn at(&self, uv: Option<Vec2>) -> [f32; 4] {
        self.map
            .as_ref()
            .zip(uv)
            .map_or(self.amounts, |(map, p)| map.sample(p).to_array())
    }
}

impl Picture {
    pub(super) fn sample(&self, uv: Vec2) -> Vec4 {
        crate::texture_sampling::Pixels {
            width: self.width,
            height: self.height,
            rgba: &self.rgba,
            srgb: self.srgb,
            repeats: self.repeats,
        }
        .sample(uv)
    }
}
