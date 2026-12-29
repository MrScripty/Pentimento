<script lang="ts">
    import { browserHost } from '$lib/browser-files';
    // Lights of the scene: the list, and the settings of the selected one.
    import { files } from '$lib/files.svelte';
    import { look, lookWith } from '$lib/look.svelte';
    import type { LightKind, LightPattern, LightPatternKind, LightSettings } from '$lib/types';
    import { tooltip } from '$lib/tooltip';
    import Check from './Check.svelte';
    import Icon from './Icon.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    import Swatch from './Swatch.svelte';
    const kinds: { value: LightKind; label: string }[] = [
        { value: 'Point', label: 'Point: in all directions' },
        { value: 'Spot', label: 'Spot: a cone' },
        { value: 'Directional', label: 'Directional: parallel, like the sun' },
        { value: 'Area', label: 'Area: a soft rectangle' },
    ];
    const lights = $derived(look.state?.lights ?? []);
    const chosen = $derived(lights.filter(light => light.selected));
    const one = $derived(chosen.length === 1 ? chosen[0] : null);
    /** Area lights that cast shadows at once; the renderer has the same number. */
    const MOST_SHADOWED = 16;
    const shadowed = $derived(lights.filter(({ light }) => light.kind === 'Area' && light.enabled && light.shadows).length);
    const switched = (id: number, light: LightSettings) => lookWith({ SetLight: { id, light } });
    function set(change: Partial<LightSettings>) {
        if (one) switched(one.id, { ...one.light, ...change });
    }
    /** What the light shines through. Area and point lights have no patterns. */
    const patterns = $derived<{ value: LightPatternKind | 'None'; label: string; disabled?: boolean; line?: boolean }[]>([
        { value: 'None', label: 'Pattern: none' },
        { value: 'Caustics', label: 'Pattern: light under water' },
        { value: 'Picture', label: one?.picture ? `Pattern: ${one.picture}` : 'Pattern: picture (choose a file below)', disabled: !one?.picture, line: true },
    ]);
    function shine(kind: LightPatternKind | 'None') {
        if (!one) return;
        const usual: LightPattern = { kind: 'Caustics', size: one.light.kind === 'Directional' ? 3 : 1, strength: 1, sharpness: 0.6, turn: 0, drift: 0, repeat: false };
        set({ pattern: kind === 'None' ? null : { ...(one.light.pattern ?? usual), kind } });
    }
    function form(change: Partial<LightPattern>) {
        if (one?.light.pattern) set({ pattern: { ...one.light.pattern, ...change } });
    }
    function choosePicture() {
        if (!one) return;
        files.light = one.id;
        files.ask('LightPicture');
    }
    let renaming = $state<number | null>(null);
    function rename(event: Event, id: number, name: string) {
        const next = (event.currentTarget as HTMLInputElement).value.trim();
        renaming = null;
        if (next && next !== name) lookWith({ RenameLight: { id, name: next } });
    }
    function key(event: KeyboardEvent, name: string) {
        const input = event.currentTarget as HTMLInputElement;
        if (event.key === 'Escape') { event.stopPropagation(); input.value = name; }
        if (event.key === 'Escape' || event.key === 'Enter') input.blur();
    }
    const focus = (input: HTMLInputElement) => { input.focus(); input.select(); };
</script>
<Section title="Lights" note={lights.length ? String(lights.length) : undefined}>
    {#snippet actions()}<Menu label="Add light" value={null} options={kinds} actions onchange={kind => { if (kind) lookWith({ AddLight: { kind } }); }} />{/snippet}
    {#if lights.length}
        <ul aria-label="Lights">
            {#each lights as { id, name, selected, light } (id)}
                <li class:selected>
                    <button type="button" class="tool" aria-pressed={light.enabled} aria-label={`${light.enabled ? 'Switch off' : 'Switch on'} ${name}`} onclick={() => switched(id, { ...light, enabled: !light.enabled })}><Icon name={light.enabled ? 'eye' : 'closedEye'} size={16} /></button>
                    {#if renaming === id}<input use:focus aria-label="Name of the light" value={name} maxlength="80" onblur={event => rename(event, id, name)} onkeydown={event => key(event, name)} />
                    {:else}<button type="button" class="name" aria-pressed={selected} use:tooltip={{ title: name, hint: 'Click to select, double-click to rename.' }} onclick={() => { if (!selected || chosen.length > 1) lookWith({ SelectLight: { id } }); }} ondblclick={() => renaming = id}>{name}</button>{/if}
                </li>
            {/each}
        </ul>
    {:else}<p class="hint">The surroundings light the scene. Add lights of your own with "Add light".</p>{/if}
    {#if one}
        {@const light = one.light}
        <Swatch label="Color" color={light.color} onchange={color => set({ color })} />
        <Check label="Color by temperature" checked={light.temperature !== null} hint="Candles have about 1900 kelvin, bulbs 2700, daylight 6500 and shade 9000." onchange={on => set({ temperature: on ? 5000 : null })} />
        {#if light.temperature !== null}<Slider label="Temperature" value={light.temperature} min={1000} max={20000} step={50} power={2} unit="K" onchange={temperature => set({ temperature })} />{/if}
        {#if light.kind === 'Directional'}
            <Slider label="Intensity" value={light.intensity} min={0} max={200000} step={10} power={3} unit="lx" hint="The sun at noon gives about 100,000 lux." onchange={intensity => set({ intensity })} />
        {:else}
            <Slider label="Intensity" value={light.intensity / 1000} min={0} max={100000} step={0.01} power={5} unit="klm" hint="Thousands of lumens. Lamps must be very bright beside daylight; for a dark room, lower the exposure value instead." onchange={value => set({ intensity: value * 1000 })} />
        {/if}
        {#if light.kind === 'Point' || light.kind === 'Spot'}
            <Slider label="Size" value={light.radius} min={0} max={2} step={0.01} power={2} unit="m" hint="Radius of the lamp. A larger one makes wider highlights." onchange={radius => set({ radius })} />
        {/if}
        {#if light.kind === 'Spot'}
            <Slider label="Cone" value={light.cone} min={1} max={160} unit="°" onchange={cone => set({ cone })} />
            <Slider label="Soft edge" value={light.blend} min={0} max={1} step={0.01} hint="Part of the cone over which the light fades out" onchange={blend => set({ blend })} />
        {/if}
        {#if light.kind === 'Area'}
            <Slider label="Width" value={light.size[0]} min={0.01} max={100} step={0.01} power={3} unit="m" onchange={width => set({ size: [width, light.size[1]] })} />
            <Slider label="Height" value={light.size[1]} min={0.01} max={100} step={0.01} power={3} unit="m" onchange={height => set({ size: [light.size[0], height] })} />
        {/if}
        {#if light.kind === 'Spot' || light.kind === 'Directional'}
            {@const pattern = light.pattern ?? null}
            {#if look.state?.light_patterns || browserHost()}
                {#if !look.state?.light_patterns}<p class="hint">Preview unavailable. Patterns appear in path-traced pictures.</p>{/if}
                <Menu label="Pattern" value={pattern?.kind ?? 'None'} options={patterns} onchange={shine} />
                <button type="button" class="action" disabled={!files.ready} onclick={choosePicture}>{one.picture ? 'Choose another picture…' : 'Choose a picture…'}</button>
                {#if pattern}
                    {#if light.kind === 'Directional'}<Slider label="Pattern size" value={pattern.size} min={0.05} max={50} step={0.01} power={3} unit="m" hint="Extent of one repetition" onchange={size => form({ size })} />
                    {:else}<Slider label="Pattern size" value={pattern.size * 100} min={5} max={400} step={1} power={2} unit="%" hint="Extent of one repetition beside the width of the cone" onchange={size => form({ size: size / 100 })} />{/if}
                    <Slider label="Pattern strength" value={pattern.strength * 100} min={0} max={100} unit="%" hint="From an even light to the whole pattern" onchange={strength => form({ strength: strength / 100 })} />
                    {#if pattern.kind === 'Caustics'}<Slider label="Pattern sharpness" value={pattern.sharpness * 100} min={0} max={100} step={5} unit="%" hint="How thin and bright the lines are. The light as a whole stays the same." onchange={sharpness => form({ sharpness: sharpness / 100 })} />{/if}
                    <Slider label="Pattern turn" value={pattern.turn} min={-180} max={180} unit="°" onchange={turn => form({ turn })} />
                    {#if pattern.kind === 'Picture'}<Check label="Repeat the picture" checked={pattern.repeat} hint="Otherwise there is no light beside it." onchange={repeat => form({ repeat })} />{/if}
                    {#if pattern.kind === 'Caustics' || pattern.repeat}<Slider label="Pattern drift" value={pattern.drift} min={0} max={10} step={0.05} power={2} hint="At 1 it moves as below calm water, at 0 it stands still. Saved pictures show the moment." onchange={drift => form({ drift })} />{/if}
                {/if}
            {:else}<p class="hint">Patterns such as light under water need a graphics card that can use many textures at once.</p>{/if}
        {/if}
        <Check label="Shadows" checked={light.shadows} onchange={shadows => set({ shadows })} />
        {#if light.kind === 'Area' && light.shadows && shadowed > MOST_SHADOWED}<p class="hint">{shadowed} area lights have shadows switched on, but only {MOST_SHADOWED} can cast them at once: those that light the middle of the view most. To choose yourself, switch off the shadows of others.</p>{/if}
    {/if}
</Section>
<style>
    ul { display: flex; flex-direction: column; gap: 1px; margin: 0; padding: 0; list-style: none; max-height: 190px; overflow-y: auto; }
    li { display: flex; align-items: center; border-radius: 3px; }
    li:hover { background: var(--hover); }
    .selected { background: var(--fill-color); }
    .name { flex: 1; min-width: 0; height: 26px; padding: 0 6px; overflow: hidden; border: none; background: transparent; color: var(--text); font: inherit; text-align: left; text-overflow: ellipsis; white-space: nowrap; cursor: pointer; }
    input { flex: 1; min-width: 0; height: 24px; padding: 0 5px; border: 1px solid var(--accent); border-radius: 2px; background: var(--well); color: var(--text); font: inherit; }
</style>
