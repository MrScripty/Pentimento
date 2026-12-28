/**
 * Lights, surroundings, camera and materials, as last reported by the renderer.
 * Components read it and send commands; they never change it themselves.
 */
import { bridge } from './bridge';
import { surface } from './object-surface.svelte';
import { studio } from './studio.svelte';
import type { LookCommand, LookState, SceneObjectCommand, TimelineState } from './types';

class Look {
    timeline = $state.raw<TimelineState | null>(null);
    state = $state.raw<LookState | null>(null);

    connect(): () => void {
        const stop = bridge.subscribe(message => {
            surface.receive(message);
            if (message.type === 'TimelineChanged') this.timeline = message.data;
            if (message.type !== 'LookStateChanged') return;
            this.state = message.data;
            // A refused value makes its control show the accepted one again.
            studio.reports += 1;
        });
        bridge.lookCommand('GetState');
        return stop;
    }
}

export const look = new Look();

export const lookWith = (command: LookCommand): void => bridge.lookCommand(command);
export const objectsWith = (command: SceneObjectCommand): void => bridge.lookCommand({ Object: command });

/** Height of a 35 mm film picture, which focal lengths usually refer to. */
const FILM = 24;
const radians = Math.PI / 180;
export const focalLength = (degrees: number): number => FILM / 2 / Math.tan((degrees * radians) / 2);
export const fieldOfView = (millimetres: number): number => (2 * Math.atan(FILM / 2 / millimetres)) / radians;
