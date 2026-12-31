"""Optional OpenColorIO integration. The host supplies the config and view."""

import array
import base64
import math
import sys

import PyOpenColorIO as ocio


DEFAULT_NAMES = {
    "rec709": "Linear Rec.709 (sRGB)",
    "acescg": "ACEScg",
    "aces2065-1": "ACES2065-1",
}


def processor(config, display, view, space="acescg", names=DEFAULT_NAMES):
    """Build a CPU display processor matching the render report's output_space."""
    return config.getProcessor(
        names[space], display, view, ocio.TRANSFORM_DIR_FORWARD
    ).getDefaultCPUProcessor()


def transform(rgba, cpu, exposure_stops=0):
    """Process a linear copy without LUT approximation. Return straight RGBA."""
    if len(rgba) % 4 or not -32 <= exposure_stops <= 32:
        raise ValueError("Expected RGBA pixels and exposure within ±32 stops")
    output = array.array("f", rgba)
    gain = 2.0 ** exposure_stops
    for i in range(0, len(output), 4):
        alpha = rgba[i + 3]
        if not 0 <= alpha <= 1:
            raise ValueError("Invalid coverage")
        scale = gain / alpha if alpha else 0.0
        for channel in range(i, i + 3):
            output[channel] *= scale
    if output:
        cpu.applyRGBA(output)
    for i in range(3, len(output), 4):
        output[i] = rgba[i]
        if not output[i]:
            output[i - 3] = output[i - 2] = output[i - 1] = 0
    return output


def install_srgb(worker, cpu, name, size=65, exposure_stops=0):
    """Sample an ACEScg to encoded sRGB processor for repeated fast previews."""
    if not 5 <= size <= worker.limits["display_edge"] or (size - 1) % 4:
        raise ValueError("Expected a supported 4n+1 cube edge")

    def sample(i):
        u = i / (size - 1)
        span, scale = (0.25, 4) if u < 0.25 else (0.75, 64)
        return 0.02 * math.sinh((u - 0.25) / span * math.asinh(scale / 0.02))

    axis = [sample(i) for i in range(size)]
    rgb = array.array("f")
    for b in axis:
        for g in axis:
            for r in axis:
                rgb.extend((r, g, b))
    cpu.applyRGB(rgb)
    if sys.byteorder != "little":
        rgb.byteswap()
    return worker.request(
        "set_display",
        name=name,
        size=size,
        exposure_stops=exposure_stops,
        data_base64=base64.b64encode(rgb).decode("ascii"),
    )
