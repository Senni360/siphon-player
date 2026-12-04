import assert from 'node:assert/strict';
import test from 'node:test';
import {
  WINDOW, accentFromPixels, blend, chooseTint, glowColor, paletteFor, tintFromArt, validTint,
} from '../../assets/web/js/tint.js';

/** RGBA pixels: each [colour, count] run in order, fully opaque. */
function pixels(...runs) {
  const out = [];
  for (const [[r, g, b], count] of runs) for (let i = 0; i < count; i++) out.push(r, g, b, 255);
  return new Uint8ClampedArray(out);
}
const lightness = rgb => (Math.max(...rgb) + Math.min(...rgb)) / 510;

test('a colour from the computer is three whole bytes', () => {
  assert.deepEqual(validTint([0, 0, 0]), [0, 0, 0]);
  assert.deepEqual(validTint([255, 128, 7]), [255, 128, 7]);
  for (const wrong of [[256, 0, 0], [-1, 0, 0], [1.5, 2, 3], ['1', 2, 3], [1, 2], [1, 2, 3, 4], '1,2,3', { r: 1 }, null, undefined, [NaN, 0, 0]]) {
    assert.equal(validTint(wrong), null, JSON.stringify(wrong));
  }
});

test("the computer's colour wins over the one read here while it plays", () => {
  const local = [10, 20, 30];
  assert.deepEqual(chooseTint({ tint: [200, 40, 60] }, local), [200, 40, 60]);
  // The phone is the one playing: its own reading of the cover counts.
  assert.deepEqual(chooseTint({ here: true, tint: [200, 40, 60] }, local), local);
  // An older computer sends none, or a broken one: the cover read here stands in.
  assert.deepEqual(chooseTint({}, local), local);
  assert.deepEqual(chooseTint({ tint: null }, local), local);
  assert.deepEqual(chooseTint({ tint: [300, 0, 0] }, local), local);
  assert.deepEqual(chooseTint(null, local), local);
  assert.equal(chooseTint({ tint: [1, 2] }, null), null);
  assert.equal(chooseTint(null, undefined), null);
});

test('the accent is the dominant hue, as on the desktop', () => {
  // The desktop's own case: three quarters blue, a white strip.
  const blue = accentFromPixels(pixels([[20, 120, 200], 12 * 16], [[255, 255, 255], 4 * 16]));
  assert.ok(blue[2] > blue[0], `expected the blue field, got ${blue}`);
  assert.deepEqual(blue, [20, 120, 200]);
});

test('a vivid colour beats black borders and grey bars that cover more', () => {
  const red = [200, 30, 30];
  assert.deepEqual(accentFromPixels(pixels([[0, 0, 0], 600], [red, 400])), red);
  assert.deepEqual(accentFromPixels(pixels([[128, 128, 128], 750], [red, 250])), red);
  assert.deepEqual(accentFromPixels(pixels([[250, 250, 250], 700], [[10, 10, 10], 100], [[40, 160, 90], 200])), [40, 160, 90]);
});

test('near colours count together and give their average', () => {
  // Both fall in one bucket of sixteen steps a channel.
  assert.deepEqual(accentFromPixels(pixels([[200, 40, 40], 10], [[206, 46, 46], 10])), [203, 43, 43]);
});

test('ties go the same way every time', () => {
  const a = accentFromPixels(pixels([[200, 30, 30], 10], [[30, 30, 200], 10]));
  const b = accentFromPixels(pixels([[30, 30, 200], 10], [[200, 30, 30], 10]));
  assert.deepEqual(a, b);
});

test('no pixels is no accent, and no accent is the plain dark page', () => {
  assert.equal(accentFromPixels(new Uint8ClampedArray()), null);
  assert.equal(accentFromPixels(new Uint8ClampedArray([1, 2, 3])), null);
  const plain = paletteFor(null);
  assert.equal(plain.lit, false);
  assert.equal(plain.glow, undefined);
  // The now-playing view keeps the desktop's dark neutral behind its words.
  assert.ok(plain.ground.every(channel => channel < 40));
  assert.deepEqual(paletteFor([999, 0, 0]), plain);
});

test('a grey cover glows grey, never a made-up hue', () => {
  const grey = accentFromPixels(pixels([[128, 128, 128], 64]));
  assert.deepEqual(grey, [128, 128, 128]);
  const colours = paletteFor(grey);
  assert.equal(colours.lit, true);
  const [r, g, b] = colours.glow;
  assert.ok(r === g && g === b, `expected a grey glow, got ${colours.glow}`);
  // A black cover too: the desktop lifts it to its tint's lightness, still grey.
  assert.deepEqual(tintFromArt([0, 0, 0]), [76, 76, 76]);
  assert.deepEqual(glowColor([76, 76, 76]), [76, 76, 76]);
});

test("the tint sits at the dark palette's lightness and keeps its hue", () => {
  for (const accent of [[20, 120, 200], [250, 220, 40], [12, 40, 20]]) {
    const tint = tintFromArt(accent);
    assert.ok(Math.abs(lightness(tint) - 0.3) < 0.02, `${accent} -> ${tint}`);
    const order = rgb => [0, 1, 2].sort((x, y) => rgb[y] - rgb[x]).join();
    assert.equal(order(tint), order(accent));
  }
});

test('a washed-out colour gets its hue back in the glow; a vivid one is left alone', () => {
  const steel = [90, 100, 110];
  const lifted = glowColor(steel);
  assert.ok(lifted[2] > lifted[0], `still blue: ${lifted}`);
  assert.ok(lifted[2] - lifted[0] > steel[2] - steel[0], `more colour: ${lifted}`);
  const vivid = [30, 80, 160];
  assert.deepEqual(glowColor(vivid), vivid);
});

test("the backdrop's foot is nearly the glow, its middle half way from the window", () => {
  const colours = paletteFor([20, 120, 200]);
  assert.deepEqual(blend(WINDOW, colours.glow, 0), WINDOW);
  assert.deepEqual(blend(WINDOW, colours.glow, 1), colours.glow);
  for (let at = 0; at < 3; at++) {
    const [low, high] = [Math.min(WINDOW[at], colours.glow[at]), Math.max(WINDOW[at], colours.glow[at])];
    assert.ok(colours.middle[at] >= low && colours.middle[at] <= colours.strong[at] + 1 && colours.strong[at] <= high);
  }
  assert.ok(colours.ground.every(channel => channel < 90), `the ground stays dark: ${colours.ground}`);
  assert.ok(colours.ground[2] > colours.ground[0], `and keeps the cover's colour: ${colours.ground}`);
});
