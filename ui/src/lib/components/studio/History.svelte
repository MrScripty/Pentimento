<script lang="ts">
    import { tooltip } from '$lib/tooltip';
    import Icon from './Icon.svelte';
    let { canUndo, canRedo, onundo, onredo }: { canUndo: boolean; canRedo: boolean; onundo: () => void; onredo: () => void } = $props();
</script>
<button type="button" class="tool" aria-label="Undo" disabled={!canUndo} use:tooltip={{ title: 'Undo', key: 'Ctrl Z' }} onclick={onundo}><Icon name="undo" size={18} /></button>
<button type="button" class="tool" aria-label="Redo" disabled={!canRedo} use:tooltip={{ title: 'Redo', key: 'Ctrl Shift Z' }} onclick={onredo}><Icon name="redo" size={18} /></button>
