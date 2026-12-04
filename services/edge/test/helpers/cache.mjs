import fs from "node:fs/promises";

/**
 * Puts `bytes` in the cache under `key` the way the resolver does: `begin`,
 * write the `.part` file, report progress, then `complete`.
 */
export async function seedCache(cache, key, bytes, { contentType = "audio/mp4" } = {}) {
  const pending = await cache.begin(key, { contentType });
  await fs.writeFile(pending.file, bytes, { flag: "wx" });
  cache.progress(key, bytes.length);
  return cache.complete(key);
}
