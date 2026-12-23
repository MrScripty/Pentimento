<script lang="ts">
    import { paintWith, setDynamics, studio } from '$lib/studio.svelte';
    import Check from './Check.svelte';
    import Menu from './Menu.svelte';
    import Slider from './Slider.svelte';
    const brush = $derived(studio.paint!);
    const tip = $derived(brush.dynamics);
    const locked = $derived(studio.painting);
    const percent = (value: number) => Math.round(value * 100);
</script>
<Menu label="Tip" value={tip.tip} disabled={locked} options={studio.catalog.paint_tips.map(t => ({ value: t.tip, label: `${t.label} tip` }))} onchange={tip => setDynamics({ tip })} />
<Slider label="Hardness" value={percent(brush.hardness)} min={0} max={100} unit="%" disabled={locked} onchange={v => paintWith({ SetBrushHardness: { hardness: v / 100 } })} />
<Slider label="Spacing" value={percent(brush.spacing)} min={1} max={100} unit="%" disabled={locked} hint="Distance between dabs, as a share of the brush width." onchange={v => paintWith({ SetBrushSpacing: { spacing: v / 100 } })} />
<Slider label="Roundness" value={percent(tip.roundness)} min={5} max={100} unit="%" disabled={locked} onchange={v => setDynamics({ roundness: v / 100 })} />
<Slider label="Angle" value={Math.round(tip.angle)} min={-180} max={180} unit="°" disabled={locked} onchange={angle => setDynamics({ angle })} />
<Check label="Turn with the stroke" checked={tip.follow_path} disabled={locked} onchange={follow_path => setDynamics({ follow_path })} />
<h3>Variation</h3>
<Slider label="Scatter" value={percent(tip.scatter)} min={0} max={400} unit="%" power={2} disabled={locked} hint="How far dabs stray sideways, in brush widths." onchange={v => setDynamics({ scatter: v / 100 })} />
<Slider label="Size jitter" value={percent(tip.size_jitter)} min={0} max={100} unit="%" disabled={locked} onchange={v => setDynamics({ size_jitter: v / 100 })} />
<Slider label="Flow jitter" value={percent(tip.flow_jitter)} min={0} max={100} unit="%" disabled={locked} onchange={v => setDynamics({ flow_jitter: v / 100 })} />
<Slider label="Angle jitter" value={percent(tip.angle_jitter)} min={0} max={100} unit="%" disabled={locked} onchange={v => setDynamics({ angle_jitter: v / 100 })} />
<Slider label="Color jitter" value={percent(tip.color_jitter)} min={0} max={100} unit="%" disabled={locked} onchange={v => setDynamics({ color_jitter: v / 100 })} />
<h3>Paper grain</h3>
<Slider label="Grain" value={percent(tip.grain)} min={0} max={100} unit="%" disabled={locked} hint="Texture fixed to the surface that breaks up the paint." onchange={v => setDynamics({ grain: v / 100 })} />
<Slider label="Grain size" value={tip.grain_scale} min={0.5} max={64} step={0.5} power={2} unit={studio.onObject ? 'cm' : 'px'} disabled={locked || tip.grain === 0} onchange={grain_scale => setDynamics({ grain_scale })} />
<h3>Pen pressure</h3>
<Check label="Changes size" checked={tip.pressure_size} disabled={locked} onchange={pressure_size => setDynamics({ pressure_size })} />
<Check label="Changes flow" checked={tip.pressure_flow} disabled={locked} onchange={pressure_flow => setDynamics({ pressure_flow })} />
