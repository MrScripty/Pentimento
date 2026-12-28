"""Restore the last acknowledged checkpoint after forcibly terminating the agent."""
import argparse
import hashlib
import json
from pathlib import Path
import tempfile

from workflow import Client


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def interrupt(binary, root):
    original = root / 'original.pentimento'
    checkpoint = root / 'recovery.pentimento'
    # An existing, pre-v4 project exercises migration in both the SDK and installers.
    legacy = Path(__file__).resolve().parents[2] / 'crates/scene/tests/data/sculpt-cube-v2.pentimento.json'
    agent = Client(binary)
    try:
        initial = agent.send('open', path=str(legacy))
        agent.send('save', path=str(original))
        old_digest = digest(original)
        shape = next(obj for obj in initial['objects'] if obj['sculpted'])
        rename = dict(op='rename', id=shape['id'], name='First pass')
        agent.send('edit', edits=[rename])
        before = agent.revision
        agent.send('checkpoint', path=str(checkpoint))
        assert agent.unsaved and agent.revision == before
        previous = digest(checkpoint)
        revised = agent.send('edit', edits=[dict(rename, name='Last complete pass')])
        agent.send('checkpoint', path=str(original), error='file_error')
        agent.send('checkpoint', path=str(checkpoint))
        assert digest(checkpoint) != previous
        assert digest(original) == old_digest and agent.unsaved
        agent.send('recover', path=str(checkpoint), error='unsaved_changes')
        assert agent.send('inspect') == revised
        agent.send('edit', edits=[dict(rename, name='Interrupted revision')])
        (root / 'expected.json').write_text(json.dumps(dict(
            old=initial, revised=revised, original=old_digest, snapshot=digest(checkpoint))))
    finally:
        agent.child.kill()
        agent.child.wait(timeout=20)
        agent.child.stdin.close()
        agent.child.stdout.close()


def resume(binary, root):
    original = root / 'original.pentimento'
    checkpoint = root / 'recovery.pentimento'
    completed = root / 'continued.pentimento'
    expected = json.loads((root / 'expected.json').read_text())
    assert digest(original) == expected['original']
    assert digest(checkpoint) == expected['snapshot']
    with Client(binary) as client:
        assert client.send('open', path=str(original)) == expected['old']
        revised = client.send('recover', path=str(checkpoint))
        assert revised == expected['revised'] and client.unsaved
        for destination in [checkpoint, original]:
            client.send('save', path=str(destination), error='file_error')
        client.send('new', error='unsaved_changes')
        client.send('open', path=str(original), error='unsaved_changes')
        obj = next(o for o in revised['objects'] if o['name'] == 'Last complete pass')
        final = client.send('edit', edits=[dict(op='rename', id=obj['id'], name='Resumed')])
        assert client.send('undo') == revised and client.unsaved
        assert client.send('redo') == final and client.unsaved
        client.send('save', path=str(completed))
        assert not client.unsaved
        duplicate = root / 'copy.pentimento'
        client.send('checkpoint', path=str(duplicate))
        assert not client.unsaved
        duplicate.write_bytes(b'changed by another application')
        client.send('checkpoint', path=str(duplicate), error='file_error')
        assert duplicate.read_bytes() == b'changed by another application'
        client.send('recover', path=str(duplicate), error='file_error')
        assert client.send('inspect') == final and not client.unsaved
    with Client(binary) as fresh:
        assert fresh.send('open', path=str(completed)) == final
    assert digest(original) == expected['original']
    assert digest(checkpoint) == expected['snapshot']
    print('Legacy migration, forced exit, recovery and further editing passed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--interrupt', type=Path)
    mode.add_argument('--resume', type=Path)
    args = parser.parse_args()
    if args.interrupt:
        args.interrupt.mkdir()
        interrupt(args.binary, args.interrupt.resolve())
    elif args.resume:
        resume(args.binary, args.resume.resolve())
    else:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            interrupt(args.binary, root)
            resume(args.binary, root)
