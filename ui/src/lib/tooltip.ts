/**
 * Tooltips drawn by the page itself. The native host renders the page offscreen,
 * where the browser's own tooltips never appear.
 */
export interface Tooltip { title: string; hint?: string; key?: string | null; side?: 'right' | 'below' | 'left' }

let card: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let owner: HTMLElement | null = null;
let hiddenAt = 0;

function hide(): void {
    clearTimeout(timer);
    if (card) hiddenAt = Date.now();
    card?.remove();
    card = owner = null;
}

function show(node: HTMLElement, tip: Tooltip): void {
    hide();
    owner = node;
    card = document.createElement('div');
    card.className = 'studio-tooltip';
    card.setAttribute('aria-hidden', 'true');
    const title = card.appendChild(document.createElement('strong'));
    title.textContent = tip.title;
    if (tip.key) title.appendChild(document.createElement('kbd')).textContent = tip.key;
    if (tip.hint) card.appendChild(document.createElement('span')).textContent = tip.hint;
    document.body.appendChild(card);
    const at = node.getBoundingClientRect();
    const size = card.getBoundingClientRect();
    const side = tip.side ?? 'below';
    const left = side === 'right' ? at.right + 8 : side === 'left' ? at.left - size.width - 8 : at.left;
    const top = side === 'below' ? at.bottom + 8 : at.top;
    card.style.left = `${Math.max(4, Math.min(left, innerWidth - size.width - 4))}px`;
    card.style.top = `${Math.max(4, Math.min(top, innerHeight - size.height - 4))}px`;
}

export function tooltip(node: HTMLElement, tip: Tooltip | null) {
    let current = tip;
    const enter = () => {
        clearTimeout(timer);
        // Moving along a strip shows each tip at once after the first.
        const wait = card || Date.now() - hiddenAt < 300 ? 0 : 450;
        timer = setTimeout(() => { if (current) show(node, current); }, wait);
    };
    const leave = () => { if (owner === node || !card) hide(); };
    node.addEventListener('pointerenter', enter);
    node.addEventListener('pointerleave', leave);
    node.addEventListener('pointerdown', hide);
    return {
        update(tip: Tooltip | null) { current = tip; },
        destroy() {
            leave();
            node.removeEventListener('pointerenter', enter);
            node.removeEventListener('pointerleave', leave);
            node.removeEventListener('pointerdown', hide);
        },
    };
}
