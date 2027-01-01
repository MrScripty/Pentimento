use super::*;
use crate::look::environment::unpack;
use crate::look::studio;
use pentimento_ipc::SurroundingsKind;

/// The colors of one level of a cube texture, face by face.
fn level(image: &Image, level: u32) -> Vec<Vec3> {
    let texels: &[u32] = bytemuck::cast_slice(image.data.as_ref().unwrap());
    let edge = |level: u32| (image.width() >> level) as usize;
    let face = texels.len() / 6;
    let before: usize = (0..level).map(|l| edge(l) * edge(l)).sum();
    let own = edge(level) * edge(level);
    let faces = (0..6).flat_map(|f| &texels[f * face + before..][..own]);
    faces.map(|texel| unpack(*texel)).collect()
}

/// A gray sky with a sun as large as the real one and very bright.
pub fn sunny(width: u32) -> Environment {
    let sun = Vec3::new(0.5, 0.7, 0.4).normalize();
    Environment::draw(width, |direction| {
        let sky = 0.2 + 0.3 * direction.y.max(0.0);
        let seen = direction.dot(sun) > 0.005f32.cos();
        Vec3::splat(if seen { 60_000.0 } else { sky })
    })
}

/// The reflections for one roughness alone, from eight times as many samples and with
/// finer texels.
pub fn reference(environment: &Environment, roughness: f32) -> Image {
    let (_, fine) = sharpest::<u32>(&environment.level());
    let levels = reduced_levels(fine);
    let lobe = Lobe::new(roughness);
    let small = |edge: usize| levels.iter().find(|level| level.edge() == edge).unwrap();
    let edge = if lobe.width() < NEAR { 256 } else { 64 };
    let made = if lobe.width() < NEAR {
        let sum = Sum::new(small(SUM_EDGE));
        let far = Cube::new(SUM_EDGE, |normal| {
            sum.mean(normal, |facing| lobe.far(facing))
        });
        let samples = lobe.samples(SAMPLES * 8, levels[0].edge());
        Cube::new(edge, |normal| {
            let near = cube::blend(&levels, &samples, normal);
            far.at(normal).lerp(near, lobe.near_part())
        })
    } else {
        let sum = Sum::new(small(128));
        Cube::new(edge, |normal| sum.mean(normal, |facing| lobe.whole(facing)))
    };
    cube_image(edge as u32, &[made.packed::<u32>()])
}

/// The mean over all texels of a fine cube, straight from the engine's formula.
fn exact(light: &Cube, roughness: f32, mirrored: Vec3) -> Vec3 {
    let alpha = roughness.max(0.089).powi(2);
    let edge = light.edge();
    let texels = (0..edge * edge * 6).into_par_iter().map(|i| {
        let (face, x, y) = (i / (edge * edge), i % edge, i / edge % edge);
        let direction = cube::direction(face, edge, x, y);
        let facing = direction.dot(mirrored);
        if facing <= 0.0 {
            return (Vec3::ZERO, 0.0);
        }
        let half = (direction + mirrored).normalize().dot(mirrored);
        let spread = half * half * (alpha * alpha - 1.0) + 1.0;
        let often = alpha * alpha / (std::f32::consts::PI * spread * spread);
        let shade = facing / (facing * (1.0 - alpha / 2.0) + alpha / 2.0);
        let angle = direction.abs().max_element().powi(3);
        let weight = often * shade * facing * angle;
        (light.at(direction) * weight, weight)
    });
    let zero = || (Vec3::ZERO, 0.0);
    let (light, weight) = texels.reduce(zero, |a, b| (a.0 + b.0, a.1 + b.1));
    light / weight
}

#[test]
fn reflections_are_means_over_everything_around() {
    let sources = [
        ("three", studio::studio(SurroundingsKind::ThreePoint)),
        ("soft", studio::studio(SurroundingsKind::SoftBox)),
        ("rim", studio::studio(SurroundingsKind::Rim)),
        ("sun", Some(sunny(2048))),
    ];
    for (name, source) in sources {
        let source = source.unwrap();
        let started = std::time::Instant::now();
        let made = lighting(&source);
        println!("{name}: {} ms", started.elapsed().as_millis());
        let (_, fine) = sharpest::<u32>(&source.level());
        for at in 1..LEVELS as u32 {
            let roughness = at as f32 / (LEVELS - 1) as f32;
            let texels = level(&made.specular, at);
            let edge = EDGE >> at;
            // Some directions, spread over all faces.
            let step = (texels.len() / 60).max(1) | 1;
            let apart = texels.iter().enumerate().step_by(step).map(|(i, texel)| {
                let (face, x, y) = (i / (edge * edge), i % edge, i / edge % edge);
                let exact = exact(&fine, roughness, cube::direction(face, edge, x, y));
                (texel.x - exact.x).abs() / exact.x
            });
            let apart: Vec<f32> = apart.collect();
            let mean = apart.iter().sum::<f32>() / apart.len() as f32;
            let most = apart.iter().copied().fold(0.0, f32::max);
            println!("{name} {roughness:.2}: mean {mean:.4}, most {most:.4}");
            // Texels are larger than the sharpest reflection of a sun.
            let allowed = if at == 1 { (0.03, 0.4) } else { (0.012, 0.1) };
            assert!(mean < allowed.0 && most < allowed.1, "{name} {roughness}");
        }
    }
}

#[test]
fn soft_light_is_what_falls_on_a_surface() {
    let made = lighting(&sunny(1024));
    let fine = sunny(1024).cube(0.0);
    let texels: &[u32] = bytemuck::cast_slice(fine.data.as_ref().unwrap());
    let soft = level(&made.diffuse, 0);
    for (i, light) in soft.iter().enumerate().step_by(211) {
        let (face, x, y) = (i / 1024, i % 32, i / 32 % 32);
        let normal = cube::in_the_world(cube::direction(face, 32, x, y));
        let edge = fine.width() as usize;
        let falls = crate::look::environment::irradiance(texels, edge, normal);
        let falls = falls.x / std::f32::consts::PI;
        assert!((light.x - falls).abs() < falls * 0.02, "{light} {falls}");
    }
}

#[test]
fn even_light_stays_even_in_every_level() {
    let color = Vec3::new(0.5, 0.25, 2.0);
    let made = lighting(&Environment::draw(64, |_| color));
    for at in 0..LEVELS as u32 {
        let texels = level(&made.specular, at);
        let edge = EDGE >> at;
        assert_eq!(texels.len(), edge * edge * 6);
        let apart = texels.iter().map(|texel| (*texel - color).abs());
        assert!(apart.fold(0.0, |most, v| v.max_element().max(most)) < 0.01);
    }
}

/// Every texel looks to its neighbours on the other faces as it does on its own.
#[test]
fn no_seam_is_seen_between_faces() {
    let light = |d: Vec3| (d + 1.5) * 2.0;
    let cube = Cube::new(16, light);
    for i in 0..500 {
        let turn = i as f32 * 0.731;
        let direction = Vec3::new(turn.cos(), 1.0, turn.sin() * 0.98).normalize();
        let apart = (cube.at(direction) - light(direction)).abs();
        assert!(apart.max_element() < 0.05, "{direction}: {apart}");
    }
}
