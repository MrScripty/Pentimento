<script lang="ts">
    // Water or air between the camera and the objects.
    import { look, lookWith } from '$lib/look.svelte';
    import type { Medium, MediumKind } from '$lib/types';
    import Check from './Check.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    import Swatch from './Swatch.svelte';
    const now = $derived(look.state?.medium ?? null);
    const kinds: { value: MediumKind | 'None'; label: string; line?: boolean }[] = [
        { value: 'None', label: 'None' },
        { value: 'ClearWater', label: 'Clear water', line: true },
        { value: 'MurkyWater', label: 'Murky water' },
        { value: 'Mist', label: 'Mist' },
        { value: 'Dust', label: 'Dust' },
    ];
    // The renderer knows what each kind starts from.
    const start = (kind: MediumKind | 'None') => lookWith(kind === 'None' ? { SetMedium: null } : { StartMedium: kind });
    function set(change: Partial<Medium>) {
        if (now) lookWith({ SetMedium: { ...now, ...change } });
    }
</script>
<Section title="Water and haze">
    <Menu label="Water and haze" value={now?.kind ?? 'None'} options={kinds} onchange={start} />
    {#if now}
        <Slider label="Visibility" value={now.visibility} min={0.1} max={1000} step={0.1} power={4} unit="m" hint="How far one can see. Things farther away disappear, and the background with them." onchange={visibility => set({ visibility })} />
        <Slider label="Starts at" value={now.start} min={0} max={1000} step={0.1} power={4} unit="m" hint="Everything closer to the camera stays clear." onchange={from => set({ start: from })} />
        <Swatch label="Color that remains" color={now.tint} onchange={tint => set({ tint })} />
        <Slider label="Scattering" value={now.scattering * 100} min={0} max={400} step={1} power={2} unit="%" hint="How bright the water or haze itself is. At 100 % distant things turn into their surroundings." onchange={scattering => set({ scattering: scattering / 100 })} />
        <Check label="Light of the surroundings" checked={now.color === null} hint="Otherwise it shines in a color of your choice." onchange={around => set({ color: around ? null : now.tint })} />
        {#if now.color}<Swatch label="Its own color" color={now.color} onchange={color => set({ color })} />{/if}
        <Slider label="Glow toward lights" value={now.glow * 100} min={0} max={100} unit="%" hint="How much brighter it is when you look toward a directional light." onchange={glow => set({ glow: glow / 100 })} />
        <Slider label="Light shafts" value={now.shafts * 100} min={0} max={100} unit="%" hint="How clearly shadows, patterns and beams of lights are seen in it." onchange={shafts => set({ shafts: shafts / 100 })} />
        <Slider label="Particles" value={now.specks * 100} min={0} max={100} unit="%" hint="Fine particles that hang in the scene." onchange={specks => set({ specks: specks / 100 })} />
        {#if now.specks > 0}
            <Slider label="Particle size" value={now.speck_size} min={0.1} max={50} step={0.1} power={3} unit="mm" onchange={size => set({ speck_size: size })} />
            <Slider label="Particle drift" value={now.drift} min={0} max={10} step={0.05} power={2} hint="At 0 they hang still. Saved pictures show the moment." onchange={drift => set({ drift })} />
        {/if}
    {/if}
</Section>
