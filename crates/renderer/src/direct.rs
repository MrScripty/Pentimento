//! Connections of a path to the lamps.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Technique {
    Lamp,
    Gloss,
    Sheet,
    Skin,
}

impl Technique {
    pub(super) const ALL: [Self; 4] = [Self::Lamp, Self::Gloss, Self::Sheet, Self::Skin];
}

impl Studio {
    pub(super) fn direct(&self, hit: &Hit, path: &mut LightPath) -> Vec3 {
        let mut total = Vec3::ZERO;
        for light in 0..self.lights.light_count() {
            for method in Technique::ALL {
                let Some(c) = hit.connection(path, self, light, method) else {
                    continue;
                };
                let pass = if c.sample.shadows {
                    self.transmission(c.origin, c.sample.direction, c.sample.distance, hit.moment)
                } else {
                    self.volume_pass(c.origin, c.sample.direction, c.sample.distance)
                };
                let value = c.radiance * pass;
                total += value;
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(rec) = &mut path.recording {
                    rec.lamp(light, method, value, c.diffuse * pass);
                }
            }
        }
        total
    }
}

impl Hit {
    pub(super) fn connection(
        &self,
        path: &mut LightPath,
        studio: &Studio,
        source: usize,
        method: Technique,
    ) -> Option<Connection> {
        if self.unlit {
            return None;
        }
        let lamps = &studio.lights;
        let view = -path.dir;
        let share = self.below.as_ref().map_or(0., |b| b.share);
        let front = self.position + self.offset_normal;
        if self.hair.is_some() && !matches!(method, Technique::Lamp) {
            return None;
        }
        let (mut origin, normal) = match method {
            Technique::Lamp => (front, self.normal),
            Technique::Gloss if lamps.is_extended(source) => (front, self.normal),
            Technique::Sheet if self.sheet.0 > 0. => {
                (self.position - self.offset_normal, -self.normal)
            }
            Technique::Skin => {
                let entry = path.entry.as_ref()?;
                (
                    entry.position + entry.normal * self.offset_normal.length(),
                    entry.normal,
                )
            }
            _ => return None,
        };
        let mut sample = match method {
            Technique::Gloss => {
                lamps.along(source, origin, self.glance(view, &mut path.random)?)?
            }
            _ => lamps.sample(source, origin, path.random.pair())?,
        };
        let incoming = sample.direction;
        let cosine = match &self.hair {
            Some(_) => 1.,
            None => normal.dot(incoming),
        };
        if cosine <= 0. {
            return None;
        }
        let (response, _diffuse) = match method {
            _ if let Some(hair) = &self.hair => {
                let clear = hair.clearance(incoming);
                origin += incoming * clear;
                sample.distance -= clear;
                (hair.response(view, incoming).0, Vec3::ZERO)
            }
            Technique::Lamp | Technique::Gloss => {
                if !self.reflects(incoming) {
                    return None;
                }
                let body = self.body_brdf(view, incoming);
                if lamps.is_extended(source) {
                    // The lamp sample already includes the inverse PDF. With the
                    // balance heuristic both estimators use this same multiplier.
                    let pdf = lamps.density(source, origin, &sample);
                    let other = self.glance_density(view, incoming);
                    if !pdf.is_finite() || pdf <= 0. {
                        return None;
                    }
                    let shine = self.shine(view, incoming) * (pdf / (pdf + other));
                    if matches!(method, Technique::Lamp) {
                        (shine + body * (1. - share), body * (1. - share))
                    } else {
                        (shine, Vec3::ZERO)
                    }
                } else {
                    (
                        self.point_brdf(view, incoming) - body * share,
                        body * (1. - share),
                    )
                }
            }
            Technique::Sheet => {
                if incoming.dot(self.offset_normal) >= 0. {
                    return None;
                }
                (self.sheet_brdf(view, incoming), Vec3::ZERO)
            }
            Technique::Skin => {
                let entry = path.entry.as_ref()?;
                // Map the entry angle to the exit normal for the diffuse lobe.
                let local = glam::Quat::from_rotation_arc(entry.normal, self.normal) * incoming;
                {
                    let value = self.body_brdf(view, local) * entry.keep * share;
                    (value, value)
                }
            }
        };
        let radiance = response * (studio.working_space.from_rec709() * sample.irradiance) * cosine;
        (radiance != Vec3::ZERO).then_some(Connection {
            origin,
            sample,
            radiance,
            #[cfg(not(target_arch = "wasm32"))]
            diffuse: _diffuse * (studio.working_space.from_rec709() * sample.irradiance) * cosine,
        })
    }
}
