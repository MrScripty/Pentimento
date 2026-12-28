<script lang="ts">
    import { untrack } from 'svelte';
    import { bridge } from '$lib/bridge';
    import type { AnimationCurve, AnimationEdit, AnimationTarget, TimelineAction, TimelineState } from '$lib/types';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';

    let { current }: { current: TimelineState } = $props();
    type Channel = AnimationTarget['property'];
    const first = untrack(() => current);
    const size = Math.max(0.001, ...first.extent);
    let joint = $state(0);
    let name = $state('');
    let center = $state<TimelineState['center']>([...first.center]);
    let radius = $state(size);
    let offset = $state<TimelineState['center']>([0, size * 0.25, 0]);
    let clip = $state('Clip 1');
    let seconds = $state(0);
    let channel = $state<Channel>('translation');
    let values = $state<number[]>([]);
    let interpolation = $state<AnimationCurve>(null);
    const modes = [
        { value: null, label: 'Keep curve' }, { value: 'linear', label: 'Linear' },
        { value: 'step', label: 'Step' }, { value: 'cubic_spline', label: 'Cubic' }
    ] satisfies { value: AnimationCurve; label: string }[];
    const axes = ['X', 'Y', 'Z', 'W'];
    const channels = $derived.by(() => {
        const choices: { value: Channel; label: string }[] = [];
        if (current.bones.length) choices.push({ value: 'translation', label: 'Position (m)' },
            { value: 'rotation', label: 'Rotation (XYZW)' }, { value: 'scale', label: 'Scale' });
        if (current.shapes.length) choices.push({ value: 'weights', label: 'Shape weights' });
        return choices;
    });
    const active = $derived(current.clips.find(c => c.name === clip));
    const before = $derived(active?.keys.filter(t => t < seconds).at(-1));
    const after = $derived(active?.keys.find(t => t > seconds));
    const end = $derived(active?.keys.at(-1) ?? 0);
    function load() {
        if (!channels.some(c => c.value === channel)) channel = channels[0]?.value ?? 'translation';
        values = channel === 'weights' ? current.shapes.map(s => s.weight) : [...(current.bones[joint]?.[channel] ?? [])];
    }
    let previous = first;
    $effect(() => {
        const report = current;
        untrack(() => {
            if (report.bones.length > previous.bones.length) {
                joint = report.bones.length - 1;
                channel = 'translation';
                name = '';
            } else if (report.shapes.length > previous.shapes.length) {
                channel = 'weights';
                name = '';
            }
            previous = report;
            joint = Math.max(0, Math.min(joint, report.bones.length - 1));
            clip = report.clip ?? report.clips[0]?.name ?? 'Clip 1';
            seconds = report.seconds;
            load();
        });
    });
    const send = (action: TimelineAction) => bridge.timeline(current.object, action);
    const edit = (edit: AnimationEdit) => send({ op: 'edit', edit });
    const seek = (seconds: number) => send({ op: 'seek', clip, seconds });
    function setKey() {
        const target: AnimationTarget = channel === 'weights' ? { property: 'weights' } : { property: channel, bone: joint };
        const length = Math.hypot(...values);
        const tuple = channel === 'rotation' && length > 0 ? values.map(v => v / length) : [...values];
        edit({ op: 'key', clip, seconds, target, values: tuple, interpolation });
    }
</script>

<Section title="Animation" open={false} note={current.playing ? 'Playing' : undefined}>
    {#if current.unavailable}
        <p class="hint">{current.unavailable}</p>
    {:else}
        {#if current.clips.length}
            <Menu label="Clip" value={current.clip} placeholder="Rest pose"
                options={current.clips.map(c => ({ label: c.name, value: c.name }))}
                onchange={name => name && send({ op: 'seek', clip: name, seconds: 0 })} />
            {#if active}
                {#if end > 0}
                    <Slider label="Playhead" value={Math.min(end, current.seconds)} min={0} max={end} step={0.001} unit="s" onchange={seek} />
                {/if}
                <div class="row">
                    <button type="button" class="action" disabled={before === undefined} onclick={() => before !== undefined && seek(before)}>Previous key</button>
                    <button type="button" class="action" disabled={end <= 0} onclick={() => send(current.playing ? { op: 'pause' } : { op: 'play', clip })}>{current.playing ? 'Pause' : 'Play'}</button>
                    <button type="button" class="action" disabled={after === undefined} onclick={() => after !== undefined && seek(after)}>Next key</button>
                </div>
            {/if}
        {/if}
        {#if current.bones.length}
            <Menu label="Joint" value={joint} options={current.bones.map((bone, value) => ({ label: bone.name, value }))}
                onchange={i => { joint = i; load(); }} />
        {/if}
        {#if channels.length}
            <h3>Keyframe</h3>
            <label>Clip name<input bind:value={clip} /></label>
            <label>Time (s)<input type="number" min="0" step="any" bind:value={seconds} onchange={() => active && seconds >= 0 && seek(seconds)} /></label>
            <Menu label="Channel" value={channel} options={channels} onchange={c => { channel = c; load(); }} />
            {#each values as _, i}
                <label>{channel === 'weights' ? current.shapes[i]?.name : axes[i]}<input type="number" step="any" bind:value={values[i]} /></label>
            {/each}
            <Menu label="Interpolation" options={modes} value={interpolation} onchange={mode => interpolation = mode} />
            <div class="row">
                <button type="button" class="action" disabled={!clip.trim() || !(seconds >= 0) || !values.every(Number.isFinite)} onclick={setKey}>Set key</button>
                <button type="button" class="action" disabled={!active?.keys.includes(seconds)} onclick={() => edit({ op: 'delete_key', clip, seconds, target: null })}>Delete keys</button>
            </div>
            <div class="row">
                <button type="button" class="action" disabled={!current.clip} onclick={() => send({ op: 'rest' })}>Rest pose</button>
                <button type="button" class="action" onclick={() => edit({ op: 'freeze' })}>Freeze pose</button>
            </div>
            {#if current.clip}
                <div class="row">
                    <button type="button" class="action" disabled={!clip.trim() || !!active} onclick={() => current.clip && edit({ op: 'rename_clip', clip: current.clip, name: clip })}>Rename clip</button>
                    <button type="button" class="action" onclick={() => current.clip && edit({ op: 'remove_clip', clip: current.clip })}>Delete clip</button>
                </div>
            {/if}
        {/if}
        <h3>Rig and shapes</h3>
        <p class="hint">Use local XYZ in metres. A child takes weight from the selected joint inside the radius.</p>
        <label>Name<input bind:value={name} /></label>
        <div class="row">Center{#each center as _, i}<input aria-label={`Center ${axes[i]}`} type="number" step="any" bind:value={center[i]} />{/each}</div>
        <label>Radius<input type="number" min="0" step="any" bind:value={radius} /></label>
        <button type="button" class="action" disabled={!(radius > 0) || !center.every(Number.isFinite)}
            onclick={() => edit({ op: 'joint', name: name.trim() ? name : `Joint ${current.bones.length + 1}`,
                parent: current.bones.length ? joint : null, position: [...center], radius })}>{current.bones.length ? 'Add child joint' : 'Add root joint'}</button>
        <div class="row">Offset{#each offset as _, i}<input aria-label={`Offset ${axes[i]}`} type="number" step="any" bind:value={offset[i]} />{/each}</div>
        <button type="button" class="action" disabled={!(radius > 0) || ![...center, ...offset].every(Number.isFinite)}
            onclick={() => edit({ op: 'shape', name: name.trim() ? name : `Shape ${current.shapes.length + 1}`, center: [...center], offset: [...offset], radius })}>Add shape key</button>
    {/if}
</Section>

<style>
    .row, label { display: flex; gap: 5px; align-items: center; font-size: 12px; }
    input { min-width: 0; flex: 1; background: #141416; color: inherit; border: 1px solid #424248; border-radius: 4px; padding: 4px; }
    .row .action { flex: 1; padding-inline: 3px; min-width: 0; }
</style>
