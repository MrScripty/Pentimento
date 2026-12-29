//! How a surface takes light, beyond its colour, roughness and metalness.
//!
//! A [`Shades`] holds every property of one point as a number from 0 to 1, so that all
//! of them blend, filter and pack alike. What only matters where light spreads, or where
//! it comes through, is stored multiplied by how much that happens. Half skin and half
//! stone then has half of the amounts and still the full reach.
//!
//! A layer keeps its properties as a [`Shading`]. Most of them are the same everywhere,
//! and those are one number instead of a plane.

use crate::plane::Plane;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The properties of one point, in the order of [`Property::ALL`].
pub type Shades = [f32; Property::COUNT];

/// Lengths of 1 in [`Shades`], in metres.
pub const LONGEST: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    /// Strength of reflections of what is no metal. 0.5 is that of most materials.
    Reflections,
    /// The part of the light that enters and spreads below the surface.
    Scatter,
    /// How far red, green and blue spread in the scene, times `Scatter`.
    ReachRed,
    ReachGreen,
    ReachBlue,
    /// How much light that entered on the far side of a thin part shows, times `Scatter`.
    Glow,
    /// The part of the light that goes through to the other side of a thin sheet.
    Through,
    /// Its colour there, times `Through`.
    ThroughRed,
    ThroughGreen,
    ThroughBlue,
    /// Thickness of the sheet, times `Through`.
    Thickness,
    Transmission,
    Coat,
    Emission,
    Sheen,
}

impl Property {
    pub const COUNT: usize = 15;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Reflections,
        Self::Scatter,
        Self::ReachRed,
        Self::ReachGreen,
        Self::ReachBlue,
        Self::Glow,
        Self::Through,
        Self::ThroughRed,
        Self::ThroughGreen,
        Self::ThroughBlue,
        Self::Thickness,
        Self::Transmission,
        Self::Coat,
        Self::Emission,
        Self::Sheen,
    ];
    pub const FINISH: [Self; 4] = [Self::Transmission, Self::Coat, Self::Emission, Self::Sheen];
    pub const REACH: [Self; 3] = [Self::ReachRed, Self::ReachGreen, Self::ReachBlue];
    pub const THROUGH_COLOR: [Self; 3] = [Self::ThroughRed, Self::ThroughGreen, Self::ThroughBlue];

    /// What an ordinary material has.
    pub const fn ordinary(self) -> f32 {
        match self {
            Self::Reflections => 0.5,
            _ => 0.0,
        }
    }
}

/// An ordinary material.
pub const ORDINARY: Shades = {
    let mut all = [0.0; Property::COUNT];
    all[Property::Reflections as usize] = Property::Reflections.ordinary();
    all
};

/// A number for each texel, or the same for all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Spread {
    Even(f32),
    Texels(Plane<f32>),
}

impl Spread {
    #[inline]
    pub fn at(&self, i: usize) -> f32 {
        match self {
            Self::Even(v) => *v,
            Self::Texels(plane) => plane[i],
        }
    }
    pub fn even(&self) -> Option<f32> {
        match self {
            Self::Even(v) => Some(*v),
            Self::Texels(_) => None,
        }
    }
    fn is_valid(&self, count: usize) -> bool {
        let valid = |v: &f32| v.is_finite() && (0.0..=1.0).contains(v);
        match self {
            Self::Even(v) => valid(v),
            Self::Texels(plane) => {
                plane.len() == count && plane.all(|values| values.iter().all(valid))
            }
        }
    }
    fn plane(&self) -> Option<&Plane<f32>> {
        match self {
            Self::Even(_) => None,
            Self::Texels(plane) => Some(plane),
        }
    }
    /// The plane, which is made if all texels had the same number.
    pub fn plane_mut(&mut self, count: usize) -> &mut Plane<f32> {
        if let Self::Even(v) = self {
            *self = Self::Texels(Plane::even(*v, count));
        }
        match self {
            Self::Texels(plane) => plane,
            Self::Even(_) => unreachable!("replaced above"),
        }
    }
}

/// The shading of a layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shading {
    /// In the order of [`Property::ALL`]. Files name them, and leave out what is
    /// ordinary.
    #[serde(with = "named")]
    pub channels: [Spread; Property::COUNT],
    /// How far they cover those of the layers below.
    #[serde(default = "whole", skip_serializing_if = "is_whole")]
    pub coverage: Spread,
}

fn whole() -> Spread {
    Spread::Even(1.0)
}
fn is_whole(coverage: &Spread) -> bool {
    coverage.even() == Some(1.0)
}

impl Shading {
    /// The same everywhere.
    pub fn even(shades: Shades) -> Self {
        Self {
            channels: shades.map(Spread::Even),
            coverage: whole(),
        }
    }
    #[inline]
    pub fn at(&self, i: usize) -> Shades {
        std::array::from_fn(|k| self.channels[k].at(i))
    }
    /// The one look of the whole layer, if it has one and covers everything.
    pub fn sole(&self) -> Option<Shades> {
        let mut out = ORDINARY;
        for (out, channel) in out.iter_mut().zip(&self.channels) {
            *out = channel.even()?;
        }
        is_whole(&self.coverage).then_some(out)
    }
    pub fn is_valid(&self, count: usize) -> bool {
        self.channels
            .iter()
            .chain([&self.coverage])
            .all(|c| c.is_valid(count))
    }
    /// Whether every plane has this many texels.
    pub fn is_sized(&self, count: usize) -> bool {
        self.held().all(|plane| plane.len() == count)
    }
    /// How many planes it holds.
    pub fn planes(&self) -> usize {
        self.held().count()
    }
    pub(crate) fn held(&self) -> impl Iterator<Item = &Plane<f32>> {
        let all = self.channels.iter().chain([&self.coverage]);
        all.filter_map(Spread::plane)
    }
    /// Every plane it holds.
    pub fn planes_mut(&mut self) -> impl Iterator<Item = &mut Plane<f32>> {
        let all = self.channels.iter_mut().chain([&mut self.coverage]);
        all.filter_map(|c| match c {
            Spread::Even(_) => None,
            Spread::Texels(plane) => Some(plane),
        })
    }
    pub fn bytes(&self) -> usize {
        size_of::<Self>() + self.held().map(|p| p.len() * 4).sum::<usize>()
    }
}

/// `above` over `below`, as far as `covered` says.
#[inline]
pub fn over(above: &Shades, covered: f32, below: &mut Shades) {
    for (below, above) in below.iter_mut().zip(above) {
        *below += (above - *below) * covered;
    }
}

/// How far something shows at a texel.
pub type Cover<'a> = &'a (dyn Fn(usize) -> f32 + Sync);

/// One layer's shading over that of another. Each comes with how far its layer shows at
/// a texel, without the coverage of the shading itself. Properties that both have alike
/// stay one number.
pub fn merged(
    upper: Option<(&Shading, Cover)>,
    lower: Option<(&Shading, Cover)>,
    count: usize,
) -> Option<Shading> {
    let both: Vec<_> = upper.into_iter().chain(lower).collect();
    let (first, _) = both.first()?;
    // How much of each is left in the result, and how far that covers.
    let shares = |i: usize| {
        let mut left = 1.0;
        let mut out = [0.0; 2];
        for (out, (shading, cover)) in out.iter_mut().zip(&both) {
            let covered = (cover(i) * shading.coverage.at(i)).clamp(0.0, 1.0);
            *out = left * covered;
            left *= 1.0 - covered;
        }
        (out, (1.0 - left).clamp(0.0, 1.0))
    };
    let plane = |value: Cover| {
        let plane = crate::threads::each(count, |i| value(i as usize));
        match plane.first() {
            Some(one) if plane.iter().all(|v| v == one) => Spread::Even(*one),
            _ => Spread::Texels(plane.into()),
        }
    };
    let coverage = plane(&|i| shares(i).1);
    let channels = std::array::from_fn(|k| {
        let alike = both.iter().all(|(s, _)| {
            let (a, b) = (s.channels[k].even(), first.channels[k].even());
            a.is_some() && a == b
        });
        if alike || both.len() == 1 {
            return first.channels[k].clone();
        }
        plane(&|i| {
            let (parts, whole) = shares(i);
            if whole <= 0.0 {
                return Property::ALL[k].ordinary();
            }
            let sum = both.iter().zip(parts);
            let sum: f32 = sum.map(|((s, _), part)| s.channels[k].at(i) * part).sum();
            (sum / whole).clamp(0.0, 1.0)
        })
    });
    Some(Shading { channels, coverage })
}

/// Properties by their name, without those of an ordinary material.
mod named {
    use super::*;

    pub fn serialize<S: Serializer>(
        channels: &[Spread; Property::COUNT],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        for (property, channel) in Property::ALL.iter().zip(channels) {
            if channel.even() != Some(property.ordinary()) {
                map.serialize_entry(property, channel)?;
            }
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[Spread; Property::COUNT], D::Error> {
        struct Channels;
        impl<'de> Visitor<'de> for Channels {
            type Value = [Spread; Property::COUNT];
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("properties of a surface by their name")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut channels = ORDINARY.map(Spread::Even);
                let mut seen = [false; Property::COUNT];
                while let Some((property, channel)) = map.next_entry::<Property, Spread>()? {
                    if std::mem::replace(&mut seen[property as usize], true) {
                        return Err(A::Error::custom("a property is there twice"));
                    }
                    channels[property as usize] = channel;
                }
                Ok(channels)
            }
        }
        deserializer.deserialize_map(Channels)
    }
}

/// How properties go into a texture of four bytes to a texel, and which of them are the
/// same wherever they matter and need no room there.
///
/// The texture is one to three tiles below each other, each as large as the painted one:
/// first `Scatter`, `Glow`, `Through` and `Reflections`; then the three
/// reaches, if their proportions change; then the colour of the far side and the
/// thickness, if those do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Packing {
    /// The longest reach. The second tile holds shares of it.
    pub longest: f32,
    /// The reaches as shares of the longest, unless there is a tile for them.
    pub reach: Option<[f32; 3]>,
    /// The thickest sheet. The third tile holds shares of it.
    pub thickest: f32,
    /// Colour and thickness of sheets, unless there is a tile for them.
    pub through: Option<[f32; 4]>,
    /// Whether light comes through anywhere, and whether it shines on the far side of
    /// what scatters.
    pub sheets: bool,
    pub glows: bool,
    pub scatters: bool,
    /// Optional RGBA tile for glass, coat, emission and sheen.
    pub finish: bool,
    pub transmits: bool,
}

/// One step of a byte.
const STEP: f32 = 1.0 / 255.0;
/// How far proportions may differ before they need a tile.
const ALIKE: f32 = 0.02;
/// Error of a product that went through 16 bits. Divided by a small amount, it grows.
const GRAIN: f32 = 2.0e-5;

/// What was found in some texels.
#[derive(Clone, Copy, Debug)]
pub struct Survey {
    /// The texels with the most of `Scatter` and `Through`, whose proportions count.
    most: [Shades; 2],
    longest: f32,
    thickest: f32,
    glow: f32,
    finish: bool,
    transmits: bool,
}

impl Default for Survey {
    fn default() -> Self {
        Self {
            most: [ORDINARY; 2],
            longest: 0.0,
            thickest: 0.0,
            glow: 0.0,
            finish: false,
            transmits: false,
        }
    }
}

const SCATTER: usize = Property::Scatter as usize;
const GLOW: usize = Property::Glow as usize;
const THROUGH: usize = Property::Through as usize;
const THICKNESS: usize = Property::Thickness as usize;

/// A property that was multiplied by an amount, alone again.
#[inline]
fn apart(product: f32, amount: f32) -> f32 {
    if amount > STEP * 0.5 {
        (product / amount).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn reach_of(s: &Shades) -> [f32; 3] {
    Property::REACH.map(|p| apart(s[p as usize], s[SCATTER]))
}
fn through_of(s: &Shades) -> [f32; 4] {
    let [r, g, b] = Property::THROUGH_COLOR.map(|p| apart(s[p as usize], s[THROUGH]));
    [r, g, b, apart(s[THICKNESS], s[THROUGH])]
}

impl Survey {
    pub fn of(texels: &[Shades]) -> Self {
        let mut out = Self::default();
        for s in texels {
            out.finish |= Property::FINISH.iter().any(|p| s[*p as usize] > STEP * 0.5);
            out.transmits |= s[Property::Transmission as usize] > STEP * 0.5;
            if s[SCATTER] > out.most[0][SCATTER] {
                out.most[0] = *s;
            }
            if s[THROUGH] > out.most[1][THROUGH] {
                out.most[1] = *s;
            }
            if s[SCATTER] > STEP * 0.5 {
                let longest = reach_of(s).into_iter().fold(0.0, f32::max);
                out.longest = out.longest.max(longest - GRAIN / s[SCATTER]);
                out.glow = out.glow.max(s[GLOW]);
            }
            if s[THROUGH] > STEP * 0.5 {
                out.thickest = out.thickest.max(through_of(s)[3] - GRAIN / s[THROUGH]);
            }
        }
        out
    }
    pub fn and(self, other: Self) -> Self {
        let more = |k: usize, at: usize| match self.most[k][at] >= other.most[k][at] {
            true => self.most[k],
            false => other.most[k],
        };
        Self {
            most: [more(0, SCATTER), more(1, THROUGH)],
            longest: self.longest.max(other.longest),
            thickest: self.thickest.max(other.thickest),
            glow: self.glow.max(other.glow),
            finish: self.finish || other.finish,
            transmits: self.transmits || other.transmits,
        }
    }
    /// A packing without the tiles for proportions. [`Packing::misfit`] tells for each
    /// texel whether they are needed.
    pub fn packing(&self) -> Packing {
        let [scatter, through] = self.most;
        let longest = self.longest;
        let reach = reach_of(&scatter).map(|r| if longest > 0.0 { r / longest } else { 0.0 });
        let [r, g, b, thickness] = through_of(&through);
        let share = apart(thickness, self.thickest);
        Packing {
            longest,
            reach: Some(reach),
            thickest: self.thickest,
            through: Some([r, g, b, share]),
            sheets: through[THROUGH] > STEP * 0.5,
            glows: self.glow > STEP * 0.5,
            scatters: scatter[SCATTER] > STEP * 0.5,
            finish: self.finish,
            transmits: self.transmits,
        }
    }
}

/// What a texel shows that a packing cannot say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Misfit {
    pub reach: bool,
    pub through: bool,
    /// Something is longer, thicker or there at all, which was not so before.
    pub range: bool,
}

impl Misfit {
    pub fn and(self, other: Self) -> Self {
        Self {
            reach: self.reach || other.reach,
            through: self.through || other.through,
            range: self.range || other.range,
        }
    }
    pub fn any(self) -> bool {
        self.reach || self.through || self.range
    }
}

impl Packing {
    /// How everything is packed if it is the same everywhere.
    pub fn even(shades: &Shades) -> Self {
        Survey::of(&[*shades]).packing()
    }
    /// Whether the renderer has to do more than for an ordinary material.
    pub fn matters(&self) -> bool {
        self.scatters || self.sheets || self.finish
    }
    pub fn tiles(&self) -> usize {
        1 + usize::from(self.reach.is_none())
            + usize::from(self.through.is_none())
            + usize::from(self.finish)
    }
    /// The same with tiles for what did not fit.
    pub fn widened(mut self, misfit: Misfit) -> Self {
        if misfit.reach {
            self.reach = None;
        }
        if misfit.through {
            self.through = None;
        }
        self
    }
    /// What of some texels has no place in this packing.
    pub fn misfit(&self, texels: &[Shades]) -> Misfit {
        let mut out = Misfit::default();
        for s in texels {
            out.range |=
                !self.finish && Property::FINISH.iter().any(|p| s[*p as usize] > STEP * 0.5);
            out.range |= !self.transmits && s[Property::Transmission as usize] > STEP * 0.5;
            if s[SCATTER] > STEP * 0.5 {
                let (reach, slack) = (reach_of(s), 4.0 * GRAIN / s[SCATTER]);
                out.range |= !self.scatters || (s[GLOW] > STEP * 0.5 && !self.glows);
                out.range |= reach.iter().any(|r| *r > self.longest * 1.001 + slack);
                if let Some(known) = self.reach {
                    let slack = slack + ALIKE * self.longest;
                    let mut pairs = reach.iter().zip(known);
                    out.reach |= pairs.any(|(a, b)| (a - b * self.longest).abs() > slack);
                }
            }
            if s[THROUGH] > STEP * 0.5 {
                let (through, slack) = (through_of(s), 4.0 * GRAIN / s[THROUGH]);
                out.range |= !self.sheets || through[3] > self.thickest * 1.001 + slack;
                if let Some(known) = self.through {
                    let mut colors = through[..3].iter().zip(known);
                    let color = colors.any(|(a, b)| (a - b).abs() > ALIKE + slack);
                    let thickness = (through[3] - known[3] * self.thickest).abs();
                    out.through |= color || thickness > ALIKE * self.thickest + slack;
                }
            }
        }
        out
    }
    /// One texel in each tile there is.
    pub fn texel(&self, s: &Shades) -> [[u8; 4]; 4] {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let first = [
            s[SCATTER],
            s[GLOW],
            s[THROUGH],
            s[Property::Reflections as usize],
        ];
        let [r, g, b] = Property::REACH.map(|p| match self.longest > 0.0 {
            true => byte(s[p as usize] / self.longest),
            false => 0,
        });
        let [x, y, z] = Property::THROUGH_COLOR.map(|p| byte(s[p as usize]));
        let thickness = match self.thickest > 0.0 {
            true => byte(s[THICKNESS] / self.thickest),
            false => 0,
        };
        let (reach, through) = ([r, g, b, 255], [x, y, z, thickness]);
        let mut tiles = [first.map(byte), [0; 4], [0; 4], [0; 4]];
        if self.reach.is_none() {
            tiles[1] = reach;
        }
        if self.through.is_none() {
            tiles[1 + usize::from(self.reach.is_none())] = through;
        }
        if self.finish {
            tiles[self.tiles() - 1] = Property::FINISH.map(|p| byte(s[p as usize]));
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin(amount: f32, reach: [f32; 3], glow: f32) -> Shades {
        let mut s = ORDINARY;
        s[SCATTER] = amount;
        for (p, r) in Property::REACH.iter().zip(reach) {
            s[*p as usize] = r * amount;
        }
        s[GLOW] = glow * amount;
        s
    }

    #[test]
    fn finish_uses_only_the_last_tile_and_round_trips_named_channels() {
        let mut shades = ORDINARY;
        for (p, amount) in Property::FINISH.into_iter().zip([0.25, 0.5, 0.75, 1.0]) {
            shades[p as usize] = amount;
        }
        let plain = Packing::even(&ORDINARY);
        assert_eq!(plain.tiles(), 1);
        assert!(plain.misfit(&[shades]).range);
        let packing = Packing::even(&shades);
        assert!(packing.transmits);
        for reach in [false, true] {
            for through in [false, true] {
                let p = packing.widened(Misfit {
                    reach,
                    through,
                    range: false,
                });
                assert_eq!(p.tiles(), 2 + usize::from(reach) + usize::from(through));
                assert_eq!(p.texel(&shades)[p.tiles() - 1], [64, 128, 191, 255]);
            }
        }
        let text = serde_json::to_string(&Shading::even(shades)).unwrap();
        assert_eq!(
            serde_json::from_str::<Shading>(&text).unwrap().sole(),
            Some(shades)
        );
    }

    #[test]
    fn files_name_only_what_is_not_ordinary() {
        let mut shading = Shading::even(skin(0.5, [0.02, 0.01, 0.004], 1.0));
        *shading.channels[SCATTER].plane_mut(3) = vec![0.0, 0.5, 1.0].into();
        let text = serde_json::to_string(&shading).unwrap();
        assert!(text.contains("scatter") && text.contains("reach_red"));
        assert!(!text.contains("reflections") && !text.contains("thickness"));
        assert!(!text.contains("coverage"));
        assert_eq!(serde_json::from_str::<Shading>(&text).unwrap(), shading);
        assert!(shading.is_valid(3) && !shading.is_valid(4));
        for bad in [
            r#"{"channels":{"colour":{"Even":0.5}}}"#,
            r#"{"channels":{"glow":{"Even":0.5},"glow":{"Even":0.1}}}"#,
            r#"{"channels":{},"more":1}"#,
        ] {
            assert!(serde_json::from_str::<Shading>(bad).is_err(), "{bad}");
        }
        let far = r#"{"channels":{"glow":{"Even":2.0}}}"#;
        assert!(!serde_json::from_str::<Shading>(far).unwrap().is_valid(3));
    }

    #[test]
    fn half_covered_skin_keeps_its_reach_and_needs_one_tile() {
        let whole = skin(1.0, [0.02, 0.01, 0.004], 0.5);
        let mut half = ORDINARY;
        over(&whole, 0.5, &mut half);
        assert_eq!(half[SCATTER], 0.5);
        for (a, b) in reach_of(&half).iter().zip([0.02, 0.01, 0.004]) {
            assert!((a - b).abs() < 1.0e-6);
        }
        let texels = [ORDINARY, half, whole];
        let packing = Survey::of(&texels).packing();
        assert!(!packing.misfit(&texels).any());
        assert_eq!(packing.tiles(), 1);
        assert!(packing.scatters && packing.glows && !packing.sheets);
        assert_eq!(packing.texel(&whole)[0], [255, 128, 0, 128]);
        assert_eq!(packing.texel(&half)[0], [128, 64, 0, 128]);
    }

    #[test]
    fn two_reaches_need_a_tile_and_a_longer_one_a_new_packing() {
        let (skin_a, skin_b) = (
            skin(1.0, [0.02, 0.01, 0.004], 0.0),
            skin(1.0, [0.01, 0.01, 0.01], 0.0),
        );
        let texels = [skin_a, skin_b];
        let packing = Survey::of(&texels).packing();
        let misfit = packing.misfit(&texels);
        assert!(misfit.reach && !misfit.range);
        let packing = packing.widened(misfit);
        assert!(!packing.misfit(&texels).any());
        assert_eq!(packing.tiles(), 2);
        assert_eq!(packing.texel(&skin_b)[1], [128, 128, 128, 255]);
        assert!(packing.misfit(&[skin(1.0, [0.05; 3], 0.0)]).range);
        assert!(packing.misfit(&[skin(1.0, [0.01; 3], 1.0)]).range);
    }

    #[test]
    fn merging_covers_like_showing_both() {
        let (a, b) = (
            Shading::even(skin(1.0, [0.02; 3], 1.0)),
            Shading::even(skin(0.5, [0.01; 3], 0.0)),
        );
        let part = |i: usize| i as f32 / 4.0;
        let both = merged(Some((&a, &part)), Some((&b, &|_| 0.5)), 5).unwrap();
        assert!(both.is_valid(5));
        // What both leave alone needs no plane.
        assert_eq!(
            both.channels[Property::Reflections as usize].even(),
            Some(0.5)
        );
        for i in 0..5 {
            let mut shown = ORDINARY;
            over(&b.at(i), 0.5, &mut shown);
            over(&a.at(i), part(i), &mut shown);
            let mut again = ORDINARY;
            over(&both.at(i), both.coverage.at(i), &mut again);
            for (x, y) in shown.iter().zip(again) {
                assert!((x - y).abs() < 1.0e-6, "{x} {y}");
            }
        }
        let alone = merged(Some((&a, &|_| 1.0)), None, 5).unwrap();
        assert_eq!(alone, a);
        assert!(merged(None, None, 5).is_none());
    }

    #[test]
    fn an_ordinary_surface_needs_nothing_from_the_renderer() {
        let packing = Packing::even(&ORDINARY);
        assert!(!packing.matters());
        assert!(!packing.misfit(&[ORDINARY]).any());
        assert_eq!(Shading::even(ORDINARY).sole(), Some(ORDINARY));
        assert_eq!(Shading::even(ORDINARY).planes(), 0);
    }
}
