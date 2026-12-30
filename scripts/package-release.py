"""Make and exercise one native installer on its target operating system."""
import argparse
import filecmp
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

from release_guides import check_guides, reference_files

ROOT = Path(__file__).resolve().parent.parent
VERSION = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
NOTICES = ['LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.md']



def run(*args):
    subprocess.run(args, check=True, cwd=ROOT)


def dependencies(folder, source):
    """Generate from the native lock or check a cross-build's prepared inventory."""
    path = folder / 'DEPENDENCY_NOTICES.json'
    tool = ROOT / 'scripts/release_notices.py'
    if source:
        shutil.copyfile(source, path)
    else:
        run(sys.executable, '-B', tool, '--output', path)
    run(sys.executable, '-B', tool, '--verify', path, '--platform', sys.platform)
    return path


def resources_to_install():
    for name in NOTICES:
        yield ROOT / name, Path(name).name
    for name in reference_files():
        yield ROOT / name, name


def stage(build, folder, suffix='', resources=None):
    folder.mkdir(parents=True)
    for stem in ['pentimento', 'pentimento-agent']:
        shutil.copy(build / (stem + suffix), folder)
    for source, name in resources_to_install():
        destination = (resources or folder) / name
        destination.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(source, destination)


def verify(folder, reference, suffix='', resources=None):
    assets = resources or folder
    for source, name in resources_to_install():
        if (assets / name).read_bytes() != source.read_bytes():
            raise ValueError(f'Missing or incorrect release file {name}')
    check_guides(assets)
    for command in ('pentimento', 'pentimento-agent'):
        binary = folder / (command + suffix)
        if not binary.is_file() or not binary.stat().st_size or not filecmp.cmp(
                binary, reference / binary.name, shallow=False):
            raise ValueError('Missing or changed executable ' + command)
    installed = subprocess.check_output([folder / ('pentimento' + suffix), '--version'],
                                        text=True, timeout=60).strip()
    if installed != f'Pentimento {VERSION}':
        raise ValueError(f'Unexpected installed editor version {installed!r}')
    run(sys.executable, '-B', assets / 'tests/agent/acceptance.py', folder / ('pentimento-agent' + suffix))


def reinstall(agent, work, install):
    """A crash before replacing the application must leave artwork recoverable."""
    restore = ROOT / 'tests/agent/recovery.py'
    documents = work / 'artwork'
    run(sys.executable, '-B', restore, agent, '--interrupt', documents)
    install()
    run(sys.executable, '-B', restore, agent, '--resume', documents)


def requirements(folder):
    """Debian packages with the libraries that the programs link to or open while they run."""
    versions = [tuple(map(int, match)) for name in ['pentimento', 'pentimento-agent']
                for match in re.findall(rb'GLIBC_(\d+)\.(\d+)', (folder / name).read_bytes())]
    # An older system would install the package and then fail to start it.
    libc = 'libc6 (>= {}.{})'.format(*max(versions))
    return [libc, 'libgcc-s1', 'libasound2 | libasound2t64', 'libudev1', 'libwayland-client0',
            'libx11-6', 'libx11-xcb1', 'libxcb1', 'libxcursor1', 'libxi6',
            'libxkbcommon0', 'libxkbcommon-x11-0', 'libvulkan1', 'zenity']


def linux(build, work, output):
    payload = work / 'root'
    library = payload / 'usr/lib/pentimento'
    stage(build, library)
    bin_dir = payload / 'usr/bin'
    bin_dir.mkdir()
    for command in ['pentimento', 'pentimento-agent']:
        (bin_dir / command).symlink_to('../lib/pentimento/' + command)
    desktop = payload / 'usr/share/applications'
    desktop.mkdir(parents=True)
    (desktop / 'pentimento.desktop').write_text('''[Desktop Entry]
Type=Application
Name=Pentimento
Exec=pentimento %f
Terminal=false
Categories=Graphics;3DGraphics;
MimeType=application/x-pentimento;
''')
    types = payload / 'usr/share/mime/packages'
    types.mkdir(parents=True)
    (types / 'pentimento.xml').write_text('''<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="application/x-pentimento">
    <comment>Pentimento project</comment>
    <glob pattern="*.pentimento"/>
  </mime-type>
</mime-info>
''')
    (payload / 'DEBIAN').mkdir()
    (payload / 'DEBIAN/control').write_text(f'''Package: pentimento
Version: {VERSION}
Architecture: amd64
Maintainer: Pentimento contributors
Depends: {', '.join(requirements(library))}
Description: 3D authoring editor and headless agent
''')
    run('dpkg-deb', '--root-owner-group', '-Zxz', '-z3', '--build', payload, output)
    # Use a private dpkg database, including for upgrades and removal.
    check = work / 'check'
    database = check / 'var/lib/dpkg'
    (database / 'updates').mkdir(parents=True)
    (database / 'info').mkdir()
    (database / 'status').touch()
    dpkg = ['dpkg', f'--root={check}', '--force-not-root', '--force-depends', f'--log={work}/dpkg.log']
    def install():
        run(*dpkg, '--install', output)
    install()
    try:
        reinstall(check / 'usr/bin/pentimento-agent', work, install)
        share = check / 'usr/share'
        run('desktop-file-validate', share / 'applications/pentimento.desktop')
        # The private dpkg database has no desktop or MIME triggers.
        env = dict(os.environ, XDG_DATA_HOME=str(share))
        subprocess.run(['update-mime-database', share / 'mime'], env=env, check=True)
        subprocess.run(['update-desktop-database', share / 'applications'], env=env, check=True)
        handlers = (share / 'applications/mimeinfo.cache').read_text()
        globs = (share / 'mime/globs').read_text()
        if 'application/x-pentimento=pentimento.desktop;' not in handlers or \
                'application/x-pentimento:*.pentimento' not in globs:
            raise ValueError('Installed project type does not point to the editor')
        verify(check / 'usr/bin', build, resources=check / 'usr/lib/pentimento')
    finally:
        run(*dpkg, '--purge', 'pentimento')


def mac_info():
    project = 'org.pentimento.project'
    return dict(
        CFBundleName='Pentimento', CFBundleExecutable='pentimento',
        CFBundleIdentifier='org.pentimento.editor', CFBundlePackageType='APPL',
        CFBundleShortVersionString=VERSION, CFBundleVersion=VERSION,
        CFBundleDocumentTypes=[dict(
            CFBundleTypeName='Pentimento project', CFBundleTypeRole='Editor',
            LSHandlerRank='Alternate', LSItemContentTypes=[project],
        )],
        UTExportedTypeDeclarations=[dict(
            UTTypeIdentifier=project, UTTypeDescription='Pentimento project',
            UTTypeConformsTo=['public.data', 'public.content'],
            UTTypeTagSpecification={'public.filename-extension': ['pentimento'],
                                    'public.mime-type': 'application/x-pentimento'},
        )],
    )


def mac(build, work, output):
    app = work / 'root/Pentimento.app/Contents'
    stage(build, app / 'MacOS', resources=app / 'Resources')
    with (app / 'Info.plist').open('wb') as info:
        plistlib.dump(mac_info(), info)
    for binary in ['pentimento', 'pentimento-agent']:
        archs = subprocess.check_output(['lipo', '-archs', app / 'MacOS' / binary], text=True)
        if archs.strip() != 'arm64':
            raise ValueError(f'Expected Apple silicon, got {archs}')
    run('codesign', '--force', '--sign', '-', app / 'MacOS/pentimento-agent')
    run('codesign', '--force', '--sign', '-', app.parent)
    run('pkgbuild', '--root', work / 'root', '--identifier', 'org.pentimento.editor',
        '--version', VERSION, '--install-location', '/Applications', output)
    if os.getenv('PENTIMENTO_INSTALL_ON_RUNNER') == '1' and os.getenv('GITHUB_ACTIONS') == 'true':
        def install():
            run('sudo', 'installer', '-pkg', output, '-target', '/')
        install()
        installed = Path('/Applications/Pentimento.app')
        reinstall(installed / 'Contents/MacOS/pentimento-agent', work, install)
    else:
        run('pkgutil', '--expand-full', output, work / 'check')
        [installed] = (work / 'check').rglob('Pentimento.app')
    run('codesign', '--verify', '--deep', '--strict', installed)
    with (installed / 'Contents/Info.plist').open('rb') as info:
        if plistlib.load(info) != mac_info():
            raise ValueError('Incorrect installed application or document type')
    verify(installed / 'Contents/MacOS', app / 'MacOS', resources=installed / 'Contents/Resources')


def windows(build, work, output):
    import winreg

    stage(build, work / 'root', '.exe')
    script = work / 'installer.iss'
    script.write_text(f'''[Setup]
AppName=Pentimento
AppVersion={VERSION}
AppId=Pentimento
DefaultDirName={{localappdata}}\\Programs\\Pentimento
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ChangesAssociations=yes
OutputDir={work}
OutputBaseFilename=pentimento-installer
[Files]
Source: "root\\*"; DestDir: "{{app}}"; Flags: ignoreversion recursesubdirs
[Icons]
Name: "{{userprograms}}\\Pentimento"; Filename: "{{app}}\\pentimento.exe"
[Registry]
Root: HKCU; Subkey: "Software\\Classes\\.pentimento\\OpenWithProgids"; ValueType: string; ValueName: "Pentimento.Project"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\\Classes\\Pentimento.Project"; ValueType: string; ValueData: "Pentimento project"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\\Classes\\Pentimento.Project\\shell\\open\\command"; ValueType: string; ValueData: """{{app}}\\pentimento.exe"" --open ""%1"""
''')
    compiler = os.getenv('ISCC') or shutil.which('iscc') or r'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'
    run(compiler, script)
    shutil.copy(work / 'pentimento-installer.exe', output)
    # Use an isolated runner. Installing even per-user updates the registry.
    def install():
        run(output, '/VERYSILENT', '/NORESTART', '/SUPPRESSMSGBOXES', '/DIR=' + str(work / 'check'))
    install()
    try:
        reinstall(work / 'check/pentimento-agent.exe', work, install)
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r'Software\Classes') as classes:
            with winreg.OpenKey(classes, r'.pentimento\OpenWithProgids') as options:
                winreg.QueryValueEx(options, 'Pentimento.Project')
            command = winreg.QueryValue(classes, r'Pentimento.Project\shell\open\command')
            if command != f'"{work / "check/pentimento.exe"}" --open "%1"':
                raise ValueError(f'Incorrect installed Open With command {command!r}')
        verify(work / 'check', work / 'root', '.exe')
    finally:
        run(work / 'check/unins000.exe', '/VERYSILENT', '/NORESTART')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--build', type=Path, default=ROOT / 'target/release')
    parser.add_argument('--out', type=Path, default=ROOT / 'dist/releases')
    parser.add_argument('--notices', type=Path, help='Inventory prepared on the cross-compilation host')
    args = parser.parse_args()
    target = (sys.platform, platform.machine().lower())
    package, name = {
        ('linux', 'x86_64'): (linux, 'linux-x86_64.deb'),
        ('win32', 'amd64'): (windows, 'windows-x86_64.exe'),
        ('darwin', 'arm64'): (mac, 'macos-arm64.pkg'),
    }[target]
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory).resolve()
        NOTICES.append(dependencies(folder, args.notices))
        artifact = folder / f'pentimento-{VERSION}-{name}'
        package(args.build.resolve(), folder, artifact)
        args.out.mkdir(exist_ok=True, parents=True)
        with artifact.open('rb') as source, (args.out / artifact.name).open('xb') as destination:
            shutil.copyfileobj(source, destination)
