//! One wave per path depth, followed by bounded shadow batches per light and sampling technique.
//! Paths retain independent random streams even as shadow rays are compacted.
use super::super::{Hit, LightPath, direct::Technique};
use super::*;
use rayon::prelude::*;

impl Intersector {
    pub(in super::super) fn wave(
        &mut self,
        studio: &Studio,
        paths: &mut [&mut LightPath],
    ) -> Result<Vec<(Option<Hit>, Vec3)>, String> {
        let mut rays: Vec<_> = paths
            .iter()
            .map(|path| (path.origin, path.dir, f32::INFINITY))
            .collect();
        let contacts = self.intersect(&rays)?;
        let mut hits: Vec<_> = paths
            .par_iter_mut()
            .zip(contacts)
            .map(|(path, contact)| {
                let hit =
                    contact.and_then(|(object, point)| studio.gpu_visible(path, object, point));
                if let Some(hit) = &hit {
                    path.prepare_entry(studio, hit);
                }
                (hit, Vec3::ZERO)
            })
            .collect();

        let sheet = hits
            .iter()
            .any(|(h, _)| h.as_ref().is_some_and(|h| h.sheet.0 > 0.));
        let skin = paths.iter().any(|p| p.entry.is_some());
        for source in 0..studio.lights.light_count() {
            for method in Technique::ALL {
                match method {
                    Technique::Gloss if !studio.lights.is_extended(source) => continue,
                    Technique::Sheet if !sheet => continue,
                    Technique::Skin if !skin => continue,
                    _ => (),
                }
                rays.clear();
                let pending: Vec<_> = hits
                    .par_iter_mut()
                    .zip(paths.par_iter_mut())
                    .filter_map(|((hit, total), path)| {
                        let boundary = hit.as_ref()?;
                        let relative = path.glass.relative(boundary);
                        let hit = relative.as_ref().unwrap_or(boundary);
                        let connection = hit.connection(path, studio, source, method)?;
                        if !connection.sample.shadows {
                            let pass = studio.volume_pass(
                                connection.origin,
                                connection.sample.direction,
                                connection.sample.distance,
                            );
                            *total += connection.radiance * pass;
                            if let Some(rec) = &mut path.recording {
                                rec.lamp(
                                    source,
                                    method,
                                    connection.radiance * pass,
                                    connection.diffuse * pass,
                                );
                            }
                            return None;
                        }
                        Some((total, connection, &mut path.recording))
                    })
                    .collect();
                rays.extend(
                    pending
                        .iter()
                        .map(|(_, c, _)| (c.origin, c.sample.direction, c.sample.distance)),
                );
                let blockers = self.intersect(&rays)?;
                pending.into_par_iter().zip(blockers).for_each(
                    |((total, c, recording), blocker)| {
                        let transmission = studio.shadow_transmission(
                            c.origin,
                            c.sample.direction,
                            c.sample.distance,
                            blocker,
                        );
                        if transmission != Vec3::ZERO {
                            let value = c.radiance * transmission;
                            *total += value;
                            if let Some(rec) = recording {
                                rec.lamp(source, method, value, c.diffuse * transmission);
                            }
                        }
                    },
                );
            }
        }
        Ok(hits)
    }
}

impl Studio {
    pub(super) fn shadow_transmission(
        &self,
        origin: Vec3,
        dir: Vec3,
        distance: f32,
        contact: Intersection,
    ) -> Vec3 {
        if contact
            .as_ref()
            .is_some_and(|(i, _)| self.objects[*i].volume_only())
        {
            return self.transmission(origin, dir, distance);
        }
        let blocker =
            contact.and_then(|(object, point)| self.shade(&self.objects[object], point, dir));
        self.transmission_from(origin, dir, distance, blocker)
    }
}
