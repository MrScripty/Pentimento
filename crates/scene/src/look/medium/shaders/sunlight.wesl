
// Light of a directional light at a place, through the air of the sky but without
// shadows and patterns.
fn sunlight(light_id: u32, P: vec3<f32>) -> vec3<f32> {
    let light = &view_bindings::lights.directional_lights[light_id];
    var color = (*light).color.rgb;
    @if(ATMOSPHERE) {
        let air = view_bindings::atmosphere;
        let place = clamp_to_surface(air, (air.world_to_atmosphere * vec4<f32>(P, 1.0)).xyz);
        let r = length(place);
        let mu = dot((*light).direction_to_light, normalize(place));
        color *= sample_transmittance_lut(r, mu)
            * calculate_visible_sun_ratio(air, r, mu, (*light).sun_disk_angular_size);
    }
    return color;
}
