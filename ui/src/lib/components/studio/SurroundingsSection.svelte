<script lang="ts">
    // What lights the scene from all around: the sky, a panorama or a studio.
    import { bridge } from '$lib/bridge';
    import { files } from '$lib/files.svelte';
    import { look, lookWith } from '$lib/look.svelte';
    import type { LightingSettings, Surroundings, SurroundingsKind } from '$lib/types';
    import Check from './Check.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    import Swatch from './Swatch.svelte';
    // Browser builds do not report the sky; there the panel keeps what it sent.
    let own = $state.raw<LightingSettings>({
        sun_direction: [-0.5, -0.7, -0.5], sun_color: [1, 0.98, 0.95], sun_intensity: 10000,
        ambient_color: [0.6, 0.7, 1], ambient_intensity: 500, time_of_day: 12, cloudiness: 0,
        use_time_of_day: true, moon_phase: 0.5, azimuth_angle: 0, pollution: 0,
    });
    const now = $derived(look.state?.surroundings ?? null);
    const sky = $derived(look.state?.sky ?? own);
    const panorama = $derived(look.state?.panorama ?? null);
    const kinds = $derived<{ value: SurroundingsKind; label: string; disabled?: boolean; line?: boolean }[]>([
        { value: 'Sky', label: 'Sky and sun' },
        { value: 'ThreePoint', label: 'Studio: three lamps', line: true },
        { value: 'SoftBox', label: 'Studio: soft box above' },
        { value: 'Rim', label: 'Studio: light from behind' },
        { value: 'Image', label: panorama ? `Panorama: ${panorama}` : 'Panorama (choose a file below)', disabled: !panorama, line: true },
    ]);
    function set(change: Partial<Surroundings>) {
        if (now) lookWith({ SetSurroundings: { ...now, ...change } });
    }
    function shine(change: Partial<LightingSettings>) {
        own = { ...sky, ...change, use_time_of_day: true };
        bridge.lighting(own);
    }
    const clock = (hours: number) => {
        const minutes = Math.round(hours * 60) % 1440;
        return `${String(Math.floor(minutes / 60)).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`;
    };
</script>
<Section title="Surroundings">
    {#if now}
        <Menu label="Surroundings" value={now.kind} options={kinds} onchange={kind => set({ kind })} />
        <button type="button" class="action" disabled={!files.ready} onclick={() => files.ask('Surroundings')}>{panorama ? 'Choose another panorama…' : 'Choose a panorama…'}</button>
    {/if}
    {#if !now || now.kind === 'Sky'}
        <Slider label={`Time of day ${clock(sky.time_of_day)}`} value={sky.time_of_day} min={0} max={24} step={0.1} unit="h" onchange={time_of_day => shine({ time_of_day })} />
        <Slider label="Sun angle" value={sky.azimuth_angle} min={0} max={360} unit="°" onchange={azimuth_angle => shine({ azimuth_angle })} />
        <Slider label="Clouds" value={sky.cloudiness * 100} min={0} max={100} unit="%" onchange={value => shine({ cloudiness: value / 100 })} />
        <Slider label="Haze" value={sky.pollution * 100} min={0} max={100} unit="%" onchange={value => shine({ pollution: value / 100 })} />
        {#if !now}<Slider label="Moon" value={sky.moon_phase * 100} min={0} max={100} unit="%" hint="How full the moon is at night" onchange={value => shine({ moon_phase: value / 100 })} />{/if}
    {:else}
        <Slider label="Rotation" value={now.rotation} min={-180} max={180} unit="°" onchange={rotation => set({ rotation })} />
        <Slider label="Brightness" value={now.brightness} min={0} max={20} step={0.01} power={3} onchange={brightness => set({ brightness })} />
        <Check label="Show behind the objects" checked={now.background} onchange={background => set({ background })} />
        {#if now.background}<Slider label="Blur" value={now.blur} min={0} max={1} step={0.01} hint="Blurs the background only; light and reflections stay as they are." onchange={blur => set({ blur })} />
        {:else}<Swatch label="Background" color={now.background_color} onchange={background_color => set({ background_color })} />{/if}
    {/if}
    {#if look.state}<Check label="Ground" checked={look.state.ground} onchange={visible => lookWith({ ShowGround: { visible } })} />{/if}
</Section>
