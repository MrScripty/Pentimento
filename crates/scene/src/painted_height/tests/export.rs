//! Displaced objects in the files of other programs.

use super::*;
use crate::import::tests::{Folder, import, material, mesh, named, run};
use crate::project::tests::editor;
use pentimento_ipc::ModelCommand;
use std::path::Path;

fn export(s: &mut Studio, path: &Path, own_geometry: bool) -> Result<String, String> {
    let command = ModelCommand::Export {
        path: path.to_string_lossy().into_owned(),
        selected_only: false,
        replace: false,
        own_geometry,
    };
    run(&mut s.app, command)
}

fn reimported(path: &Path) -> (App, Entity) {
    let (mut app, target) = editor();
    app.world_mut().despawn(target);
    import(&mut app, path).unwrap();
    let object = named(&mut app, "Cube");
    (app, object)
}

fn displace(s: &mut Studio, finer: bool) {
    let settings = PaintedHeightSettings {
        view: PaintedHeightView::Displaced,
        amount: 1.0,
        finer,
    };
    send(s, PaintedHeightCommand::Set(settings));
}

/// Triangles of an imported object, moved back to where the exported one was. The
/// import puts the whole scene in the middle.
fn triangles(app: &App, object: Entity, before: &[[Vec3; 3]]) -> Vec<[Vec3; 3]> {
    let place = app.world().get::<Transform>(object).unwrap();
    let mut found = triangles_of(mesh(app, object));
    for corner in found.as_flattened_mut() {
        *corner = place.transform_point(*corner);
    }
    let middle = |triangles: &[[Vec3; 3]]| {
        let corners = triangles.as_flattened().iter();
        let none = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let (low, high) = corners.fold(none, |(l, h), p| (l.min(*p), h.max(*p)));
        (low + high) / 2.0
    };
    let offset = middle(before) - middle(&found);
    for corner in found.as_flattened_mut() {
        *corner += offset;
    }
    found
}

fn assert_same(found: &[[Vec3; 3]], wanted: &[[Vec3; 3]]) {
    assert_eq!(found.len(), wanted.len());
    let corners = found.as_flattened().iter().zip(wanted.as_flattened());
    let worst = corners.map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
    assert!(worst < 1.0e-5, "{worst} apart");
}

/// The directions that a normal map holds.
fn normal_map(app: &App, object: Entity) -> (UVec2, Vec<Vec3>) {
    let map = material(app, object).normal_map_texture.as_ref();
    let images = app.world().resource::<Assets<Image>>();
    let image = images.get(map.unwrap()).unwrap();
    let ten_bits = image.texture_descriptor.format
        == bevy::render::render_resource::TextureFormat::Rgb10a2Unorm;
    let direction = |texel: &[u8; 4]| {
        let bits = u32::from_le_bytes(*texel);
        let part = |i: u32| match ten_bits {
            true => (bits >> (10 * i) & 1023) as f32 / 511.5 - 1.0,
            false => f32::from(texel[i as usize]) / 127.5 - 1.0,
        };
        Vec3::new(part(0), part(1), part(2)).normalize()
    };
    let texels = image.data.as_ref().unwrap().as_chunks::<4>().0.iter();
    (image.size(), texels.map(direction).collect())
}

/// Corners with what a renderer lights them by.
type Lit = [(Vec2, Vec3, [f32; 4]); 3];

/// The normal in the middle of a texel, as every renderer works it out.
fn lit(corners: &Lit, w: Vec3, map: Vec3) -> Vec3 {
    let mix = |v: [Vec3; 3]| v[0] * w.x + v[1] * w.y + v[2] * w.z;
    let up = mix(corners.map(|c| c.1));
    let along = mix(corners.map(|c| Vec3::from_slice(&c.2[..3])));
    let across = up.cross(along) * corners[0].2[3];
    (along * map.x + across * map.y + up * map.z).normalize()
}

/// Angles in degrees between the normals on screen and those of a file, for every texel
/// in a triangle. The smallest come first.
fn differences(
    screen: (&[Lit], &(UVec2, Vec<Vec3>)),
    file: (&[Lit], &(UVec2, Vec<Vec3>)),
) -> Vec<f32> {
    let size = screen.1.0;
    assert_eq!(size, file.1.0);
    let mut found = Vec::new();
    for (before, after) in screen.0.iter().zip(file.0) {
        let [a, b, c] = before.map(|corner| corner.0 * size.as_vec2() - 0.5);
        let area = (b - a).perp_dot(c - a);
        let (low, high) = (a.min(b).min(c).ceil(), a.max(b).max(c).floor());
        for y in low.y as i32..=high.y as i32 {
            for x in low.x as i32..=high.x as i32 {
                let at = Vec2::new(x as f32, y as f32) - a;
                let (v, w) = (at.perp_dot(c - a) / area, (b - a).perp_dot(at) / area);
                let weights = Vec3::new(1.0 - v - w, v, w);
                // A texel on an edge belongs to only one of the triangles there.
                let inside = weights.min_element() > 1.0e-3;
                if !inside {
                    continue;
                }
                let texel = (y as u32 * size.x + x as u32) as usize;
                let before = lit(before, weights, screen.1.1[texel]);
                let after = lit(after, weights, file.1.1[texel]);
                found.push(before.angle_between(after).to_degrees());
            }
        }
    }
    found.sort_unstable_by(f32::total_cmp);
    found
}

fn lit_corners(mesh: &Mesh) -> Vec<Lit> {
    let tangents = crate::painted_relief::new_tangents(mesh).unwrap();
    let normals = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap();
    let normals = normals.as_float3().unwrap();
    let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
        panic!("no texture coordinates");
    };
    let indices: Vec<usize> = mesh.indices().unwrap().iter().collect();
    let corner = |i: usize| (uvs[i].into(), normals[i].into(), tangents[i]);
    let corners = indices.as_chunks::<3>().0.iter();
    corners.map(|t| t.map(corner)).collect()
}

#[test]
fn a_displaced_object_is_exported_as_it_is_displayed() {
    let folder = Folder::new();
    let mut s = painted(Some(ball(96)));
    for (name, finer) in [
        ("coarse.obj", false),
        ("coarse.glb", false),
        ("fine.glb", true),
    ] {
        displace(&mut s, finer);
        let displaced = s.app.world().get::<Displaced>(s.cube).unwrap();
        let (surface, _) = displaced.surface().unwrap();
        let (mut shown, mut screen): (Vec<[Vec3; 3]>, Vec<Lit>) = Default::default();
        for piece in surface.pieces() {
            for corners in piece.indices.as_chunks::<3>().0 {
                let corners = corners.map(usize::from);
                shown.push(corners.map(|i| piece.positions[i]));
                screen.push(corners.map(|i| (piece.uvs[i], piece.normals[i], piece.tangents[i])));
            }
        }
        assert_eq!(displaced.face_count(), Some(shown.len()));
        assert_near(front(&shown), FRONT + RAISED);
        let map = normal_map(&s.app, s.cube);

        let path = folder.0.join(name);
        export(&mut s, &path, false).unwrap();
        let (app, object) = reimported(&path);
        assert_same(&triangles(&app, object, &shown), &shown);
        let normals = mesh(&app, object).attribute(Mesh::ATTRIBUTE_NORMAL);
        let normals = normals.unwrap().as_float3().unwrap();
        assert!(normals.iter().all(|n| Vec3::from(*n).is_normalized()));
        assert!(material(&app, object).base_color_texture.is_some());

        // The triangles are lit by normals of their own now, and together with the map
        // that gives what is on screen: no slope counts twice, and none is lost.
        let file = lit_corners(mesh(&app, object));
        let found = differences((&screen, &map), (&file, &normal_map(&app, object)));
        let at = |share: f32| found[((found.len() - 1) as f32 * share) as usize];
        let text = format!(
            "{name}: {} triangles, {} texels, half within {} degrees, 99.9% within {}, all within {}",
            shown.len(),
            found.len(),
            at(0.5),
            at(0.999),
            at(1.0)
        );
        println!("{text}");
        assert!(
            found.len() > 300_000 && at(0.5) < 0.6 && at(0.999) < 2.0,
            "{text}"
        );
        // The map of before would be wrong here.
        let twice = differences((&screen, &map), (&file, &map));
        let wrong = twice.iter().filter(|angle| **angle > 10.0).count();
        assert!(wrong > 1_000, "{wrong}");
    }
    // Nothing in the scene changed by it.
    assert_near(seen_front(&mut s), FRONT + RAISED);

    let path = folder.0.join("own.glb");
    let map = normal_map(&s.app, s.cube);
    export(&mut s, &path, true).unwrap();
    let (app, object) = reimported(&path);
    let own = own(&s);
    assert_same(&triangles(&app, object, &own), &own);
    let written = normal_map(&app, object);
    let texels = written.1.iter().zip(&map.1);
    let worst = texels.map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
    assert!(worst < 0.02, "{worst}");
}

#[test]
fn a_sculpted_object_is_exported_as_it_is_displayed() {
    let folder = Folder::new();
    let mut s = painted(Some(ball(48)));
    displace(&mut s, true);
    enter(&mut s, EditMode::Sculpt);
    finish(&mut s);
    let shown = seen_triangles(&mut s);
    assert_near(front(&shown), FRONT + RAISED);
    let path = folder.0.join("sculpted.glb");
    export(&mut s, &path, false).unwrap();
    let (app, object) = reimported(&path);
    let found = triangles(&app, object, &shown);
    assert_eq!(found.len(), shown.len());
    // They come in another order.
    for wanted in &shown {
        let near = |t: &&[Vec3; 3]| (0..3).all(|i| t[i].distance(wanted[i]) < 1.0e-5);
        let turned = |t: &&[Vec3; 3]| {
            let [a, b, c] = **t;
            near(&&[a, b, c]) || near(&&[b, c, a]) || near(&&[c, a, b])
        };
        assert!(found.iter().any(|t| turned(&t)), "{wanted:?}");
    }

    // Switched off there, it is not displayed, so it is not written either.
    sculpt(&mut s, SculptCommand::SetPaintedHeight { visible: false });
    finish(&mut s);
    let shown = seen_triangles(&mut s);
    let path = folder.0.join("plain.glb");
    export(&mut s, &path, false).unwrap();
    let (app, object) = reimported(&path);
    assert_near(front(&triangles(&app, object, &shown)), FRONT);
}

fn told(s: &mut Studio) -> (usize, usize) {
    let mut outbound = s.app.world_mut().resource_mut::<OutboundUiMessages>();
    outbound.drain();
    s.send(UiToBevy::ModelCommand(ModelCommand::GetDisplaced));
    let mut outbound = s.app.world_mut().resource_mut::<OutboundUiMessages>();
    let answer = outbound
        .drain()
        .into_iter()
        .find_map(|message| match message {
            BevyToUi::DisplacedObjects { all, selected } => Some((all, selected)),
            _ => None,
        });
    answer.unwrap()
}

#[test]
fn an_export_knows_which_objects_are_displaced() {
    let folder = Folder::new();
    let mut s = painted(Some(ball(400)));
    assert_eq!(told(&mut s), (0, 0));
    // The surface is made in the background, and is not there yet.
    s.send(UiToBevy::PaintedHeight(view(
        PaintedHeightView::Displaced,
        1.0,
    )));
    let making = |s: &Studio| {
        let displaced = s.app.world().get::<Displaced>(s.cube);
        displaced.is_some_and(Displaced::is_making)
    };
    for _ in 0..10 {
        if !making(&s) {
            s.app.update();
        }
    }
    assert!(making(&s));
    assert_eq!(told(&mut s), (1, 1));
    let path = folder.0.join("early.glb");
    let refused = export(&mut s, &path, false).unwrap_err();
    assert!(refused.contains("not finished yet"), "{refused}");
    assert!(!path.exists());
    export(&mut s, &path, true).unwrap();

    finish(&mut s);
    s.app.world_mut().entity_mut(s.cube).remove::<Selected>();
    assert_eq!(told(&mut s), (1, 0));
    let mut cube = s.app.world_mut().entity_mut(s.cube);
    cube.insert((Selected, Visibility::Hidden));
    assert_eq!(
        told(&mut s),
        (0, 1),
        "only the selection exports hidden ones"
    );
}
