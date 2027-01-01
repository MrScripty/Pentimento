//! Counter-addressed camera streams. The independent sampler retains its
//! original SplitMix sequence, including calls made after the Halton prefix.
use super::*;

/// The low-discrepancy option is for camera jobs with a fixed number of samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampler {
    #[default]
    Independent,
    Halton,
}

impl Sampler {
    pub(super) fn is_independent(&self) -> bool {
        *self == Self::Independent
    }
}

const BASES: [u32; 16] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53];

pub(super) struct Random {
    state: u64,
    rotation: u64,
    sample: u32,
    dimension: usize,
}

impl Random {
    pub(super) fn seeded(state: u64) -> Self {
        Self {
            state,
            rotation: 0,
            sample: 0,
            dimension: BASES.len(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn seed(&self) -> u64 {
        self.state
    }

    pub(super) fn camera(pixel: usize, seed: u32, sample: u32, sampler: Sampler) -> Self {
        let mut random = Self::for_path(pixel, seed, sample);
        if sampler == Sampler::Halton {
            random.rotation = Self::mix(Self::mix(pixel as u64) ^ u64::from(seed));
            random.sample = sample;
            random.dimension = 0;
        }
        random
    }

    // Scramble path identities before advancing the stream. Otherwise the
    // first paths of adjacent pixels can share shifted subsequences.
    pub(super) fn for_path(pixel: usize, seed: u32, sample: u32) -> Self {
        let stream = Self::mix((pixel as u64).wrapping_add(0x9e3779b97f4a7c15));
        Self::seeded(Self::mix(
            stream ^ (u64::from(seed) << 32) ^ u64::from(sample),
        ))
    }

    pub(super) fn mix(mut x: u64) -> u64 {
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        x ^ (x >> 31)
    }

    pub(super) fn next(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let Some(&base) = BASES.get(self.dimension) else {
            return (Self::mix(self.state) >> 40) as f32 / 16777216.;
        };
        // Each dimension has an independent Cranley-Patterson rotation.
        // Use a fixed 24-bit grid so conversion to f32 cannot round up to 1.
        let shift = Self::mix(self.rotation.wrapping_add(self.dimension as u64)) >> 40;
        self.dimension += 1;
        let mut step = 1. / f64::from(base);
        let mut n = self.sample;
        let mut value = 0.;
        while n != 0 {
            value += f64::from(n % base) * step;
            n /= base;
            step /= f64::from(base);
        }
        let fixed = ((value * 16777216.) as u64 + shift) & 0xff_ffff;
        fixed as f32 / 16777216.
    }

    pub(super) fn pair(&mut self) -> Vec2 {
        Vec2::new(self.next(), self.next())
    }

    pub(super) fn cosine_hemisphere(&mut self, n: Vec3) -> Vec3 {
        let (a, b) = n.any_orthonormal_pair();
        let (s, c) = (TAU * self.next()).sin_cos();
        let r = self.next();
        n * (1. - r).sqrt() + (a * c + b * s) * r.sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_first_dimension_stratifies_each_power_of_two_prefix() {
        for seed in [0, 7, u32::MAX] {
            let mut counts = [0u8; 256];
            for sample in 0..256 {
                let mut sequence = Random::camera(4, seed, sample, Sampler::Halton);
                let x = sequence.next();
                counts[(x * 256.) as usize] += 1;
                for _ in 1..BASES.len() {
                    assert!((0.0..1.0).contains(&sequence.next()));
                }
            }
            assert_eq!(counts, [1; 256]);
        }
    }

    #[test]
    fn independent_stream_resumes_after_the_rotated_prefix() {
        let mut original = Random::for_path(7, 45, 9);
        let mut sequence = Random::camera(7, 45, 9, Sampler::Halton);
        for _ in 0..BASES.len() {
            original.next();
            sequence.next();
        }
        for _ in 0..32 {
            assert_eq!(original.next(), sequence.next());
        }
        let first = |pixel, seed| Random::camera(pixel, seed, 9, Sampler::Halton).pair();
        assert_ne!(first(4, 0), first(5, 0));
        assert_ne!(first(4, 0), first(4, 1));
    }
}
