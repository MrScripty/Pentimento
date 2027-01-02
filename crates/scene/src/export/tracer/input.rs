//! Move snapshot arrays into the headless renderer without copying their contents.
use crate::export::{Choice, Finish, Picture, Piece, Scene, copy_entities};
use crate::look::illumination::{Illumination, Sample};
use bevy::prelude::*;
use pentimento_renderer as render;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};

pub(super) fn capture(
    world: &World,
    choice: Choice,
    objects: Vec<Entity>,
) -> Result<Scene, String> {
    if objects.is_empty() {
        return Ok(Scene::default());
    }
    copy_entities(world, choice, objects)
}

fn texture(mut p: Picture) -> render::Texture {
    let acescg = if p.half {
        let ap1 = render::ColorSpace::AcesCg.from_rec709();
        let bytes = std::mem::take(&mut p.rgba);
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&pixel| {
                let rgba = Vec4::from_array(crate::paint_pixels::decode(pixel));
                (ap1 * rgba.truncate()).extend(rgba.w).to_array()
            })
            .collect()
    } else {
        Vec::new()
    };
    render::Texture {
        acescg,
        width: p.width,
        height: p.height,
        rgba: p.rgba,
        srgb: p.srgb,
        repeats: p.repeats,
    }
}

/// Movement between two moments is a straight line, so a turn needs more of them.
const MOST_MOMENTS: usize = 9;
/// How far the straight way may be from the true one, as a share of its length.
const STRAY: f32 = 0.01;

impl Piece {
    /// Take the shapes that an animated object has while the shutter is open.
    fn pass(&mut self, shutter: f32) -> Result<(), String> {
        let Some(animation) = self.animation.as_ref().filter(|_| shutter > 0.) else {
            return Ok(());
        };
        let Some(cursor) = &animation.cursor else {
            return Ok(());
        };
        let at = |share: f32| crate::animation::Cursor {
            seconds: (cursor.seconds + (share - 0.5) * shutter).max(0.),
            ..cursor.clone()
        };
        let shape = |share| animation.rig.deform(&animation.bind, Some(&at(share)));
        let mut shapes = vec![shape(0.)?, shape(1.)?];
        loop {
            let count = shapes.len();
            let bytes = (shapes[0].len() * 24 * (count - 1)) as u64;
            painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
            let (mut far, mut stray, mut between) = (0f32, 0f32, Vec::new());
            for (i, pair) in shapes.windows(2).enumerate() {
                let middle = shape((i as f32 + 0.5) / (count - 1) as f32)?;
                let ends = pair[0].iter().zip(&pair[1]);
                for ((a, b), m) in ends.zip(&middle) {
                    let [a, b, m] = [a, b, m].map(|p| Vec3::from(*p));
                    far = far.max(a.distance(b)).max(a.distance(m));
                    stray = stray.max(m.distance((a + b) * 0.5));
                }
                between.push(middle);
            }
            if far == 0. {
                return Ok(());
            }
            if stray <= STRAY * far || count >= MOST_MOMENTS {
                break;
            }
            for (i, middle) in between.into_iter().enumerate() {
                shapes.insert(2 * i + 1, middle);
            }
        }
        let last = (shapes.len() - 1) as f32;
        let mut normals = Vec::with_capacity(shapes.len());
        for i in 0..shapes.len() {
            match animation.normals_at(Some(&at(i as f32 / last)))? {
                Some(own) if !self.normals.is_empty() => normals.push(own),
                // Then the tracer makes them from the faces.
                _ => break,
            }
        }
        if normals.len() != shapes.len() {
            normals = vec![Vec::new(); shapes.len()];
        }
        let transform = self.place.compute_affine();
        let mut moments = shapes.into_iter().zip(normals);
        (self.positions, self.normals) = moments.next().ok_or("A shape is missing")?;
        let later = moments.map(|(positions, normals)| render::Move {
            transform,
            positions,
            normals,
        });
        self.moves = later.collect();
        Ok(())
    }
}

/// A material without its textures.
fn material(
    from: &StandardMaterial,
    [transmission, finish_coat, glow, sheen]: [f32; 4],
    waves: crate::waves::Waves,
    body: render::Body,
) -> render::Material {
    // Legacy documents accept finite values outside the unit interval.
    // Preserve their clipped appearance at the strict renderer boundary.
    let [r, g, b, a] = from.base_color.to_linear().to_f32_array();
    render::Material {
        base_color: [r, g, b, a.clamp(0., 1.)],
        emission: from.emissive.to_f32_array_no_alpha(),
        emissive_exposure_weight: from.emissive_exposure_weight.clamp(0., 1.),
        body,
        // Body supplies the uniform or painted reflectance multiplier.
        dielectric_f0: (from.specular_tint.to_linear().to_vec3().powf(2.) * 0.16)
            .min(Vec3::ONE)
            .to_array(),
        metallic: from.metallic.clamp(0., 1.),
        roughness: from.perceptual_roughness.clamp(0., 1.),
        transmission,
        coat: from.clearcoat,
        coat_roughness: from.clearcoat_perceptual_roughness,
        finish_coat,
        glow,
        sheen,
        ior: from.ior.max(1.),
        anisotropy: from.anisotropy_strength.clamp(0., 1.),
        anisotropy_rotation: from.anisotropy_rotation,
        film_thickness: waves.film,
        film_ior: waves.film_ior,
        dispersion: waves.dispersion,
        #[cfg(not(target_arch = "wasm32"))]
        fog: waves.smoke.map(|smoke| super::smoke::fog(&smoke, from)),
        unlit: from.unlit,
        double_sided: from.double_sided,
        flip_normal_map_y: from.flip_normal_map_y,
        uv_transform: from.uv_transform,
        alpha_mode: match from.alpha_mode {
            AlphaMode::Opaque => render::AlphaMode::Opaque,
            AlphaMode::Mask(t) => render::AlphaMode::Mask(t.clamp(0., 1.)),
            _ => render::AlphaMode::Blend,
        },
        ..Default::default()
    }
}

/// An object of a copied scene.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Copied {
    pub entity: Entity,
    /// Whether paint decides about its finish.
    painted: bool,
    /// What its shape was filled with, and what grew on it.
    grown: Grown,
}

#[cfg(not(target_arch = "wasm32"))]
type Grown = (Option<pentimento_ipc::Smoke>, Option<pentimento_ipc::Hair>);

#[cfg(not(target_arch = "wasm32"))]
fn grown(waves: &crate::waves::Waves) -> Grown {
    (waves.smoke, waves.hair)
}

#[cfg(not(target_arch = "wasm32"))]
impl Copied {
    pub fn new(world: &World, entity: Entity) -> Self {
        Self {
            entity,
            painted: Finish::unpainted(world, entity).is_none(),
            grown: grown(&crate::waves::Waves::of_object(world, entity)),
        }
    }
}

/// What the materials of copied objects are now, without shapes and pictures.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Looks(Vec<(StandardMaterial, crate::waves::Waves, Option<Finish>)>);

#[cfg(not(target_arch = "wasm32"))]
impl Looks {
    /// None if only another copy of the scene can show the change: paint decides about the
    /// finish of an object whose own `finished` changed, or it did not before. Other smoke
    /// and other hair have another shape.
    pub fn of(world: &World, objects: &[Copied], finished: &HashSet<Entity>) -> Option<Self> {
        let materials = world.get_resource::<Assets<StandardMaterial>>()?;
        let look = |copied: &Copied| {
            let (entity, painted) = (copied.entity, copied.painted);
            let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity)?;
            let from = materials.get(&handle.0)?.clone();
            let finish = Finish::unpainted(world, entity);
            let known = finish.is_none() == painted && !(painted && finished.contains(&entity));
            let waves = crate::waves::Waves::of_object(world, entity);
            (known && grown(&waves) == copied.grown).then_some((from, waves, finish))
        };
        objects.iter().map(look).collect::<Option<_>>().map(Self)
    }

    /// Textures stay with the materials that had them. Those of hair follow all others.
    pub fn over(self, old: &[render::Material]) -> Vec<render::Material> {
        let hair: Vec<_> = self
            .0
            .iter()
            .map(|(_, waves, _)| super::hair::of(waves))
            .collect();
        let mut looks: Vec<_> = self
            .0
            .into_iter()
            .zip(old)
            .map(|((from, waves, finish), old)| {
                let (amounts, body) = match finish {
                    // There is no picture to append, or it would not be unpainted.
                    Some(finish) => (finish.amounts, finish.body.into_render(|_| usize::MAX)),
                    None => (
                        [old.transmission, old.finish_coat, old.glow, old.sheen],
                        old.body,
                    ),
                };
                render::Material {
                    base_texture: old.base_texture,
                    normal_texture: old.normal_texture,
                    surface_texture: old.surface_texture,
                    occlusion_texture: old.occlusion_texture,
                    emission_texture: old.emission_texture,
                    finish_texture: old.finish_texture,
                    ..material(&from, amounts, waves, body)
                }
            })
            .collect();
        for (i, hair) in hair.iter().enumerate() {
            if let Some(hair) = hair {
                looks.push(super::hair::look(&looks[i], hair));
            }
        }
        looks
    }
}

pub(super) fn convert(
    #[allow(unused_mut)] mut scene: Scene,
    ids: Vec<Option<u64>>,
) -> Result<render::Scene, String> {
    #[cfg(feature = "mesh_painting")]
    scene.make_shapes()?;
    if !ids.is_empty() && ids.len() != scene.pieces.len() {
        return Err("Object IDs do not match exported meshes".into());
    }
    let reserved: HashSet<_> = ids.iter().copied().flatten().collect();
    let mut anonymous = (0..=u64::MAX).rev().filter(|id| !reserved.contains(id));
    for piece in &mut scene.pieces {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(smoke) =
            (scene.looks.get(piece.material)).and_then(|look| look.finish.waves.smoke)
        {
            super::smoke::fill(piece, &smoke)?;
            continue;
        }
        piece.pass(scene.shutter)?;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let mut strands = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    for piece in &scene.pieces {
        let look = scene.looks.get(piece.material);
        if let Some(hair) = look.and_then(|look| super::hair::of(&look.finish.waves)) {
            strands.push((piece.material, hair, super::hair::grow(piece, &hair)?));
        }
    }
    let mut meshes: Vec<_> = scene
        .pieces
        .into_iter()
        .enumerate()
        .map(|(i, p)| render::Mesh {
            moves: p.moves,
            density: p.density,
            copy_of: None,
            strands: None,
            id: ids
                .get(i)
                .copied()
                .flatten()
                .unwrap_or_else(|| anonymous.next().unwrap()),
            name: p.name,
            transform: p.place.compute_affine(),
            positions: p.positions,
            normals: p.normals,
            uvs: p.uvs,
            colors: p.colors,
            indices: p.indices,
            material: p.material,
        })
        .collect();
    share_shapes(&mut meshes);
    let mut textures: Vec<_> = scene.pictures.into_iter().map(texture).collect();
    #[allow(unused_mut)]
    let mut materials: Vec<_> = scene
        .looks
        .into_iter()
        .map(|look| {
            let mut append = |p| {
                let index = textures.len();
                textures.push(texture(p));
                index
            };
            let finish_texture = look.finish.map.map(&mut append);
            let body = look.finish.body.into_render(append);
            render::Material {
                base_texture: look.color,
                normal_texture: look.normal,
                surface_texture: look.surface,
                occlusion_texture: look.occlusion,
                emission_texture: look.emissive,
                finish_texture,
                ..material(&look.from, look.finish.amounts, look.finish.waves, body)
            }
        })
        .collect();
    #[cfg(not(target_arch = "wasm32"))]
    for (material, hair, mesh) in strands {
        meshes.push(render::Mesh {
            id: anonymous.next().unwrap(),
            material: materials.len(),
            ..mesh
        });
        materials.push(super::hair::look(&materials[material], &hair));
    }
    Ok(render::Scene {
        meshes,
        materials,
        textures,
    })
}

/// Faces that copies have to save. Below that, the boxes of separate meshes fit each other
/// better, which makes them faster.
const WORTH_SHARING: usize = 50_000;

/// Keep what several objects have in common only once.
fn share_shapes(meshes: &mut [render::Mesh]) {
    fn words<const N: usize>(all: &[[f32; N]]) -> impl Iterator<Item = u32> {
        all.as_flattened().iter().map(|v| v.to_bits())
    }
    let hash = |m: &render::Mesh| {
        let mut hasher = bevy::platform::hash::FixedHasher.build_hasher();
        for word in words(&m.positions).chain(m.indices.iter().copied()) {
            hasher.write_u32(word);
        }
        hasher.finish()
    };
    let same = |a: &render::Mesh, b: &render::Mesh| {
        a.indices == b.indices
            && words(&a.positions).eq(words(&b.positions))
            && words(&a.normals).eq(words(&b.normals))
            && words(&a.uvs).eq(words(&b.uvs))
            && words(&a.colors).eq(words(&b.colors))
    };
    // Few have as many vertices and faces as another, so that few need a closer look.
    let mut sizes = HashMap::<_, Vec<usize>>::new();
    for (i, mesh) in meshes.iter().enumerate() {
        if mesh.moves.is_empty() && mesh.density.is_none() {
            let size = (mesh.positions.len(), mesh.indices.len());
            sizes.entry(size).or_default().push(i);
        }
    }
    let worth = |faces: usize, count: usize| (count - 1).saturating_mul(faces) >= WORTH_SHARING;
    for ((_, indices), group) in sizes {
        if !worth(indices / 3, group.len()) {
            continue;
        }
        let mut shapes = HashMap::<u64, Vec<usize>>::new();
        for i in group {
            shapes.entry(hash(&meshes[i])).or_default().push(i);
        }
        for mut group in shapes.into_values() {
            let first = group.remove(0);
            group.retain(|&i| same(&meshes[first], &meshes[i]));
            if !worth(indices / 3, group.len() + 1) {
                continue;
            }
            for i in group {
                let of = Some(meshes[first].id);
                let mesh = &mut meshes[i];
                *mesh = render::Mesh {
                    id: mesh.id,
                    name: std::mem::take(&mut mesh.name),
                    material: mesh.material,
                    transform: mesh.transform,
                    copy_of: of,
                    ..default()
                };
            }
        }
    }
}

fn light_sample(s: Sample) -> render::LightSample {
    render::LightSample {
        direction: s.direction,
        distance: s.distance,
        irradiance: s.irradiance,
        shadows: s.shadows,
    }
}

impl render::Lighting for Illumination {
    fn light_count(&self) -> usize {
        self.sources.len()
    }
    fn sample(&self, index: usize, at: Vec3, jitter: Vec2) -> Option<render::LightSample> {
        self.sources
            .get(index)?
            .sample(at, jitter)
            .map(light_sample)
    }
    fn is_extended(&self, index: usize) -> bool {
        self.sources.get(index).is_some_and(|s| s.is_extended())
    }
    fn along(&self, index: usize, at: Vec3, dir: Vec3) -> Option<render::LightSample> {
        self.sources.get(index)?.along(at, dir).map(light_sample)
    }
    fn density(&self, index: usize, at: Vec3, sample: &render::LightSample) -> f32 {
        let sample = Sample {
            direction: sample.direction,
            distance: sample.distance,
            irradiance: sample.irradiance,
            shadows: sample.shadows,
        };
        self.sources
            .get(index)
            .map_or(0., |source| source.density(at, &sample))
    }
    fn canvas(&self, origin: Vec3, dir: Vec3, distance: f32) -> Vec4 {
        super::canvases::over(
            &self.canvases,
            (origin, dir),
            distance,
            self.exposure_unit,
            Vec4::ZERO,
        )
    }
    fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3 {
        Illumination::environment(self, dir, primary, jitter)
    }
    fn through_medium(&self, dir: Vec3, distance: f32) -> (Vec3, Vec3) {
        Illumination::through_medium(self, dir, 0., distance)
    }
    fn medium_segment(&self, dir: Vec3, before: f32, distance: f32) -> (Vec3, Vec3) {
        Illumination::through_medium(self, dir, before, distance)
    }
    fn exposure_unit(&self) -> f32 {
        self.exposure_unit
    }
    fn unit(&self) -> f32 {
        self.unit
    }
    fn table(&self) -> Result<render::table::LightTable, String> {
        Illumination::table(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bone that turns needs more moments than one that slides.
    #[test]
    fn animated_shapes_pass_while_the_shutter_is_open() {
        let piece = |property: &str, width: usize, values: &[f32]| {
            let rig = serde_json::json!({
                "bones": [{"name": "Root"}],
                "joints": [[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]],
                "weights": [[1, 0, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0]],
                "clips": [{"name": "Go", "tracks": [{
                    "target": {"property": property, "bone": 0},
                    "times": [0, 1],
                    "values": values,
                }]}],
            });
            assert_eq!(values.len(), 2 * width);
            let positions = vec![[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            Piece {
                positions: positions.clone(),
                normals: vec![[0., 0., 1.]; 3],
                indices: vec![0, 1, 2],
                animation: Some(crate::animation::Animation {
                    rig: serde_json::from_value(rig).unwrap(),
                    cursor: Some(crate::animation::Cursor {
                        clip: "Go".into(),
                        seconds: 0.5,
                    }),
                    bind: positions,
                    normals: Some(vec![[0., 0., 1.]; 3]),
                }),
                ..default()
            }
        };
        let mut slides = piece("translation", 3, &[0., 0., 0., 0., 8., 0.]);
        slides.pass(0.).unwrap();
        assert!(slides.moves.is_empty());
        slides.pass(0.25).unwrap();
        assert_eq!(slides.positions[0], [1., 3., 0.]);
        assert_eq!(slides.moves.len(), 1);
        assert_eq!(slides.moves[0].positions[0], [1., 5., 0.]);
        assert_eq!(slides.moves[0].normals, [[0., 0., 1.]; 3]);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let mut turns = piece("rotation", 4, &[0., 0., 0., 1., half, 0., 0., half]);
        turns.pass(1.).unwrap();
        assert!(
            (2..MOST_MOMENTS).contains(&turns.moves.len()),
            "{}",
            turns.moves.len()
        );
        let normal = Vec3::from(turns.moves.last().unwrap().normals[0]);
        assert!(normal.abs_diff_eq(Vec3::NEG_Y, 1e-4), "{normal}");
        // Held at its end, nothing moves.
        let mut rests = piece("translation", 3, &[0., 0., 0., 0., 8., 0.]);
        rests
            .animation
            .as_mut()
            .unwrap()
            .cursor
            .as_mut()
            .unwrap()
            .seconds = 3.;
        rests.pass(0.25).unwrap();
        assert!(rests.moves.is_empty());
    }

    use crate::export::Piece;

    #[test]
    fn anonymous_ids_never_steal_an_authored_id() {
        let scene = Scene {
            pieces: (0..3).map(|_| Piece::default()).collect(),
            ..Default::default()
        };
        let converted = convert(scene, vec![None, Some(u64::MAX), None]).unwrap();
        assert_eq!(
            converted
                .meshes
                .iter()
                .map(|mesh| mesh.id)
                .collect::<Vec<_>>(),
            [u64::MAX - 1, u64::MAX, u64::MAX - 2]
        );
        assert!(convert(Scene::default(), vec![None]).is_err());
    }

    #[test]
    fn objects_of_one_shape_keep_it_once_where_that_saves_much() {
        let ball = |size: f32, detail: u32| {
            let mesh = Sphere::new(size).mesh().uv(detail, detail);
            crate::export::piece(&mesh).unwrap()
        };
        let scene = |detail| Scene {
            pieces: vec![
                ball(1., detail),
                ball(2., detail),
                Piece {
                    place: Transform::from_xyz(3., 0., 0.),
                    ..ball(1., detail)
                },
                ball(1., detail),
            ],
            ..Default::default()
        };
        let ids = vec![Some(5), Some(6), Some(7), Some(8)];
        let all = convert(scene(200), ids.clone()).unwrap().meshes;
        let copies = all.iter().map(|m| (m.id, m.copy_of)).collect::<Vec<_>>();
        assert_eq!(copies, [(5, None), (6, None), (7, Some(5)), (8, Some(5))]);
        assert!(all[2].positions.is_empty() && !all[1].positions.is_empty());
        assert_eq!(all[2].transform.translation.x, 3.);
        let few = convert(scene(20), ids).unwrap().meshes;
        assert!(few.iter().all(|m| m.copy_of.is_none()));
    }

    #[test]
    fn legacy_material_values_are_clipped_before_strict_validation() {
        let look = crate::export::Look {
            finish: crate::export::Finish {
                amounts: [0.; 4],
                map: None,
                waves: Default::default(),
                body: crate::export::finish::body::Body::of(
                    [0.25, 0.5, 0.125, 0.25],
                    Vec3::splat(0.01),
                    Vec3::Y * 0.125,
                ),
            },
            from: StandardMaterial {
                base_color: Color::linear_rgba(-0.1, 0.25, 1., 1.2),
                perceptual_roughness: 1.1,
                metallic: -0.01,
                alpha_mode: AlphaMode::Mask(-0.1),
                ..Default::default()
            },
            color: None,
            surface: None,
            normal: None,
            occlusion: None,
            emissive: None,
        };
        let scene = Scene {
            looks: vec![look],
            ..Default::default()
        };
        let converted = convert(scene, Vec::new()).unwrap();
        converted.validate().unwrap();
        let material = &converted.materials[0];
        assert_eq!(material.base_color, [-0.1, 0.25, 1., 1.]);
        assert_eq!(material.roughness, 1.);
        assert_eq!(material.metallic, 0.);
        assert_eq!(material.body.reflections, 0.25);
        assert_eq!(material.body.reach, [0.02; 3]);
        assert_eq!(material.body.glow, 0.25);
        assert_eq!(material.body.far_color, [0., 0.5, 0.]);
    }
}
