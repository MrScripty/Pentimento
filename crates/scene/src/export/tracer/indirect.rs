//! Diffuse light arriving from the environment and one surface interaction.
//! The same six axis readings can be queried by an agent or baked into a grid.
use super::*;
use crate::look::{SceneLook, illumination::Setup};
use pentimento_ipc::BounceSettings;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct Bake {
    scene: Scene,
    lights: Setup,
    foreground: Vec<bool>,
    settings: BounceSettings,
}

type Lobes = [Vec3; 6];

pub(crate) struct Field {
    pub place: Transform,
    pub size: UVec3,
    pub cells: Vec<Lobes>,
    pub clearance: Vec<[f32; 6]>,
    // Without room for both terms, cells already holds the combined result.
    pub reflected: Vec<Lobes>,
}

impl Field {
    pub fn reusable(&self) -> bool {
        !self.reflected.is_empty()
    }

    pub fn light(&self, index: usize, side: usize, strength: f32) -> Vec3 {
        let base = self.cells[index][side];
        match self.reflected.get(index) {
            Some(bounce) => base + bounce[side] * strength,
            None => base,
        }
    }
}

fn allocate<T: Clone>(value: T, count: usize) -> Result<Vec<T>, String> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|e| format!("Cannot allocate light probes: {e}"))?;
    result.resize(count, value);
    Ok(result)
}

impl Bake {
    pub(crate) fn capture(world: &mut World) -> Result<Self, String> {
        let settings = world.resource::<SceneLook>().bounce;
        settings.validate()?;
        let objects = exported(world, false);
        // The floor receives bounces without spreading every probe across the
        // full studio floor. Use all objects when there is only a floor.
        let foreground = objects
            .iter()
            .map(|entity| world.get::<crate::Ground>(*entity).is_none())
            .collect();
        let choice = Choice {
            selected_only: false,
            own_geometry: false,
            appearance: false,
        };
        let scene = if objects.is_empty() {
            Scene::default()
        } else {
            copy_entities(world, choice, objects)?
        };
        Ok(Self {
            scene,
            lights: Setup::capture(world),
            foreground,
            settings,
        })
    }

    /// Both the parallel worker and the browser's incremental pass start
    /// with exactly the same scene, index, grid, memory checks and seeds.
    fn start(self, volume_limit: Option<u32>) -> Result<Option<Grid>, String> {
        if self.scene.pieces.is_empty() {
            return Ok(None);
        }
        let settings = self.settings;
        let studio = Studio::new(self.scene, self.lights.indirect())?;
        let Some((lo, hi)) = bounds(&studio.objects, &self.foreground) else {
            return Ok(None);
        };
        let (place, size) = grid(lo, hi, settings.resolution)?;
        if let Some(texture_limit) = volume_limit
            && (size.x > texture_limit || size.y > texture_limit / 2 || size.z > texture_limit / 3)
        {
            return Err(format!(
                "The light grid needs a {} × {} × {} texture. This device supports {texture_limit} per side. Reduce the grid resolution.",
                size.x,
                2 * u64::from(size.y),
                3 * u64::from(size.z)
            ));
        }
        let count = size
            .to_array()
            .into_iter()
            .try_fold(1usize, |n, v| n.checked_mul(v as usize))
            .ok_or("The light grid size overflows this device")?;
        let bytes = count
            .checked_mul(168)
            .ok_or("The light grid is too large for this device")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        // Retain sky and reflected light separately when there is headroom
        // for an interactive strength adjustment. Never require that cache.
        let cache = count
            .checked_mul(168 + size_of::<Lobes>())
            .is_some_and(|need| painting::memory::room_for(need as u64).is_ok());
        let cells = allocate([Vec3::ZERO; 6], count)?;
        let inside = allocate(false, count)?;
        let clearance = allocate([f32::INFINITY; 6], count)?;
        let reflected = if cache {
            allocate([Vec3::ZERO; 6], count).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Some(Grid {
            integrator: Integrator {
                studio,
                place,
                size,
                settings,
            },
            inside,
            cells,
            reflected,
            clearance,
        }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn calculate(
        self,
        cancel: &AtomicBool,
        texture_limit: u32,
    ) -> Result<Option<Field>, String> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Some(mut grid) = self.start(Some(texture_limit))? else {
            return Ok(None);
        };
        let integrator = &grid.integrator;
        let absent = grid.cells.len() - grid.reflected.len();
        let reflection = grid
            .reflected
            .par_iter_mut()
            .map(Some)
            .chain((0..absent).into_par_iter().map(|_| None));
        grid.cells
            .par_iter_mut()
            .zip(&mut grid.inside)
            .zip(&mut grid.clearance)
            .zip(reflection)
            .enumerate()
            .for_each(|(i, (((cell, invalid), open), bounce))| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let mut probe = integrator.probe(i);
                while !probe.sample(integrator) {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                }
                (*cell, *invalid, *open) = probe.finish(integrator, bounce);
            });
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        Ok(Some(grid.finish()))
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn incremental(self) -> Result<Option<Incremental>, String> {
        Ok(self.start(None)?.map(|grid| Incremental {
            grid,
            index: 0,
            current: None,
        }))
    }
}

struct Grid {
    integrator: Integrator,
    inside: Vec<bool>,
    cells: Vec<Lobes>,
    reflected: Vec<Lobes>,
    clearance: Vec<[f32; 6]>,
}

impl Grid {
    fn finish(mut self) -> Field {
        let Integrator { size, place, .. } = self.integrator;
        fill_interiors(size, &mut self.cells, &mut self.reflected, &mut self.inside);
        Field {
            place,
            size,
            cells: self.cells,
            reflected: self.reflected,
            clearance: self.clearance,
        }
    }
}

struct Integrator {
    studio: Studio,
    place: Transform,
    size: UVec3,
    settings: BounceSettings,
}

impl Integrator {
    fn probe(&self, index: usize) -> Probe {
        let row = self.size.x as usize;
        let layer = row * self.size.y as usize;
        let xyz = Vec3::new(
            (index % row) as f32,
            (index % layer / row) as f32,
            (index / layer) as f32,
        );
        let position =
            self.place.translation + ((xyz + 0.5) / self.size.as_vec3() - 0.5) * self.place.scale;
        Probe::new(position, ((self.settings.seed as u64) << 32) ^ index as u64)
    }
}

/// A browser can yield to input and rendering even part way through one
/// probe. Dropping the job cancels it without publishing a partial volume.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) struct Incremental {
    grid: Grid,
    index: usize,
    current: Option<Probe>,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Incremental {
    pub(crate) fn advance(&mut self, mut yield_now: impl FnMut() -> bool) -> bool {
        let scene = &self.grid.integrator;
        while self.index < self.grid.cells.len() {
            let probe = self.current.get_or_insert_with(|| scene.probe(self.index));
            if probe.sample(scene) {
                let i = self.index;
                (
                    self.grid.cells[i],
                    self.grid.inside[i],
                    self.grid.clearance[i],
                ) = self
                    .current
                    .take()
                    .unwrap()
                    .finish(scene, self.grid.reflected.get_mut(i));
                self.index += 1;
            }
            if yield_now() {
                break;
            }
        }
        self.index == self.grid.cells.len()
    }

    pub(crate) fn finish(self) -> Field {
        assert_eq!(self.index, self.grid.cells.len());
        self.grid.finish()
    }
}

fn bounds(objects: &[Geometry], foreground: &[bool]) -> Option<(Vec3, Vec3)> {
    let any = foreground.contains(&true);
    objects
        .iter()
        .zip(foreground)
        .filter(|(_, visible)| **visible || !any)
        .map(|(piece, _)| piece.surface.bounds())
        .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
}

fn grid(low: Vec3, high: Vec3, resolution: u32) -> Result<(Transform, UVec3), String> {
    let longest = (high - low).max_element().max(0.01);
    let step = longest / (resolution.saturating_sub(2).max(1) as f32);
    let size = (((high - low) / step)
        .ceil()
        .as_uvec3()
        .saturating_add(UVec3::splat(2)))
    .clamp(UVec3::splat(2), UVec3::splat(resolution));
    let place = Transform::from_translation((high + low) * 0.5).with_scale(step * size.as_vec3());
    if !place.translation.is_finite() || !place.scale.is_finite() {
        return Err("Move the scene closer to the origin to compute bounced light".into());
    }
    Ok((place, size))
}

struct Probe {
    position: Vec3,
    random: Random,
    turn: f32,
    index: u32,
    back: u32,
    sky: Lobes,
    reflected: Lobes,
    weight: [f32; 6],
}

impl Probe {
    fn new(position: Vec3, seed: u64) -> Self {
        let mut random = Random(seed);
        let turn = random.next();
        Self {
            position,
            random,
            turn,
            index: 0,
            back: 0,
            sky: [Vec3::ZERO; 6],
            reflected: [Vec3::ZERO; 6],
            weight: [0.; 6],
        }
    }

    fn sample(&mut self, scene: &Integrator) -> bool {
        let settings = scene.settings;
        let studio = &scene.studio;
        let random = &mut self.random;
        let at = self.position;
        let end = self.index.saturating_add(32).min(settings.rays);
        for i in self.index..end {
            // An equal-area spiral samples the whole sphere once. Each sample
            // contributes to the three lobes that face it, weighted by cosine.
            let y = 1. - 2. * ((i as f32 + 0.5) / settings.rays as f32);
            let r = (1. - y * y).max(0.).sqrt();
            let (s, c) = (TAU * self.turn).sin_cos();
            self.turn = (self.turn + 0.38196602).fract();
            let direction = Vec3::new(c * r, y, s * r);
            let (sum, incoming) = if let Some(hit) = studio.visible(at, direction, random) {
                let radiance = if !hit.entering && !hit.two_sided && hit.glass < 0.5 {
                    self.back += 1;
                    Vec3::ZERO
                } else {
                    studio.diffuse(&hit, random)
                };
                (&mut self.reflected, radiance)
            } else {
                (
                    &mut self.sky,
                    studio.lights.environment(direction, false, Vec2::ZERO),
                )
            };
            for (axis, d) in direction.to_array().into_iter().enumerate() {
                let side = axis * 2 + usize::from(d < 0.);
                self.weight[side] += d.abs();
                sum[side] += incoming * d.abs();
            }
        }
        self.index = end;
        end == settings.rays
    }

    fn values(mut self, strength: f32, cache: Option<&mut Lobes>) -> (Lobes, bool) {
        for (side, total) in self.weight.into_iter().enumerate() {
            self.sky[side] /= total.max(1e-7);
            self.reflected[side] /= total.max(1e-7);
        }
        if let Some(separate) = cache {
            *separate = self.reflected;
        } else {
            for (base, light) in self.sky.iter_mut().zip(self.reflected) {
                *base += light * strength;
            }
        }
        (self.sky, self.back > self.index / 2)
    }

    fn finish(self, scene: &Integrator, cache: Option<&mut Lobes>) -> (Lobes, bool, [f32; 6]) {
        let step = scene.place.scale.x / scene.size.x as f32;
        let clearance = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ]
        .map(|dir| scene.studio.clearance(self.position, dir, step));
        let (light, blocked) = self.values(scene.settings.strength, cache);
        (light, blocked, clearance)
    }
}

impl Studio {
    fn diffuse(&self, hit: &Hit, random: &mut Random) -> Vec3 {
        let origin = hit.position + hit.normal * (1e-5 * hit.position.abs().max_element().max(1.));
        let mut incoming = Vec3::ZERO;
        for lamp in &self.lights.sources {
            let Some(sample) = lamp.sample(origin, random.pair()) else {
                continue;
            };
            let cosine = hit.normal.dot(sample.direction);
            if cosine <= 0. {
                continue;
            }
            let visible = if sample.shadows {
                self.transmission(origin, sample.direction, sample.distance)
            } else {
                Vec3::ONE
            };
            incoming += sample.irradiance * visible * cosine;
        }
        hit.emission
            + incoming * hit.color * ((1. - hit.metallic) * (1. - hit.glass) * hit.occlusion / PI)
    }
}

/// Extend nearby exterior samples in successive layers. Keeping each layer
/// separate prevents a single corner from smearing through an entire object.
fn fill_interiors(size: UVec3, cells: &mut [Lobes], reflected: &mut [Lobes], inside: &mut [bool]) {
    let width = size.x as usize;
    let plane = width * size.y as usize;
    let mut missing: Vec<_> = inside
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.then_some(i))
        .collect();
    while !missing.is_empty() {
        let mut ready = Vec::new();
        missing.retain(|&i| {
            let mut light = [Vec3::ZERO; 6];
            let mut bounce = [Vec3::ZERO; 6];
            let mut count = 0;
            for (step, n) in [
                (1, width),
                (width, size.y as usize),
                (plane, size.z as usize),
            ] {
                let axis = i / step % n;
                for j in [
                    (axis > 0).then(|| i - step),
                    (axis + 1 < n).then_some(i + step),
                ]
                .into_iter()
                .flatten()
                {
                    if !inside[j] {
                        for (v, c) in light.iter_mut().zip(cells[j]) {
                            *v += c;
                        }
                        if let Some(neighbor) = reflected.get(j) {
                            for (v, c) in bounce.iter_mut().zip(neighbor) {
                                *v += *c;
                            }
                        }
                        count += 1;
                    }
                }
            }
            if count == 0 {
                return true;
            }
            cells[i] = light.map(|v| v / count as f32);
            if let Some(slot) = reflected.get_mut(i) {
                *slot = bounce.map(|v| v / count as f32);
            }
            ready.push(i);
            false
        });
        if ready.is_empty() {
            break;
        }
        for i in ready {
            inside[i] = false;
        }
    }
}

#[cfg(feature = "agent")]
pub(crate) fn probe(
    world: &mut World,
    position: [f32; 3],
) -> Result<([[f32; 3]; 6], bool), String> {
    let at = Vec3::from(position);
    if !at.is_finite() {
        return Err("Supply a finite probe position in world metres".into());
    }
    let bake = Bake::capture(world)?;
    let studio = Studio::new(bake.scene, bake.lights.indirect())?;
    let scene = Integrator {
        studio,
        place: Transform::IDENTITY,
        size: UVec3::ONE,
        settings: bake.settings,
    };
    let mut probe = Probe::new(at, (bake.settings.seed as u64) << 32);
    while !probe.sample(&scene) {}
    let (light, inside) = probe.values(bake.settings.strength, None);
    Ok((light.map(|v| v.to_array()), inside))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_a_flat_scene_has_exterior_samples_on_both_sides() {
        let (place, size) = grid(Vec3::ZERO, Vec3::new(1., 0., 0.5), 16).unwrap();
        assert_eq!(size, UVec3::new(16, 2, 9));
        assert!(place.scale.cmpgt(Vec3::new(1., 0., 0.5)).all());
        assert!(grid(Vec3::splat(f32::MIN), Vec3::splat(f32::MAX), 16).is_err());
        let (_, size) = grid(Vec3::ZERO, Vec3::ONE, u32::MAX).unwrap();
        assert_eq!(size.x, u32::MAX);
    }

    #[test]
    fn light_enters_a_solid_from_its_neighbours_without_crossing_an_array_boundary() {
        let mut cells = vec![[Vec3::ZERO; 6]; 10];
        cells[0] = [Vec3::X; 6];
        cells[4] = [Vec3::Z; 6];
        let mut blocked = [true; 10];
        blocked[0] = false;
        blocked[4] = false;
        let mut reflected = cells
            .iter()
            .map(|row| row.map(|v| v * 2.))
            .collect::<Vec<_>>();
        fill_interiors(
            UVec3::new(5, 2, 1),
            &mut cells,
            &mut reflected,
            &mut blocked,
        );
        assert_eq!(reflected[7], [Vec3::new(1., 0., 1.); 6]);
        assert!(!blocked.contains(&true));
        assert_eq!(cells[5], [Vec3::X; 6]);
        assert_eq!(cells[7], [Vec3::new(0.5, 0., 0.5); 6]);
        assert_eq!(cells[9], [Vec3::Z; 6]);
    }

    fn sheet(w: u32, h: u32) -> World {
        use bevy::mesh::PrimitiveTopology;
        let positions = (0..=h)
            .flat_map(|y| {
                (0..=w).map(move |x| {
                    let (x, y) = (x as f32 / w as f32, y as f32 / h as f32);
                    [x, y, 0.02 * (13. * x).sin() * (9. * y).cos()]
                })
            })
            .collect::<Vec<_>>();
        let triangles = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |x| {
                    let a = y * (w + 1) + x;
                    let b = a + w + 1;
                    [a, a + 1, b, b, a + 1, b + 1]
                })
            })
            .collect();
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, default());
        mesh.insert_indices(Indices::U32(triangles));
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 1.]; positions.len()]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        let mut meshes = Assets::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let mut world = World::new();
        world.spawn((
            crate::Selectable { id: "sheet".into() },
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials.add(StandardMaterial::default())),
            Transform::IDENTITY,
        ));
        world.insert_resource(meshes);
        world.insert_resource(materials);
        world.init_resource::<Assets<Image>>();
        world.insert_resource(SceneLook {
            bounce: BounceSettings {
                enabled: true,
                ..default()
            },
            ..default()
        });
        world
    }

    #[test]
    fn yielding_in_the_middle_of_a_probe_preserves_every_sample() {
        let mut world = sheet(4, 4);
        world.resource_mut::<SceneLook>().bounce = BounceSettings {
            resolution: 6,
            rays: 71,
            seed: 98,
            ..default()
        };
        let reference = Bake::capture(&mut world)
            .unwrap()
            .calculate(&AtomicBool::new(false), 256)
            .unwrap()
            .unwrap();
        let mut job = Bake::capture(&mut world)
            .unwrap()
            .incremental()
            .unwrap()
            .unwrap();
        let mut yields = 0;
        while !job.advance(|| true) {
            yields += 1;
        }
        assert!(yields > reference.cells.len() * 2);
        let obtained = job.finish();
        assert_eq!(reference.cells, obtained.cells);
        assert_eq!(reference.reflected, obtained.reflected);
        assert_eq!(reference.clearance, obtained.clearance);
        assert_eq!(reference.size, obtained.size);
        assert_eq!(reference.place, obtained.place);
    }

    #[test]
    fn a_strength_change_matches_retracing_without_the_optional_cache() {
        let mut world = sheet(4, 4);
        for (_, material) in world.resource_mut::<Assets<StandardMaterial>>().iter_mut() {
            material.emissive = LinearRgba::rgb(2., 1., 0.25);
        }
        let settings = &mut world.resource_mut::<SceneLook>().bounce;
        settings.resolution = 6;
        settings.rays = 33;
        settings.strength = 0.;
        let field = Bake::capture(&mut world)
            .unwrap()
            .calculate(&AtomicBool::new(false), 256)
            .unwrap()
            .unwrap();
        assert!(field.reusable());
        assert!(field.reflected.iter().flatten().any(|v| v.x > 0.));
        for strength in [0., 0.5, 3.5] {
            world.resource_mut::<SceneLook>().bounce.strength = strength;
            let mut job = Bake::capture(&mut world)
                .unwrap()
                .incremental()
                .unwrap()
                .unwrap();
            job.grid.reflected = Vec::new();
            assert!(job.advance(|| false));
            let combined = job.finish();
            assert!(!combined.reusable());
            for i in 0..field.cells.len() {
                for side in 0..6 {
                    let expected = combined.light(i, side, strength);
                    let reused = field.light(i, side, strength);
                    assert!(expected.abs_diff_eq(reused, 1e-5 * expected.max_element().max(1.)));
                }
            }
        }
    }

    #[test]
    fn cancellation_and_an_oversized_grid_leave_the_document_alone() {
        let mut world = sheet(2, 2);
        let stop = AtomicBool::new(true);
        let capture = Bake::capture(&mut world).unwrap();
        assert!(capture.calculate(&stop, 64).unwrap().is_none());
        stop.store(false, Ordering::Relaxed);
        let capture = Bake::capture(&mut world).unwrap();
        let Err(message) = capture.calculate(&stop, 4) else {
            panic!("too large")
        };
        assert!(message.contains("texture"));
        assert_eq!(world.resource::<SceneLook>().bounce.resolution, 16);
    }

    #[test]
    #[ignore = "measures a large light bake, run in a fresh release process"]
    fn four_million_triangles() {
        let mut world = sheet(2000, 1000);
        let start = web_time::Instant::now();
        let capture = Bake::capture(&mut world).unwrap();
        let copied = start.elapsed();
        let field = capture
            .calculate(&AtomicBool::new(false), 2048)
            .unwrap()
            .unwrap();
        let total = start.elapsed();
        let light = field.cells.iter().flatten().copied().sum::<Vec3>();
        println!(
            "triangles=4000000 capture_ms={} worker_ms={} probes={} light={light:?}",
            copied.as_millis(),
            (total - copied).as_millis(),
            field.cells.len()
        );
        assert!(light.is_finite() && light.min_element() > 0.);
    }
}
