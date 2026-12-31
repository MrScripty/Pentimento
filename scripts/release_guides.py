"""Reference files shared by the SDK and installed editors, with relative links intact."""
from pathlib import Path
import re
import runpy

ROOT = Path(__file__).resolve().parent.parent
LINK = re.compile(r'\]\(([^)]+)\)')
GUIDES = [
    'docs/rust-sdk.md', 'docs/agent-api.md', 'docs/project-format-v4.md', 'docs/project-format-v5.md',
    'docs/performance/projects.md', 'docs/performance/live-materials.md',
    'docs/project-format-v1.md', 'docs/project-directuv-v2.md', 'docs/shared-uv-layers-v3.md',
    'docs/direct-uv-ui-qualification.md', 'docs/shared-uv-live.md', 'docs/shared-uv-blends.md',
    'docs/shared-uv-masks.md', 'docs/surface_painting.md', 'docs/brush_panels.md',
    'tests/agent/acceptance.py', 'tests/agent/viewport.py', 'tests/agent/finishes.py',
    'crates/scene/examples/headless_project.rs',
    'crates/scene/tests/data/sculpt-cube-v2.pentimento.json',
    'examples/rust-agent/Cargo.toml', 'examples/rust-agent/Cargo.lock',
    'examples/rust-agent/src/main.rs', 'examples/rust-agent/src/embedded.rs',
]


def reference_files():
    suites = runpy.run_path(str(ROOT / 'tests/agent/acceptance.py'))['SUITES']
    return [*GUIDES, *(f'tests/agent/{name}.py' for name in suites)]


def check_guides(folder):
    """Each runnable example and cross-reference must ship with the reader."""
    for guide in [*folder.glob('README.md'), *(folder / 'docs').rglob('*.md')]:
        for link in LINK.findall(guide.read_text(encoding='utf-8')):
            if link.startswith(('https://', 'http://', '#')):
                continue
            target = (guide.parent / link.split('#', 1)[0]).resolve()
            if not target.is_relative_to(folder.resolve()) or not target.exists():
                raise ValueError(f'Unresolved packaged reference in {guide.name}: {link}')


def check_sources():
    """Find a guide that refers to something that does not ship, without packaging."""
    # Both packages add these themselves.
    legal = ['LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.md']
    files = {(ROOT / name).resolve() for name in [*legal, *reference_files()]}
    shipped = files | {parent for file in files for parent in file.parents if parent != ROOT}
    for guide in sorted(file for file in files if file.suffix == '.md' and file.parent != ROOT):
        for link in LINK.findall(guide.read_text(encoding='utf-8')):
            if link.startswith(('https://', 'http://', '#')):
                continue
            if (guide.parent / link.split('#', 1)[0]).resolve() not in shipped:
                raise ValueError(
                    f'{guide.relative_to(ROOT)} links to {link}, which does not ship with it. '
                    'Add the file to GUIDES or use its web address.')


if __name__ == '__main__':
    check_sources()
