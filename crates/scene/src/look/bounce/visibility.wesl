        // Trilinear interpolation, excluding probes on the other side of a
        // wall. The alpha channel stores the two clearances along each axis.
        let point = stp - 0.5;
        let extent = vec3<i32>(resolution);
        let base = vec3<i32>(floor(point));
        let fraction = fract(point);
        let side = vec3<i32>(select(vec3(0.0f), vec3(resolution.y), N < vec3(0.0f)));
        let NN = N * N;
        var sum = vec3(0.0f);
        var valid = 0.0f;
        for (var index = 0u; index < 8u; index += 1u) {
            let bits = vec3(index, index >> 1u, index >> 2u) & vec3(1u);
            let corner = min(base + vec3<i32>(bits), extent - 1);
            let x_probe = textureLoad(irradiance_volume_texture, corner + vec3(0, side.x, 0), 0);
            let y_probe = textureLoad(irradiance_volume_texture, corner + vec3(0, side.y, extent.z), 0);
            let z_probe = textureLoad(irradiance_volume_texture, corner + vec3(0, side.z, 2 * extent.z), 0);
            let encoded = vec3(x_probe.a, y_probe.a, z_probe.a) - 2.0f;
            // Bias the test out of the surface by two quantization steps.
            let travel = point - vec3<f32>(corner) + N / 15.0f;
            let minus = floor(encoded / 32.0f);
            let plus = encoded - minus * 32.0f;
            let gap = select(minus, plus, travel >= vec3(0.0f));
            // At a corner a ray parallel to either wall can miss both. A
            // sample behind this surface cannot light its front hemisphere.
            let behind = dot(N, point - vec3<f32>(corner)) > 0.0f;
            let separated = any((gap < vec3(31.0f)) & (abs(travel) * 30.0f > gap + 0.5f));
            if (all(encoded >= vec3(0.0f)) && (behind || separated)) {
                continue;
            }
            let factors = select(1.0f - fraction, fraction, bits == vec3(1u));
            let weight = factors.x * factors.y * factors.z;
            sum += weight * (x_probe.rgb * NN.x + y_probe.rgb * NN.y + z_probe.rgb * NN.z);
            valid += weight;
        }
        total_irradiance += sum * (query_result.intensity * query_result.weight / max(valid, 0.00001f));
