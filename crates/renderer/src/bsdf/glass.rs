//! Each transmitted continuation crosses one dielectric boundary. Keep its
//! absolute index so subsequent interfaces can use the actual surrounding
//! medium. Reflection, thin leaves and cutout tests never change this state.
use super::*;

pub(crate) const NESTING: &str = "Invalid glass nesting. Use consistently oriented, non-intersecting shells with one mesh per material boundary";

#[derive(Default)]
pub(crate) struct Glass {
    // Empty paths do not allocate. Depth cannot exceed the number of bounces.
    layers: Vec<(u32, f32)>,
    left_initial: bool,
    /// The one color that is left, from red to violet, once glass has spread the light.
    pub(crate) wave: Option<f32>,
}

impl Hit {
    pub(crate) fn dielectric_boundary(&self) -> bool {
        self.glass > 0. && self.metallic < 1. && !self.unlit
    }
}

impl Glass {
    pub(crate) fn inside(&self) -> bool {
        !self.layers.is_empty()
    }

    // One unmatched exit is allowed for a
    // camera starting inside glass. Never guess the order of crossing solids.
    pub(crate) fn check(&self, hit: Option<&Hit>) -> Result<(), String> {
        let Some(hit) = hit.filter(|h| h.dielectric_boundary() && !h.patchy) else {
            return Ok(());
        };
        let valid = if hit.entering {
            !self.layers.iter().any(|&(id, _)| id == hit.object)
        } else {
            self.layers
                .last()
                .map_or(!self.left_initial, |&(id, _)| id == hit.object)
        };
        if !valid {
            return Err(NESTING.into());
        }
        Ok(())
    }

    /// A relative hit is local to the BSDF. Store the unmodified absolute
    /// IOR in the path on transmission. Reflection PDFs, direct lighting
    /// and continuation must all see the same relative interface.
    pub(crate) fn relative(&self, hit: &Hit) -> Option<Hit> {
        if !hit.dielectric_boundary() {
            return None;
        }
        if hit.patchy {
            let &(_, exterior) = self.layers.iter().rfind(|(id, _)| *id != hit.object)?;
            return (exterior != 1.).then(|| Hit {
                ior: hit.ior / exterior,
                ..hit.clone()
            });
        }
        let layers = if hit.entering {
            self.layers.as_slice()
        } else {
            let (&(id, _), outer) = self.layers.split_last()?;
            if id != hit.object {
                return None;
            }
            outer
        };
        let &(_, exterior) = layers.last()?;
        (exterior != 1.).then(|| Hit {
            ior: hit.ior / exterior,
            ..hit.clone()
        })
    }

    pub(crate) fn cross(&mut self, hit: &Hit) {
        if hit.patchy {
            self.layers.retain(|(id, _)| *id != hit.object);
            if hit.entering {
                self.layers.push((hit.object, hit.ior));
            }
        } else if hit.entering {
            self.layers.push((hit.object, hit.ior));
        } else if self.layers.pop().is_none() {
            self.left_initial = true;
        }
    }
}
