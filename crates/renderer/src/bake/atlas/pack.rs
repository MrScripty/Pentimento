//! Best-fit decreasing-height shelves. Quantize chart bounds before packing
//! to reserve complete texels on both sides even at non-power-of-two sizes.
use super::*;
use charts::Chart;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct Slot {
    min: DVec2,
    max: DVec2,
    rotated: bool,
}

fn place(charts: &[Chart], s: &AtlasSettings, density: f64, portrait: bool) -> Option<Vec<Slot>> {
    let (width, height) = if portrait {
        (s.height, s.width)
    } else {
        (s.width, s.height)
    };
    let margin = s.padding * 2;
    let mut shelves: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut used = 0;
    let mut slots = Vec::with_capacity(charts.len());
    for chart in charts {
        let extent = (chart.size * density).ceil().max(DVec2::ONE);
        if extent.x > f64::from(width - margin) || extent.y > f64::from(height - margin) {
            return None;
        }
        let (w, h) = (extent.x as u32 + margin, extent.y as u32 + margin);
        // Prior shelves are at least as tall as this chart.
        let (x, y) = if let Some((&remaining, rows)) = shelves.range_mut(w..).next() {
            let y = rows.pop()?;
            if rows.is_empty() {
                shelves.remove(&remaining);
            }
            (width - remaining, y)
        } else {
            let y = used;
            used += h;
            if used > height {
                return None;
            }
            (0, y)
        };
        let remaining = width - x - w;
        if remaining > margin {
            shelves.entry(remaining).or_default().push(y);
        }
        let min = DVec2::new((x + s.padding) as f64, (y + s.padding) as f64);
        let max = min + extent;
        let swap = |v: DVec2| if portrait { DVec2::new(v.y, v.x) } else { v };
        slots.push(Slot {
            min: swap(min),
            max: swap(max),
            rotated: portrait,
        });
    }
    Some(slots)
}

fn density(charts: &[Chart], s: &AtlasSettings, portrait: bool) -> Option<(f64, Vec<Slot>)> {
    if let Some(d) = s.texels_per_meter {
        return place(charts, s, d as f64, portrait).map(|slots| (d as f64, slots));
    }
    let area = charts.iter().map(|c| c.size.element_product()).sum::<f64>();
    let mut high = ((s.width * s.height) as f64 / area).sqrt();
    // A long, thin strip can be many orders of magnitude below the area bound.
    let size = DVec2::new(s.width as f64, s.height as f64);
    let size = if portrait {
        DVec2::new(size.y, size.x)
    } else {
        size
    };
    for chart in charts {
        high = high.min(((size - (2 * s.padding) as f64) / chart.size).min_element());
    }
    let mut best = None;
    let mut low = 0.;
    for _ in 0..26 {
        let d = (low + high) * 0.5;
        if let Some(slots) = place(charts, s, d, portrait) {
            low = d;
            best = Some((d, slots));
        } else {
            high = d;
        }
    }
    best
}

/// Normalized f32 UVs can round a chart edge into an adjacent texel. Round
/// inward only at such edges so dilation cannot steal a neighbor's gutter.
fn texel(x: f64, min: f64, max: f64, size: u32) -> f32 {
    let size = f64::from(size);
    let uv = (x.clamp(min, max) / size) as f32;
    let p = f64::from(uv) * size;
    if p < min {
        uv.next_up()
    } else if p > max {
        uv.next_down()
    } else {
        uv
    }
}

pub(super) fn pack(
    charts: &mut [Chart],
    objects: &mut [AtlasObject],
    s: &AtlasSettings,
) -> Result<f32, String> {
    charts.sort_by(|a, b| {
        b.size
            .y
            .total_cmp(&a.size.y)
            .then(b.size.x.total_cmp(&a.size.x))
    });
    let (density, slots) = [false, true]
        .into_iter()
        .filter_map(|portrait| density(charts, s, portrait))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .ok_or_else(|| {
            format!(
                "{} charts cannot fit in {} × {}. Increase resolution or reduce density or padding",
                charts.len(),
                s.width,
                s.height
            )
        })?;
    let size = DVec2::new(s.width as f64, s.height as f64);
    for (id, (chart, slot)) in charts.iter_mut().zip(slots).enumerate() {
        let obj = &mut objects[chart.object];
        for (&face, corners) in chart.faces.iter().zip(&mut chart.triangles) {
            obj.charts[face as usize] = id as u32;
            for (i, uv) in corners.iter_mut().enumerate() {
                let point = if slot.rotated {
                    DVec2::new(chart.size.y - uv.y, uv.x)
                } else {
                    *uv
                };
                let p = point * density + slot.min;
                let packed = Vec2::new(
                    texel(p.x, slot.min.x, slot.max.x, s.width),
                    texel(p.y, slot.min.y, slot.max.y, s.height),
                );
                obj.uvs[3 * face as usize + i] = packed.to_array();
                *uv = packed.as_dvec2() * size;
            }
        }
        if !charts::valid(&chart.triangles) {
            return Err(format!(
                "Atlas UV precision is insufficient for object {} chart {id}",
                obj.object
            ));
        }
    }
    let density = density as f32;
    if !density.is_finite() || density <= 0. {
        return Err("Atlas density overflows its numeric range".into());
    }
    Ok(density)
}
