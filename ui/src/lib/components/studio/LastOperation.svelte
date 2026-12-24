<script lang="ts">
    // The numbers of the last modeling operation, which is repeated with new ones.
    import { modelWith } from '$lib/studio.svelte';
    import type { ModelOperation } from '$lib/types';
    import Check from './Check.svelte';
    import Menu from './Menu.svelte';
    import Slider from './Slider.svelte';
    let { operation }: { operation: ModelOperation } = $props();
    type Values = Record<string, number | boolean | string | [number, number, number]>;
    type Row =
        | { kind: 'number'; key: string; axis?: 0 | 1 | 2; label: string; min: number; max: number; step: number; unit?: string; power?: number }
        | { kind: 'check'; key: string; label: string }
        | { kind: 'along'; key: string };
    const name = $derived(Object.keys(operation)[0]);
    const values = $derived((operation as unknown as Record<string, Values>)[name]);
    const axes = (key: string): Row[] => ([0, 1, 2] as const).map(axis => ({ kind: 'number', key, axis, label: 'XYZ'[axis], min: -10, max: 10, step: 0.001 }));
    const length = (key: string, label: string, low = -5): Row => ({ kind: 'number', key, label, min: low, max: 5, step: 0.001, power: low < 0 ? 1 : 3 });
    const count = (key: string, label: string, max: number, min = 1): Row => ({ kind: 'number', key, label, min, max, step: 1 });
    const soft: Row = { kind: 'number', key: 'soft', label: 'Soft radius', min: 0, max: 10, step: 0.01, power: 3 };
    const each: Row = { kind: 'check', key: 'each', label: 'Each face alone' };
    const rows: Record<string, Row[]> = {
        Move: [...axes('offset'), soft],
        Rotate: [{ kind: 'number', key: 'angle', label: 'Angle', min: -360, max: 360, step: 0.1, unit: '°' }, soft],
        Scale: [...axes('factors'), { kind: 'check', key: 'local', label: 'Along the axes of the object' }, soft],
        Extrude: [length('distance', 'Distance'), { kind: 'along', key: 'along' }],
        ExtrudeEdges: axes('offset'),
        Inset: [length('width', 'Width', 0), length('depth', 'Depth'), each],
        Bevel: [length('width', 'Width', 0), count('segments', 'Segments', 64)],
        LoopCut: [count('cuts', 'Cuts', 100), { kind: 'number', key: 'slide', label: 'Slide', min: -1, max: 1, step: 0.01 }],
        Subdivide: [count('cuts', 'Cuts', 10)],
        MergeByDistance: [length('distance', 'Distance', 0)],
        Bridge: [count('segments', 'Segments', 64), count('twist', 'Twist', 32, -32)],
    };
    const shown = (row: Row) => {
        const value = values[row.key];
        return row.kind === 'number' && row.axis !== undefined ? (value as number[])[row.axis] : value;
    };
    function change(row: Row, value: number | boolean | string) {
        let next = value as Values[string];
        if (row.kind === 'number' && row.axis !== undefined) {
            const all = [...values[row.key] as number[]] as [number, number, number];
            all[row.axis] = value as number;
            next = all;
        }
        modelWith({ Adjust: { [name]: { ...values, [row.key]: next } } as unknown as ModelOperation });
    }
</script>
{#each rows[name] ?? [] as row (name + row.key + ('axis' in row ? row.axis : ''))}
    {#if row.kind === 'number'}
        <Slider label={row.label} value={Number((shown(row) as number).toFixed(4))} min={Math.min(row.min, shown(row) as number)} max={Math.max(row.max, shown(row) as number)} step={row.step} unit={row.unit} power={row.power} onchange={value => change(row, value)} />
    {:else if row.kind === 'check'}
        <Check label={row.label} checked={shown(row) as boolean} onchange={on => change(row, on)} />
    {:else}
        <Menu label="Direction" value={shown(row) as string} options={[
            { value: 'Together', label: 'All in one direction' }, { value: 'Normals', label: 'Where each face points' }, { value: 'Each', label: 'Each face alone' },
        ]} onchange={along => change(row, along)} />
    {/if}
{/each}
