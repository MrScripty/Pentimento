"""Optional interoperability check with the MaterialX 1.39 Python SDK."""

from pathlib import Path
import subprocess
import sys
import tempfile

import MaterialX as mx

EXAMPLES = Path(__file__).resolve().parents[2] / "examples" / "rendering"


def validate(document, library):
    document.setDataLibrary(library)
    valid, issues = document.validate()
    assert valid, issues
    for element in document.traverseTree():
        if isinstance(element, mx.Node):
            assert element.getNodeDef(), element.getNamePath()


def material(graph):
    document = mx.createDocument()
    shader = document.addNode("standard_surface", "finish", "surfaceshader")
    if graph:
        color = document.addNode("mix", "blend", "color3")
        color.setInputValue("fg", mx.Color3(0.5, 0.75, 1.0))
        color.setInputValue("bg", mx.Color3(0.0, 0.25, 0.5))
        color.setInputValue("mix", 0.5)
        shader.setConnectedNode("base_color", color)
    else:
        shader.setInputValue("base_color", mx.Color3(0.25, 0.5, 0.75))
    document.addMaterialNode("sample", shader)
    return document


def textured(key):
    document = mx.createDocument()
    image = document.addNode("image", "tile", "color3")
    image.setInputValue("file", key, "filename")
    shader = document.addNode("standard_surface", "glaze", "surfaceshader")
    shader.setConnectedNode("base_color", image)
    document.addMaterialNode("ceramic", shader)
    return document


def verify(binary, folder):
    library = mx.createDocument()
    mx.loadLibraries(mx.getDefaultDataLibraryFolders(), mx.getDefaultDataSearchPath(), library)
    ceramic = mx.createDocument()
    mx.readFromXmlFile(ceramic, str(EXAMPLES / "ceramic.mtlx"))
    validate(ceramic, library)

    def render(name, *options):
        path = folder / f"{name}.png"
        subprocess.run([binary, EXAMPLES / "studio.pentimento", path, "--size", "96", "56",
                        "--samples", "4", "--bounces", "2", *options], check=True)
        return path.read_bytes()

    images = []
    for name, graph in [("arithmetic", True), ("literal", False)]:
        document = material(graph)
        path = folder / f"{name}.mtlx"
        mx.writeToXmlFile(document, str(path))
        validate(document, library)
        images.append(render(name, "--material", "1", path))
    assert images[0] == images[1], "Mix and its independent arithmetic result differ"
    assert images[0] != render("original"), "Object assignment did not affect the picture"

    # On this sphere UV0 stays within the first tile. The graph must address
    # the same texels with a numbered texture and a single image binding.
    texture = EXAMPLES.parents[1] / "docs" / "images" / "ceramic.png"
    mapped = []
    for name, key in [("udim", "tile.<UDIM>.png"), ("single", "tile.1001.png")]:
        document = textured(key)
        path = folder / f"{name}.mtlx"
        mx.writeToXmlFile(document, str(path))
        validate(document, library)
        mapped.append(render(name, "--material", "1", path, "--image", "tile.1001.png", texture))
    assert mapped[0] == mapped[1], "Tile 1001 differs from single-image sampling"
    assert mapped[0] != images[0], "Texture did not affect the picture"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        verify(sys.argv[1], Path(temp))
    print(f"MaterialX {mx.getVersionString()} library validation and render comparison passed")
