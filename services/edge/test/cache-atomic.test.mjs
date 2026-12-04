// A crash must never leave a short file under a real cache name: a fetch is
// written as `.part` and only gets its final name once it is complete.
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { CacheStore } from "../src/cache.mjs";
import { tempDir } from "./helpers/context.mjs";

const blob = (fill, length = 40) => Buffer.alloc(length, fill);

test("a .part file from a crash is swept and never indexed", async (t) => {
  const dir = await tempDir();
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  const cache = new CacheStore({ dir, maxBytes: 1024, now: () => 1 });
  await cache.init();
  const key = cache.keyFor("user", "youtube:video:bbbbbbbbbbb");
  await fs.writeFile(path.join(cache.dir, `${key}.m4a.part`), blob("b", 40));
  await fs.writeFile(path.join(cache.dir, ".tmp-stale"), "{}");

  const reopened = new CacheStore({ dir, maxBytes: 1024, now: () => 1 });
  await reopened.init();
  assert.equal(reopened.has(key), false);
  const names = await fs.readdir(cache.dir);
  assert.deepEqual(names.filter((name) => name.includes(".part") || name.startsWith(".tmp-")), []);
});

test("a growing fetch is readable before it gets its final name", async (t) => {
  const dir = await tempDir();
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  const cache = new CacheStore({ dir, maxBytes: 1024, now: () => 1 });
  await cache.init();
  const key = cache.keyFor("user", "youtube:video:ccccccccccc");
  const pending = await cache.begin(key, { contentType: "audio/mp4" });
  assert.match(pending.file, /\.m4a\.part$/);
  await fs.writeFile(pending.file, blob("c", 20));
  cache.progress(key, 20);
  assert.equal(cache.get(key), null, "nothing is final yet");
  assert.equal(cache.status(key).complete, false);
  assert.equal(cache.status(key).size, 20);

  const waited = await cache.waitForBytes(key, 10, null);
  assert.equal(waited.size, 20);
  const entry = await cache.complete(key);
  assert.equal(entry.size, 20);
  assert.match(entry.file, /\.m4a$/);
  assert.equal(cache.status(key).complete, true);
  assert.equal(await fs.readFile(entry.file).then((bytes) => bytes.length), 20);
  await assert.rejects(fs.stat(pending.file), (error) => error.code === "ENOENT");
});
