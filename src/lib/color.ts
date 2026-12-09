// Extracts a vivid accent colour from an artwork, returned as "r g b"
// (usable as `rgb(var(--accent))`).

const FALLBACK = "167 139 250";

export async function accentFromImage(url: string): Promise<string> {
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    const size = 24;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return FALLBACK;
    ctx.drawImage(img, 0, 0, size, size);
    const data = ctx.getImageData(0, 0, size, size).data;

    // Weighted average favouring saturated, mid-bright pixels.
    let r = 0, g = 0, b = 0, w = 0;
    for (let i = 0; i < data.length; i += 4) {
      const [pr, pg, pb] = [data[i], data[i + 1], data[i + 2]];
      const max = Math.max(pr, pg, pb), min = Math.min(pr, pg, pb);
      const sat = max === 0 ? 0 : (max - min) / max;
      const light = max / 255;
      const weight = 0.05 + sat * sat * (light > 0.2 && light < 0.95 ? 1 : 0.2);
      r += pr * weight; g += pg * weight; b += pb * weight; w += weight;
    }
    return boost(r / w, g / w, b / w);
  } catch {
    return FALLBACK;
  }
}

/** Keep the hue, but make it bright & saturated enough to read on black. */
function boost(r: number, g: number, b: number): string {
  const [h, s, l] = rgbToHsl(r, g, b);
  const [nr, ng, nb] = hslToRgb(h, Math.max(s, 0.55), Math.min(Math.max(l, 0.6), 0.72));
  return `${Math.round(nr)} ${Math.round(ng)} ${Math.round(nb)}`;
}

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  r /= 255; g /= 255; b /= 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = max === r ? (g - b) / d + (g < b ? 6 : 0) : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h / 6, s, l];
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const f = (n: number) => {
    const k = (n + h * 12) % 12;
    const a = s * Math.min(l, 1 - l);
    return 255 * (l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1)));
  };
  return [f(0), f(8), f(4)];
}
