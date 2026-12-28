//! Show or bake the height of the active paint stack without starting an editor.
use super::*;
use crate::painted_height::BakeSource;
use painting::HeightMap;
use painting::poly_mesh::document::Polygons;
pub use pentimento_ipc::{PaintedHeightSettings, PaintedHeightView};
use std::sync::atomic::{AtomicBool, Ordering};

impl ProjectDocument {
    pub(super) fn bake_height(
        &mut self,
        key: &str,
        splits: u32,
        keep: bool,
        signal: &AtomicBool,
    ) -> Result<(), String> {
        let sun = *crate::lighting::daylight(&self.lighting.clone().unwrap_or_default()).back();
        let o = self.object(key)?;
        if o.animation.is_some() {
            return Err(crate::animation::DETACH.into());
        }
        let settings = o.painted_height.unwrap_or_default();
        if settings.view == PaintedHeightView::Hidden || settings.amount == 0. {
            return Err("Show the painted height with a nonzero amount before baking".into());
        }
        let mut layers = o.resolved_stack(sun, signal)?;
        let map = HeightMap::of(layers.document(), None, None);
        if map.most() == 0. {
            return Err("Nothing is painted with height on this object".into());
        }
        if signal.load(Ordering::Relaxed) {
            return Err("Height bake cancelled".into());
        }
        let (source, tangents) = if let Some(surface) = o.surface.take() {
            (BakeSource::Sculpted(surface.0), false)
        } else {
            let asset =
                Arc::unwrap_or_clone(o.mesh.take().ok_or("Missing painted mesh")?).restore();
            let tangents = asset.contains_attribute(Mesh::ATTRIBUTE_TANGENT);
            let source = match o.polygons.take() {
                Some(polygons) => BakeSource::Polygons(polygons.restore()?),
                None => BakeSource::Plain(asset),
            };
            (source, tangents)
        };
        let made = source.bake(Arc::new(map), settings.amount, splits, tangents)?;
        if let Some(sculpt) = made.sculpt {
            o.surface = Some(SurfaceDocument(sculpt.mesh().clone()));
        } else {
            if let Some(polygons) = made.polygons {
                let mesh = polygons
                    .current(&made.asset)
                    .ok_or("The baked polygons no longer match the mesh")?;
                o.polygons = Some(Polygons::Mesh(mesh.clone()));
            }
            o.mesh = Some(Arc::new(MeshDocument::capture(&made.asset)?));
        }
        if keep {
            o.painted_height = Some(PaintedHeightSettings {
                view: PaintedHeightView::Hidden,
                ..settings
            });
        } else {
            layers.take_height();
        }
        self.save_stack(key, &layers)
    }
}
