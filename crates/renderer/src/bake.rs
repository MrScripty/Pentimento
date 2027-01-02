//! CPU lightmap baking. Store incident diffuse irradiance divided by π,
//! independent of receiver albedo. UV (0,0) is at the top left, as in textures.
use super::*;
use glam::{DVec2, DVec3};
use rayon::prelude::*;

mod atlas;
mod directional;
mod groups;
mod visibility;
pub use atlas::{AtlasLayout, AtlasMode, AtlasObject, AtlasSettings};
pub use groups::BakedLightGroup;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BakeSettings {
    pub object: u64,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub seed: u32,
    /// Absolute time for MaterialX time nodes. The prepared poses and light
    /// setup stay fixed until the scene is prepared again.
    pub seconds: f32,
    /// Additional diffuse or glossy interactions after leaving the receiver.
    /// Zero still includes lamps, visible emitters and the environment.
    pub bounces: u32,
    /// Number of texels of dilation outside covered UV charts.
    pub padding: u32,
    /// Optional secondary UVs in triangle corner order, one pair per mesh
    /// index. These do not change UVs seen by material graphs or normal maps.
    pub uvs: Vec<[f32; 2]>,
    pub output_space: ColorSpace,
    /// Also record signed RGB coefficients for world-space normal changes.
    pub directional: bool,
    /// Maximum distance in metres for the optional ambient visibility and bent normal.
    pub ao_distance: Option<f32>,
    /// Keep an independent output for each otherwise ungrouped light source.
    pub per_light: bool,
    /// Disjoint named source sets. Remaining sources share an 'other' output
    /// when per_light is false. Empty with per_light false disables recording.
    pub light_groups: std::collections::BTreeMap<String, Vec<String>>,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            object: 0,
            width: 512,
            height: 512,
            samples: 8,
            seed: 1,
            seconds: 0.,
            bounces: 2,
            padding: 4,
            uvs: Vec::new(),
            output_space: ColorSpace::Rec709,
            directional: false,
            ao_distance: None,
            per_light: false,
            light_groups: Default::default(),
        }
    }
}

impl BakeSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=16384).contains(&self.width)
            || !(1..=16384).contains(&self.height)
            || self.width * self.height > 16_777_216
        {
            return Err("Bake dimensions must be 1–16384 with at most 16777216 texels".into());
        }
        if !(1..=65536).contains(&self.samples) || self.bounces > 64 || self.padding > 64 {
            return Err(
                "Bake requires 1–65536 samples and at most 64 bounces and 64 padding texels".into(),
            );
        }
        groups::validate(&self.light_groups)?;
        if self.ao_distance.is_some_and(|d| !d.is_finite() || d <= 0.) {
            return Err("Bake ao_distance must be positive and finite".into());
        }
        if !self.seconds.is_finite() {
            return Err("Bake time must be finite".into());
        }
        if !self.uvs.len().is_multiple_of(3)
            || !self.uvs.iter().flatten().all(|x| (0. ..=1.).contains(x))
        {
            return Err("Bake UVs require three pairs per triangle in the unit square".into());
        }
        Ok(())
    }
}

/// Straight scene-linear lighting, including dilation into the gutters.
/// Coverage records actual UV area and stays zero on padded texels.
#[derive(Debug)]
pub struct BakedLightmap {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 3]>,
    directions: Option<Vec<[[f32; 3]; 3]>>,
    visibility: Option<Vec<[f32; 4]>>,
    light_groups: Vec<BakedLightGroup>,
    coverage: Vec<f32>,
    space: ColorSpace,
    paths: u64,
}

impl BakedLightmap {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }
    pub fn coverage(&self) -> &[f32] {
        &self.coverage
    }
    pub fn output_space(&self) -> ColorSpace {
        self.space
    }
    pub fn paths(&self) -> u64 {
        self.paths
    }

    /// Float RGB plus a separate coverage channel, preserving gutter color.
    pub fn exr(&self) -> Result<Vec<u8>, String> {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2 as Position};
        if self.directions.is_some() || self.visibility.is_some() || !self.light_groups.is_empty() {
            return self.multichannel();
        }
        painting::memory::room_for(self.pixels.len() as u64 * 48).map_err(|e| e.to_string())?;
        let size = (self.width as usize, self.height as usize);
        let channels = SpecificChannels::build()
            .with_channel("R")
            .with_channel("G")
            .with_channel("B")
            .with_channel("coverage")
            .with_pixel_fn(|p: Position<usize>| {
                let i = p.y() * size.0 + p.x();
                let [r, g, b] = self.pixels[i];
                (r, g, b, self.coverage[i])
            });
        self.encode(&mut Image::from_encoded_channels(
            size,
            Encoding::SMALL_LOSSLESS,
            channels,
        ))
    }

    fn multichannel(&self) -> Result<Vec<u8>, String> {
        use exr::prelude::{AnyChannel, AnyChannels, Encoding, FlatSamples, Image};
        let count = 4
            + 9 * u64::from(self.directions.is_some())
            + 4 * u64::from(self.visibility.is_some())
            + 6 * self.light_groups.len() as u64;
        // Planar float channels plus encoding and the returned in-memory file.
        painting::memory::room_for(self.pixels.len() as u64 * count * 16)
            .map_err(|e| e.to_string())?;
        let mut channels = Vec::with_capacity(count as usize);
        let mut add =
            |name: &str, data| channels.push(AnyChannel::new(name, FlatSamples::F32(data)));
        add("coverage", self.coverage.clone());
        for (c, color) in ["R", "G", "B"].into_iter().enumerate() {
            add(color, self.pixels.iter().map(|p| p[c]).collect());
            for group in self.light_groups() {
                for (kind, data) in [("direct", &group.direct), ("indirect", &group.indirect)] {
                    add(
                        &format!("light.{}.{kind}.{color}", group.name),
                        data.iter().map(|p| p[c]).collect(),
                    );
                }
            }
            if let Some(axes) = self.directions() {
                for (i, axis) in ["axisX", "axisY", "axisZ"].into_iter().enumerate() {
                    add(
                        &format!("{axis}.{color}"),
                        axes.iter().map(|p| p[i][c]).collect(),
                    );
                }
            }
        }
        if let Some(samples) = self.visibility() {
            for (c, name) in ["bentNormal.X", "bentNormal.Y", "bentNormal.Z", "AO"]
                .into_iter()
                .enumerate()
            {
                add(name, samples.iter().map(|p| p[c]).collect());
            }
        }
        self.encode(&mut Image::from_encoded_channels(
            (self.width as usize, self.height as usize),
            Encoding::SMALL_LOSSLESS,
            AnyChannels::sort(channels.into()),
        ))
    }

    fn encode<'a, L: exr::image::write::layers::WritableLayers<'a>>(
        &self,
        light: &'a mut exr::image::Image<L>,
    ) -> Result<Vec<u8>, String> {
        use exr::prelude::WritableImage;
        light.attributes.chromaticities = Some(self.space.chromaticities());
        let mut bytes = std::io::Cursor::new(Vec::new());
        light
            .write()
            .to_buffered(&mut bytes)
            .map_err(|e| format!("Cannot encode baked lightmap: {e}"))?;
        Ok(bytes.into_inner())
    }

    /// Breadth-first dilation in eight directions. Break equal-distance ties
    /// in a fixed order; black texels are valid sources too.
    fn dilate(&mut self, padding: u32, progress: &mut impl FnMut(usize, usize) -> bool) -> bool {
        if padding == 0 {
            return true;
        }
        let (width, height) = (self.width as usize, self.height as usize);
        let mut queue = Vec::with_capacity(self.coverage.len());
        let mut seen: Vec<_> = self
            .coverage
            .iter()
            .enumerate()
            .map(|(i, &area)| {
                if area > 0. {
                    queue.push(i as u32);
                }
                area > 0.
            })
            .collect();
        let mut start = 0;
        for step in 1..=padding {
            let end = queue.len();
            for k in start..end {
                let at = queue[k] as usize;
                let (x, y) = (at % width, at / width);
                for row in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for col in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        let i = row * width + col;
                        if !seen[i] {
                            self.pixels[i] = self.pixels[at];
                            if let Some(axes) = &mut self.directions {
                                axes[i] = axes[at];
                            }
                            if let Some(visibility) = &mut self.visibility {
                                visibility[i] = visibility[at];
                            }
                            for group in &mut self.light_groups {
                                group.direct[i] = group.direct[at];
                                group.indirect[i] = group.indirect[at];
                            }
                            seen[i] = true;
                            queue.push(i as u32);
                        }
                    }
                }
            }
            start = end;
            if !progress(height + step as usize, height + padding as usize) {
                return false;
            }
        }
        true
    }
}

type Triangle = [DVec2; 3];

/// A triangle clipped by four half planes has at most seven vertices.
#[derive(Clone, Copy, Default)]
struct Polygon {
    points: [DVec2; 7],
    count: usize,
}

impl Polygon {
    fn new(corners: Triangle) -> Self {
        let mut p = Self::default();
        for corner in corners {
            p.push(corner);
        }
        p
    }

    fn push(&mut self, p: DVec2) {
        self.points[self.count] = p;
        self.count += 1;
    }

    fn clip(self, axis: usize, bound: f64, side: f64) -> Self {
        if self.count == 0 {
            return self;
        }
        let mut result = Self::default();
        let mut a = self.points[self.count - 1];
        for &b in &self.points[..self.count] {
            let da = side * (a[axis] - bound);
            let db = side * (b[axis] - bound);
            if (da < 0. && db > 0.) || (da > 0. && db < 0.) {
                // Roundoff in the other coordinate must not push an edge
                // on an integer texel boundary into the filtering gutter.
                let mut intersection = a.lerp(b, da / (da - db)).clamp(a.min(b), a.max(b));
                intersection[axis] = bound;
                result.push(intersection);
            }
            if db >= 0. {
                result.push(b);
            }
            a = b;
        }
        result
    }

    fn strip(self, axis: usize, i: usize) -> Self {
        self.clip(axis, i as f64, 1.)
            .clip(axis, (i + 1) as f64, -1.)
    }

    fn bounds(&self) -> (DVec2, DVec2) {
        self.points[..self.count].iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::ZERO),
            |(lo, hi), &p| (lo.min(p), hi.max(p)),
        )
    }

    fn range(&self, axis: usize) -> std::ops::Range<usize> {
        let (lo, hi) = self.bounds();
        lo[axis].floor() as usize..hi[axis].ceil() as usize
    }

    fn fan(&self) -> impl Iterator<Item = (DVec2, DVec2, f64)> + '_ {
        let p = self.points[0];
        self.points[1..self.count.max(1)]
            .windows(2)
            .map(move |edge| {
                let (a, b) = (edge[0] - p, edge[1] - p);
                (a, b, 0.5 * a.perp_dot(b).abs())
            })
    }

    /// Select an area-weighted fan triangle, then sample it uniformly.
    fn sample(&self, mut pick: f64, jitter: Vec2) -> DVec2 {
        let r = f64::from(jitter.x).sqrt();
        for (a, b, area) in self.fan() {
            if pick < area {
                return self.points[0] + a.lerp(b, jitter.y as f64) * r;
            }
            pick -= area;
        }
        self.points[0]
    }
}

/// Separating axes of two convex triangles. A shared edge or vertex has
/// zero area and is legal, including across a mirrored chart.
fn overlap(a: Triangle, b: Triangle) -> bool {
    let separates = |[a, b, c]: Triangle, other: Triangle| {
        let sign = (b - a).perp_dot(c - a).signum();
        [(a, b), (b, c), (c, a)]
            .iter()
            .any(|&(p, q)| other.iter().all(|&v| sign * (q - p).perp_dot(v - p) <= 0.))
    };
    !separates(a, b) && !separates(b, a)
}

/// Sweep along the narrowest mean extent before testing actual triangles.
/// Many disjoint subpixel triangles can share a low-resolution texel.
fn first_pair<T: Copy>(
    boxes: &mut [(DVec2, DVec2, T)],
    test: impl Fn(T, T) -> bool,
) -> Option<(T, T)> {
    let extent = boxes.iter().map(|&(lo, hi, _)| hi - lo).sum::<DVec2>();
    let axis = usize::from(extent.x > extent.y);
    let other = 1 - axis;
    boxes.sort_unstable_by(|a, b| a.0[axis].total_cmp(&b.0[axis]));
    for (index, &(lo, hi, a)) in boxes.iter().enumerate() {
        for &(min, max, b) in &boxes[index + 1..] {
            if min[axis] >= hi[axis] {
                break;
            }
            if min[other] < hi[other] && max[other] > lo[other] && test(a, b) {
                return Some((a, b));
            }
        }
    }
    None
}

struct Fragment {
    face: u32,
    polygon: Polygon,
    area: f64,
}

struct Receiver<'a> {
    object: &'a Geometry,
    face: u32,
    uv: Triangle,
}

#[derive(Clone, Default)]
struct Sum {
    light: DVec3,
    axes: [DVec3; 3],
    visibility: visibility::Sum,
    groups: Vec<[DVec3; 2]>,
}

struct Atlas<'a> {
    settings: &'a BakeSettings,
    faces: Vec<Receiver<'a>>,
    studio: &'a Studio,
    path: RenderSettings,
    groups: groups::Selection,
}

impl Atlas<'_> {
    /// Bin by starting row only. Clipping the active faces to a row first
    /// keeps thin diagonals from visiting their entire bounding rectangles.
    fn bins(&self) -> Vec<Vec<(u32, usize)>> {
        let mut bins = vec![Vec::new(); self.settings.height as usize];
        for (index, receiver) in self.faces.iter().enumerate() {
            let rows = Polygon::new(receiver.uv).range(1);
            bins[rows.start].push((index as u32, rows.end));
        }
        bins
    }

    fn raster(&self, y: usize, active: &[(u32, usize)]) -> Result<Vec<Vec<Fragment>>, String> {
        // A dense atlas can cross one row many more times than its width,
        // particularly with thin faces nearly parallel to the scanline.
        let mut strips = Vec::with_capacity(active.len());
        let mut spans = 0u64;
        for &(face, _) in active {
            let strip = Polygon::new(self.faces[face as usize].uv).strip(1, y);
            let columns = strip.range(0);
            spans += columns.len() as u64;
            strips.push((face, strip, columns));
        }
        let bytes = spans * 2 * size_of::<Fragment>() as u64;
        painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
        let mut row: Vec<Vec<Fragment>> = (0..self.settings.width).map(|_| Vec::new()).collect();
        for (face, strip, columns) in strips {
            for x in columns {
                let polygon = strip.strip(0, x);
                let area = polygon.fan().map(|(_, _, a)| a).sum::<f64>();
                if area > 0. {
                    row[x].push(Fragment {
                        face,
                        polygon,
                        area,
                    });
                }
            }
        }
        for parts in row.iter().filter(|p| p.len() > 1) {
            self.check_overlap(parts)?;
        }
        Ok(row)
    }

    fn check_overlap(&self, parts: &[Fragment]) -> Result<(), String> {
        let faces = |a: u32, b: u32| (&self.faces[a as usize], &self.faces[b as usize]);
        let test = |a, b| {
            let (a, b) = faces(a, b);
            overlap(a.uv, b.uv)
        };
        let pair = if let [a, b] = parts {
            test(a.face, b.face).then_some((a.face, b.face))
        } else {
            let mut boxes: Vec<_> = parts
                .iter()
                .map(|f| {
                    let (lo, hi) = f.polygon.bounds();
                    (lo, hi, f.face)
                })
                .collect();
            first_pair(&mut boxes, test)
        };
        if let Some((a, b)) = pair {
            let (a, b) = faces(a, b);
            return Err(format!(
                "Bake UVs overlap on object {} face {} and object {} face {}",
                a.object.id, a.face, b.object.id, b.face
            ));
        }
        Ok(())
    }

    fn receiver(&self, face: u32, p: DVec2) -> Result<Hit, String> {
        let Receiver {
            object,
            face,
            uv: [a, b, c],
        } = self.faces[face as usize];
        let det = (b - a).perp_dot(c - a);
        let y = (p - a).perp_dot(c - a) / det;
        let z = (b - a).perp_dot(p - a) / det;
        let w = DVec3::new(1. - y - z, y, z).as_vec3().max(Vec3::ZERO);
        let w = w / w.element_sum();
        if !w.is_finite() {
            return Err(format!("Ill-conditioned bake UVs on face {face}"));
        }
        let [a, b, c] = object.surface.face_positions(face);
        let point = painting::SurfacePoint {
            face,
            barycentric: w,
            position: a * w.x + b * w.y + c * w.z,
        };
        let normal = object
            .normal(&point, 0.)
            .ok_or("Invalid bake receiver normal")?;
        self.studio
            .shade(object, point, -normal, 0.)
            .ok_or_else(|| "Invalid receiver shading".into())
    }

    fn incoming(
        &self,
        receiver: &Hit,
        mut random: Random,
        sum: &mut Sum,
        scratch: &mut Option<Box<shot::native::lightmap::Recording>>,
    ) -> Vec3 {
        let studio = self.studio;
        let origin = receiver.position + receiver.offset_normal;
        let mut lighting = Vec3::ZERO;
        for lamp in 0..studio.lights.light_count() {
            let Some(sample) = studio.lights.sample(lamp, origin, random.pair()) else {
                continue;
            };
            if !receiver.reflects(sample.direction) {
                continue;
            }
            let pass = if sample.shadows {
                studio.transmission(origin, sample.direction, sample.distance, 0.)
            } else {
                studio.volume_pass(origin, sample.direction, sample.distance)
            };
            let flux = studio.working_space.from_rec709() * sample.irradiance * pass;
            if self.settings.directional {
                directional::record(&mut sum.axes, sample.direction, flux / PI);
            }
            let direct = flux * (receiver.normal.dot(sample.direction) / PI);
            self.groups.direct(&mut sum.groups, 2 + lamp, direct);
            lighting += direct;
        }
        let dir = if self.settings.directional {
            directional::hemisphere(receiver.normal, random.pair())
        } else {
            random.cosine_hemisphere(receiver.normal)
        };
        if !receiver.reflects(dir) {
            return lighting;
        }
        // Uniform solid-angle sampling uses 2*cosine. Cosine sampling already
        // accounts for the entire cosine/π factor in the receiver response.
        let weight = if self.settings.directional {
            2. * receiver.normal.dot(dir)
        } else {
            1.
        };
        let mut path = LightPath::indirect(origin, dir, random);
        path.recording = scratch.take();
        let incoming = loop {
            let hit = studio.visible(path.origin, path.dir, 0., &mut path.random);
            if self.settings.bounces == 0 {
                let distance = hit
                    .as_ref()
                    .map_or(f32::INFINITY, |h| h.position.distance(origin));
                let (source, value) = match hit {
                    None => (0, studio.sky(dir, false, path.random.pair())),
                    Some(h) => (1, h.emission),
                };
                if studio.volumes.active() {
                    let (pass, emission) =
                        studio.unscattered_volume(origin, dir, distance, &mut path.random);
                    self.groups
                        .direct(&mut sum.groups, source, pass * value * weight);
                    self.groups.direct(&mut sum.groups, 1, emission * weight);
                    break pass * value + emission;
                }
                self.groups.direct(&mut sum.groups, source, value * weight);
                break value;
            }
            if !path.bounce(studio, &self.path, hit.as_ref()) {
                break path.result().truncate();
            }
        };
        if let Some(mut rec) = path.recording {
            self.groups.finish(&mut sum.groups, &mut rec, weight);
            *scratch = Some(rec);
        }
        if self.settings.directional {
            directional::record(&mut sum.axes, dir, 2. * incoming);
        }
        lighting + incoming * weight
    }
}

impl Renderer {
    /// Bake the specified object in the prepared scene, on CPU. Fixed-sample
    /// paths are seeded by texel, independently of thread scheduling. Progress
    /// counts rows and dilation passes. Returning false cancels before output.
    pub fn bake(
        &mut self,
        settings: &BakeSettings,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<BakedLightmap>, String> {
        self.bake_receivers(settings, &[(settings.object, &settings.uvs)], progress)
    }

    fn bake_receivers(
        &mut self,
        settings: &BakeSettings,
        receivers: &[(u64, &[[f32; 2]])],
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<BakedLightmap>, String> {
        settings.validate()?;
        for geometry in &mut self.studio.objects {
            geometry.seconds = settings.seconds;
        }
        let studio = &self.studio;
        let objects = atlas::receivers(studio, receivers.iter().map(|r| r.0))?;
        let face_count: usize = objects.iter().map(|obj| obj.surface.face_count()).sum();
        if face_count >= u32::MAX as usize {
            return Err("Too many faces for a single lightmap".into());
        }
        let (width, height) = (settings.width as usize, settings.height as usize);
        let total = height + settings.padding as usize;
        if !progress(0, total) {
            return Ok(None);
        }
        let count = width * height;
        let groups = groups::Selection::new(settings, studio.lights.light_count())?;
        // Film, dilation queue, active face records and a row of UV fragments.
        let texel_bytes = 24
            + 36 * u64::from(settings.directional)
            + 16 * u64::from(settings.ao_distance.is_some());
        let bytes = groups.bytes(width, count)
            + count as u64 * texel_bytes
            + face_count as u64 * 288
            + width as u64 * 1024;
        painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
        let mut faces = Vec::with_capacity(face_count);
        let scale = DVec2::new(width as f64, height as f64);
        for (object, &(id, corners)) in objects.into_iter().zip(receivers) {
            if object.surface.strands().is_some() {
                return Err(format!("The strands of object {id} can't receive a bake"));
            }
            if object.volume_only() {
                return Err(format!(
                    "Volume boundary {id} cannot receive a surface bake"
                ));
            }
            let n = object.surface.face_count();
            if !corners.is_empty() && corners.len() != 3 * n {
                return Err(format!(
                    "Bake UVs must have one pair per triangle corner for object {id}"
                ));
            }
            for face in 0..n as u32 {
                let [p, q, r] = object.surface.face_positions(face);
                if (q - p).cross(r - p).try_normalize().is_none() {
                    return Err(format!(
                        "Degenerate bake geometry on object {id} face {face}"
                    ));
                }
                let uv = if corners.is_empty() {
                    object
                        .surface
                        .face_uvs(face)
                        .ok_or("Bake receiver has no UVs")?
                } else {
                    corners.as_chunks::<3>().0[face as usize].map(Vec2::from)
                };
                if uv
                    .iter()
                    .any(|v| !v.is_finite() || v.min_element() < 0. || v.max_element() > 1.)
                {
                    return Err(format!(
                        "UVs on object {id} face {face} are outside the unit square"
                    ));
                }
                let uv @ [a, b, c] = uv.map(|v| v.as_dvec2() * scale);
                if (b - a).perp_dot(c - a) == 0. {
                    return Err(format!("Degenerate bake UVs on object {id} face {face}"));
                }
                faces.push(Receiver { object, face, uv });
            }
        }
        let atlas = Atlas {
            groups,
            settings,
            faces,
            studio,
            path: RenderSettings {
                bounces: settings.bounces.saturating_sub(1),
                denoise: false,
                transparent: false,
                ..Default::default()
            },
        };
        let bins = atlas.bins();
        let mut map = BakedLightmap {
            width: settings.width,
            height: settings.height,
            space: settings.output_space,
            pixels: vec![[0.; 3]; count],
            directions: settings.directional.then(|| vec![[[0.; 3]; 3]; count]),
            light_groups: atlas.groups.layers(count),
            visibility: settings.ao_distance.map(|_| vec![[0.; 4]; count]),
            coverage: vec![0.; count],
            paths: 0,
        };
        let convert = studio.working_space.transform_to(settings.output_space);
        let mut active = Vec::new();
        let mut sums = vec![
            Sum {
                groups: vec![[DVec3::ZERO; 2]; map.light_groups.len()],
                ..Sum::default()
            };
            width
        ];
        let wave = (MAX_RAYS / width).max(1) as u32;
        for (y, start) in bins.into_iter().enumerate() {
            active.retain(|&(_, end)| y < end);
            active.extend(start);
            let row = atlas.raster(y, &active)?;
            let areas: Vec<_> = row
                .iter()
                .map(|pieces| pieces.iter().map(|p| p.area).sum::<f64>())
                .collect();
            for sum in &mut sums {
                sum.light = DVec3::ZERO;
                sum.axes = [DVec3::ZERO; 3];
                sum.visibility = visibility::Sum::default();
                sum.groups.fill([DVec3::ZERO; 2]);
            }
            for first in (0..settings.samples).step_by(wave as usize) {
                if first > 0 && !progress(y, total) {
                    return Ok(None);
                }
                sums.par_iter_mut().enumerate().try_for_each_init(
                    || atlas.groups.start(),
                    |scratch, (x, sum)| -> Result<(), String> {
                        let parts = &row[x];
                        if parts.is_empty() {
                            return Ok(());
                        }
                        let mut index = 0;
                        let mut skipped = 0.;
                        for sample in first..(first + wave).min(settings.samples) {
                            let mut random = Random::for_path(y * width + x, settings.seed, sample);
                            // Stratify across all triangle fragments in this texel.
                            let pick = areas[x] * (sample as f64 + random.next() as f64)
                                / settings.samples as f64;
                            while index + 1 < parts.len() && pick >= skipped + parts[index].area {
                                skipped += parts[index].area;
                                index += 1;
                            }
                            let fragment = &parts[index];
                            let p = fragment.polygon.sample(pick - skipped, random.pair());
                            let hit = atlas.receiver(fragment.face, p)?;
                            if let Some(distance) = settings.ao_distance {
                                let ao = Random::for_path(
                                    y * width + x,
                                    settings.seed ^ 0xae53_310b,
                                    sample / 2,
                                );
                                sum.visibility
                                    .add(studio, &hit, distance, ao, sample % 2 == 1);
                            }
                            let light = atlas.incoming(&hit, random, sum, scratch);
                            sum.light += light.as_dvec3();
                        }
                        Ok(())
                    },
                )?;
            }
            for x in 0..width {
                if areas[x] <= 0. {
                    continue;
                }
                let i = y * width + x;
                let mean = |sum: DVec3| convert * (sum / settings.samples as f64).as_vec3();
                let light = mean(sums[x].light);
                for (group, &[direct, indirect]) in map.light_groups.iter_mut().zip(&sums[x].groups)
                {
                    let (direct, indirect) = (mean(direct), mean(indirect));
                    if !direct.is_finite() || !indirect.is_finite() {
                        return Err(format!(
                            "Non-finite baked group {} at ({x}, {y})",
                            group.name
                        ));
                    }
                    group.direct[i] = direct.to_array();
                    group.indirect[i] = indirect.to_array();
                }
                if let Some(visibility) = &mut map.visibility {
                    visibility[i] = sums[x].visibility.finish(settings.samples)?;
                }
                if let Some(axes) = &mut map.directions {
                    axes[i] = sums[x].axes.map(|sum| mean(sum).to_array());
                    if !axes[i].iter().flatten().all(|v| v.is_finite()) {
                        return Err(format!("Non-finite directional lighting at ({x}, {y})"));
                    }
                }
                if !light.is_finite() {
                    return Err(format!("Non-finite baked lighting at ({x}, {y})"));
                }
                map.pixels[i] = light.to_array();
                map.coverage[i] = areas[x].min(1.) as f32;
                map.paths += settings.samples as u64;
            }
            if !progress(y + 1, total) {
                return Ok(None);
            }
        }
        if !map.dilate(settings.padding, &mut progress) {
            return Ok(None);
        }
        Ok(Some(map))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn plane(id: u64, z: f32) -> Mesh {
        Mesh {
            id,
            positions: vec![[0., 0., z], [1., 0., z], [1., 1., z], [0., 1., z]],
            uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        }
    }

    fn renderer(meshes: Vec<Mesh>, background: f32) -> Renderer {
        Renderer::new(
            Scene {
                meshes,
                materials: vec![Material {
                    base_color: [0., 0., 0., 1.],
                    ..Default::default()
                }],
                ..Default::default()
            },
            Lights {
                environment: [background; 3],
                sources: vec![Light::Directional {
                    direction: [0., 0., 1.],
                    color: [2., 1., 0.25],
                    intensity: PI,
                    shadows: true,
                }],
            },
        )
        .unwrap()
    }

    fn settings() -> BakeSettings {
        BakeSettings {
            width: 4,
            height: 4,
            samples: 4,
            padding: 0,
            ..Default::default()
        }
    }

    #[test]
    fn plane_receives_direct_light_and_environment_without_albedo() {
        let mut renderer = renderer(vec![plane(0, 0.)], 0.5);
        let bake = renderer.bake(&settings(), |_, _| true).unwrap().unwrap();
        assert!(bake.directions().is_none());
        assert_eq!(bake.paths(), 64);
        assert_eq!(bake.coverage(), &[1.; 16]);
        for &p in bake.pixels() {
            assert!(Vec3::from(p).abs_diff_eq(Vec3::new(2.5, 1.5, 0.75), 1e-5));
        }
        let second = renderer.bake(&settings(), |_, _| true).unwrap().unwrap();
        assert_eq!(bake.pixels(), second.pixels());
    }

    #[test]
    fn only_the_lighting_environment_reaches_the_receiver() {
        struct Background;
        impl Lighting for Background {
            fn light_count(&self) -> usize {
                0
            }
            fn sample(&self, _: usize, _: Vec3, _: Vec2) -> Option<LightSample> {
                None
            }
            fn environment(&self, _: Vec3, primary: bool, _: Vec2) -> Vec3 {
                if primary { Vec3::X } else { Vec3::Y }
            }
            fn through_medium(&self, _: Vec3, _: f32) -> (Vec3, Vec3) {
                (Vec3::ONE, Vec3::Z)
            }
            fn canvas(&self, _: Vec3, _: Vec3, _: f32) -> Vec4 {
                Vec4::ONE
            }
            fn unit(&self) -> f32 {
                1.
            }
        }
        let scene = Scene {
            meshes: vec![plane(0, 0.)],
            materials: vec![Material::default()],
            ..Default::default()
        };
        let mut renderer = Renderer::new(scene, Background).unwrap();
        for bounces in [0, 2] {
            let s = BakeSettings {
                bounces,
                ..settings()
            };
            let bake = renderer.bake(&s, |_, _| true).unwrap().unwrap();
            assert!(bake.pixels().iter().all(|&p| p == Vec3::Y.to_array()));
        }
    }

    #[test]
    fn time_is_explicit_for_every_bake() {
        let mut emitter = plane(1, 0.01);
        for p in &mut emitter.positions {
            p[0] = p[0] * 200. - 100.;
            p[1] = p[1] * 200. - 100.;
        }
        let mut renderer = renderer(vec![plane(0, 0.), emitter], 0.);
        let xml = r#"<materialx version="1.38">
          <time name="t" type="float"/>
          <surface_unlit name="screen" type="surfaceshader">
            <input name="emission" type="float" nodename="t"/>
            <input name="emission_color" type="color3" value="1,1,1"/>
          </surface_unlit>
        </materialx>"#;
        let m = MaterialX::parse(xml, None).unwrap();
        renderer.set_materials([(1, m)].into()).unwrap();
        let on = BakeSettings {
            seconds: 2.,
            ..settings()
        };
        let bake = renderer.bake(&on, |_, _| true).unwrap().unwrap();
        assert!(bake.pixels().iter().all(|&p| p == [2.; 3]));
        let bake = renderer.bake(&settings(), |_, _| true).unwrap().unwrap();
        assert!(bake.pixels().iter().all(|&p| p == [0.; 3]));
    }

    #[test]
    fn blocker_removes_direct_light_and_cancellation_discards_work() {
        let mut renderer = renderer(vec![plane(0, 0.), plane(1, 1.)], 0.);
        let s = BakeSettings {
            bounces: 0,
            ..settings()
        };
        let bake = renderer.bake(&s, |_, _| true).unwrap().unwrap();
        assert!(bake.pixels().iter().all(|&p| p == [0.; 3]));
        assert!(renderer.bake(&s, |done, _| done < 2).unwrap().is_none());
    }

    #[test]
    fn overlapping_subpixel_charts_and_invalid_layouts_are_rejected() {
        let mut renderer = renderer(vec![plane(0, 0.)], 0.);
        let mut s = BakeSettings {
            uvs: vec![
                [0., 0.],
                [0.01, 0.],
                [0., 0.01],
                [0., 0.],
                [0.01, 0.],
                [0., 0.01],
            ],
            ..settings()
        };
        let mut error = |s: &BakeSettings| renderer.bake(s, |_, _| true).unwrap_err();
        assert!(error(&s).contains("overlap"));
        s.uvs[3][0] = -0.01;
        assert!(error(&s).contains("unit square"));
        s.uvs[3] = s.uvs[4];
        assert!(error(&s).contains("Degenerate"));
        s.uvs.clear();
        s.width = 0;
        assert!(error(&s).contains("dimensions"));
        s.width = 4;
        s.object = 42;
        assert!(error(&s).contains("object"));
    }

    #[test]
    fn small_secondary_chart_has_fractional_coverage_and_unassociated_padding() {
        let mut mesh = plane(0, 0.);
        mesh.uvs.clear();
        let mut renderer = renderer(vec![mesh], 0.);
        assert!(renderer.bake(&settings(), |_, _| true).is_err());
        let s = BakeSettings {
            uvs: vec![
                [0., 0.],
                [0.125, 0.],
                [0.125, 0.125],
                [0., 0.],
                [0.125, 0.125],
                [0., 0.125],
            ],
            padding: 1,
            output_space: ColorSpace::AcesCg,
            ..settings()
        };
        let bake = renderer.bake(&s, |_, _| true).unwrap().unwrap();
        assert_eq!(bake.paths(), 4);
        assert_eq!(bake.coverage()[0], 0.25);
        assert!(bake.coverage()[1..].iter().all(|&x| x == 0.));
        assert_eq!(bake.pixels()[5], bake.pixels()[0]);
        assert_eq!(bake.pixels()[2], [0.; 3]);
        let expected = s.output_space.from_rec709() * Vec3::new(2., 1., 0.25);
        assert!(Vec3::from(bake.pixels()[0]).abs_diff_eq(expected, 1e-5));

        use exr::prelude::{ReadChannels, ReadLayers, read};
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(std::io::Cursor::new(bake.exr().unwrap()))
            .unwrap();
        assert_eq!(
            image.attributes.chromaticities.unwrap().red,
            s.output_space.chromaticities().red
        );
        let channels = &image.layer_data.channel_data.list;
        assert_eq!(channels.len(), 4);
        for c in channels {
            let exr::image::FlatSamples::F32(values) = &c.sample_data else {
                panic!("Expected float data")
            };
            if c.name.to_string() == "coverage" {
                assert_eq!(values, bake.coverage());
            }
        }
    }
}
