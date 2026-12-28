//! Edit a gradient in linear light, keeping its stops ordered.
use super::RampStop;

pub fn color_at(stops: &[RampStop], place: f32) -> [f32; 3] {
    if stops.is_empty() {
        return [0.0; 3];
    }
    let index = stops.partition_point(|s| s.at <= place);
    let next = (index < stops.len()).then_some(index);
    match next {
        Some(0) => stops[0].color,
        None => stops[stops.len() - 1].color,
        Some(next) => {
            let (a, b) = (stops[next - 1], stops[next]);
            let share = (place - a.at) / (b.at - a.at).max(1e-6);
            std::array::from_fn(|i| a.color[i] + (b.color[i] - a.color[i]) * share)
        }
    }
}
fn thousandths(place: f32) -> f32 {
    (place.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}
/// Moves a stop, which keeps its place in the list and so cannot pass a neighbor.
pub fn moved(stops: &[RampStop], index: usize, at: f32) -> Vec<RampStop> {
    if index >= stops.len() {
        return stops.to_vec();
    }
    let low = index.checked_sub(1).map_or(0.0, |i| stops[i].at);
    let high = stops.get(index + 1).map_or(1.0, |s| s.at);
    let mut stops = stops.to_vec();
    stops[index].at = thousandths(at.clamp(low, high.max(low)));
    stops
}
/// Adds the color that is there already. Gives the place of the new stop in the list.
pub fn added(stops: &[RampStop], at: f32) -> (Vec<RampStop>, usize) {
    let index = stops.partition_point(|s| s.at <= at);
    let color = color_at(stops, at);
    let mut stops = stops.to_vec();
    let at = thousandths(at);
    stops.insert(index, RampStop { at, color });
    (stops, index)
}
