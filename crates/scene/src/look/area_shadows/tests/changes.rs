//! More kinds of light and surface, and shadows that are kept while nothing changes.

use super::*;
use bevy::mesh::VertexAttributeValues;

impl Studio {
    /// Compare with rays, and keep the pictures.
    pub(super) fn compare(&mut self, scene: &Scene, name: &str, mean: f32, most: f32) {
        let rays = by_rays(scene, self.size);
        let drawn = self.arriving();
        // Whatever changes next must find the shadows at rest.
        self.rest();
        let found = differences(&drawn, &rays);
        println!("{name}: {found:?}");
        let apart = drawn.iter().zip(&rays).map(|(a, b)| (a - b).abs() * 4.0);
        let apart: Vec<f32> = apart.collect();
        keep(name, self.size, &[&drawn, &rays, &apart]);
        assert!(found[0] < mean && found[2] < most, "{name}: {found:?}");
    }

    /// Wait for the shadows after a change. They must be those that appear if everything
    /// is drawn again without a reason.
    pub(super) fn settled(&mut self, name: &str) -> Vec<f32> {
        self.rest();
        let seen = self.light();
        self.app.world_mut().resource_mut::<Planner>().casters ^= 1;
        self.rest();
        let anew = self.light();
        let stale = differing(&seen, &anew);
        println!("{name}: {stale} pixels are out of date");
        keep(&format!("change-{name}"), self.size, &[&seen, &anew]);
        assert_eq!(stale, 0, "{name}");
        seen
    }

    fn material(&mut self, part: usize) -> Mut<'_, StandardMaterial> {
        let world = self.app.world_mut();
        let paint = world.get::<MeshMaterial3d<StandardMaterial>>(self.parts[part]);
        let paint = paint.unwrap().0.clone();
        let materials = world.resource_mut::<Assets<StandardMaterial>>();
        materials.map_unchanged(|all| all.get_mut(&paint).unwrap().into_inner())
    }
}

/// Pixels that are not the same, up to the noise of adding lights in another order.
pub(super) fn differing(a: &[f32], b: &[f32]) -> usize {
    let most = a.iter().chain(b).copied().fold(0.0, f32::max);
    let pairs = a.iter().zip(b);
    pairs
        .filter(|(a, b)| (*a - *b).abs() > most * 5.0e-3)
        .count()
}

#[test]
#[ignore = "needs a graphics adapter"]
fn six_lights_have_the_shadows_of_rays() {
    let size = UVec2::new(640, 360);
    let mut scene = still_life();
    let around = [
        (Vec3::new(-2.5, 2.0, 1.5), Vec2::new(0.5, 0.5)),
        (Vec3::new(0.5, 3.5, -1.5), Vec2::new(1.0, 1.0)),
        (Vec3::new(3.0, 1.2, -0.5), Vec2::new(0.3, 1.5)),
        (Vec3::new(-1.0, 4.0, 2.5), Vec2::new(2.0, 0.4)),
        (Vec3::new(-3.0, 3.0, -1.0), Vec2::new(0.8, 1.2)),
    ];
    for (at, sides) in around {
        let place = Transform::from_translation(at).looking_at(Vec3::Y * 0.3, Vec3::Y);
        scene.lights.push((place, sides));
    }
    let mut studio = Studio::new(&scene, size);
    studio.rest();
    studio.compare(&scene, "six-rest", 0.004, 0.05);
    studio.stir(20);
    studio.compare(&scene, "six-moving", 0.008, 0.1);
}

/// What the engine lets no light through casts the shadow of its outline.
#[test]
#[ignore = "needs a graphics adapter"]
fn holes_let_light_through_and_glass_does_not() {
    let size = UVec2::new(640, 360);
    let sheet = |x: f32, holes: Holes| Shape::Sheet {
        at: Vec3::new(x, 0.7, 0.0),
        half: 0.6,
        holes,
    };
    let scene = Scene {
        shapes: vec![
            Shape::Floor,
            sheet(-0.9, Holes::Fields { closed: 0 }),
            sheet(0.9, Holes::Glass),
        ],
        ..still_life()
    };
    let mut studio = Studio::new(&scene, size);
    studio.rest();
    studio.compare(&scene, "holes", 0.004, 0.07);
}

/// At rest nothing is drawn, so each change must be noticed that a shadow depends on.
#[test]
#[ignore = "needs a graphics adapter"]
fn shadows_at_rest_follow_every_change() {
    let mut scene = still_life();
    scene.shapes.push(Shape::Sheet {
        at: Vec3::new(-0.3, 1.0, 1.2),
        half: 0.4,
        holes: Holes::Fields { closed: 0 },
    });
    const BALL: usize = 2;
    const SHEET: usize = 5;
    let mut studio = Studio::new(&scene, UVec2::new(320, 180));
    let mut before = studio.settled("start");
    type Change = fn(&mut Studio);
    let changes: [(&str, Change); 13] = [
        ("mesh", |studio| {
            let world = studio.app.world_mut();
            let mesh = world.get::<Mesh3d>(studio.parts[BALL]).unwrap().0.clone();
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            let mut mesh = meshes.get_mut(&mesh).unwrap();
            let places = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION).unwrap();
            let VertexAttributeValues::Float32x3(places) = places else {
                unreachable!();
            };
            places.iter_mut().for_each(|place| place[1] *= 1.8);
        }),
        ("other-mesh", |studio| {
            let world = studio.app.world_mut();
            let mesh = Cylinder::new(0.3, 1.6).mesh().build();
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.entity_mut(studio.parts[BALL]).insert(Mesh3d(mesh));
        }),
        ("moved", |studio| {
            let world = studio.app.world_mut();
            let mut place = world.get_mut::<Transform>(studio.parts[BALL]).unwrap();
            place.translation.x += 0.4;
        }),
        ("hidden", |studio| {
            let ball = studio.parts[BALL];
            studio
                .app
                .world_mut()
                .entity_mut(ball)
                .insert(Visibility::Hidden);
        }),
        ("shown", |studio| {
            let ball = studio.parts[BALL];
            studio
                .app
                .world_mut()
                .entity_mut(ball)
                .insert(Visibility::Inherited);
        }),
        // The engine lets light through what is hardly there.
        ("faint", |studio| {
            let mut paint = studio.material(SHEET);
            paint.base_color.set_alpha(0.01);
            paint.alpha_mode = AlphaMode::Blend;
        }),
        ("solid", |studio| {
            let mut paint = studio.material(SHEET);
            paint.base_color.set_alpha(1.0);
            paint.alpha_mode = AlphaMode::Opaque;
        }),
        ("holes", |studio| {
            studio.material(SHEET).alpha_mode = AlphaMode::Mask(0.5);
        }),
        ("laid", |studio| {
            let half = bevy::math::Affine2::from_scale(Vec2::splat(0.5));
            studio.material(SHEET).uv_transform = half;
        }),
        ("picture", |studio| {
            let picture = studio.material(SHEET).base_color_texture.clone().unwrap();
            let mut images = studio.app.world_mut().resource_mut::<Assets<Image>>();
            let mut picture = images.get_mut(&picture).unwrap();
            picture.data = Some(Holes::Fields { closed: 4 }.texels());
        }),
        ("sides", |studio| {
            studio.material(SHEET).cull_mode = Some(bevy::render::render_resource::Face::Front);
        }),
        ("deleted", |studio| {
            studio.app.world_mut().despawn(studio.parts[BALL]);
        }),
        ("light", |studio| {
            let world = studio.app.world_mut();
            let mut lights = world.query::<&mut RectLight>();
            lights.single_mut(world).unwrap().width = 0.2;
        }),
    ];
    for (name, change) in changes {
        change(&mut studio);
        let after = studio.settled(name);
        let changed = differing(&before, &after);
        println!("{name}: {changed} pixels are others");
        assert!(changed > 100, "{name} changes the picture");
        before = after;
    }
}

/// Lights share the maps in another way when their number passes a power of two.
#[test]
#[ignore = "needs a graphics adapter"]
fn shadows_stay_while_other_lights_come_and_go() {
    let scene = still_life();
    let mut studio = Studio::new(&scene, UVec2::new(320, 180));
    studio.rest();
    let shown = studio.light();
    studio.shadows(false);
    studio.frames(12);
    let open = studio.light();
    studio.shadows(true);
    studio.rest();
    let shown = parts_of(&shown, &open);
    let mut others = Vec::new();
    let follow = |studio: &mut Studio, count: usize| {
        let mut worst = [0.0f32; 4];
        for _ in 0..24 {
            let found = differences(&parts_of(&studio.next_light(), &open), &shown);
            worst = std::array::from_fn(|i| worst[i].max(found[i]));
        }
        println!("{count} lights: {worst:?}");
        assert!(worst[0] < 0.006 && worst[2] < 0.1, "{count}: {worst:?}");
    };
    for count in 2..=9 {
        // These are below the floor and shine away from everything.
        let away = Transform::from_xyz(count as f32 - 5.0, -1.0, 0.0);
        let away = away.looking_to(Vec3::NEG_Y, Vec3::Z);
        others.push(studio.add_light((away, Vec2::ONE)));
        follow(&mut studio, count);
    }
    while let Some(other) = others.pop() {
        studio.app.world_mut().despawn(other);
        follow(&mut studio, others.len() + 1);
    }
}
