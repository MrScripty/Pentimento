use super::*;

/// The catalog of the renderer and its built-in materials, as the browser tests use
/// them; a test of the painting engine keeps the file true.
pub(crate) fn fixture() -> (Catalog, HashMap<String, MaterialGraph>) {
    #[derive(Deserialize)]
    struct Fixture {
        catalog: Catalog,
        materials: Vec<(String, String, String, MaterialGraph)>,
    }
    let text = include_str!("../../../../tests/ui/fixtures/material-catalog.json");
    let fixture: Fixture = serde_json::from_str(text).unwrap();
    let materials = fixture.materials.into_iter();
    (fixture.catalog, materials.map(|m| (m.0, m.3)).collect())
}
fn grown(catalog: &Catalog, kinds: &[&str]) -> MaterialGraph {
    let empty = catalog.empty_graph().unwrap();
    kinds.iter().fold(empty, |graph, kind| {
        graph.with_node(catalog, kind, [0.0; 2]).unwrap().0
    })
}
fn link(from: u32, to: u32, input: &str) -> GraphLink {
    GraphLink {
        from,
        output: "value".into(),
        to,
        input: input.into(),
    }
}

#[test]
fn documents_are_written_as_the_renderer_writes_them() {
    let (_, materials) = fixture();
    let text = include_str!("../../../../tests/ui/fixtures/material-catalog.json");
    let raw: serde_json::Value = serde_json::from_str(text).unwrap();
    for material in raw["materials"].as_array().unwrap() {
        let key = material[0].as_str().unwrap();
        let ours = serde_json::to_value(&materials[key]).unwrap();
        let again: MaterialGraph = serde_json::from_value(ours.clone()).unwrap();
        assert_eq!(again, materials[key], "{key}");
        // Numbers are compared as the engine reads them.
        let theirs: MaterialGraph = serde_json::from_value(material[3].clone()).unwrap();
        assert_eq!(theirs, materials[key]);
        assert_eq!(ours["nodes"].as_array().unwrap().len(), theirs.nodes.len());
    }
}

#[test]
fn a_new_node_gets_a_free_number_and_a_second_end_is_refused() {
    let (catalog, _) = fixture();
    let empty = catalog.empty_graph().unwrap();
    let (graph, id) = empty.with_node(&catalog, "Noise", [10.4, -3.6]).unwrap();
    assert_eq!((id, graph.nodes[1].at), (2, [10.0, -4.0]));
    assert_eq!(empty.nodes.len(), 1);
    assert!(empty.with_node(&catalog, "Material", [0.0; 2]).is_none());
    assert!(empty.with_node(&catalog, "Nonsense", [0.0; 2]).is_none());
    assert_eq!(catalog.max_nodes, None);
    let mut imported = empty.clone();
    imported.nodes[0].id = u32::MAX;
    let (graph, id) = imported.with_node(&catalog, "Noise", [0.; 2]).unwrap();
    assert_eq!(id, 1);
    let (_, ids) = graph
        .with_copies(
            &catalog,
            &grown(&catalog, &["Math", "Value"]).copied(&catalog, &NodeIds::from([2, 3])),
            [1.; 2],
        )
        .unwrap();
    assert_eq!(ids, NodeIds::from([2, 3]));
    let older = Catalog {
        max_nodes: Some(2),
        ..catalog
    };
    assert!(graph.with_node(&older, "Noise", [0.; 2]).is_none());
}

#[test]
fn links_replace_each_other_at_an_input_and_never_lead_in_a_circle() {
    let (catalog, _) = fixture();
    let (noise, first, second) = (2, 3, 4);
    let graph = grown(&catalog, &["Noise", "Math", "Math"]);
    let graph = graph.with_link(&catalog, link(noise, first, "a")).unwrap();
    let graph = graph.with_link(&catalog, link(first, second, "a")).unwrap();
    let refused = |l| graph.refusal(&catalog, &l).unwrap();
    assert!(refused(link(second, first, "b")).contains("circle"));
    assert!(refused(link(first, first, "b")).contains("circle"));
    assert!(refused(link(noise, first, "operation")).contains("Nothing"));
    assert!(refused(link(noise, 99, "a")).contains("Nothing"));
    let graph = graph.with_link(&catalog, link(noise, second, "a")).unwrap();
    assert_eq!(
        graph.link_into(second, "a"),
        Some(&link(noise, second, "a"))
    );
    assert_eq!(graph.links.len(), 2);
    let bare = graph.without_links(&[link(noise, second, "a")]);
    assert_eq!(bare.links, [link(noise, first, "a")]);
}

#[test]
fn a_surface_joins_only_an_input_for_a_surface() {
    let (catalog, _) = fixture();
    let (end, noise, skin, mix) = (1, 2, 3, 4);
    let graph = grown(&catalog, &["Noise", "SkinSurface", "MixSurfaces"]);
    let refused = |from, output: &str, to, input| {
        let output = output.into();
        let link = GraphLink {
            output,
            ..link(from, to, input)
        };
        graph.refusal(&catalog, &link)
    };
    assert_eq!(refused(skin, "surface", end, "surface"), None);
    assert_eq!(refused(skin, "surface", mix, "a"), None);
    assert_eq!(refused(noise, "value", skin, "amount"), None);
    let lost = refused(skin, "surface", end, "color").unwrap();
    assert!(lost.contains("only be linked to an input for a surface"));
    assert_eq!(refused(skin, "surface", mix, "factor"), Some(lost));
    let wrong = refused(noise, "value", end, "surface").unwrap();
    assert!(wrong.contains("takes only a surface"));
}

#[test]
fn an_object_begins_with_one_surface_that_has_its_present_looks() {
    let (catalog, _) = fixture();
    let kinds: Vec<_> = catalog.surfaces().map(|n| &*n.kind).collect();
    assert_eq!(
        kinds,
        [
            "StandardSurface",
            "SkinSurface",
            "LeafSurface",
            "GlassSurface",
            "ClearCoatSurface",
            "GlowSurface",
            "VelvetSurface"
        ]
    );
    let skin = catalog.node("SkinSurface").unwrap();
    let color = ParamValue::Triple([1.0, 0.0, 0.0]);
    let values = Values::from([
        ("color".into(), color.clone()),
        (
            "roughness".into(),
            skin.setting("roughness").unwrap().control.start(),
        ),
        ("metallic".into(), ParamValue::Number(1.0)),
    ]);
    let graph = catalog.surface_graph("SkinSurface", &values).unwrap();
    // Only what the node has and what differs from its start.
    assert_eq!(
        graph.nodes[1].values,
        Values::from([("color".into(), color)])
    );
    assert_eq!(graph.refusal(&catalog, &graph.links[0]), None);
    assert!(catalog.surface_graph("MixSurfaces", &values).is_none());
}

#[test]
fn only_changed_settings_are_kept_and_conditions_follow_them() {
    let (catalog, _) = fixture();
    let size = catalog.node("Noise").unwrap().setting("size").unwrap();
    let ParamValue::Number(start) = size.control.start() else {
        panic!("size is a number")
    };
    let graph = grown(&catalog, &["Noise"]);
    let changed = graph.with_value(2, size, ParamValue::Number(start + 1.0));
    assert_eq!(
        changed.nodes[1].values["size"],
        ParamValue::Number(start + 1.0)
    );
    let back = changed.with_value(2, size, ParamValue::Number(start));
    assert!(back.nodes[1].values.is_empty());
    assert_eq!(changed.with_reset(2), graph);
    let inputs = &catalog.node("Material").unwrap().inputs;
    let find = |key: &str| inputs.iter().find(|s| s.key == key).unwrap();
    let mut values = Values::new();
    assert!(find("color").applies(inputs, &values));
    find("lay_color").put(&mut values, ParamValue::Toggle(false));
    assert!(!find("color").applies(inputs, &values));
}

#[test]
fn deleting_keeps_the_end_and_a_copy_brings_its_inner_links_along() {
    let (catalog, materials) = fixture();
    let worn = &materials["worn_paint"];
    let all: NodeIds = worn.nodes.iter().map(|n| n.id).collect();
    let bare = worn.without_nodes(&catalog, &all);
    assert_eq!((bare.nodes.len(), bare.links.len()), (1, 0));
    assert!(catalog.is_end(&bare.nodes[0]));
    let copied = worn.copied(&catalog, &all);
    assert_eq!(copied.nodes.len(), worn.nodes.len() - 1);
    let (pasted, new) = worn.with_copies(&catalog, &copied, [10.0; 2]).unwrap();
    let numbers: NodeIds = pasted.nodes.iter().map(|n| n.id).collect();
    assert_eq!(numbers.len(), pasted.nodes.len());
    let links = &pasted.links[worn.links.len()..];
    assert_eq!(links.len(), copied.links.len());
    assert!(
        links
            .iter()
            .all(|l| new.contains(&l.from) && new.contains(&l.to))
    );
    let nothing = MaterialGraph::default();
    assert!(worn.with_copies(&catalog, &nothing, [0.0; 2]).is_none());
}

#[test]
fn masks_are_added_on_top_and_moved_within_the_stack() {
    let (catalog, _) = fixture();
    let mut stack = MaskStack::new();
    for kind in ["Edges", "Noise", "Facing"] {
        stack = with_mask(&stack, &catalog, kind).unwrap().0;
    }
    let kinds = |stack: &MaskStack| stack.iter().map(|m| m.kind.clone()).collect::<Vec<_>>();
    assert_eq!(
        kinds(&with_mask_at(&stack, 1, 9)),
        ["Noise", "Facing", "Edges"]
    );
    assert_eq!(
        kinds(&with_mask_at(&stack, 3, 0)),
        ["Facing", "Edges", "Noise"]
    );
    let off = with_mask_changed(&stack, 2, |m| m.on = false);
    let written = serde_json::to_value(&off).unwrap();
    assert_eq!(written[1]["on"], false);
    assert!(written[0].get("on").is_none(), "what is usual is left out");
    let (stack, id) = with_mask(&stack, &catalog, "Graph").unwrap();
    assert_eq!(stack[id as usize - 1].graph, catalog.empty_graph());
    assert_eq!(catalog.max_masks, None);
    let mut many = stack;
    many[0].id = u32::MAX;
    for _ in 0..64 {
        many = with_mask(&many, &catalog, "Edges").unwrap().0;
    }
    assert_eq!(
        many.len(),
        many.iter().map(|m| m.id).collect::<NodeIds>().len()
    );
    let older = Catalog {
        max_masks: Some(32),
        ..catalog
    };
    assert!(with_mask(&many, &older, "Edges").is_none());
}

#[test]
fn a_search_finds_every_word_and_puts_names_first() {
    let (catalog, _) = fixture();
    assert_eq!(catalog.found("").len(), catalog.nodes.len() - 1);
    let found = catalog.found("noise");
    assert!(found[0].label.to_lowercase().starts_with("noise"));
    assert!(found.len() > 1);
    assert!(catalog.found("noise nowhere").is_empty());
    let group = |n: &NodeInfo| catalog.groups.iter().position(|(key, _)| *key == n.group);
    assert!(catalog.found("").is_sorted_by_key(|n| group(n)));
}
