// Malformed input and stored JSON that can't be read answer plainly; none of
// them reaches the caller as an unhandled SyntaxError (a 500).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createService } from '../src/service.js';
import { MemoryStorage, RedisStorage } from '../src/storage.js';

const invite = 'a-long-test-invite';
const ID = '11111111-1111-4111-8111-111111111111';
const BROKEN = '{"revision": 1, "items": [';

function fixture() {
  let time = 1_000_000;
  const store = new MemoryStorage(() => time);
  const service = createService(store, invite, undefined, () => time);
  const call = async (path: string, method = 'GET', input?: unknown, secret?: string) => {
    const response = await service(new Request(`https://test/api${path}`, {
      method,
      headers: { 'content-type': 'application/json', ...(secret ? { authorization: `Bearer ${secret}` } : {}) },
      body: input === undefined ? undefined : JSON.stringify(input),
    }), 'a');
    return { status: response.status, body: await response.json() as any };
  };
  const join = async (name: string) => (await call('/join', 'POST', { invite_code: invite, display_name: name })).body as { user_id: string; secret: string };
  return { store, call, join };
}

test('a malformed posts cursor is a 400, never a 500', async () => {
  const { call, join } = fixture();
  const me = await join('Ana');
  const cursors = [
    'not-base64-json!!',
    Buffer.from('{"created_at": 1, "id":').toString('base64url'),
    Buffer.from('null').toString('base64url'),
    Buffer.from('[]').toString('base64url'),
    Buffer.from(JSON.stringify({ created_at: 'x', id: ID })).toString('base64url'),
    'A'.repeat(300),
  ];
  for (const cursor of cursors) {
    const answer = await call(`/posts?cursor=${encodeURIComponent(cursor)}`, 'GET', undefined, me.secret);
    assert.equal(answer.status, 400, cursor);
    assert.equal(answer.body.error, 'Invalid cursor');
  }
  const fine = Buffer.from(JSON.stringify({ created_at: 5, id: ID })).toString('base64url');
  assert.equal((await call(`/posts?cursor=${fine}`, 'GET', undefined, me.secret)).status, 200);
});

test('a corrupt remote inbox reads as empty and the next command replaces it', async () => {
  const { store, call, join } = fixture();
  const computer = await join('Senni');
  const code = (await call('/link/start', 'POST', {}, computer.secret)).body.code;
  const phone = (await call('/link/claim', 'POST', { code })).body.secret;

  await store.livePut(`remote:${computer.user_id}:inbox`, BROKEN, 60);
  const polled = await call('/live/remote/poll', 'GET', undefined, computer.secret);
  assert.equal(polled.status, 200);
  assert.deepEqual(polled.body.commands, []);

  await store.livePut(`remote:${computer.user_id}:inbox`, BROKEN, 60);
  assert.equal((await call('/live/remote/send', 'POST', { id: ID, kind: 'next' }, phone)).status, 202);
  assert.deepEqual((await call('/live/remote/poll', 'GET', undefined, computer.secret)).body.commands, [{ id: ID, kind: 'next' }]);

  await store.livePut(`remote:${computer.user_id}:phone`, BROKEN, 60);
  await store.livePut(`remote:${computer.user_id}:state`, BROKEN, 60);
  const again = await call('/live/remote/poll', 'GET', undefined, computer.secret);
  assert.equal(again.status, 200);
  assert.equal(again.body.phone, null);
  assert.equal((await call('/live/remote/state', 'GET', undefined, phone)).body.state, null);

  await store.livePut(`remote:${computer.user_id}:reply:${ID}`, BROKEN, 60);
  assert.deepEqual((await call(`/live/remote/reply/${ID}`, 'GET', undefined, phone)).body, { ready: false });
});

test('a corrupt phone link code is refused like an unknown one, and is spent', async () => {
  const { store, call } = fixture();
  const code = 'ABCDEFGH';
  const key = `link:${createHash('sha256').update(code).digest('hex')}`;
  for (const held of [BROKEN, 'null', '{"client_id":"x"}']) {
    await store.livePut(key, held, 60);
    const claimed = await call('/link/claim', 'POST', { code });
    assert.equal(claimed.status, 404, held);
    assert.deepEqual(await store.liveRead([key]), [null], 'the broken code is gone');
  }
});

test('a corrupt shared playlist is not found rather than a crash', async () => {
  const { store, call, join } = fixture();
  const me = await join('Ana');
  const made = await call('/playlists', 'POST', {
    name: 'Mix', items: [{ url: 'https://open.spotify.com/track/abc', source: 'spotify', title: 'Song', artists: ['Ana'], artwork_url: null, duration_ms: 1000 }],
  }, me.secret);
  assert.equal(made.status, 201, JSON.stringify(made.body));
  const id = made.body.id as string;
  assert.equal((await call(`/playlists/${id}`, 'GET', undefined, me.secret)).status, 200);
  for (const held of [BROKEN, '{"not":"a list"}']) {
    await store.livePut(`playlist:${id}`, held, 60);
    const opened = await call(`/playlists/${id}`, 'GET', undefined, me.secret);
    assert.equal(opened.status, 404, held);
    assert.equal(opened.body.error, 'Playlist not found');
  }
});

test('a live write replaces a stored document that cannot be read', async () => {
  const store = new MemoryStorage();
  await store.livePut('doc', BROKEN, 60);
  assert.equal(await store.liveCas('doc', 1, '{"revision":2}', 60), false, 'a revision it never had does not match');
  assert.equal(await store.liveCas('doc', 0, '{"revision":1}', 60), true, 'unreadable counts as absent');
  await store.livePut('doc', 'null', 60);
  assert.equal(await store.liveCas('doc', 0, '{"revision":1}', 60), true);
  assert.deepEqual(await store.liveRead(['doc']), ['{"revision":1}']);
});

test('Redis answers that are not JSON, and a stored group that is not, fail as plain errors', async (t) => {
  const answers: string[] = [];
  t.mock.method(globalThis, 'fetch', async () => new Response(answers.shift() ?? 'null', { status: 200 }));
  const redis = new RedisStorage('https://redis.example', 'token');

  answers.push('{"result": "oops');
  await assert.rejects(redis.read(), (error: Error) => !(error instanceof SyntaxError) && error.message === 'Storage unavailable');

  answers.push(JSON.stringify({ result: '{"revision": 3, "users": [' }));
  await assert.rejects(redis.read(), (error: Error) => !(error instanceof SyntaxError) && error.message === 'Invalid stored group',
    'a broken group is never read as empty, which the next write would save over everyone');
});
