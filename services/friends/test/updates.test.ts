import assert from 'node:assert/strict';
import test from 'node:test';
import { createUpdates } from '../src/updates.js';

const ORIGIN = 'https://feed.example';
const ZIP = 'siphon-v1.0.0-pre.10-x86_64-pc-windows-msvc.zip';
const RELEASES = [
  { tag_name: 'v9.0.0', draft: true, published_at: '2030-01-01T00:00:00Z', assets: [{ id: 9, name: 'secret.zip', size: 1 }] },
  { tag_name: 'v1.0.0-pre.9', prerelease: true, published_at: '2026-01-01T00:00:00Z', body: 'Old <b>notes</b>', assets: [] },
  { tag_name: 'v0.9.0', published_at: '2025-12-01T00:00:00Z', assets: [] },
  { tag_name: 'v1.0.0-pre.10', prerelease: true, published_at: '2026-02-01T00:00:00Z', assets: [
    { id: 7, name: ZIP, size: 5 }, { id: 8, name: 'checksums.txt', size: 3 },
  ] },
  { tag_name: 'not-a-version', published_at: '2026-03-01T00:00:00Z', assets: [] },
];

function github(log: { url: string; headers: Record<string, string> }[], status = 200) {
  return (async (url: string, init?: RequestInit) => {
    log.push({ url, headers: (init?.headers ?? {}) as Record<string, string> });
    if (url.endsWith('/releases/assets/7')) return new Response('bytes', { headers: { 'content-length': '5' } });
    return new Response(JSON.stringify(RELEASES), { status });
  }) as unknown as typeof fetch;
}

const read = async (answer: Awaited<ReturnType<ReturnType<typeof createUpdates>['answer']>>) =>
  typeof answer!.body === 'string' ? answer!.body : await new Response(answer!.body).text();

test('the preview list is published releases only, newest first, served from the feed', async () => {
  const updates = createUpdates({ SIPHON_UPDATES_ORIGIN: ORIGIN }, github([]));
  const answer = await updates.answer('GET', '/updates/releases.json');
  assert.equal(answer?.status, 200);
  const list = JSON.parse(await read(answer)) as any[];
  assert.deepEqual(list.map(release => release.tag_name), ['v1.0.0-pre.10', 'v1.0.0-pre.9', 'v0.9.0']);
  assert.equal(list[0].html_url, `${ORIGIN}/updates/notes/v1.0.0-pre.10`);
  assert.deepEqual(list[0].assets[0], { name: ZIP, size: 5, browser_download_url: `${ORIGIN}/updates/download/v1.0.0-pre.10/${ZIP}` });
  assert.ok(list[0].assets.every((asset: any) => asset.browser_download_url.startsWith(`${ORIGIN}/`)));
});

test('a stable copy hears only about the newest stable release', async () => {
  const updates = createUpdates({}, github([]));
  const latest = JSON.parse(await read(await updates.answer('GET', '/updates/latest.json')));
  assert.equal(latest.tag_name, 'v0.9.0');
  assert.equal(latest.prerelease, false);
  assert.match(latest.html_url, /^https:\/\/siphon-friends\.vercel\.app\/updates\/notes\/v0\.9\.0$/);
});

test('a file is streamed from GitHub with the token, and GitHub is asked rarely', async () => {
  const log: { url: string; headers: Record<string, string> }[] = [];
  let now = 1000;
  const updates = createUpdates({ SIPHON_RELEASES_TOKEN: 'token-value' }, github(log), () => now);
  const answer = await updates.answer('GET', `/updates/download/v1.0.0-pre.10/${ZIP}`);
  assert.equal(answer?.status, 200);
  assert.equal(answer?.headers['Content-Length'], '5');
  assert.equal(await read(answer), 'bytes');
  assert.equal(log.at(-1)?.headers.accept, 'application/octet-stream');
  assert.ok(log.every(request => request.headers.authorization === 'Bearer token-value'));
  await updates.answer('GET', '/updates/releases.json');
  assert.equal(log.filter(request => request.url.includes('per_page')).length, 1);
  now += 120_000;
  await updates.answer('GET', '/updates/releases.json');
  assert.equal(log.filter(request => request.url.includes('per_page')).length, 2);
});

test('only files of published releases can be downloaded', async () => {
  const updates = createUpdates({}, github([]));
  for (const path of ['/updates/download/v9.0.0/secret.zip', '/updates/download/v1.0.0-pre.10/other.zip', '/updates/download/../x', '/updates/download/v1.0.0-pre.10/%E0%A4%A', '/updates/nothing']) {
    assert.equal((await updates.answer('GET', path))?.status, 404, path);
  }
  assert.equal((await updates.answer('POST', '/updates/releases.json'))?.status, 405);
  assert.equal(await updates.answer('GET', '/api/posts'), null);
  assert.equal(await updates.answer('GET', '/download'), null);
});

test('release notes are a page, with their text escaped', async () => {
  const updates = createUpdates({}, github([]));
  const notes = await updates.answer('GET', '/updates/notes/v1.0.0-pre.9');
  assert.equal(notes?.status, 200);
  assert.match(await read(notes), /Old &#60;b&#62;notes&#60;\/b&#62;/);
});

test('when GitHub cannot answer, the last good list is kept and the download button falls back', async () => {
  let fail = false;
  let now = 0;
  const ask = (async (url: string) => fail ? new Response('', { status: 403 }) : github([])(url)) as unknown as typeof fetch;
  const updates = createUpdates({}, ask, () => now);
  assert.equal(await updates.newestZip(), `/updates/download/v1.0.0-pre.10/${ZIP}`);
  fail = true; now += 120_000;
  assert.equal((await updates.answer('GET', '/updates/releases.json'))?.status, 200);
  const cold = createUpdates({}, ask);
  assert.equal((await cold.answer('GET', '/updates/releases.json'))?.status, 503);
  assert.equal(await cold.newestZip(), null);
});
