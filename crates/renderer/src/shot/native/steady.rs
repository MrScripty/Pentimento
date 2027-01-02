//! Noise reduction for the pictures of an animation together, so that what remains of the
//! noise holds still.
//!
//! What a pixel shows of a surface is looked up in the pictures before and after, wherever
//! the surface is there. Its light is averaged with that of the pixel where both differ no
//! more than their noise. Then the filter for single pictures has less to do. It is the
//! reprojection of Schied et al. 2017, "Spatiotemporal Variance-Guided Filtering", but
//! from both sides, so that nothing lags behind, with the patches of Rousselle et al. 2012,
//! "Adaptive Rendering with Non-Local Means Filtering", to compare the light.
use super::*;
use crate::shape::Surface;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

mod plan;
pub use plan::Spread;

/// Light in patches may differ by this many times its noise and still be the same.
const ALIKE: f32 = 1.5;
/// The same for the sum of a patch, in which even a small difference stands out.
const ALIKE_ALTOGETHER: f32 = 4.;
/// How many pixels a patch reaches to each side.
const PATCH: usize = 2;
/// How many pixels around it also have to be the same altogether. Faint changes of light show
/// in a wide area only.
const WIDE: usize = 8;
/// Differences below this share of the light are not seen.
const UNSEEN: f32 = 0.01;
/// Surfaces may be this many pixels apart and still be the same.
const NEAR: f32 = 2.;
/// A pixel that isn't known.
const NONE: f32 = -1.;

/// A picture whose noise nobody has taken out yet, with the surfaces that it shows.
struct Taken {
    options: Job,
    report: RenderReport,
    film: Option<Film>,
    /// Light on the surface, and how far off its brightness may be, squared.
    light: Vec<Vec4>,
    /// The same of fog before the surfaces, and how far away it is. Nothing without fog.
    fog: Vec<Vec4>,
    far: Vec<f32>,
    sight: Arc<Sight>,
}

/// The surfaces that a picture shows.
struct Sight {
    lens: Lens,
    width: usize,
    seen: Vec<Option<Seen>>,
    objects: Vec<(u64, Surface)>,
}

/// What is in the middle of a pixel.
#[derive(Clone, Copy)]
struct Seen {
    object: u32,
    face: u32,
    weights: Vec3,
    place: Vec3,
    /// From the corners of the face. Zero for a strand of hair.
    normal: Vec3,
}

/// Pictures of an animation in their order.
pub struct Steady {
    reach: usize,
    taken: VecDeque<Taken>,
    /// The next one of them to be finished.
    next: usize,
    /// What the last picture showed, and how much its samples differed there.
    last: Option<(Arc<Sight>, Vec<plan::Noise>)>,
    spread: Spread,
    samples: Vec<u32>,
}

fn upright([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a).normalize_or_zero()
}

fn at(corners: [Vec3; 3], weights: Vec3) -> Vec3 {
    corners[0] * weights.x + corners[1] * weights.y + corners[2] * weights.z
}

impl Sight {
    fn new(studio: &Studio, job: &Job, before: Option<&Self>) -> Result<Self, String> {
        let (count, lens) = job.settings.film_spec(&job.view)?;
        let bytes = count * size_of::<Option<Seen>>();
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let lens = lens.at(MIDDLE).into_owned();
        let width = job.settings.width as usize;
        let seen = (0..count).into_par_iter().map(|i| {
            let (origin, dir) = lens.middle(i, width);
            studio.seen(origin, dir)
        });
        let seen = seen.collect();
        let objects = studio.objects.iter().map(|o| (o.id, o.surface.clone()));
        let mut objects: Vec<_> = objects.collect();
        if let Some(before) = before {
            // Most things are the same in all pictures.
            let old: HashMap<u64, &Surface> = before.objects.iter().map(|(i, s)| (*i, s)).collect();
            for (id, surface) in &mut objects {
                if let Some(old) = old.get(id) {
                    surface.share(old);
                }
            }
        }
        Ok(Self {
            lens,
            width,
            seen,
            objects,
        })
    }

    /// Where each pixel's surface is in another picture: up to four of its pixels with how
    /// much each of them counts.
    fn within<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl IndexedParallelIterator<Item = Option<Near>> + 'a {
        let places: HashMap<u64, usize> = (other.objects.iter().enumerate())
            .map(|(i, (id, _))| (*id, i))
            .collect();
        let partners: Vec<_> = self
            .objects
            .iter()
            .map(|(id, surface)| {
                let there = *places.get(id)?;
                let same = &other.objects[there].1;
                (same.face_count() == surface.face_count()).then_some((there as u32, same))
            })
            .collect();
        self.seen.par_iter().map(move |seen| {
            let seen = seen.as_ref()?;
            let (object, surface) = partners[seen.object as usize]?;
            let corners = surface.face_positions_at(seen.face, MIDDLE);
            other.near(object, at(corners, seen.weights), upright(corners))
        })
    }

    /// The same where the surface would be, whatever the other picture shows there. A pixel
    /// without a surface is where it is.
    fn around<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl IndexedParallelIterator<Item = Option<Near>> + 'a {
        let (width, height) = (self.width, self.seen.len() / self.width);
        self.seen.par_iter().enumerate().map(move |(i, seen)| {
            let Some(seen) = seen else {
                return Some([(i, 1.), (0, 0.), (0, 0.), (0, 0.)]);
            };
            let spot = other.lens.find(seen.place)?.floor();
            let inside = spot.cmpge(Vec2::ZERO).all()
                && (spot.x as usize) < width
                && (spot.y as usize) < height;
            let there = || spot.y as usize * width + spot.x as usize;
            inside.then(|| [(there(), 1.), (0, 0.), (0, 0.), (0, 0.)])
        })
    }

    fn near(&self, object: u32, place: Vec3, normal: Vec3) -> Option<Near> {
        let spot = self.lens.find(place)? - 0.5;
        let near = NEAR * self.lens.scale * place.distance(self.lens.eye);
        let found = corners(spot, [self.width, self.seen.len() / self.width]);
        let found = found.map(|(i, weight)| {
            let Some(seen) = self.seen[i].as_ref().filter(|_| weight > 0.) else {
                return (0, 0.);
            };
            let apart = seen.place - place;
            let apart = match normal == Vec3::ZERO {
                true => apart.length(),
                false => apart.dot(normal).abs(),
            };
            let along = normal == Vec3::ZERO || seen.normal.dot(normal) > 0.8;
            match seen.object == object && apart < near && along {
                true => (i, weight),
                false => (0, 0.),
            }
        });
        (found.iter().map(|(_, weight)| weight).sum::<f32>() > 0.25).then_some(found)
    }
}

type Near = [(usize, f32); 4];

/// The four pixels around a spot with how much each of them counts.
fn corners(spot: Vec2, [width, height]: [usize; 2]) -> Near {
    let (low, part) = (spot.floor(), spot - spot.floor());
    let side = |far: isize, part: f32| if far == 1 { part } else { 1. - part };
    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| {
        let weight = side(x, part.x) * side(y, part.y);
        let (x, y) = (low.x as isize + x, low.y as isize + y);
        let inside = (0..width as isize).contains(&x) && (0..height as isize).contains(&y);
        match inside {
            true => (y as usize * width + x as usize, weight),
            false => (0, 0.),
        }
    })
}

/// Light between pixels, if enough of them have any.
fn blend(light: &[Vec4], near: Option<Near>) -> Vec4 {
    let (mut sum, mut variance, mut all) = (Vec3::ZERO, 0., 0.);
    for (i, weight) in near.into_iter().flatten() {
        let light = light[i];
        if weight > 0. && light.w >= 0. {
            sum += light.truncate() * weight;
            variance += light.w * weight * weight;
            all += weight;
        }
    }
    match all > 0.25 {
        true => (sum / all).extend(variance / (all * all)),
        false => Vec4::new(0., 0., 0., NONE),
    }
}

impl Taken {
    fn new(state: Paused, report: RenderReport, sight: Arc<Sight>) -> Result<Self, String> {
        let Paused {
            job: options,
            mut film,
            pixels,
            progress,
            ..
        } = state;
        if !progress.complete {
            return Err("Progressive sampling is incomplete".into());
        }
        for pixel in pixels {
            film.store(pixel, None, false);
        }
        let (mut light, mut fog, mut far) = (Vec::new(), Vec::new(), Vec::new());
        if let Some(cleaner) = &mut film.cleaner {
            cleaner.prepare(&mut film.pixels);
            light = cleaner.prepared();
            fog = cleaner.prepared_fog();
            if !fog.is_empty() {
                let guides = cleaner.saved_guides().iter();
                far = guides.map(|g| g.fog.w / g.samples.max(1.)).collect();
            }
        }
        Ok(Self {
            options,
            report,
            film: Some(film),
            light,
            fog,
            far,
            sight,
        })
    }

    /// The light of another picture on what this one shows.
    fn from(&self, other: &Self) -> Vec<Vec4> {
        let places = self.sight.within(&other.sight);
        places.map(|near| blend(&other.light, near)).collect()
    }

    /// The fog of another picture where that of this one is.
    fn fog_from(&self, other: &Self) -> Vec<Vec4> {
        if other.fog.is_empty() {
            return vec![Vec4::new(0., 0., 0., NONE); self.fog.len()];
        }
        let (own, width) = (&self.sight, self.sight.width);
        let lens = &other.sight.lens;
        let there = |(i, far): (usize, &f32)| {
            let (eye, dir) = own.lens.middle(i, width);
            let spot = lens.find(eye + dir * far.max(1e-3))? - 0.5;
            Some(corners(spot, [width, self.fog.len() / width]))
        };
        let places = self.far.par_iter().enumerate().map(there);
        places.map(|near| blend(&other.fog, near)).collect()
    }
}

impl Steady {
    /// Look at so many pictures before and after each one.
    pub fn new(reach: usize) -> Self {
        Self {
            reach,
            taken: VecDeque::new(),
            next: 0,
            last: None,
            spread: Spread::default(),
            samples: Vec::new(),
        }
    }

    /// How to spread the samples of the pictures from now on.
    pub fn spread(&mut self, spread: Spread) {
        self.spread = spread;
    }

    /// How many samples the pixels of the last picture got at most.
    pub fn samples(&self) -> &[u32] {
        &self.samples
    }

    /// Trace the picture after the last one and add it. Returns false if `progress`, which
    /// gets a number of rows, told to stop.
    ///
    /// Most samples go to the pixels that flickered most in the pictures before, wherever
    /// their surfaces are now: edges, soft shadows and smoke rather than even surfaces.
    pub fn trace(
        &mut self,
        renderer: &mut Renderer,
        job: &Job,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<bool, String> {
        plan::trace(self, renderer, job, progress)
    }

    /// Bytes for each pixel of each picture that it looks at.
    pub const BYTES: usize = size_of::<Vec4>() + size_of::<Option<Seen>>();

    /// The next picture, once those after it are there as well. None are awaited at the
    /// `end`.
    pub fn next(&mut self, end: bool) -> Result<Option<Frame>, String> {
        let awaited = if end { 0 } else { self.reach };
        if self.next + awaited >= self.taken.len() {
            return Ok(None);
        }
        let own = &self.taken[self.next];
        let light = self.together(self.next, &own.light, |other| own.from(other));
        let fog = match own.fog.is_empty() {
            true => Vec::new(),
            false => self.together(self.next, &own.fog, |other| own.fog_from(other)),
        };
        let own = &mut self.taken[self.next];
        let mut film = own.film.take().ok_or("The picture is finished")?;
        if let Some(cleaner) = &mut film.cleaner {
            cleaner.replace(light, fog);
        }
        let report = RenderReport {
            device: own.report.device.clone(),
            ..own.report
        };
        let frame = finish_frame(&own.options, film, None, report, |_, _| true)?;
        self.next += 1;
        if self.next > self.reach {
            self.taken.pop_front();
            self.next -= 1;
        }
        Ok(frame)
    }

    /// The average of a picture's light with what is the same in those around it.
    fn together(
        &self,
        picture: usize,
        own: &[Vec4],
        from: impl Fn(&Taken) -> Vec<Vec4>,
    ) -> Vec<Vec4> {
        let (width, count) = (self.taken[picture].sight.width, own.len());
        let bright = |v: Vec4| grain::brightness(v.truncate());
        let mut sums: Vec<_> = own.iter().map(|v| (*v, 1f32)).collect();
        let first = (picture + 1).saturating_sub(self.reach + 1);
        let others = self.taken.iter().enumerate().skip(first);
        for (_, other) in others
            .take(picture + self.reach + 1 - first)
            .filter(|(i, _)| *i != picture)
        {
            let there = from(other);
            let compared = own.par_iter().zip(&there).map(|(a, b)| {
                if a.w < 0. || b.w < 0. {
                    return Vec3::ZERO;
                }
                let (x, y) = (bright(*a), bright(*b));
                Vec3::new(x - y, a.w + b.w + (UNSEEN * x).powi(2), UNSEEN * x)
            });
            let wide = areas(&compared.collect::<Vec<_>>(), width, WIDE);
            sums.par_iter_mut().enumerate().for_each(|(i, (sum, all))| {
                let (here, found) = (own[i], there[i]);
                if here.w < 0. || found.w < 0. {
                    return;
                }
                let (mut differ, mut altogether) = (0., 0f32);
                let (mut ours, mut theirs, mut unseen) = (1e-20, 1e-20, 0.);
                for (j, _) in grain::around(i, width, count, 1, PATCH) {
                    let (a, b) = (own[j], there[j]);
                    if a.w >= 0. && b.w >= 0. {
                        let (x, y) = (bright(a), bright(b));
                        differ += (x - y).powi(2);
                        altogether += x - y;
                        (ours, theirs) = (ours + a.w, theirs + b.w);
                        unseen += (UNSEEN * x).powi(2);
                    }
                }
                let noise = ours + theirs + unseen;
                let strange = (differ / noise - ALIKE).max(0.)
                    + (altogether.powi(2) / noise - ALIKE_ALTOGETHER).max(0.)
                    + ((wide[i].x.powi(2) - wide[i].z.powi(2)) / (wide[i].y + 1e-20)
                        - ALIKE_ALTOGETHER)
                        .max(0.);
                // Much noise in the other picture would hide that its light is another one.
                let worth = ((ours + unseen) / (theirs + unseen)).min(1.);
                let weight = worth * (-strange).exp();
                *sum += (found.truncate() * weight).extend(found.w * weight * weight);
                *all += weight;
            });
        }
        let mean = |(sum, all): (Vec4, f32)| (sum.truncate() / all).extend(sum.w / (all * all));
        sums.into_par_iter().map(mean).collect()
    }
}

/// Sums over squares that reach so many pixels to each side.
fn areas(values: &[Vec3], width: usize, reach: usize) -> Vec<Vec3> {
    // One direction at a time, and the next one by turning the picture.
    let across = |from: &[Vec3], width: usize| -> Vec<Vec3> {
        let rows = from.par_chunks(width).map(|row| {
            let mut sums = Vec::with_capacity(width + 1);
            let mut sum = glam::DVec3::ZERO;
            sums.push(sum);
            for value in row {
                sum += value.as_dvec3();
                sums.push(sum);
            }
            let of = |x: usize| {
                let (low, high) = (x.saturating_sub(reach), (x + reach + 1).min(width));
                (sums[high] - sums[low]).as_vec3()
            };
            (0..width).map(of).collect::<Vec<_>>()
        });
        let rows: Vec<_> = rows.collect();
        let turned = (0..width).into_par_iter();
        let turned = turned.flat_map_iter(|x| rows.iter().map(move |row| row[x]));
        turned.collect()
    };
    let turned = across(values, width);
    across(&turned, values.len() / width)
}

/// Pictures show things where they are in the middle of the time.
const MIDDLE: f32 = 0.5;

impl Lens {
    /// Through the middle of a pixel and of the lens.
    fn middle(&self, i: usize, width: usize) -> (Vec3, Vec3) {
        let Crop { frame, at } = self.crop;
        let pixel = Vec2::new(
            (i % width + at[0] as usize) as f32 - frame[0] as f32 * 0.5,
            (i / width + at[1] as usize) as f32 - frame[1] as f32 * 0.5,
        );
        let p = (pixel + 0.5) * self.scale;
        let toward = self.forward + self.right * p.x - self.up * p.y;
        (self.eye, toward.normalize())
    }

    /// Where a place is in the picture, in pixels from its corner.
    fn find(&self, place: Vec3) -> Option<Vec2> {
        let Crop { frame, at } = self.crop;
        let way = place - self.eye;
        let far = way.dot(self.forward) * self.scale;
        let spot = Vec2::new(way.dot(self.right), -way.dot(self.up)) / far;
        let corner = Vec2::new(
            at[0] as f32 - frame[0] as f32 * 0.5,
            at[1] as f32 - frame[1] as f32 * 0.5,
        );
        (far > 0. && spot.is_finite()).then(|| spot - corner)
    }
}

impl Studio {
    /// The first surface that covers at least half of what is behind it.
    fn seen(&self, mut origin: Vec3, dir: Vec3) -> Option<Seen> {
        for _ in 0..64 {
            let (object, point) = self.nearest(origin, dir, f32::INFINITY, MIDDLE)?;
            let geometry = &self.objects[object as usize];
            let (face, weights) = (point.face, point.barycentric);
            let hit = self.shade(geometry, point, dir, MIDDLE)?;
            if hit.opacity >= 0.5 {
                let corners = geometry.surface.face_positions_at(face, MIDDLE);
                return Some(Seen {
                    object,
                    face,
                    weights,
                    place: at(corners, weights),
                    normal: upright(corners),
                });
            }
            origin = hit.position - hit.offset_normal;
        }
        None
    }
}
