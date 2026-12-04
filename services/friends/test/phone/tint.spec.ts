import { test, expect } from './fixtures.js';
import type { Page } from '@playwright/test';

/** The colours the page works out for an accent, from the page's own module. */
async function expected(page: Page, accent: number[]): Promise<{ glow: number[]; strong: number[] }> {
  return page.evaluate(async ({ rgb, module }) => (await import(module)).paletteFor(rgb), { rgb: accent, module: '/js/tint.js' });
}

/** The glow the page shows now, once its change has run, as [r, g, b]. */
async function shownGlow(page: Page): Promise<number[] | null> {
  return page.evaluate(() => {
    if (!document.documentElement.hasAttribute('data-glow')) return null;
    const value = getComputedStyle(document.documentElement).getPropertyValue('--glow');
    const numbers = value.match(/\d+(\.\d+)?/g);
    return numbers ? numbers.slice(0, 3).map(Number).map(Math.round) : null;
  });
}

test("the page glows with the computer's colour for its song", async ({ phone, page, server }) => {
  await page.addInitScript(() => { localStorage.setItem('encore.target', 'computer'); });
  server.state = { ...server.state, playing: true, tint: [200, 40, 60], at: Date.now() };
  await phone.open();
  const red = await expected(page, [200, 40, 60]);
  await expect.poll(() => shownGlow(page)).toEqual(red.glow);

  // The next song's colour follows it.
  server.setComputerState({ tint: [30, 90, 200] });
  const blue = await expected(page, [30, 90, 200]);
  await expect.poll(() => shownGlow(page)).toEqual(blue.glow);

  // No blurred copy of the cover anywhere: the glow is colour alone.
  await phone.openSheet();
  const pictures = await page.evaluate(() => [...document.querySelectorAll('.app-glow, .mini .tint, .sheet .glow')]
    .map(node => getComputedStyle(node).backgroundImage + getComputedStyle(node).filter)
    .filter(style => style.includes('url(') || style.includes('blur')));
  expect(pictures).toEqual([]);
});

test('a song played here glows with its cover, read on the phone', async ({ phone, page }) => {
  // Every cover is one colour, served the way artwork CDNs serve it.
  await page.route(url => url.hostname !== new URL(phone.server.url).hostname, async route => {
    if (route.request().resourceType() !== 'image') return route.fallback();
    await route.fulfill({
      status: 200,
      headers: { 'access-control-allow-origin': '*' },
      contentType: 'image/svg+xml',
      body: '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="rgb(40,160,90)"/></svg>',
    });
  });
  await phone.open();
  await phone.openMix();
  await phone.playRow(2);
  const green = await expected(page, [40, 160, 90]);
  await expect.poll(() => shownGlow(page), { timeout: 15_000 }).toEqual(green.glow);
});

test('play sits dead centre in the transport', async ({ phone, page }) => {
  await phone.open();
  await phone.openMix();
  await phone.playRow(3);
  await phone.openSheet();
  for (const playing of [true, false]) {
    if (!playing) await page.locator('.sheet .transport .main').click();
    await expect(page.locator('.sheet .transport .main')).toHaveAttribute('aria-label', playing ? 'Pause' : 'Play');
    const place = await page.evaluate(() => {
      const centre = (node: Element) => { const box = node.getBoundingClientRect(); return box.left + box.width / 2; };
      const row = document.querySelector('.sheet .transport')!;
      const wings = [...row.querySelectorAll('.wing')].map(wing => wing.getBoundingClientRect().width);
      return { row: centre(row), main: centre(row.querySelector('.main')!), page: innerWidth / 2, wings };
    });
    expect(Math.abs(place.main - place.row)).toBeLessThan(0.5);
    expect(Math.abs(place.main - place.page)).toBeLessThan(0.5);
    expect(place.wings).toHaveLength(2);
    expect(Math.abs(place.wings[0]! - place.wings[1]!)).toBeLessThan(0.5);
  }
});
