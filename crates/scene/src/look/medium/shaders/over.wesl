
// A transparent object is drawn after the pass over opaque ones and leaves no depth, so
// it goes through the medium by itself. The medium is the first entry of the table of
// light patterns while there is one.
@if(CLUSTERED_DECALS_ARE_USABLE)
fn medium_over(color: vec4<f32>, flags: u32, P: vec3<f32>) -> vec4<f32> {
    let mode = flags & pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_OPAQUE
            || mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_MASK
            || mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_ALPHA_TO_COVERAGE
            || mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_MULTIPLY {
        return color;
    }
    let entry = &view_bindings::clustered_decals.decals[0];
    if (*entry).tag != MEDIUM_TAG {
        return color;
    }
    let parts = (*entry).local_from_world;
    let medium = Medium(
        parts[0].xyz, parts[0].w, parts[1].xyz, parts[1].w,
        parts[2].x, parts[2].y, parts[2].z, parts[2].w,
    );
    let toward = P - view_bindings::view.world_position;
    let away = max(length(toward), 1.0e-6);
    let added = medium_added(medium, toward / away, away);
    var share = 1.0;
    if mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_ADD {
        share = 0.0;
    } else if mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_PREMULTIPLIED {
        share = color.a;
    }
    return vec4<f32>(color.rgb * medium_left(medium, away) + added * share, color.a);
}
