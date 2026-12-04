// The playing cover's colour, worked out the way the desktop app does it, so the
// phone and the computer glow with the same colour for the same song.
//
// While the computer plays, its snapshot carries the cover's accent as `tint`
// ([r, g, b], the first colour of `art_palette` in src/images.rs) and that is
// used as it is. Otherwise the phone reads the cover itself: the same weighted
// buckets over a 48 px copy, the heaviest bucket's colour. Either way the accent
// then goes through the desktop's own steps: `tint_from_art` for a dark palette
// (src/theme.rs), `glow_color` (src/ui/mod.rs), and the backdrop's blends with
// the window. Everything but `coverAccent` is pure, for the unit tests.

/** The window the glow rises over, and the now-playing view's dark ground. */
export const WINDOW = [0x0b, 0x0b, 0x0c];
const GROUND = [10, 10, 12];
/** The now-playing view's colour with no cover colour to use. */
const NEUTRAL = [0x28, 0x28, 0x2d];
/** The side of the copy of a cover that is read, as the desktop's thumbnail. */
export const SAMPLE = 48;

/** `value` as an [r, g, b] colour of whole bytes, or null when it is not one. */
export function validTint(value) {
  if (!Array.isArray(value) || value.length !== 3) return null;
  return value.every(channel => Number.isInteger(channel) && channel >= 0 && channel <= 255) ? [...value] : null;
}

/**
 * The accent to use: the computer's, while it is the one playing and sent one,
 * otherwise what the phone read from the cover. Null when there is neither.
 */
export function chooseTint(state, local) {
  const sent = state && !state.here ? validTint(state.tint) : null;
  return sent ?? validTint(local);
}

/**
 * A cover's accent from its pixels (RGBA, as `getImageData` gives them): the
 * pixels in buckets of nearby colours, each weighed toward vivid mid-tones so
 * black borders and white text lose, and the heaviest bucket's average colour.
 * This is `art_buckets` and the head of `art_palette` in src/images.rs. Null
 * when there are no pixels.
 */
export function accentFromPixels(data) {
  const buckets = new Map();
  for (let at = 0; at + 3 < data.length; at += 4) {
    const r = data[at], g = data[at + 1], b = data[at + 2];
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    const saturation = max === 0 ? 0 : (max - min) / max;
    const lightness = (max + min) / 510;
    const weight = Math.floor((1 + saturation * 6) * Math.max(1 - Math.abs(lightness - 0.5) * 1.4, 0.05) * 100);
    if (weight <= 0) continue;
    const key = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4);
    const bucket = buckets.get(key) ?? { key, weight: 0, sum: [0, 0, 0] };
    bucket.weight += weight;
    bucket.sum[0] += r * weight;
    bucket.sum[1] += g * weight;
    bucket.sum[2] += b * weight;
    buckets.set(key, bucket);
  }
  let best = null;
  // The key settles ties, so a cover always gives the same colour.
  for (const bucket of buckets.values()) {
    if (!best || bucket.weight > best.weight || (bucket.weight === best.weight && bucket.key < best.key)) best = bucket;
  }
  return best ? best.sum.map(channel => Math.floor(channel / best.weight)) : null;
}

/** `tint_from_art` for a dark palette: the accent at a lightness that sits behind text. */
export function tintFromArt(rgb) {
  const [r, g, b] = rgb.map(channel => channel / 255);
  const lightness = (Math.max(r, g, b) + Math.min(r, g, b)) / 2;
  const target = 0.3;
  const scaled = lightness < 0.01 ? [target, target, target] : [r, g, b].map(channel => Math.min(channel * (target / lightness), 1));
  return scaled.map(channel => Math.floor(channel * 255));
}

// egui keeps hue and blends in linear light; these are its conversions.
const linear = byte => (byte <= 10 ? byte / 3294.6 : ((byte + 14.025) / 269.025) ** 2.4);
const gamma = value => (value <= 0 ? 0 : value <= 0.0031308 ? Math.round(3294.6 * value) : value <= 1 ? Math.round(269.025 * value ** (1 / 2.4) - 14.025) : 255);

function hsv([r, g, b]) {
  const max = Math.max(r, g, b), min = Math.min(r, g, b), range = max - min;
  let h = max === min ? 0 : max === r ? (g - b) / (6 * range) : max === g ? (b - r) / (6 * range) + 1 / 3 : (r - g) / (6 * range) + 2 / 3;
  h = (h + 1) % 1;
  return [h, max === 0 ? 0 : 1 - min / max, max];
}
function rgbOf([h, s, v]) {
  const f = h * 6 - Math.floor(h * 6);
  const p = v * (1 - s), q = v * (1 - f * s), t = v * (1 - (1 - f) * s);
  return [[v, t, p], [q, v, p], [p, v, t], [p, q, v], [t, p, v], [v, p, q]][Math.floor(h * 6) % 6];
}

/**
 * `glow_color`: pale and greyish cool tones read as steel rather than colour, so
 * a tint with any real hue is lifted to at least moderate saturation and
 * brightness; true greys stay grey.
 */
export function glowColor(rgb) {
  let [h, s, v] = hsv(rgb.map(linear));
  if (s >= 0.12 && s < 0.5) {
    s = 0.5;
    v = Math.min(Math.max(v, 0.45), 0.62);
  }
  return rgbOf([h, s, v]).map(gamma);
}

/** egui's `blend`: `amount` of the way from `base` to `tint`, in linear light. */
export function blend(base, tint, amount) {
  return base.map((channel, at) => gamma(linear(channel) * (1 - amount) + linear(tint[at]) * amount));
}

/**
 * Every colour the page paints from one accent: the glow itself, the backdrop's
 * strong foot and middle (as the desktop's `backdrop`), and the now-playing
 * view's ground (as `now_playing`). With no accent, the glow is off and the
 * view keeps its dark neutral.
 */
export function paletteFor(accent) {
  const valid = validTint(accent);
  if (!valid) return { lit: false, ground: blend(GROUND, NEUTRAL, 0.38) };
  const tint = tintFromArt(valid);
  const glow = glowColor(tint);
  return {
    lit: true,
    glow,
    strong: blend(WINDOW, glow, 0.95),
    middle: blend(WINDOW, glow, 0.45),
    ground: blend(GROUND, tint, 0.38),
  };
}

export const css = rgb => `rgb(${rgb[0]} ${rgb[1]} ${rgb[2]})`;

// ---------------------------------------------------------------- reading a cover

const read = new Map();
const HELD = 64;

/**
 * The accent of the cover at `url`, read from a small copy of it. The picture is
 * asked for with CORS, so its pixels can be read; a server that doesn't allow
 * that, or a picture that fails, gives null and the page stays its plain dark.
 */
export function coverAccent(url) {
  if (typeof url !== 'string' || !url.startsWith('https://')) return Promise.resolve(null);
  const known = read.get(url);
  if (known) return known;
  const reading = new Promise(resolve => {
    const picture = new Image();
    picture.crossOrigin = 'anonymous';
    picture.decoding = 'async';
    picture.onload = () => {
      try {
        const scale = SAMPLE / Math.max(picture.naturalWidth, picture.naturalHeight, 1);
        const width = Math.max(1, Math.round(picture.naturalWidth * scale));
        const height = Math.max(1, Math.round(picture.naturalHeight * scale));
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        const context = canvas.getContext('2d', { willReadFrequently: true });
        context.drawImage(picture, 0, 0, width, height);
        resolve(accentFromPixels(context.getImageData(0, 0, width, height).data));
      } catch {
        // A picture the browser won't let the page read.
        resolve(null);
      }
    };
    picture.onerror = () => resolve(null);
    picture.src = url;
  });
  read.set(url, reading);
  if (read.size > HELD) read.delete(read.keys().next().value);
  return reading;
}

// ---------------------------------------------------------------- painting it

let painted;
/** Paints the page with `accent`: the glow, the mini player's tint and the sheet's ground. */
export function paintTint(accent) {
  const key = validTint(accent)?.join(',') ?? '';
  if (key === painted) return;
  painted = key;
  const root = document.documentElement;
  const colours = paletteFor(accent);
  root.style.setProperty('--ground', css(colours.ground));
  if (colours.lit) {
    root.style.setProperty('--glow', css(colours.glow));
    root.style.setProperty('--glow-strong', css(colours.strong));
    root.style.setProperty('--glow-middle', css(colours.middle));
  }
  // Without a colour, the last one fades out rather than turning grey first.
  root.toggleAttribute('data-glow', colours.lit);
}

let asked = null;
/**
 * Follows what is playing: the computer's accent when it sends one, otherwise
 * the cover read here. A cover read for a song that has since changed is not
 * painted.
 */
export function followTint(state, visible) {
  const song = visible ? state?.song : null;
  const image = typeof song?.image === 'string' ? song.image : null;
  const sent = chooseTint(state, null);
  if (sent || !image) {
    asked = image;
    paintTint(sent);
    return;
  }
  if (asked === image) return;
  asked = image;
  coverAccent(image).then(accent => {
    if (asked === image) paintTint(accent);
  });
}
