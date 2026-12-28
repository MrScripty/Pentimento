use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

fn mesh(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn tetrahedra() -> Mesh {
    mesh(
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [3., 0., 0.],
            [4., 0., 0.],
            [3., 1., 0.],
            [3., 0., 1.],
        ],
        vec![
            0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3, 4, 6, 5, 4, 5, 7, 4, 7, 6, 5, 6, 7,
        ],
    )
}

#[test]
fn manifold_rejects_two_closed_vertex_fans() {
    let mut he = HalfEdgeMesh::from_bevy_mesh(&tetrahedra()).unwrap();
    for edge in &mut he.half_edges {
        if edge.origin == VertexId(4) {
            edge.origin = VertexId(0);
        }
    }
    he.vertices[4].outgoing_half_edge = None;
    he.edge_map.clear();
    for edge in &he.half_edges {
        he.edge_map.insert(
            (edge.origin, he.half_edges[edge.next.0 as usize].origin),
            edge.id,
        );
    }
    assert!(
        he.check_manifold().is_err(),
        "two tetrahedral fans sharing one vertex are not manifold"
    );
}

#[test]
fn manifold_accepts_a_boundary_triangle() {
    let he = HalfEdgeMesh::from_bevy_mesh(&mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2],
    ))
    .unwrap();
    assert!(he.check_manifold().is_ok());
    assert_eq!(he.get_adjacent_vertices(VertexId(0)).len(), 2);
}

#[test]
fn import_preserves_uv_corners_and_declared_seam_connectivity() {
    let mut source = mesh(
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [0., 0., 0.],
            [1., -1., 0.],
        ],
        vec![0, 1, 2, 3, 4, 5],
    );
    let uv = vec![
        [0., 0.],
        [0.5, 0.],
        [0., 1.],
        [1., 0.],
        [0.75, 0.],
        [1., 1.],
    ];
    source.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv.clone());
    let imported = HalfEdgeMesh::from_bevy_mesh(&source).unwrap();
    let output = imported.to_bevy_mesh();
    assert_eq!(
        output.attribute(Mesh::ATTRIBUTE_UV_0),
        Some(&VertexAttributeValues::Float32x2(uv))
    );
    assert!(imported.half_edges().iter().all(|edge| edge.twin.is_none()));
}

#[test]
fn import_does_not_join_touching_closed_components() {
    let mut source = tetrahedra();
    let VertexAttributeValues::Float32x3(positions) =
        source.attribute_mut(Mesh::ATTRIBUTE_POSITION).unwrap()
    else {
        panic!()
    };
    positions[4] = positions[0];
    let he = HalfEdgeMesh::from_bevy_mesh(&source).unwrap();
    assert_eq!(he.get_face_vertices(FaceId(4))[0], VertexId(4));
    assert!(he.check_manifold().is_ok());
}

#[test]
fn import_rejects_duplicate_directed_edge() {
    let source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., -1., 0.]],
        vec![0, 1, 2, 0, 1, 3],
    );
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
}

#[test]
fn invalid_indices_return_an_error_without_panicking() {
    let source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 9],
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        HalfEdgeMesh::from_bevy_mesh(&source)
    }));
    assert!(matches!(result, Ok(Err(_))));
}

#[test]
fn vertex_queries_cover_both_sides_of_a_boundary_fan() {
    let source = mesh(
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [-1., 1., 0.],
        ],
        vec![0, 1, 2, 0, 2, 3, 0, 3, 4],
    );
    let mut he = HalfEdgeMesh::from_bevy_mesh(&source).unwrap();
    he.vertices[0].outgoing_half_edge = Some(HalfEdgeId(3));
    assert_eq!(he.get_vertex_faces(VertexId(0)).len(), 3);
    assert_eq!(he.get_adjacent_vertices(VertexId(0)).len(), 4);
}

#[test]
fn high_valence_fan_is_not_truncated_at_one_hundred() {
    let count = 130;
    let mut positions = vec![[0., 0., 0.]];
    for i in 0..count {
        let angle = i as f32 * std::f32::consts::TAU / count as f32;
        positions.push([angle.cos(), angle.sin(), 0.]);
    }
    let indices = (0..count)
        .flat_map(|i| [0, i + 1, (i + 1) % count + 1])
        .collect();
    let he = HalfEdgeMesh::from_bevy_mesh(&mesh(positions, indices)).unwrap();
    assert_eq!(he.get_vertex_faces(VertexId(0)).len(), count as usize);
    assert_eq!(he.get_adjacent_vertices(VertexId(0)).len(), count as usize);
}

#[test]
fn malformed_attributes_and_non_triangle_topology_return_errors() {
    let mut source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2],
    );
    source.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 1.]]);
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
    let mut source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2],
    );
    source.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0., 0.]]);
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
    let source = mesh(
        vec![[f32::NAN, 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2],
    );
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
    let mut lines = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
    lines.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
    );
    lines.insert_indices(Indices::U32(vec![0, 1, 2]));
    assert!(HalfEdgeMesh::from_bevy_mesh(&lines).is_err());
}

#[test]
fn import_rejects_zero_area_triangles_without_removing_them() {
    let source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [2., 0., 0.]],
        vec![0, 1, 2],
    );
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
}

#[test]
fn reverse_winding_duplicate_facets_are_rejected() {
    let source = mesh(
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2, 1, 0, 2],
    );
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
    assert!(HalfEdgeMesh::from_bevy_mesh(&source).is_err());
}

#[test]
fn allocation_free_triangle_query_matches_face_traversal_and_rejects_bad_cycles() {
    let source = Sphere::new(1.).mesh().uv(16, 8);
    let mut he = HalfEdgeMesh::from_bevy_mesh(&source).unwrap();
    for face in he.faces() {
        assert_eq!(
            he.get_triangle_vertices(face.id).unwrap().as_slice(),
            he.get_face_vertices(face.id)
        );
    }
    let first = he.faces[0].half_edge;
    let saved = he.half_edges[first.0 as usize].clone();
    he.half_edges[first.0 as usize].face = None;
    assert!(he.get_triangle_vertices(FaceId(0)).is_none());
    he.half_edges[first.0 as usize] = saved;
    he.half_edges[first.0 as usize].next = first;
    assert!(he.get_triangle_vertices(FaceId(0)).is_none());
    assert!(he.get_triangle_vertices(FaceId(u32::MAX)).is_none());
}

#[test]
fn long_faces_traverse_the_entire_loop_or_return_no_partial_ring() {
    const N: u32 = 257;
    let face = FaceId(0);
    let vertices = (0..N)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / N as f32;
            Vertex {
                id: VertexId(i),
                position: Vec3::new(t.cos(), t.sin(), 0.0),
                normal: Vec3::Z,
                uv: None,
                outgoing_half_edge: Some(HalfEdgeId(i)),
                source_index: i,
                hard: false,
            }
        })
        .collect();
    let edges = (0..N)
        .map(|i| HalfEdge {
            id: HalfEdgeId(i),
            origin: VertexId(i),
            corner_uv: None,
            twin: None,
            next: HalfEdgeId((i + 1) % N),
            prev: HalfEdgeId((i + N - 1) % N),
            face: Some(face),
        })
        .collect();
    let faces = vec![Face {
        id: face,
        half_edge: HalfEdgeId(0),
        normal: Vec3::Z,
    }];
    let mut ring = HalfEdgeMesh::from_raw(vertices, edges, faces, Default::default());
    assert!(
        ring.get_face_vertices(face)
            .into_iter()
            .eq((0..N).map(VertexId))
    );
    assert!(
        ring.get_face_half_edges(face)
            .into_iter()
            .eq((0..N).map(HalfEdgeId))
    );
    for bad in [HalfEdgeId(12), HalfEdgeId(N + 1)] {
        ring.half_edges[175].next = bad;
        assert!(ring.get_face_vertices(face).is_empty());
        assert!(ring.get_face_half_edges(face).is_empty());
    }
    ring.half_edges[175].next = HalfEdgeId(176);
    ring.half_edges[176].face = Some(FaceId(1));
    assert!(ring.get_face_vertices(face).is_empty());
    assert!(ring.get_face_half_edges(face).is_empty());
}
