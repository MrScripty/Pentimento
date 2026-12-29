"""Measure the cost of retaining a history with idle painted objects."""
from argparse import ArgumentParser
import json
from pathlib import Path
import statistics
from time import perf_counter
from workflow import Client


def memory(pid):
    path = Path(f'/proc/{pid}/status')
    if path.is_file():
        for line in path.read_text().splitlines():
            if line.startswith('VmHWM:'):
                return int(line.split()[1])
    return None


def measure(binary, objects, extent, steps, painted=False):
    with Client(binary) as agent:
        edits = []
        for i in range(objects):
            edits.append(dict(op='add', name=f'Painted {i}', kind='Cube', position=[i, 0, 0]))
            edits.append(dict(op='paint', id=str(i+1), uv=[0.5, 0.5], radius=extent/4,
                              rgba=[1, .3, 0, 1], size=extent))
        edits.append(dict(op='add', name='Mover', kind='Cube', position=[0, 2, 0]))
        before = agent.send('edit', edits=edits)
        initial = memory(agent.child.pid)
        key = before['objects'][0 if painted else -1]['id']
        latencies = []
        for step in range(steps):
            start = perf_counter()
            last = agent.send('edit', edits=[dict(op='move', id=key, position=[step+1, 2, 0])])
            latencies.append((perf_counter()-start)*1000)
        peak = memory(agent.child.pid)
        for _ in range(steps):
            restored = agent.send('undo')
        assert restored == before
        for _ in range(steps):
            restored = agent.send('redo')
        assert restored == last
        sample = agent.send('sample_paint', id='1', uv=[.5, .5])
        assert sample['rgba'][0] > .9, sample
        print(json.dumps(dict(objects=objects, resolution=extent, steps=steps, painted=painted,
                              initial_peak_kib=initial, peak_kib=peak,
                              median_ms=statistics.median(latencies), worst_ms=max(latencies))))


if __name__ == '__main__':
    args = ArgumentParser(description=__doc__)
    args.add_argument('binary')
    args.add_argument('--objects', type=int, default=8)
    args.add_argument('--extent', type=int, default=512)
    args.add_argument('--steps', type=int, default=24)
    args.add_argument('--painted', action='store_true', help='Move a painted object itself')
    measure(**vars(args.parse_args()))
