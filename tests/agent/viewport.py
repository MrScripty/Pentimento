"""Check the installed viewport renderer with no display or window manager."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from rendering import compose, PROFILE
from workflow import Client


def cancel(binary, root):
    path = root / 'interrupted.png'
    with subprocess.Popen([binary, '--stream'], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as child:
        request = dict(version=1, request_id='image',
                       command=dict(op='render_viewport', path=str(path), width=192, height=128))
        print(json.dumps(request), file=child.stdin, flush=True)
        stages = []
        for line in child.stdout:
            response = json.loads(line)
            assert response['request_id'] == 'image'
            if 'result' in response:
                assert response['result']['Err']['code'] == 'cancelled', response
                assert response['revision'] == '0' and not response['unsaved']
                break
            assert response['unit'] == 'stages' and response['total'] == 4
            stages.append(response['completed'])
            if len(stages) == 1:
                print(json.dumps(dict(version=1, cancel='image')), file=child.stdin, flush=True)
        else:
            raise AssertionError('No completion after cancellation')
        child.stdin.close()
        assert child.wait(timeout=30) == 0
    assert stages == sorted(stages) and not path.exists()


def verify(binary, root, unavailable=False):
    source, expected = compose(binary, root)
    with Client(binary) as client:
        capabilities = client.send('describe')
        assert not capabilities['requires_gpu'] and not capabilities['requires_display']
        assert capabilities['gpu_commands'] == ['render_viewport']
        assert 'render_viewport' in capabilities['cancellable']
        assert client.send('open', path=source) == expected
        revision = client.revision
        path = root / 'camera.png'
        original = path.read_bytes()
        failure = client.send('render_viewport', path=str(path), error='file_error')
        assert failure['conflicts'] == [str(path)] and path.read_bytes() == original
        client.send('render_viewport', path='relative.png', error='invalid_request')
        path = root / 'cutout.png'
        client.send('render_viewport', path=str(path), width=0, error='invalid_request')
        assert not path.exists()
        if unavailable:
            failure = client.send('render_viewport', path=str(path), error='renderer_unavailable')
            assert failure['recovery'] == 'use_cpu_renderer' and not path.exists()
        else:
            from PIL import Image
            saved = client.send('render_viewport', path=str(path))
            assert saved['files'] == [str(path)]
            with Image.open(path) as image:
                assert image.size == (PROFILE['width'], PROFILE['height'])
                assert image.getchannel('A').getextrema() == (0, 255)
                r, g, b, a = image.getpixel((image.width // 2, image.height // 2))
                assert g > r and b > r and a == 255, (r, g, b, a)
            client.send('render_viewport', path=str(path), width=217, height=139,
                        transparent=False, replace=[str(path)])
            with Image.open(path) as image:
                assert image.size == (217, 139)
                assert image.getchannel('A').getextrema() == (255, 255)
                assert len(set(image.convert('RGB').tobytes())) > 30
            path = root / 'linear.exr'
            client.send('render_viewport', path=str(path))
            assert path.read_bytes().startswith(b'\x76\x2f\x31\x01')
        assert client.send('inspect') == expected
        assert client.revision == revision and not client.unsaved
        client.send('render_project', path=str(root / 'again.png'))
        assert (root / 'again.png').read_bytes() == original


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary')
    parser.add_argument('--no-device', action='store_true')
    args = parser.parse_args()
    os.environ.pop('DISPLAY', None)
    os.environ.pop('WAYLAND_DISPLAY', None)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        if not args.no_device:
            cancel(args.binary, root)
        verify(args.binary, root, args.no_device)
    print('Graphics failure left CPU output intact' if args.no_device else
          'Offscreen viewport, cancellation, camera, alpha, EXR and unchanged CPU output passed')
