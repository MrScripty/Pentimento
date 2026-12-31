"""Bundle a version-matched Rust workspace without any window or browser hosts."""
import argparse
import gzip
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

from release_guides import check_guides, reference_files

ROOT = Path(__file__).resolve().parent.parent
CRATES = ('ipc', 'config', 'painting', 'color', 'renderer', 'sculpting', 'scene', 'frontend-core', 'egui-ui')


def workspace_files():
    return [
        'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.md', 'vendor/pulp-0.22.3',
        'tests/ui/fixtures/material-catalog.json', *reference_files(),
    ]


def registry(lock):
    packages = tomllib.loads(lock.read_text(encoding='utf-8'))['package']
    return {(p['name'], p['version'], p['source'], p.get('checksum')) for p in packages if 'source' in p}


def prepare(folder):
    members = [f'crates/{name}' for name in CRATES]
    files = workspace_files()
    paths = subprocess.check_output(
        ['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard', '--',
         *members, *files], cwd=ROOT).decode().split('\0')
    for name in filter(None, paths):
        source = ROOT / name
        if not source.exists():
            continue  # locally deleted, still in the index
        if source.is_symlink():
            raise ValueError(f'Unexpected link in the SDK: {source}')
        destination = folder / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
    for name in files:
        if not (folder / name).exists():
            raise ValueError(f'Missing SDK input: {name}')
    (folder / 'README.md').write_text(
        '# Pentimento Rust SDK\n\n'
        'Start with the [Rust guide](docs/rust-sdk.md) to build both example hosts. '
        'See the [agent API](docs/agent-api.md) for the JSON protocol and '
        'the [project format](docs/project-format-v5.md) for stored artwork.\n',
        encoding='utf-8',
    )
    check_guides(folder)
    source = (ROOT / 'Cargo.toml').read_text(encoding='utf-8')
    start = source.index('[workspace.package]')
    end = source.index('[patch.crates-io]')
    # Only the SIMD dependency needs a local patch in the library graph.
    manifest = (f'[workspace]\nresolver = "2"\nmembers = {json.dumps(members)}\n\n'
                + source[start:end] + '[patch.crates-io]\npulp = { path = "vendor/pulp-0.22.3" }\n')
    (folder / 'Cargo.toml').write_text(manifest, encoding='utf-8')
    lock = folder / 'Cargo.lock'
    shutil.copyfile(ROOT / 'Cargo.lock', lock)
    # Allow Cargo to prune the desktop and web packages. Reject any new source,
    # version or checksum, including in the independent sample application.
    subprocess.run(['cargo', 'tree', '--workspace', '--all-features', '--depth', '0'],
                   cwd=folder, check=True)
    allowed = registry(ROOT / 'Cargo.lock')
    for manifest in (folder, folder / 'examples/rust-agent'):
        differences = registry(manifest / 'Cargo.lock') - allowed
        if differences:
            raise ValueError(f'Dependencies outside the release lock: {sorted(differences)}')
        tree = subprocess.check_output(
            ['cargo', 'tree', '--locked', '--prefix', 'none', '--format', '{p}'], cwd=manifest)
        packages = {line.split()[0] for line in tree.decode().splitlines() if line}
        forbidden = {'winit', 'bevy_winit', 'dioxus', 'cef'}
        if manifest != folder:
            forbidden.update(('egui', 'pentimento-egui-ui'))
        if hosts := packages & forbidden:
            raise ValueError(f'Unexpected host dependencies in {manifest}: {sorted(hosts)}')


def package(output):
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work) / 'pentimento-sdk'
        folder.mkdir()
        prepare(folder)
        # The archive contains source files only and is reproducible across hosts.
        archive = Path(work) / 'bundle'
        with archive.open('wb') as raw, gzip.GzipFile(filename='', fileobj=raw, mode='wb', mtime=0) as compressed:
            with tarfile.open(mode='w|', fileobj=compressed) as bundle:
                for path in sorted(folder.rglob('*')):
                    if not path.is_file():
                        continue
                    entry = tarfile.TarInfo(path.relative_to(work).as_posix())
                    entry.size = path.stat().st_size
                    with path.open('rb') as file:
                        bundle.addfile(entry, file)
        with archive.open('rb') as source, output.open('xb') as destination:
            shutil.copyfileobj(source, destination)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, default=ROOT / 'dist/releases/pentimento-sdk.tar.gz')
    package(parser.parse_args().output)
