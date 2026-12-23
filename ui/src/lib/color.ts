/** Hue in degrees, saturation and value from 0 to 1, of an sRGB hex color. */
export type Hsv = [number, number, number];

export function hexToHsv(hex: string): Hsv {
    const [r, g, b] = [1, 3, 5].map(at => parseInt(hex.slice(at, at + 2), 16) / 255);
    const high = Math.max(r, g, b);
    const range = high - Math.min(r, g, b);
    if (range === 0) return [0, 0, high];
    const sector = high === r ? (g - b) / range : high === g ? (b - r) / range + 2 : (r - g) / range + 4;
    return [(sector * 60 + 360) % 360, range / high, high];
}

export function hsvToHex([hue, saturation, value]: Hsv): string {
    const channel = (offset: number) => {
        const k = (offset + hue / 60) % 6;
        const level = value - value * saturation * Math.max(0, Math.min(k, 4 - k, 1));
        return Math.round(level * 255).toString(16).padStart(2, '0');
    };
    return `#${channel(5)}${channel(3)}${channel(1)}`;
}

/** Accept `#rgb`, `rrggbb` and the like; null when it is not a color. */
export function parseHex(text: string): string | null {
    const digits = text.trim().replace(/^#/, '').toLowerCase();
    if (/^[0-9a-f]{3}$/.test(digits)) return '#' + [...digits].map(d => d + d).join('');
    return /^[0-9a-f]{6}$/.test(digits) ? '#' + digits : null;
}

/** Shares of a slider's travel for its value; a power above 1 gives small values more room. */
export const toTravel = (value: number, min: number, max: number, power: number): number =>
    max > min ? Math.pow(Math.max(0, Math.min(1, (value - min) / (max - min))), 1 / power) : 0;
export const fromTravel = (travel: number, min: number, max: number, power: number): number =>
    min + (max - min) * Math.pow(Math.max(0, Math.min(1, travel)), power);
