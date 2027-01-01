<script lang="ts">
    // Exposure, colors and lens of the view, and what a picture of it needs.
    import { bridge } from '$lib/bridge';
    import { files } from '$lib/files.svelte';
    import { fieldOfView, focalLength, look, lookWith } from '$lib/look.svelte';
    import type { AmbientOcclusionSettings, BounceChange, RenderProfile, ToneMapping, Turntable, ViewSettings } from '$lib/types';
    import { tooltip } from '$lib/tooltip';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    const tones: { value: ToneMapping; label: string }[] = [
        { value: 'Aces', label: 'Colors: film (ACES)' },
        { value: 'AgX', label: 'Colors: soft film (AgX)' },
        { value: 'Filmic', label: 'Colors: Blender filmic' },
        { value: 'Neutral', label: 'Colors: neutral, for products' },
        { value: 'Reinhard', label: 'Colors: Reinhard' },
        { value: 'None', label: 'Colors: unchanged' },
    ];
    const qualities = ['Low', 'Medium', 'High', 'Highest'].map((label, value) => ({ value, label: `Quality: ${label.toLowerCase()}` }));
    const now = $derived(look.state);
    function set(change: Partial<ViewSettings>) {
        if (now) lookWith({ SetView: { ...now.view, ...change } });
    }
    const defaults: RenderProfile = { renderer: 'Viewport', width: 1920, height: 1080, transparent: false, samples: 8, bounces: 3, seed: 1, denoise: true };
    const output = $derived(now?.render ?? defaults);
    function render(change: Partial<RenderProfile>) {
        lookWith({ SetRender: { ...output, ...change } });
    }
    function bounce(change: BounceChange) {
        if (now) lookWith({ AdjustBounce: change });
    }
    function shade(change: Partial<AmbientOcclusionSettings>) {
        if (now) bridge.ambientOcclusion({ ...now.ambient_occlusion, ...change });
    }
    let seconds = $state(20);
    let lights = $state(false);
    const table = $derived<Turntable>(now?.turntable ?? { lights, seconds });
    function turn(change: Partial<Turntable>) {
        const next = { ...table, ...change };
        ({ lights, seconds } = next);
        if (now?.turntable) lookWith({ SetTurntable: next });
    }
</script>
{#if now}
    {@const view = now.view}
    {@const shutter = view.shutter ?? 0}
    <Section title="Camera">
        <Slider label="Exposure value" value={view.exposure} min={-2} max={20} step={0.1} unit="EV" hint="A higher value makes a darker picture. Daylight needs about 13, a lit room about 6." onchange={exposure => set({ exposure })} />
        <Menu label="Colors" value={view.tone} options={tones} onchange={tone => set({ tone })} />
        <Slider label="Focal length" value={focalLength(view.field_of_view)} min={8} max={270} power={2} unit="mm" hint={`Longer lenses show less and flatten the depth. The view is ${view.field_of_view.toFixed(0)}° high.`} onchange={value => set({ field_of_view: fieldOfView(value) })} />
        <Slider label="Bloom" value={view.bloom} min={0} max={1} step={0.01} hint="Glow around bright places" onchange={bloom => set({ bloom })} />
        <Check label="Depth of field" checked={view.depth_of_field} hint="Blurs what is nearer or farther than the focus" onchange={depth_of_field => set({ depth_of_field })} />
        {#if view.depth_of_field}
            <Slider label="Aperture f/" value={view.aperture} min={0.1} max={32} step={0.1} power={3} hint="A lower number blurs more." onchange={aperture => set({ aperture })} />
            <div class="row">
                <button type="button" class="action" aria-pressed={now.picking_focus} onclick={() => lookWith({ PickFocus: { active: !now.picking_focus } })}>{now.picking_focus ? 'Click in the scene…' : 'Pick focus'}</button>
                <button type="button" class="action" disabled={view.focus === null} use:tooltip={{ title: 'Automatic focus', hint: 'Keeps what the camera turns around in focus.' }} onclick={() => set({ focus: null })}>Automatic</button>
            </div>
            {#if view.focus !== null}<Slider label="Focus distance" value={view.focus} min={0.01} max={200} step={0.01} power={3} unit="m" onchange={focus => set({ focus })} />{/if}
        {/if}
        <Check label="Motion blur" checked={shutter > 0} hint="What moves while the shutter is open is blurred in traced pictures" onchange={on => set({ shutter: on ? 1 / 48 : 0 })} />
        {#if shutter > 0}
            <Slider label="Shutter" value={shutter * 1000} min={0.1} max={1000} step={0.1} power={3} unit="ms" hint={`How long the shutter stays open. This is 1/${(1 / shutter).toFixed(0)} of a second.`} onchange={time => set({ shutter: time / 1000 })} />
        {/if}
        <Check label="Shade corners" checked={now.ambient_occlusion.enabled} hint="Darkens creases and places where things touch" onchange={enabled => shade({ enabled })} />
        {#if now.ambient_occlusion.enabled}
            <Menu label="Quality" value={now.ambient_occlusion.quality_level} options={qualities} onchange={quality_level => shade({ quality_level })} />
            <Slider label="Thickness" value={now.ambient_occlusion.constant_object_thickness} min={0.0625} max={4} step={0.01} power={2} unit="m" hint="How thick objects are taken to be" onchange={constant_object_thickness => shade({ constant_object_thickness })} />
        {/if}
        <Check label="Bounced light" checked={now.bounce.enabled} hint="Preview one diffuse bounce between surfaces. Rebuilds after edits stop." onchange={enabled => bounce({ enabled })} />
        {#if now.bounce.enabled}
            <Slider label="Grid resolution" value={now.bounce.resolution} min={4} max={40} step={1} onchange={resolution => bounce({ resolution })} />
            <Slider label="Rays per probe" value={now.bounce.rays} min={8} max={256} step={1} onchange={rays => bounce({ rays })} />
            <Slider label="Bounce strength" value={now.bounce.strength} min={0} max={4} step={0.01} onchange={strength => bounce({ strength })} />
            {#if now.bounce_status === 'Baking'}
                <p class="hint" role="status">Calculating bounced light…</p>
            {:else if now.bounce_status === 'Failed'}
                <p class="hint" role="status">Could not update bounced light. Try a smaller grid.</p>
            {:else if now.bounce_status === 'Unavailable'}
                <p class="hint" role="status">This device cannot preview bounced light. Use the path tracer for indirect lighting.</p>
            {/if}
        {/if}
    </Section>
    <Section title="Present" open={false}>
        <Check label="Turntable" checked={now.turntable !== null} hint="Turns slowly to show all sides. Nothing in the project changes." onchange={on => lookWith({ SetTurntable: on ? table : null })} />
        <Choice label="What turns" value={table.lights ? 'lights' : 'view'} options={[{ value: 'view', label: 'Camera' }, { value: 'lights', label: 'Lights' }]} onchange={what => turn({ lights: what === 'lights' })} />
        <Slider label="One turn takes" value={table.seconds} min={2} max={120} unit="s" power={2} onchange={value => turn({ seconds: value })} />
        <Choice label="Renderer" value={output.renderer} options={[{value:'Viewport',label:'Viewport'},{value:'PathTracer',label:'Path tracer'}]} onchange={renderer => render({renderer})} />
        {#if output.renderer === 'PathTracer'}
            <Slider label="Samples" min={1} max={1024} step={1} power={3} value={output.samples} onchange={samples => render({ samples: Math.round(samples) })} />
            <Slider label="Bounces" min={0} max={32} step={1} value={output.bounces} onchange={bounces => render({ bounces: Math.round(bounces) })} />
            <Slider label="Seed" min={0} max={65535} step={1} value={output.seed} onchange={seed => render({ seed: Math.round(seed) })} />
            <Check label="Noise reduction" checked={output.denoise} hint="Averages light on the same surface once all paths are traced." onchange={denoise => render({ denoise })} />
        {/if}
        <button type="button" class="action" disabled={now.busy || !files.ready} onclick={() => files.ask('Render')}>{now.busy ? 'Making the picture…' : 'Save picture…'}</button>
    </Section>
{/if}
<style>
    .hint { color: var(--secondary-text, #c1c1c1); font-size: 12px; }
    .row { display: flex; gap: 5px; }
    .row button { flex: 1; }
    .row button[aria-pressed='true'] { background: var(--accent); color: var(--on-accent); }
</style>
