# Encore agent guide

Encore (Siphon: Encore) is a private Windows x64 music app for the owner and a
few friends. `PRODUCT.md` says what it is for and `DESIGN.md` how it looks.
This file holds only what the tests and scripts cannot check; add a line only
after something has gone wrong without it.

## Limits

- Never log or publish credentials, authorization responses, the signing key,
  the group invite code, or private SoundCloud and unlisted YouTube links.
- Do not circumvent DRM. Spotify songs play from Spotify, through librespot or
  the optional Soloist player, never from a substitute source. The one
  exception, the owner's call on 2026-11-05: the phone web app, which can't
  play Spotify, plays a Spotify song as the same song matched on YouTube or
  SoundCloud. The phone never hands playback to another app.
- Each listener uses their own Spotify developer app. Never use someone else's
  Client ID.
- Only Windows x64 is built and verified. macOS has an on-demand workflow;
  never claim another platform compiles.

## Working

- The interface is optimistic. A control shows its result the moment it is
  used, and the backend makes it true behind it. A late answer from before the
  user's action is stale: hold the shown state and ask again.
- Settings and state files stay backward compatible: a new field gets a
  default, and a test that an older file still loads.
- When you change behaviour that a page under `docs/` describes, change the
  page with it.
- Work on `main`, one topic per commit. There is no CI, so run
  `packaging/check.sh` before pushing. Pushing `main` redeploys
  `services/friends` on Vercel.
- To release, write `packaging/release-notes/vVERSION.md`, commit everything
  else, and run `packaging/release.sh VERSION`.
