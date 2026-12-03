// The app's update feed, so the repository can stay private. The updater reads
// `releases.json` (previews) or `latest.json` (stable) and downloads only from
// this origin, so every release file is streamed through here from GitHub. The
// updater trusts the release by its signed checksums, never by this server.

import { SITE_HEADERS, page } from './site.js';

const REPO = 'Senni360/siphon-player';
const API = `https://api.github.com/repos/${REPO}`;
const TAG = /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?$/;
const ZIP = /^siphon-v[^/]+-x86_64-pc-windows-msvc\.zip$/;
const REMEMBER_MS = 60 * 1000;
export const DEFAULT_UPDATES_ORIGIN = 'https://siphon-friends.vercel.app';

type GitHubAsset = { id: number; name: string; size: number };
type GitHubRelease = {
  tag_name: string; draft?: boolean; prerelease?: boolean; published_at?: string | null;
  name?: string | null; body?: string | null; assets?: GitHubAsset[];
};

export type UpdateAnswer = { status: number; headers: Record<string, string>; body: string | ReadableStream<Uint8Array> | null };

const JSON_HEADERS = { 'Content-Type': 'application/json', 'Cache-Control': 'public, max-age=60', 'X-Content-Type-Options': 'nosniff' };
const missing = (): UpdateAnswer => ({ status: 404, headers: { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }, body: '{"error":"Not found"}' });
const unavailable = (): UpdateAnswer => ({ status: 503, headers: { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }, body: '{"error":"Releases unavailable"}' });

const escape = (text: string) => text.replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);

/** Published releases, newest first. A draft or a tag that isn't a version never leaves. */
const published = (releases: GitHubRelease[]) => releases
  .filter(release => !release.draft && release.published_at && TAG.test(release.tag_name))
  .sort((a, b) => Date.parse(b.published_at!) - Date.parse(a.published_at!));

export function createUpdates(env: NodeJS.ProcessEnv, ask: typeof fetch = fetch, now: () => number = Date.now) {
  const origin = (env.SIPHON_UPDATES_ORIGIN ?? DEFAULT_UPDATES_ORIGIN).replace(/\/$/, '');
  const token = env.SIPHON_RELEASES_TOKEN;
  const github = (accept: string) => ({
    accept, 'user-agent': 'siphon-friends', 'x-github-api-version': '2022-11-28',
    ...(token ? { authorization: `Bearer ${token}` } : {}),
  });
  let remembered: { releases: GitHubRelease[]; until: number } | null = null;

  /** GitHub's release list, remembered for a minute; the last good one if GitHub can't answer. */
  async function releases(): Promise<GitHubRelease[]> {
    if (remembered && remembered.until > now()) return remembered.releases;
    try {
      const answer = await ask(`${API}/releases?per_page=100`, { headers: github('application/vnd.github+json'), signal: AbortSignal.timeout(8000) });
      if (!answer.ok) throw new Error(`GitHub answered ${answer.status}`);
      const list = published(await answer.json() as GitHubRelease[]);
      remembered = { releases: list, until: now() + REMEMBER_MS };
      return list;
    } catch (error) {
      if (remembered) return remembered.releases;
      throw error;
    }
  }

  const entry = (release: GitHubRelease) => ({
    tag_name: release.tag_name,
    name: release.name ?? release.tag_name,
    draft: false,
    prerelease: Boolean(release.prerelease),
    published_at: release.published_at,
    html_url: `${origin}/updates/notes/${release.tag_name}`,
    assets: (release.assets ?? []).map(asset => ({
      name: asset.name,
      size: asset.size,
      browser_download_url: `${origin}/updates/download/${release.tag_name}/${encodeURIComponent(asset.name)}`,
    })),
  });

  /** Where the site's download button goes: the newest Windows zip, previews included. */
  async function newestZip(): Promise<string | null> {
    try {
      for (const release of await releases()) {
        const zip = release.assets?.find(asset => ZIP.test(asset.name));
        if (zip) return `/updates/download/${release.tag_name}/${encodeURIComponent(zip.name)}`;
      }
    } catch { /* The front page still works. */ }
    return null;
  }

  async function download(tag: string, name: string, signal?: AbortSignal): Promise<UpdateAnswer> {
    const asset = (await releases()).find(release => release.tag_name === tag)?.assets?.find(asset => asset.name === name);
    if (!asset) return missing();
    // GitHub sends a short-lived storage link, which fetch follows without the token.
    const answer = await ask(`${API}/releases/assets/${asset.id}`, { headers: github('application/octet-stream'), signal });
    if (!answer.ok || !answer.body) return unavailable();
    return {
      status: 200,
      headers: {
        'Content-Type': 'application/octet-stream',
        'Content-Disposition': `attachment; filename="${name.replace(/[^\w.-]/g, '_')}"`,
        'Content-Length': answer.headers.get('content-length') ?? String(asset.size),
        'Cache-Control': 'no-store',
        'X-Content-Type-Options': 'nosniff',
      },
      body: answer.body,
    };
  }

  /** The answer for a request under `/updates/`, or null when it isn't one. */
  async function answer(method: string | undefined, url: string | undefined, signal?: AbortSignal): Promise<UpdateAnswer | null> {
    const path = new URL(url ?? '/', 'http://localhost').pathname;
    if (!path.startsWith('/updates/')) return null;
    if (method !== 'GET' && method !== 'HEAD') return { status: 405, headers: { Allow: 'GET, HEAD', 'Cache-Control': 'no-store' }, body: null };
    try {
      if (path === '/updates/releases.json') {
        return { status: 200, headers: JSON_HEADERS, body: JSON.stringify((await releases()).map(entry)) };
      }
      if (path === '/updates/latest.json') {
        const stable = (await releases()).find(release => !release.prerelease);
        return stable ? { status: 200, headers: JSON_HEADERS, body: JSON.stringify(entry(stable)) } : missing();
      }
      const notes = /^\/updates\/notes\/([^/]+)$/.exec(path);
      if (notes && TAG.test(notes[1])) {
        const release = (await releases()).find(release => release.tag_name === notes[1]);
        return release ? { status: 200, headers: SITE_HEADERS, body: notesPage(release) } : missing();
      }
      const file = /^\/updates\/download\/([^/]+)\/([^/]+)$/.exec(path);
      if (file && TAG.test(file[1])) {
        let name: string;
        try { name = decodeURIComponent(file[2]); } catch { return missing(); }
        return await download(file[1], name, signal);
      }
      return missing();
    } catch {
      return unavailable();
    }
  }

  return { answer, newestZip };
}

function notesPage(release: GitHubRelease): string {
  const title = escape(release.name || release.tag_name);
  return page(title, '', `<h1>${title}</h1>
<p style="white-space: pre-wrap">${escape(release.body?.trim() || 'No notes for this release.')}</p>
<a class="primary" href="/">Back to Encore</a>`);
}
