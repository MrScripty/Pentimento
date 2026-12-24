<script lang="ts">
    // Materials to start from. Choosing one adds a layer, which can then be changed.
    import { onMount } from 'svelte';
    import { liveCommand } from '$lib/layers';
    import { live } from '$lib/live-layer.svelte';
    import { paintWith } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import Card from './Card.svelte';
    let { disabled, onclose }: { disabled: boolean; onclose: () => void } = $props();
    // Pictures are drawn when they are first asked for.
    onMount(() => paintWith(liveCommand('ShowMaterials')));
    function choose(material: string) {
        paintWith(liveCommand({ CreateMaterial: { material } }));
        onclose();
    }
</script>
<Card title="New material layer" {onclose}>
    <ul>
        {#each live.materials as material (material.key)}
            <li><button type="button" {disabled} use:tooltip={{ title: material.label, hint: material.hint }} onclick={() => choose(material.key)}>
                <span class="picture">{#if live.samples[material.key]}<img src={live.samples[material.key]} alt="" draggable="false" />{/if}</span>
                {material.label}
            </button></li>
        {/each}
    </ul>
</Card>
<style>
    ul { display: grid; grid-template-columns: repeat(3, 1fr); gap: 4px; margin: 0; padding: 0; list-style: none; }
    button { display: flex; flex-direction: column; align-items: center; gap: 3px; width: 100%; height: 100%; padding: 4px 2px 5px; border: 1px solid transparent; border-radius: 4px; background: transparent; color: var(--text); font: inherit; line-height: 1.2; text-align: center; cursor: pointer; }
    button:hover:not(:disabled) { background: var(--hover); }
    button:disabled { opacity: .45; cursor: default; }
    .picture { width: 72px; height: 72px; border-radius: 4px; background: var(--well); }
    img { display: block; width: 72px; height: 72px; }
</style>
