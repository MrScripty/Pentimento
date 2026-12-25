//! Memory of large planes, kept for the next ones.
//!
//! A material that is being set makes some hundred megabytes many times a second.
//! Getting that much from the system and giving it back takes longer than filling it.

use std::sync::Mutex;

/// Planes of each kind that are kept.
const KEPT: usize = 6;

#[derive(Default)]
pub struct Spare {
    colors: Mutex<Vec<Vec<[f32; 4]>>>,
    values: Mutex<Vec<Vec<f32>>>,
    bytes: Mutex<Vec<Vec<u8>>>,
}

fn take<T: Clone + Default>(kept: &Mutex<Vec<Vec<T>>>, count: usize) -> Vec<T> {
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    // Planes of another size belong to a texture that was resized.
    kept.retain(|plane| plane.len() == count);
    let found = kept.pop();
    drop(kept);
    found.unwrap_or_else(|| vec![T::default(); count])
}

fn give<T>(kept: &Mutex<Vec<Vec<T>>>, plane: Vec<T>) {
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    if kept.len() < KEPT && !plane.is_empty() {
        kept.push(plane);
    }
}

/// Planes come back with whatever they held before.
impl Spare {
    pub fn color(&self, count: usize) -> Vec<[f32; 4]> {
        take(&self.colors, count)
    }
    pub fn value(&self, count: usize) -> Vec<f32> {
        take(&self.values, count)
    }
    pub fn byte(&self, count: usize) -> Vec<u8> {
        take(&self.bytes, count)
    }
    pub fn keep_color(&self, plane: Vec<[f32; 4]>) {
        give(&self.colors, plane);
    }
    pub fn keep_value(&self, plane: Vec<f32>) {
        give(&self.values, plane);
    }
    pub fn keep_byte(&self, plane: Vec<u8>) {
        give(&self.bytes, plane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planes_come_back_only_at_the_size_asked_for() {
        let spare = Spare::default();
        spare.keep_value(vec![5.0; 8]);
        spare.keep_value(vec![6.0; 4]);
        assert_eq!(spare.value(4), [6.0; 4]);
        assert_eq!(spare.value(8), [0.0; 8]);
        for _ in 0..100 {
            spare.keep_byte(vec![1; 16]);
        }
        assert_eq!(spare.bytes.lock().unwrap().len(), KEPT);
    }
}
