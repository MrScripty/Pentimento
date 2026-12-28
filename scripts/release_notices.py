"""Collect dependency declarations and original license files for a release."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parent.parent
SUPPLEMENTS = ROOT / 'scripts/notices'
WEB = 'wasm32-unknown-unknown'
PLATFORMS = {
    'win32': {'x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu'},
    'linux': {'x86_64-unknown-linux-gnu'},
    'darwin': {'aarch64-apple-darwin'},
    'browser': {WEB},
}


def run(*command):
    return subprocess.check_output(command, cwd=ROOT, encoding='utf-8')


def host():
    return next(line.removeprefix('host: ') for line in run('rustc', '-vV').splitlines()
                if line.startswith('host: '))


def reachable(data, entry_points):
    """Two sources can ship crates with the same name and version."""
    nodes = {node['id']: node for node in data['resolve']['nodes']}
    pending = [p['id'] for p in data['packages'] if p['name'] in entry_points]
    found = set()
    while pending:
        key = pending.pop()
        if key in found:
            continue
        found.add(key)
        for dependency in nodes[key]['deps']:
            if any(edge['kind'] != 'dev' for edge in dependency['dep_kinds']):
                pending.append(dependency['pkg'])
    return found


def rust_packages(target):
    """Resolve the same entry points and features as the release build."""
    if target == WEB:
        packages = ['-p', 'pentimento-wasm']
        features = 'pentimento-wasm/selection'
    else:
        packages = ['-p', 'pentimento', '-p', 'pentimento-scene']
        features = 'pentimento/egui,pentimento-scene/agent'
    selected = ['--locked', '--features', features]
    # Metadata also covers unrelated workspace members. Use tree to select
    # normal and build dependencies of the two distributed entry points.
    tree = run('cargo', 'tree', *selected, *packages, '--target', target,
               '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}')
    keys = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    data = json.loads(run('cargo', 'metadata', *selected, '--format-version', '1',
                          '--filter-platform', target))
    roots = {}
    members = set(data['workspace_members'])
    selected_ids = reachable(data, packages[1::2])
    for package in data['packages']:
        key = package['name'], 'v' + package['version']
        if key not in keys or package['id'] not in selected_ids:
            continue
        if key in roots:
            raise ValueError(f'Ambiguous package source {key}')
        roots[key] = package
    if unknown := keys - roots.keys():
        raise ValueError(f'Unresolved Cargo dependencies {sorted(unknown)}')
    for key, package in sorted(roots.items()):
        if package['id'] in members:
            continue
        directory = Path(package['manifest_path']).parent
        yield package, directory


def bundled_modules(listing):
    lock = json.loads((ROOT / 'package-lock.json').read_text(encoding='utf-8'))['packages']
    entries = json.loads(listing.read_text(encoding='utf-8'))
    if 'node_modules/svelte' not in entries:
        raise ValueError('Svelte missing from the browser bundle inventory')
    for entry in sorted(entries):
        directory = (ROOT / entry).resolve()
        if not directory.is_relative_to(ROOT / 'node_modules') or entry not in lock:
            raise ValueError(f'Unrecognized frontend package {entry}')
        package = json.loads((directory / 'package.json').read_text(encoding='utf-8'))
        if package['version'] != lock[entry]['version'] or not entry.endswith('/' + package['name']):
            raise ValueError(f'Unexpected package or version for {entry}')
        yield package, directory


def notice_files(directory):
    for path in sorted(directory.rglob('*')):
        relative = path.relative_to(directory)
        if 'node_modules' in relative.parts or path.is_symlink() or not path.is_file():
            continue
        if re.search(r'(^|[-_.])(licen[cs]es?|copying|copyright|notice|unlicense|ofl|ufl)([-_.]|$)',
                     path.name, re.I) or path.name == 'Hack-Regular.txt':
            if path.suffix.lower() not in {'.rs', '.js', '.ts', '.c', '.h', '.png', '.html'}:
                yield relative.as_posix(), path


def inventory(target, ui=None):
    if (target == WEB) != bool(ui):
        raise ValueError('Only the browser build requires the Vite package list')
    sources = list(rust_packages(target))
    crates = {p['name']: directory for p, directory in sources}
    entries = []
    texts = {}

    def add(kind, package, directory):
        name, version = package['name'], package['version']
        license_id = package.get('license') or package.get('license_file')
        files = dict(notice_files(directory))
        if kind == 'cargo':
            if name == 'bevy_text':
                files['FiraMono-LICENSE'] = SUPPLEMENTS / 'FiraMono-LICENSE'
            if name == 'mutants':
                files['LICENSE'] = SUPPLEMENTS / 'mutants-LICENSE'
            if name in {'taffy', 'clipboard-win'}:
                files['LICENSE'] = SUPPLEMENTS / (name + '-LICENSE')
            if name == 'dispatch' or name in {'block2', 'objc-sys', 'objc2'} or name.startswith('objc2-'):
                files['Steven-Sheldon-MIT'] = SUPPLEMENTS / 'Steven-Sheldon-MIT'
                if name != 'dispatch':
                    files['objc2-LICENSE.md'] = SUPPLEMENTS / 'objc2-LICENSE.md'
            if name == 'pulp-wasm-simd-flag':
                files['pulp/LICENSE'] = crates['pulp'] / 'LICENSE'
            if name in {'encase_derive', 'encase_derive_impl'}:
                files['encase/LICENSE'] = crates['encase'] / 'LICENSE'
            if package.get('license_file'):
                relative = package['license_file']
                files[relative] = directory / relative
            if license_id and 'Apache-2.0' in license_id and not any(
                    key.lower().startswith('license') for key in files):
                files['Apache-2.0'] = ROOT / 'LICENSE'
        if not files:
            raise ValueError(f'No license files for {kind} {name} {version}')
        references = {}
        for filename, path in sorted(files.items()):
            text = path.read_text(encoding='utf-8-sig')
            if not text.strip() or '\0' in text:
                raise ValueError(f'Invalid notice for {name} in {filename}')
            digest = hashlib.sha256(text.encode()).hexdigest()
            references[filename] = digest
            texts[digest] = text
        entries.append(dict(registry=kind, package=name, version=version,
                            license=license_id, notices=references))

    for package, directory in sources:
        add('cargo', package, directory)
    if ui:
        for package, directory in bundled_modules(ui):
            add('npm', package, directory)
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    return dict(pentimento=version, target=target, dependencies=entries, texts=texts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target')
    parser.add_argument('--ui', type=Path, help='Vite bundle package list for WASM')
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--output', type=Path)
    mode.add_argument('--verify', type=Path)
    parser.add_argument('--platform', choices=PLATFORMS)
    args = parser.parse_args()
    if args.verify:
        if not args.platform:
            parser.error('Specify the expected platform with --platform')
        data = json.loads(args.verify.read_bytes())
        verify(data, args.platform)
        print(f"Verified notices for {data['target']}")
        return
    data = inventory(args.target or host(), args.ui)
    args.output.write_bytes((json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2) + '\n').encode())
    print(f"Recorded {len(data['dependencies'])} dependencies and {len(data['texts'])} distinct notices for {data['target']}")


def verify(data, platform):
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    if data['target'] not in PLATFORMS[platform] or data['pentimento'] != version:
        raise ValueError('Dependency notices do not match the release target and version')
    rust = tomllib.loads((ROOT / 'Cargo.lock').read_text(encoding='utf-8'))['package']
    locked = {('cargo', p['name'], p['version']) for p in rust}
    required = {('cargo', 'bevy')}
    if platform == 'browser':
        npm = json.loads((ROOT / 'package-lock.json').read_text(encoding='utf-8'))['packages']
        locked.update(('npm', path.split('node_modules/')[-1], p['version'])
                      for path, p in npm.items() if path)
        required.update({('npm', 'svelte'), ('cargo', 'wasm-bindgen')})
    else:
        required.add(('cargo', 'egui'))
    texts = data['texts']
    used = set()
    for package in data['dependencies']:
        key = package['registry'], package['package'], package['version']
        if key not in locked or not package['notices'] or not package['license']:
            raise ValueError(f'Incomplete or unrecognized dependency {key}')
        required.discard(key[:2])
        used.update(package['notices'].values())
    if required or used != texts.keys():
        raise ValueError('Missing dependencies or unmatched license texts')
    for digest, text in texts.items():
        if not text.strip() or hashlib.sha256(text.encode()).hexdigest() != digest:
            raise ValueError('Changed or empty license text')


if __name__ == '__main__':
    main()
