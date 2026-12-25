/**
 * How the current object shows its painted height, as last reported by the renderer.
 */
import { bridge } from './bridge';
import { studio } from './studio.svelte';
import type { PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings } from './types';

class PaintedHeight {
    /** Null without an object that has paint layers. */
    object = $state.raw<PaintedHeightInfo | null>(null);

    connect(): () => void {
        const stop = bridge.subscribe(message => {
            if (message.type !== 'PaintedHeightChanged') return;
            this.object = message.data.object;
            // A refused value makes its control show the accepted one again.
            studio.reports += 1;
        });
        heightWith('GetState');
        return stop;
    }
}

export const paintedHeight = new PaintedHeight();

export const heightWith = (command: PaintedHeightCommand): void => bridge.paintedHeightCommand(command);
export function showHeight(change: Partial<PaintedHeightSettings>): void {
    if (paintedHeight.object) heightWith({ Set: { ...paintedHeight.object.settings, ...change } });
}

/** Most triangles that baking suggests on its own. */
const SUGGESTED = 2_000_000;

/** The finest detail that the texture can fill without making a very heavy object. */
export function suggestedDetail({ faces, detailed }: PaintedHeightInfo): number {
    let best = 0;
    for (let at = 1; at <= Math.min(detailed, faces.length - 1); at++) if (faces[at] <= SUGGESTED) best = at;
    return best;
}
