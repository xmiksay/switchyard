// A tag's chip colours (#53): the user picks only the background; the text is black or white,
// whichever contrasts more with it by WCAG 2 relative luminance. The chip carries both colours
// itself, so it reads the same on any page background, light or dark.

const HEX = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i;

/** `#rrggbb` → [r, g, b] in 0..255; `null` for anything else (the server only stores that form). */
export function parseHex(color: string): [number, number, number] | null {
  const m = HEX.exec(color.trim());
  if (!m) return null;
  return [parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16)];
}

function channel(c: number): number {
  const s = c / 255;
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

/** WCAG 2 relative luminance, 0 (black) .. 1 (white). */
export function relativeLuminance([r, g, b]: [number, number, number]): number {
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

/** WCAG contrast ratio of two luminances, 1..21. */
export function contrastRatio(a: number, b: number): number {
  const [hi, lo] = a >= b ? [a, b] : [b, a];
  return (hi + 0.05) / (lo + 0.05);
}

/** Black or white text for `background`, whichever has the higher contrast ratio (a tie: black). */
export function readableText(background: string): "#000000" | "#ffffff" | null {
  const rgb = parseHex(background);
  if (!rgb) return null;
  const l = relativeLuminance(rgb);
  return contrastRatio(l, 0) >= contrastRatio(l, 1) ? "#000000" : "#ffffff";
}

/** Inline style for a chip of `color`; `null` (no or a malformed colour) means the theme's
 * default tag tokens (`bg-tag text-tag-ink`), which are themselves a readable pair. */
export function tagChipStyle(color: string | null): { backgroundColor: string; color: string } | null {
  if (!color) return null;
  const text = readableText(color);
  return text ? { backgroundColor: color, color: text } : null;
}
