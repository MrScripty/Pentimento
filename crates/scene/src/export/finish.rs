//! The four finish channels of the object and all visible paint layers.
//! Keep a uniform value for surfaces without a pattern. A painted mask can
//! vary the finish independently of the color and roughness textures.
use super::*;
#[cfg(feature = "atmosphere")]
pub(super) mod body;

pub(super) struct Finish {
    pub amounts: [f32; 4],
    pub map: Option<Picture>,
    /// Only for pictures, not for files.
    #[cfg(feature = "atmosphere")]
    pub body: body::Body,
    pub waves: crate::waves::Waves,
}

impl Finish {
    /// `appearance` asks for what only pictures need.
    pub(super) fn capture(world: &World, entity: Entity, appearance: bool) -> Result<Self, String> {
        Ok(Self {
            waves: crate::waves::Waves::of_object(world, entity),
            ..Self::channels(world, entity, appearance)?
        })
    }

    /// The same for an object whose paint leaves the finish alone.
    #[cfg(feature = "atmosphere")]
    pub(super) fn unpainted(world: &World, entity: Entity) -> Option<Self> {
        #[cfg(feature = "mesh_painting")]
        {
            use crate::surface_shading::{OwnSurface, ground};
            let base = ground(world.get::<OwnSurface>(entity), reflections(world, entity));
            let stack = layers(world, entity).map(|l| l.document().stack());
            let shades = match stack {
                Some(stack) => stack.sole_shading(base)?,
                None => base,
            };
            Some(Self {
                waves: crate::waves::Waves::of_object(world, entity),
                ..Self::even(&shades)
            })
        }
        #[cfg(not(feature = "mesh_painting"))]
        Self::capture(world, entity, true).ok()
    }

    #[cfg(feature = "mesh_painting")]
    fn even(shades: &painting::shading::Shades) -> Self {
        Self {
            amounts: painting::shading::Property::FINISH.map(|p| shades[p as usize]),
            map: None,
            #[cfg(feature = "atmosphere")]
            body: body::Body::even(shades),
            waves: Default::default(),
        }
    }

    fn channels(world: &World, entity: Entity, appearance: bool) -> Result<Self, String> {
        #[cfg(not(feature = "atmosphere"))]
        let _ = appearance;
        #[cfg(feature = "mesh_painting")]
        {
            use crate::surface_shading::{OwnSurface, ground};
            use painting::shading::{Property, Shades};
            let channels = |s: &Shades| Property::FINISH.map(|p| s[p as usize]);
            let reflections = reflections(world, entity);
            let base = ground(world.get::<OwnSurface>(entity), reflections);
            let Some(layers) = layers(world, entity) else {
                return Ok(Self::even(&base));
            };
            let doc = layers.document();
            let stack = doc.stack();
            if let Some(sole) = stack.sole_shading(base) {
                return Ok(Self::even(&sole));
            }
            let texels = Texels {
                size: (doc.width, doc.height),
                base,
                lay: &|region, shades| stack.lay_shading(None, None, region, shades),
            };
            let map = texels.picture(channels)?;
            let first: [u8; 4] = std::array::from_fn(|i| map.rgba[i]);
            let same = map.rgba.par_chunks_exact(4).all(|p| p == first);
            Ok(Self {
                amounts: if same {
                    first.map(|v| v as f32 / 255.)
                } else {
                    channels(&base)
                },
                map: (!same).then_some(map),
                #[cfg(feature = "atmosphere")]
                body: if appearance {
                    body::Body::painted(&texels)?
                } else {
                    body::Body::even(&base)
                },
                waves: Default::default(),
            })
        }
        #[cfg(not(feature = "mesh_painting"))]
        {
            let _ = (world, entity, appearance);
            Ok(Self {
                amounts: [0.; 4],
                map: None,
                #[cfg(feature = "atmosphere")]
                body: body::Body::plain(reflections(world, entity)),
                waves: Default::default(),
            })
        }
    }
}

#[cfg(feature = "mesh_painting")]
fn layers(world: &World, entity: Entity) -> Option<&painting::uv_layers::UvLayers> {
    let painted = world.get::<crate::PaintableMesh>(entity)?;
    world
        .get_resource::<crate::MeshPaintingResource>()?
        .uv_layers(painted.mesh_id)
}

/// Strength of reflections of the object's own material, below any paint.
#[cfg(any(feature = "mesh_painting", feature = "atmosphere"))]
fn reflections(world: &World, entity: Entity) -> f32 {
    #[cfg(feature = "mesh_painting")]
    if let Some(shown) = world.get::<crate::surface_shading::ShownShading>(entity) {
        return shown.below().0;
    }
    world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .zip(world.get_resource::<Assets<StandardMaterial>>())
        .and_then(|(handle, materials)| materials.get(&handle.0))
        .map_or(0.5, |material| material.reflectance)
}

/// Lays the shading of all layers of a region over what lies below them.
#[cfg(feature = "mesh_painting")]
type Lay<'a> = dyn Fn((u32, u32, u32, u32), &mut [painting::shading::Shades]) + Sync + 'a;

/// The shading of all layers of an object, worked out in parts.
#[cfg(feature = "mesh_painting")]
struct Texels<'a> {
    size: (u32, u32),
    base: painting::shading::Shades,
    lay: &'a Lay<'a>,
}

#[cfg(feature = "mesh_painting")]
impl Texels<'_> {
    /// Bound scratch space independently of the atlas size.
    fn rows(&self) -> u32 {
        (16384 / self.size.0).max(1)
    }

    /// The shades of a band of rows.
    fn band(&self, index: usize, count: usize) -> Vec<painting::shading::Shades> {
        let mut shades = vec![self.base; count];
        let width = self.size.0;
        let region = (0, index as u32 * self.rows(), width, count as u32 / width);
        (self.lay)(region, &mut shades);
        shades
    }

    /// Four numbers from 0 to 1 of each texel as a texture.
    fn picture(
        &self,
        of: impl Fn(&painting::shading::Shades) -> [f32; 4] + Sync,
    ) -> Result<Picture, String> {
        let (width, height) = self.size;
        let count = width as usize * height as usize;
        painting::memory::room_for(count as u64 * 4).map_err(|e| e.to_string())?;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(count * 4)
            .map_err(|e| format!("Cannot allocate a finish texture: {e}"))?;
        rgba.resize(count * 4, 0u8);
        rgba.par_chunks_mut((width * self.rows() * 4) as usize)
            .enumerate()
            .for_each(|(i, out)| {
                let shades = self.band(i, out.len() / 4);
                for (pixel, shade) in out.chunks_exact_mut(4).zip(&shades) {
                    let four = of(shade).map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
                    pixel.copy_from_slice(&four);
                }
            });
        Ok(Picture {
            half: false,
            width,
            height,
            rgba,
            srgb: false,
            repeats: false,
        })
    }
}

impl Picture {
    pub(super) fn sample(&self, uv: Vec2) -> Vec4 {
        crate::texture_sampling::Pixels {
            width: self.width,
            height: self.height,
            rgba: &self.rgba,
            half: self.half,
            srgb: self.srgb,
            repeats: self.repeats,
        }
        .sample(uv)
    }
}
