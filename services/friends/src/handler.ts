import type { IncomingMessage, ServerResponse } from 'node:http';
import { Readable } from 'node:stream';
import { configuredStorage } from './storage.js';
import { createService } from './service.js';
import { createJev } from './jev.js';
import { configuredAudioStore } from './audio.js';
import { SITE_HEADERS, sitePage } from './site.js';
import { createUpdates } from './updates.js';
import { WEB_HOST, webAnswer } from './web.js';

export function createHandler(env: NodeJS.ProcessEnv) {
  let service: ReturnType<typeof createService> | undefined;
  const updates = createUpdates(env);
  return async function handler(req: IncomingMessage, res: ServerResponse) {
    const disconnected = new AbortController();
    const abort = () => disconnected.abort();
    const closed = () => { if (!res.writableEnded) abort(); };
    req.once('aborted', abort);
    res.once('close', closed);
    try {
      if (req.headers.host?.split(':')[0] === (env.ENCORE_WEB_HOST ?? WEB_HOST)) {
        const tag = req.headers['if-none-match'];
        const answer = webAnswer(req.method ?? 'GET', req.url ?? '/', Array.isArray(tag) ? tag.join(',') : tag);
        if (answer) {
          res.writeHead(answer.status, answer.headers);
          res.end(req.method === 'HEAD' ? undefined : answer.body);
          return;
        }
      }
      if ((req.method === 'GET' || req.method === 'HEAD') && new URL(req.url ?? '/', 'http://localhost').pathname === '/download') {
        res.writeHead(302, { Location: await updates.newestZip() ?? '/', 'Cache-Control': 'no-store' });
        res.end();
        return;
      }
      const update = await updates.answer(req.method, req.url, disconnected.signal);
      if (update) {
        res.writeHead(update.status, update.headers);
        if (req.method === 'HEAD' || update.body === null) { res.end(); if (typeof update.body !== 'string') void update.body?.cancel().catch(() => {}); return; }
        if (typeof update.body === 'string') { res.end(update.body); return; }
        // A release file goes out as it arrives, never whole in memory.
        const reader = update.body.getReader();
        try {
          for (let part = await reader.read(); !part.done; part = await reader.read()) {
            if (!res.write(part.value)) await new Promise<void>(resolve => { res.once('drain', resolve); res.once('close', resolve); });
            if (res.destroyed) { void reader.cancel().catch(() => {}); break; }
          }
        } catch { res.destroy(); return; }
        res.end();
        return;
      }
      const page = sitePage(req.method, req.url);
      if (page) {
        res.writeHead(page.status, SITE_HEADERS);
        res.end(req.method === 'HEAD' ? undefined : page.html);
        return;
      }
      if (req.aborted || res.destroyed) abort();
      service ??= createService(configuredStorage(env), env.SIPHON_FRIENDS_INVITE_CODE ?? '', createJev(env), undefined, undefined, env.SIPHON_FRIENDS_OWNER_SPOTIFY_ID ?? '', configuredAudioStore(env), env.EDGE_TOKEN_SECRET ?? '');
      const headers = new Headers();
      for (const [key, value] of Object.entries(req.headers)) if (value) headers.set(key, Array.isArray(value) ? value.join(',') : value);
      // Vercel may have parsed the body before invoking the Node handler.
      const parsed = (req as IncomingMessage & { body?: unknown }).body;
      const requestBody = parsed === undefined ? Readable.toWeb(req) as ReadableStream :
        Buffer.isBuffer(parsed) ? new Uint8Array(parsed) :
        typeof parsed === 'string' ? parsed : JSON.stringify(parsed);
      const request = new Request(`http://localhost${req.url}`, {
        method: req.method, headers, signal: disconnected.signal,
        ...(!['GET', 'HEAD'].includes(req.method ?? 'GET') ? { body: requestBody, duplex: 'half' } : {}),
      });
      const ip = env.VERCEL ? headers.get('x-vercel-forwarded-for') ?? 'unknown' : req.socket.remoteAddress ?? 'local';
      const result = await service(request, ip);
      res.writeHead(result.status, Object.fromEntries(result.headers));
      // An event stream goes out as it's written; everything else whole.
      if (result.body && result.headers.get('content-type')?.startsWith('text/event-stream')) {
        res.flushHeaders();
        const reader = result.body.getReader();
        disconnected.signal.addEventListener('abort', () => { void reader.cancel().catch(() => {}); }, { once: true });
        try {
          for (let part = await reader.read(); !part.done; part = await reader.read()) res.write(part.value);
        } catch { /* the listener went away */ }
        res.end();
        return;
      }
      res.end(Buffer.from(await result.arrayBuffer()));
    } catch {
      res.writeHead(503, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
      res.end('{"error":"Service unavailable"}');
    } finally { req.off('aborted', abort); res.off('close', closed); }
  };
}

export default createHandler(process.env);
