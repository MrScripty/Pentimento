<script lang="ts">
    // A mask takes shades of grey instead of colors.
    import { paintWith, studio } from '$lib/studio.svelte';
    import Slider from './Slider.svelte';
    const color = $derived(studio.paint!.color);
    // The renderer reads a color on a mask as its brightness.
    const shade = $derived(Math.round((0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2]) * 100));
    const set = (value: number) => paintWith({ SetBrushColor: { color: [value / 100, value / 100, value / 100, 1] } });
</script>
<div class="line">
    <button type="button" class="action" disabled={studio.painting} onclick={() => set(0)}>Hide</button>
    <button type="button" class="action" disabled={studio.painting} onclick={() => set(100)}>Show</button>
</div>
<Slider label="Shows the layer" value={shade} min={0} max={100} unit="%" disabled={studio.painting} onchange={set} />
<p class="hint">You are painting the mask of the active layer. Click its mask again to paint color.</p>
