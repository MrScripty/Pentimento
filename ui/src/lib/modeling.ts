/** Names of modeling actions, shared by the dock and the menus at the pointer. */
import type { ModelAction } from './types';

/** The letter chooses the action while its menu is open; the renderer reads the key. */
export interface NamedAction { action: ModelAction; label: string; key?: string }

export const deleting: NamedAction[] = [
    { action: 'DeleteVertices', label: 'Delete vertices', key: 'V' },
    { action: 'DissolveVertices', label: 'Dissolve vertices' },
    { action: 'DeleteEdges', label: 'Delete edges', key: 'E' },
    { action: 'DissolveEdges', label: 'Dissolve edges' },
    { action: 'DeleteFaces', label: 'Delete faces', key: 'F' },
    { action: 'DissolveFaces', label: 'Dissolve faces' },
];
export const merging: NamedAction[] = [
    { action: 'MergeAtCenter', label: 'At center', key: 'C' },
    { action: 'MergeAtFirst', label: 'At first', key: 'F' },
    { action: 'MergeAtLast', label: 'At last', key: 'L' },
    { action: 'Collapse', label: 'Collapse', key: 'O' },
];
/** Titles of the operations whose numbers can be changed. */
export const labels: Record<string, string> = {
    Move: 'Move', Rotate: 'Rotate', Scale: 'Scale', Extrude: 'Extrude', ExtrudeEdges: 'Extrude edges',
    Inset: 'Inset', Bevel: 'Bevel', LoopCut: 'Loop cut', Subdivide: 'Subdivide',
    MergeByDistance: 'Merge by distance', Bridge: 'Bridge',
};
