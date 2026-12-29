"""Open the other two runners' projects with this runner's exact release payload."""
import argparse
from contextlib import contextmanager
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
SYSTEMS = {'linux': 'Linux', 'win32': 'Windows', 'darwin': 'macOS'}


@contextmanager
def unpack(packages, work):
    if sys.platform == 'linux':
        package, = packages.glob('*.deb')
        subprocess.run(['dpkg-deb', '--extract', package, work], check=True)
        yield work / 'usr/bin/pentimento-agent'
    elif sys.platform == 'darwin':
        package, = packages.glob('*.pkg')
        subprocess.run(['pkgutil', '--expand-full', package, work / 'mac'], check=True)
        app, = work.rglob('Pentimento.app')
        subprocess.run(['codesign', '--verify', '--deep', '--strict', app], check=True)
        yield app / 'Contents/MacOS/pentimento-agent'
    elif sys.platform == 'win32':
        package, = packages.glob('*.exe')
        folder = work / 'installed'
        subprocess.run([package, '/VERYSILENT', '/NORESTART', '/SUPPRESSMSGBOXES',
                        '/DIR=' + str(folder)], check=True)
        try:
            yield folder / 'pentimento-agent.exe'
        finally:
            subprocess.run([folder / 'unins000.exe', '/VERYSILENT', '/NORESTART'], check=True)
    else:
        raise ValueError(f'Unknown release platform {sys.platform}')


def run(packages, projects):
    with tempfile.TemporaryDirectory() as directory:
        with unpack(packages.resolve(), Path(directory).resolve()) as agent:
            for name in sorted(set(SYSTEMS.values()) - {SYSTEMS[sys.platform]}):
                folder = projects / f'scene-{name}'
                if not (folder / 'portable.pentimento').is_file():
                    raise ValueError(f'No project from {name}')
                print(f'Checking artwork from {name} with the {SYSTEMS[sys.platform]} agent', flush=True)
                for step in ('revise', 'finish'):
                    subprocess.run([sys.executable, '-B', ROOT / 'tests/agent/portable.py',
                                    agent, '--step', step, '--folder', folder],
                                   check=True, timeout=240)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('packages', type=Path)
    parser.add_argument('projects', type=Path)
    args = parser.parse_args()
    run(args.packages, args.projects)
