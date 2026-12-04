---
title: How It Connects
description: Independent Spotify grants, what is stored, and how API traffic is routed.
nav_order: 1
---

This personal fork's SoundCloud engine accepts resolved audio URLs through
the configured HTTP client and proxy. Its bounded range/segment reads, URL
refresh and shared-output handoff are documented in the
[SoundCloud engine contract](/soundcloud-engine/). Mixed contexts use the
application's local queue. Playing or preloading a SoundCloud row resolves
its stream through the SoundCloud client, and an expiring URL is refreshed
without sending account credentials to the audio host. Playback and queue
polls from Spotify cannot replace that local order. Optional SoundCloud
account restoration runs after the proxy is ready; its credentials remain
independent of Spotify's grants.

## Independent grants, once each

This personal fork can also delegate an explicit **Download** action to the
installed Siphon extension helper on Windows. SoundCloud supplies its public
permalink; Spotify supplies metadata for a conservative match on YouTube and
SoundCloud's public listings. No Spotify audio or account grant goes to the
helper, and playback is unchanged.
See [Downloads](/downloads/) for requests, defaults and network access.

A row's **BPM and key** tool reads the song's own audio, never Spotify's:
a downloaded or local file needs no network, and a SoundCloud or YouTube
song uses the same stream playback would. A Spotify song is measured only
from a download the app already has or from the download matcher's saved
match; with neither, the tool says why instead of substituting a source.
The reading is cached in `bpm-key.json` in the profile's cache folder, so a
song is measured once. No audio leaves this computer and no credentials are
sent to the audio host.

Siphon uses separate credentials for Web API access and local playback:

1. **Your own Spotify app**, the personal app, carries the Web API: account,
   library, catalogue, search, playlists and playback control. Since 0.14.2
   it is the only way to sign in. The sign-in screen walks through creating
   one, and its Client ID is kept in settings
   ([Getting Started](/getting-started/#make-a-spotify-app)). Before
   opening the browser, Siphon asks Spotify's token endpoint whether it
   knows the Client ID, with a code that cannot be valid: an unknown client
   is refused as such, a real one for the code, and the sign-in screen says
   which. Spotify's own page shows a redirect URI that does not match and
   never tells the app, so the screen waiting for the browser explains it.
   Home's **Made for you** shelf first reads the account's actual
   personalized section over the playback session. Only if that read fails
   does it try four playlist searches as an approximate fallback.
   Spotify's desktop client identity cannot take the personal app's place:
   Spotify answers its Web API requests with "too many requests" from the
   first one. Versions before 0.14.2 signed everyone in through one shared
   app, which the ncspot project registered
   ([#1057](https://github.com/crmne/spotifast/issues/1057)). A grant still
   saved for it is deleted at start and never used.
2. **Local playback** uses
   [librespot](https://github.com/librespot-org/librespot). It needs one more
   browser approval and keeps an independent reusable credential. Spotify Premium
   is required. While it is signed in, its session also reads the playlists
   a personal app cannot: other people's, Spotify's own among them, and the
   account's own when the personal app is not ready. The personalized Made for you
   shelf needs this active session and the verified personal app's grant. Spotify's private Home request receives the Web API access token as
   its `sp_t` context and the session's Login5 bearer and client token as
   headers. No token is logged
   or persisted for this shelf. Its response is kept in memory for ten minutes
   per account. Visible cards are also saved in the account-scoped Home cache
   for the next start and removed on sign-out. A manual refresh bypasses the
   in-memory cache but respects any
   `Retry-After` cooldown. A failed refresh keeps previously shown cards.
   If the Home read fails or playback is not set up, a Web API search looks for
   Spotify-owned playlists named Discover Weekly, Release Radar, Daily Mix,
   and daylist. The shelf keeps its **Made for you** heading, although search
   cannot recover the account's Home ordering or every personalized card.
   The same read also asks for the account's **Your top mixes** section, at
   the same time, with the same tokens, cache and cooldown; a `Retry-After`
   from either section pauses both. Search cannot find personal mixes, so
   that shelf has no fallback and keeps any cards it already shows.
   When playback becomes ready after Home, the personalized read is retried
   while existing cards stay visible. This
   private response can change without notice. Radio pages come only from
   this session: the Web API has no stations. Opening one resolves the
   station and reads its songs' details in one batched request.
   Play counts on album pages and an artist's popular songs come from the
   same Pathfinder queries Spotify's own album and artist pages make, with the
   session's token and an already verified Web API grant. Each album or artist
   is read once per run, and a read that fails leaves the column out.

   The **Listening activity** panel also needs this session. While the panel
   is open, and only then, the session reads Spotify's private
   `listening-activity/v1/feed` every 15 seconds through librespot's
   spclient, then reads the songs' details in one batched request. Friends' names, avatars and playlist names
   are read once per run and kept in memory. Nothing from the panel is written
   to disk or logged. If the feed fails, the session's older
   `presence-view/v1/buddylist` stands in.

Local playback authorization stays separate from the Web API grants. Its
browser approval requests only the streaming permission and always shows the
consent dialog. The playback session uses the account ID verified by a
Web API grant, so it cannot sign in without one: there is no playback-only
mode. Verifying a restored grant keeps retrying in the background through
rate limits without showing the top bar's "Waiting for Spotify" spinner,
since nothing on screen waits for it.

Web API sign-in opens the browser only after its local callback port is available. If
port 8989 is occupied, the sign-in screen keeps the error visible. Close the
app using that port, then choose **Try again**. Since 0.13.2, playback setup
does the same with its port, 8898: if another app holds it, Settings shows the
error, the browser stays closed, and a saved playback approval is kept.

A phone can use this computer through `encore.senni.dev`, once linked with a one-time
code from **Settings > Devices > Your phone**. The code makes that phone or browser
another device of the same account, with a secret of its own that can be signed out
alone. Each code works once, so more than one phone or browser can be linked, each
with its own code. Its commands then wait with the group service for this computer,
which looks every fifteen seconds until a phone is watching. Answers (songs, names and pictures, and possibly private links in them) pass
through the same way and expire within a minute. The link carries no Spotify,
SoundCloud or Google access, and none is sent from this computer to the phone.
A Spotify sign-in made on the phone stays that phone's own. This connection only
runs on a computer that has linked a phone.

A Spotify song on the phone plays as the same song from YouTube or SoundCloud. This
computer finds it with the download matcher, looking three ways at once: the song's
album on YouTube Music (`music.youtube.com`, the official uploads with their exact
lengths), a YouTube search and a SoundCloud search. Each candidate is judged by the
name its source gives it, not the tidied name the app shows. A SoundCloud copy that
is a preview, blocked or served only encrypted is never a candidate: it does not play
here, and nothing breaks its encryption. When only an unnamed "Release - Topic" upload
fits, its own YouTube page is read for the artist. A match is saved once it has played;
one that will not play is set aside and the search runs again without it, three tries
at most. Matches saved before this check are looked for again once.

YouTube's audio address only works from this computer's own connection, and the edge
cannot reach YouTube, so a YouTube match is downloaded here and uploaded to the edge,
and the answer names the copy so the phone's next try asks the edge for it. While this
computer is on and the edge is enabled, the Spotify songs of the mixed playlists are
made ready the same way ahead of time: one song every few seconds, at most 1,000 per
run of the app, a YouTube copy the edge already holds is not downloaded again, and
nothing is fetched while **Play my local files on my phone** is off.

A phone can add a song to a playlist too. The library answer lists the playlists that
take songs (`editable`: the mixed playlists, and the Spotify ones this account may
edit), and the phone's `add_to_playlist` command names one of them and the song. This
computer adds it only to a playlist it listed and only a song it may play, without the
duplicate question its own window asks, since nobody may be looking at it.

A phone can also send a song here to download. This computer says it can in the
state it publishes (`can: ["download", "presave", "add_to_playlist"]`), the phone's command carries the song's
address, name, artists and length, and the download then runs here exactly as one
started on this computer.

A phone can pre-save an artist's upcoming release, the same write this computer
makes from the artist page. The artist answer carries its `upcoming` entries
(`uri`, `album_uri`, `name`, `image`, `release`, `kind`, `saved`), and the
phone's `presave` command names the resolved album URI with the state it wants.
Any other URI is refused, so a phone cannot write anything else to the library.

The phone reads lyrics itself for a song it plays, and for any song while this computer
is off: it asks [lrclib.net](https://lrclib.net) with the song's title and artist, and
nothing else. A song this computer plays keeps this computer's lyrics.

The always-on edge at `edge.encore.senni.dev` is the phone's second answer, for while
this computer is off. It is spoken to directly and is entirely optional. The phone asks
the group service (`POST /api/edge/token`) for five-minute tokens carrying its account
id and its own role, one each for realtime, media and sync; the service signs them with
the same HMAC secret the edge verifies, and answers 503 when that secret is not set.
Tokens are fetched lazily and refreshed before they run out, and an expired one is
replaced once. The phone never holds the secret itself.

With an edge token, a song's audio comes from the edge first: a SoundCloud track by its
public permalink, a Spotify track as the same song found by YouTube or SoundCloud with
the download matcher (a saved match outranks a new search). Only public sources the
edge accepts are sent, and a refusal, a timeout or a slow answer falls back to asking
this computer as before. A YouTube song asks this computer first while it is online;
without it the edge is tried, and the page's normal "can't play here" state follows if
that fails too. YouTube refuses the edge's server without a signed-in browser's cookies,
which it doesn't use, so those songs normally need this computer. A
SoundCloud link carrying a private `s-` path or a query string is never sent to the
edge. Group links and anything else keep going through this computer. The phone also
asks the edge to warm the next two songs ahead of time, instead of only looking up
their addresses. None of this shows an error by itself: if neither side can
answer, the page takes its existing stuck state with a plain reason.

The edge also answers the phone's own library while this computer is off: home from the
recent plays and new releases, the playlist library, one playlist or mixed playlist,
liked songs, albums, artists, search and SoundCloud likes. Its pages are followed up to a
bound (200 playlists, or 500 songs) and carry the same shapes the computer answers with,
so no screen changes. These questions are put to the edge only once the computer's first
state has been read and found absent, so a computer that is there keeps answering; a
missing vault (`503`), an expired token, a timeout or any other failure simply falls back
to the relay, unchanged. A mixed playlist's local file that the edge holds plays from the
edge: the phone asks `/v1/media-token` for its key and plays the address it answers.

While the phone's page is open, it also keeps a WebSocket open to the edge's `/v1/live`
room, reconnecting with backoff and replaying what it missed by sequence number, and
tries again when the page becomes visible or the network returns. While a computer is
in that room, the phone's commands travel over it and its state comes back the same
way, so the two agree at once. The phone sends a command down one path only: with no
computer in the room, or with the socket down, everything keeps using the group
service's relay and event stream described below, unchanged, and a down socket is never
shown as an error.

This computer is the other side of that room once a phone is linked. It asks the same
group route (`POST /api/edge/token`) for its own five-minute tokens, with the role
`computer`, and keeps `/v1/live` open the same way: it sends its playback picture at
least every eight seconds and whenever something changes, which is how the phone knows
a computer is there. Its pause, play and seek reach the phone at once, and a command or
a question from the phone is carried out here and answered on the same socket, with the
relay answering too when it is open. A command seen on both paths is acted on once, by
its id. An answer too large for the socket's 64 KiB frame, such as a long library
page, is replaced by a small word there and asked for again over the relay, which
carries it whole. Its token is replaced shortly before it expires and the socket is
opened again with the fresh one, resuming from the last sequence number. Nothing
about the edge is shown when it is unreachable: the relay goes on exactly as
before, and reconnects wait 1, 2, 4, 8, 16 and then 30 seconds.

While a phone is linked, this computer also keeps the edge's small per-account store
current: the playlist rows and the mixed playlists with their songs, the queue and
where it is, and the saved Spotify-to-YouTube/SoundCloud matches. A SoundCloud song in
a mixed playlist carries its own public page, which the edge plays it from; a private
link is never sent. Each document is
offered on its own, so a moving queue does not rewrite the playlists; a change waits
three seconds, then the snapshot is offered with the revision the edge last returned.
A `409` means a phone wrote first, so the stored revision is read and the snapshot
offered once more. A snapshot the edge does not accept because it is unreachable is
kept and offered again with backoff, so a computer that starts without a network still
fills the store; one the edge can never accept, such as a document over its 4 MiB
per-account limit, is dropped until something changes. The queue's position is stored
to ten seconds; the exact one travels over the socket. The edge's automatic matches
come back here too, so a later play still finds them when the edge is unreachable; a
hand-chosen match on the edge outranks an automatic one and is never overwritten.

Playlist local files are uploaded one at a time (`PUT /v1/upload/:key`) under a key
derived from their URI, and the synced song names that key so the edge can answer
`upload:<key>` for it; a file the edge already holds is skipped, a protected M4P
file never leaves this computer, and a fetched file is deleted here once the edge
has it. The music a phone plays from YouTube is also fetched here, because the
edge has no signed-in browser of its own; the edge then answers that song's
`youtube:video:` address from the upload before trying YouTube itself. Only a
public SoundCloud permalink is sent: a private `s-` path or a query string never
leaves this computer. If the listener allows it, this computer also keeps its
Spotify and SoundCloud sign-ins in the edge's encrypted vault
(`PUT /v1/vault/:provider`); turning that off deletes them there, and a delete that
fails is tried again. `Settings > Devices > Your phone` has a switch for the server
connection, one for playlist local files, and one for the sign-ins, whose default is
on for the group's owner and off for everyone else. Turning the server connection off
stops the socket, the uploads and the vault writes, and leaves the phone's group
connection exactly as it was. No token, no address carrying one, and no sign-in is ever
logged.

While the phone's page is open, the phone and this computer each also keep an event
stream open to the group service (`/live/remote/events`), which hears through Redis
publish and subscribe. A waiting command, a change to what plays here, or a ready answer
then reaches the other side within moments, and the looks slow to every five or six
seconds as a safety net. The stream stays open whether or not the edge WebSocket is:
the edge carries commands only while a computer is in its room. The service ends each
stream after four minutes and it's opened again. While no phone is open, no stream is.

When the phone plays music itself, it tells the computer what it plays, whether
it's paused and where it is, when that changes and at least every half minute, through
the group service or the edge socket when a computer is in its room, and the service
keeps it for two minutes. This computer reads it with its looks, every four
seconds while the phone plays, and shows it over the player. Pressing pause or play
there sends a word on the phone's stream, which only a phone with Encore open hears.
**Play here** plays the same song on this computer from the same place and pauses the
phone.

When the phone plays music itself, it asks for a song's audio, the edge first when that
answers and this computer otherwise, and gets back a short-lived address it fetches
directly: SoundCloud's stream, YouTube's audio, or a group song's Blob link. A Spotify
song is looked up by artist, title and length on YouTube and SoundCloud with the
download matcher, and the first match is remembered on disk, so a later play or
download searches no more. The edge keeps its own saved matches and is preferred over
a new search there. Without a match the page says so, with Skip and Play on computer:
the phone never hands playback to another app or leaves the page. A failure the page
can mend itself, such as a dropped address or a stall, is retried at the same place
rather than skipped: after 1, 2 and 4 seconds, then every 8 seconds.

An artist's page also reads what they have elsewhere, so it can list what Spotify
doesn't have. It searches SoundCloud's and YouTube's public listings for the artist's
name and reads the likeliest accounts' uploads, with the same requests their own pages
make: no account is needed and only the artist's name is sent. It compares those
titles with the artist's songs, whose release listings it reads over the playback
session. Nothing replaces a Spotify song; a song only on SoundCloud plays from there.
It lists their SoundCloud sets that aren't a Spotify release. It also searches for the artist's snippets, leaks and scrapped songs, reads through the
few accounts that keep posting them, and looks for songs crediting the artist as
producer in their titles (Spotify has no such list). From the artist's SoundCloud account
it reads their bio, reposts and followings to find another account they post on, which
counts only if the bio gives its name as a handle and the two are connected. What's found is kept for a day in
`artist-sources` under the cache folder. Which account
is whose stays in `artist-links.json`, where a listener's choice outranks any search.

Artist pages read popular tracks over the verified account's local playback
session when it is ready. The list uses that account's country, or Spotify's
worldwide (`ZZ`) ranking when its country is absent, and keeps the first ten
tracks in Spotify's order. Track details arrive in one metadata batch. If the
session is unavailable or cannot answer, the Web API remains the fallback,
including its rate limits. It goes to the personal app, which Spotify may
refuse it. A different account's playback
session never supplies this list.
An explicitly empty ranking is kept. If a nonempty ranking resolves to no
tracks, the Web API gets its turn rather than showing a false empty answer.

Related artists also prefer the same-account playback session. The existing
configured HTTP client sends `queryArtistRelated` with the session's Login5
bearer and client token, without waiting on the Web API's authorization,
rate-limit cooldown or request budget. The returned cards retain their order,
names and images. A successful empty list stays empty; a missing or malformed
private response falls back to the Web API, with the same limits as popular
tracks. This uses the
same session-read deadline and does not request another grant or permission.

Background reads have separate four-request budgets for the Web API and the
playback session. Waiting for sign-in or rate-limit recovery on one therefore
cannot occupy the other's slots. A failed session read releases its slot before trying the Web
API. Foreground requests retain their existing transport concurrency limit.

Since 0.8.0, local playback retains the artist IDs
already supplied by librespot. Artist links in the player bar work before the
Web API's track metadata arrives, without an extra request.

Since 0.8.0, local seeks discard audio queued from the previous
position once librespot confirms the seek. This also applies when another
Spotify client controls playback on this computer. Natural track transitions
retain their queue for gapless playback. The seek still waits for librespot to
find and fetch the requested audio, and sound already handed to the device
cannot be recalled. Seeking adds no Web API request or full-track download.

Explicit track replacements and confirmed seeks also clear the equalizer's
filter history and the limiter's eight milliseconds of held audio. This keeps
a fragment of the previous song out of a replacement's silent intro. Natural
track transitions and pause/resume retain that history.

Since 0.8.0, requests that need a grant still being
verified wait for it instead of showing "not signed in". Sign-out cancels
pending requests, and their late results cannot undo a new sign-in. If Spotify
rejects a saved refresh grant, Siphon removes that grant and asks for a new
browser approval. Upgrading to protected storage does not itself require
signing in again.

Each personal app has its own Development Mode quota. Playback state is
checked every 15
seconds, every 20 while this computer's player is active, every 30 while the
window cannot be seen and nothing plays, every 4 while the window is visible
for ten seconds after a command or a switch to another device, once more
just after a song on another device should end, and as soon as this computer's
player stops. See
[Make It Even Faster](/make-it-even-faster/#api-rate-limits).

While the playback engine is connected, Spotify also pushes the Connect
cluster to it over the session's existing Dealer connection
(`hm://connect-state/v1/cluster`), whether or not this computer is the
active device. The pinned librespot publishes each snapshot through
`Spirc::watch_player_state` and `Spirc::watch_cluster_state`, so Siphon adds
no subscription or request of its own to receive them (#902). When the
active device is another one, a different song, context, play or pause,
shuffle or repeat, a switch of device, or a seek of more than two seconds
from where the song should be by now (`RemoteChanged`) brings a playback
poll at once instead of waiting for the next one. A change of that device's
volume alone (`RemoteVolume`) is shown straight away with no request; a
volume chosen here and not yet confirmed by a poll outranks it. Snapshots
about this computer's own playback ask for nothing, since its engine already
reports it.

Polls asked for this way go out at most once a second (#1306). Pushes that
arrive before that second is up fold into one poll when it is, and pushes
that arrive while a poll is out bring exactly one more once it returns.
Soloist's own change notices share this pacing, after a 0.7-second wait for
the Web API to catch up with Soloist.

A search is one request to the personal app for all six types, with ten
results for each, because Development Mode rejects a larger page. A newer or
cleared search cancels the previous request, including one waiting for
sign-in, and an answer belonging to an earlier search is discarded rather than
shown. A new query starts a fresh result set; old songs never appear under its
name.

Since 0.8.0, explicitly sorting a Library section loads its remaining
pages through the existing Web API grant, one at a time, while loaded entries
stay visible. A failed page stops automatic loading. Spotify custom playlist
order uses the existing account-scoped rootlist from local playback; sorting
and dragging never write that order back to Spotify. When the window regains
focus, or is shown again from the tray, after every playlist page has loaded,
Siphon reads the rootlist again over the playback session, at most once
every 5 seconds, so an order changed in another Spotify app appears without a
restart. A return sooner than that reads once the 5 seconds have passed. This
read uses no Web API quota.

Since 0.9.0, a playlist-folder and invitation-permission read requested
before local playback connects waits for that connection instead of being lost.
Sign-out discards the waiting read and any result from the previous session.

Since 0.9.0, a dropped active playback session retains its resolved
contexts and queue in memory. The replacement session restores them after
Connect registration instead of loading only the interrupted song. Unresolved
context pages continue through the new session. The snapshot contains no login
credentials, is never written to disk, and cannot be restored by another
account. The replacement engine starts at the volume being heard. This
recovery applies to unexpected disconnects; changing audio settings still
restarts the engine with its current-track pickup.

A song playing or paused when the session drops stays as it is while the
replacement session connects: the player keeps playing the audio it has
already fetched, and the new session takes that same player over and picks
the song up where it has got to, without loading it again.
Pausing or playing during the reconnect works on that song. A song that runs
out of fetched audio, or the next song, which needs a new audio key, waits
for the new session. The song plays on through failed reconnection attempts
that are retried; choosing something else, changing audio settings, signing
out, or a reconnection that gives up stops it.

A song can also stall while the session still looks connected: a socket
hangs, and the song stops moving without an error (#999, #763). Every 250 ms
the engine looks at the Connect song while it plays or loads. Any change in
its position, its track, its playing or loading state counts as progress;
seven seconds without any is a stall, a second before librespot would give
up on the fetch (at eight seconds) and skip the song. Waiting is not
stalling, and each of these starts the seven seconds over: the output being
opened, checked or reopened, or a song held for a device another app took;
and the session backing off after Spotify refused an audio key. A paused
song never stalls, not even while it loads. Neither does anything Siphon plays itself: while a hybrid
Spotify song plays from the app's own queue, or SoundCloud or YouTube holds
the output, the watch stands down, and those players keep their own
recovery.

A stalled song is held where it stopped: its position stops counting and it
shows as loading. The engine pauses its decoder, so librespot's own give-up
cannot skip the song, and ends the session as if it had dropped, which keeps
the playback, context and queue for the next one. The reconnect described
above then picks the same song up at the position where it stopped. What the
ending session still reports about the stalled song (its pause, stop, or an
unavailable fetch) is hidden, so no error flashes while it reloads; the
reload is a new request, and its own failure does show. A pause or play
pressed while the song is held shows at once and is kept by the pickup. A
pause also pauses its player; a play never plays the decoder that was
stopped on purpose, and waits, shown as loading, for the pickup. If the
stalled session has not ended five seconds later, its engine is replaced
anyway, so a hung socket cannot hold the pickup up, and that session ends
without a word whenever it does; while another connection is already in
flight, it is looked at again five seconds later instead, so the engine is
never given up with nothing to replace it. A song that stalls while the new
engine still carries it, with the reconnect's pickup still to load it,
waits for that pickup. One that stalls after the pickup was sent is a new
stall, and a resume check never takes a song held after a stall for picked
up. A recovery counts once the song sounds again, and a song the listener
chooses instead of waiting is no recovery. Each stall reconnect is also an
attempt, whether anything is heard after it or not, and a session that
connects does not reset the attempts, so a pickup that never sounds (a
broken CDN, a silent loop) cannot reconnect every ten seconds for ever.
After three recoveries or five attempts in ten minutes, the next stall stops
retrying: the song is paused where it stopped, the app says playback keeps
stalling, and the hung session is ended as for any stall, so librespot's own
give-up cannot skip to the next song. The reconnect picks the song up
paused on a fresh session, and pressing play plays it there. These checks
read only the player's own state and send nothing over the network.

A hybrid Spotify song whose load fails because the session is down is not
taken for a song Spotify withholds: the same queue row is tried again on the
replacement session, instead of being skipped with the note that Spotify
plays it only in its own player. An audio key refused while the session is
down is the session's failure in the same way. A row chosen or retried while
the session is down is not loaded against it, which would only fail again at
once: the engine that replaces it says the row was interrupted when it is
ready, and the row loads there.

## What the client stores

- Since 0.8.0, the Web API grant
  and the reusable playback credential are kept out of ordinary state
  files. On macOS they live in the Keychain. On Windows they live only in
  files in the data folder, encrypted for the Windows account with the
  Data Protection API; Credential Manager refused or lost grants on some
  machines, so it is no longer written. A grant an older version left in
  Credential Manager, under the current or the pre-rebrand name, is moved
  once: sealed into the data folder, read back, and only then deleted from
  Credential Manager. Since 0.13.4, a portable Windows copy keeps that
  data folder next to its executable, and the first time it makes one
  from the installed copy's state it saves those grants again in its own
  folder, never moving or deleting the installed copy's
  ([portable copies](/settings-and-files/#portable-copies)). Librespot retains its reusable credential in
  memory; Siphon owns persistence.
  Version 0.7.1 still uses the older unencrypted files. A shared grant
  saved before 0.14.2 is deleted at start, and with every other grant at
  sign-out.
  See [migration, sign-out, and storage protection](/settings-and-files/).
- Downloaded audio and artwork, in the cache directory, within the budget
  you set.
- On Windows and macOS, desktop media controls load the cover themselves and
  are given a file, so the full-size artwork is downloaded into that cache
  when a song starts, even when no view on screen is showing it.
- Positive lyrics, in the cache directory, for a month, written atomically.
  Missing answers are not persisted. External-source lookup and the
  session-only ISRC mapping cache are described in
  [Track details](/track-details/).
- Liked Songs metadata, scoped to the verified account, in the cache directory.
  This behavior is available since 0.8.0.
  Cached pages less than 15 minutes old need no repeat request. Older cached
  prefixes refresh through the existing Web API grant, one page at a time,
  while the saved rows remain visible. Manual refresh starts immediately.
  Like and Unlike are kept over lagging reads until Spotify confirms them.
- Siphon has no telemetry or analytics. An optional owner-configured private
  Friends service receives explicitly shared metadata and source links,
  including private SoundCloud tokens when those links are shared. The group
  bearer uses an independent protected credential slot. Pressing **Connect
  Spotify** on the Group page sends the app's current Web API access token to the
  service once, which reads the account's id from `GET /v1/me` with it and neither
  stores nor logs it. That token carries the app's full Web API scopes until it
  expires, within the hour, so connecting means trusting whoever runs the service
  for that long. Nothing is sent before that press. No SoundCloud grant ever
  leaves the app: linking SoundCloud only tells the service your username. The
  same group sign-in can mint five-minute edge tokens; the service stores
  neither them nor the shared secret, and only answers when `EDGE_TOKEN_SECRET`
  is configured. See the repository's `services/friends/README.md`
  for its API, deployment setup, membership revocation and local-forget rules.
  Once a member agrees to share their listening, it also receives the song they
  are playing and its position, when that changes and every 90 seconds, and keeps
  only the latest for 200 seconds. While they listen along with someone or are in a
  channel, Siphon reads the group's live state every 3 seconds, and every 15 seconds
  while the Group page is open. While Discord is open, the song playing here also
  goes to Discord through its local socket, with its artwork and link, a count of
  how often it played, and a count of group
  members on the same song (never their names), unless it came from a private
  SoundCloud link or the switch is off. Discord itself fetches the card's badge
  image, from this repository on GitHub or, while a song plays, from the group
  service with the colour of the cover's glow in its address; the app does not. No audio from any service goes through it: each listener plays
  the song on their own account from its own service. The exception is a file
  someone chooses to share, described under Shared files. A member who shares also sends
  their monthly and all-time totals and the top of each list, about once an hour,
  never individual plays. The listening statistics read
  `/me/player/recently-played` every 30 minutes and, on the Stats tab only, an
  artist's genres from `/artists/{id}` or a song's artists from `/tracks/{id}`, one
  request every 3 seconds, at most 40 per report. The plays themselves stay in the
  state folder's `listening/`.
  When the lyrics
  panel is open and neither Spotify nor a local file has lyrics, it sends
  the track's artist, title, album, and length to
  [lrclib.net](https://lrclib.net). It also checks
  Siphon's release feed at siphon-friends.vercel.app/updates once a day for
  updates; the feed reads the GitHub releases for it. You can turn off automatic checks in
  Settings, or request one there at any time. On macOS, **Check for Updates**
  is also in the application menu. On a connection the system reports as
  metered (Windows), the daily check, automatic downloads, and the large cover
  the media controls show wait for one that is not; a check by hand still
  runs. On macOS, the daily check and automatic downloads also wait while the
  system reports no internet connection.

  On Windows, macOS, and Linux, downloading an update fetches release metadata and
  `checksums.txt` and `checksums.txt.sig` from that feed, which streams them from
  the project's GitHub release. It
  verifies the manifest's Ed25519 signature against its embedded publisher key
  before downloading the matching binary archive, Windows installer, or universal
  macOS DMG. Siphon then checks the published SHA-256 digest and the portable
  executable's reported version before offering a restart.
  Automatic downloads are optional; installation always waits for your click.
  Checks and downloads do not open the update popup. The green update pill opens
  it on request; closing the popup does not cancel a download.
  No Spotify credential is sent. Missing or invalid publisher signatures are
  rejected; the updater does not fall back to trusting unsigned checksums.

  Updates stage their files in a private `.siphon-update-*` directory beside
  the application so replacement stays on the same filesystem. The directory
  retains the previous executable or Mac app bundle and `result.txt` for recovery and diagnosis.
  Helper startup errors are retained in `helper.log`. On macOS the helper runs
  from a copy of the whole signed bundle in that directory, so replacing or
  restoring the installed app never moves the helper's own code.
  Settings, caches and credential stores are not replaced. Package-manager
  installs keep their package-manager update path. Mac updates verify the bundle
  identifier, version and code signature before replacing the whole app bundle.
  A Developer ID installation also requires the same signing team and a passing
  macOS security assessment. Apps running from a disk image or an App Translocation
  directory must be moved to a writable installation directory first.

## Shared files

Only a song someone chooses to share leaves the computer. Encore checks the file
locally, asks the group service for a place, and sends the file straight to
Vercel Blob with a token that allows that one path and that one size. Then it
tells the service the upload finished.

Listing shared files sends nothing but the group's own request, and returns no
file addresses. Playing one asks the service for the address, which counts the
song's size against the month's downloads, then streams it from Blob like any
other song. A file's address is hard to guess but works for anyone who has it.

Without a Blob store on the service, these requests answer 503 and nothing is
uploaded. The limits are in `services/friends/src/audio.ts`.

## Collection loading and artwork

Since 0.9.0, opening a playlist, album, artist, or podcast keeps any
title, summary, and cover Siphon already knows while the complete page is
requested. Controls that need unfinished details stay disabled, and a loading
indicator marks the unfinished content. If the request fails, the known header
stays above **Retry**. A direct link with no known details shows only the normal
loading or error state.

Each cover uses the smallest artwork URL already present in Spotify metadata
with at least a quarter more pixels than the cover takes on the display.
Spotify's 64-pixel thumbnail serves only covers of 32 pixels or less, so at
100% scaling library rows, cards and page headers use the 300-pixel URL. Of
the usual 25% scaling steps, page headers use the 640-pixel one from 125% and
cards from 175% (to the whole percent, from 114% and 163%). Page tint
extraction and softened loading previews use 64-pixel thumbnails. These URLs
remain unchanged and follow the configured proxy and normal artwork cache.
Choosing an artwork size and reusing known details add no Web API request.

A ready sharp cover stays visible until its replacement is ready. A 300-pixel
grid cover already loaded for the same item can preview a larger page cover
without another download. When only a small known thumbnail is available, a
softened preview may appear while the larger image loads. If the completed
response has no cover, the page shows its placeholder instead of an old image.

Since 0.8.0, album and playlist scrollbars can request a distant track
page through the existing session or Web API read path, without fetching all
preceding tracks. These reads run one at a time per list and retain the existing
rate-limit handling. Unloaded
rows are placeholders until their page arrives; scrolling never starts playback.

## When Spotify pushes back

[Spotify is being slow](/troubleshooting/#rate-limits) explains rate limits
for listeners.

The Web API and the playback session have separate concurrency and rate
limits. A `Retry-After` response pauses only the one that received it. A
playlist read the librespot session
refuses outright, because the playlist is gone or private, is shown as such. A
dropped connection, a read that takes longer than 30 seconds, or a page whose
song details Spotify did not supply in full, hands the read to the Web API
instead of caching rows without songs. A song Spotify no longer has, or
withholds for legal reasons, is an empty row, as the Web API shows it.

A player command (play, pause, seek, volume, shuffle, repeat, transfer) that
loses its connection is sent again twice, 200 ms and 700 ms later, because the
interface has already shown it as done; only after those tries does it fail.
Next and previous are sent again only when the connection never opened, since
repeating one that may have arrived would skip twice.

The playlist list comes from the playback session's rootlist whenever local
playback is signed in, as described below, because a personal app's list
leaves out Spotify's own playlists. Otherwise it, and the fallback Made for
you searches, go to the personal app. While the
Web API waits out Spotify's limits, the
sidebar and Home show what they last showed for the account, from the cache
described in [Settings & Files](/settings-and-files/).

While local playback is signed in, the playlist list is read from
the playback session's rootlist: every saved and followed playlist,
Spotify's own among them, in one request per 500 playlists. The rootlist names
each owner by ID only, so their display names are read from their profiles
over the same session, four at a time, for at most five seconds; a name that
does not arrive in time shows as the ID. A playlist without a cover of its
own keeps the mosaic the earlier list showed for it. A list still waiting on
the Web API when local playback connects is read again this way. If the
session cannot read the list, the request goes to the personal app. None of
the session's reads use Web API quota.

Spotify can also explicitly refuse the key needed to decrypt a track. When
that happens, Siphon stops local playback and leaves the rest of the queue
alone instead of treating every following track as unavailable. This refusal
comes from Spotify; trying again later may work. A banner says so and offers
the device picker, since other Spotify Connect devices fetch their own audio
and keys; [Spotify refused the audio key](/troubleshooting/#audio-key)
explains it for listeners. The banner reads the engine's own event and adds no request.

Before adding songs to an existing playlist, Siphon checks the rows it
already holds. A known duplicate produces an immediate confirmation naming the
song. Only a playlist that has not been fully loaded needs a background scan to
rule out duplicates. Once confirmed, the new rows appear locally at once.
Since 0.8.0,
a drop into an open editable playlist sends its chosen insertion position
through the same Web API grant. Duplicate checks and confirmation retain that
position; partial loaded pages keep the correct continuation offset. A
successful write advances the cached playlist to Spotify's returned snapshot
instead of downloading the playlist again. If Spotify cannot answer the scan,
Siphon preserves the requested edit and lets the write report its result.

Since 0.8.0, manually reloading an edited playlist waits for all
pending writes and confirmation of the returned Spotify revision before
requesting replacement rows. Current rows, filtering, sorting, and selection
stay visible while it loads. Automatic paging also waits for those edits.
If metadata still reports an older revision after three immediate rechecks,
or the request fails, the page keeps the edits and offers a retry. Refreshing
again retries confirmation without losing the local changes. This uses the
existing playlist requests and adds no periodic polling.

## New releases on Home

Home's **New releases** shelf is read when Home refreshes, and again when
local playback becomes ready. With local playback set up, Siphon sends
Spotify's own new-releases feed query (`queryWhatsNewFeed`) to Pathfinder
with the session's Login5 bearer and client token, asking for the first 50
albums, EPs and singles. Siphon never sends the feed's mutation that marks
items as seen, so the bell in Spotify's apps is left as it was. The query
uses no Web API quota.

When local playback is not set up, or the feed cannot be read, the Web API
stands in: the followed artists, 50 to a page, and for each of the first 50
of them its ten newest albums and singles, through the personal app, merged and sorted by release date. That answer costs a request
for each artist, so it is kept in memory for an hour. A rate limit, exhausted
quota or expired sign-in stops the remaining artists for that refresh; the
shelf keeps what it showed before.

The **New releases** page lists the songs of the releases on the shelf. Over
the playback session they come from two batched metadata reads, one for the
releases' track lists and one for the songs; without it, from the Web API's
album tracks, one request per release.

## Songs hidden in a playlist

Spotify's own playlists, Discover Weekly and the other mixes made for you,
offer **Hide in this playlist** in a song's menu, as Spotify's apps do. The
hidden songs live in the account's `playcontextbans` collection set on
Spotify's client API, which librespot reads and writes for Siphon. When
local playback connects, Siphon reads that set once, 500 items to a
page. Hiding or showing a song greys its row out or brings it back at once,
and sends one write for that song and playlist; if Spotify turns it away,
the row goes back and an error is shown. While a playlist has hidden songs,
playing it plays the songs on screen without them, as a filtered playlist
does, so Shuffle and Repeat follow the shown songs. Hiding needs local
playback; without it the menu entry is not offered.

## Podcasts

Podcasts and audiobooks are not in the library and have no shelf on Home.
Spotify's podcast search results still open their show page, and episodes play
and continue from Spotify's saved position.

## Album queueing

Since 0.9.0, adding an album, single, or EP to the queue resolves
its songs before sending playback commands. A complete album already loaded
in the app needs no catalogue request. Otherwise, the existing album-track
endpoint is read in pages of 50, through the personal app and its rate
limits. The album URI itself is never sent to Spotify's song queue.
Local playback queues the resolved songs through librespot. On another device,
Web API queue writes run one at a time in album order. A later song waits for
the album's writes, and partial queue reads cannot remove the shown album
while those writes are pending. A rate-limited queue write waits for the full
`Retry-After` delay and retries automatically, keeping its place ahead of later
additions. This applies to individual songs too. Sign-out cancels the wait.
A permanent rejection stops the remaining album writes, reports the error, and
removes only the unaccepted additions. Songs already accepted stay queued.
Network failures and server errors are not retried automatically because an
append might already have succeeded.

## Playlist cover uploads

Since 0.9.0, **Edit details → Change cover** opens the native file
picker. Siphon reads only the selected JPEG or PNG, preserves its aspect ratio, flattens transparent
pixels onto white, and encodes a JPEG preview. Files must be smaller than 20 MB
and no larger than 8192 pixels per side, within a 128 MB decoding budget.
Encoding reduces the image to fit
Spotify's 256 KB Base64 request limit. **Upload cover** sends that preview to
Spotify; **Save** separately saves the name, description, and visibility.

Uploads go through the personal app, as playlist edits do. The uploaded image stays visible while
Spotify propagates its artwork. A changed URL can still contain an earlier
upload, so Siphon checks the largest returned image through its normal
artwork cache, off the UI thread. Only matching image bytes or decoded pixels
replace the temporary preview. It makes at most three immediate metadata
rechecks; if Spotify is still catching up or the check fails, the preview stays
and a later page refresh can check again. Once confirmed, later cover changes
from other clients can appear. The selected source file is not copied to the
cache or settings.

Image uploads require renewed Web API consent. If Siphon asks you to sign
in again after updating, approve the image upload permission. Reconnect your
personal app in Settings too, if you use one. Local playback authorization is
unchanged. Spotify can refuse changes to playlists you do not own.

On Linux the file picker uses a desktop portal, with Zenity as a fallback.
Install your desktop's file chooser portal or Zenity if no picker opens.

## Receivers on the local network

Spotify's device list only shows signed-in receivers. A new librespot or
spotifyd receiver is therefore invisible to the Web API.

Receivers announce themselves over mDNS as `_spotify-connect._tcp` and answer
a small HTTP interface. Opening or refreshing the picker first reads
`getInfo` to find each receiver's name and device ID. These probes run off
the UI thread, four at a time, with a two-second limit per receiver and six
seconds overall after discovery. Only responding receivers with a name and
ID are offered. Matching IDs are combined; separate devices can have the
same name. These reads send no account credential.

When a receiver is selected, Siphon encrypts the stored librespot credential
with a receiver-specific key and a key from a Diffie-Hellman exchange. The
encrypted value only works for that receiver and exchange. Siphon does not
save another copy of the credential.

The receiver then signs in and appears in Spotify's device list. Siphon
uses the Web API for subsequent control requests.

### Restricted devices and Sonos

Spotify marks some devices as restricted, Sonos players among them. The Web
API refuses every player command for one with "Restriction violated" and
leaves an idle one out of the device list. Siphon sends commands for a
restricted device over the playback session's Connect state service instead,
as Spotify's own apps do: a transfer, then player commands (play, pause,
resume, skip, seek, shuffle, repeat, queue) and volume, all sent from this
computer's Connect device to that one. This needs local playback enabled,
because the session belongs to it. Playback state is still read from the Web
API, which reports a restricted device while it plays.

Shuffle Play enables shuffle before starting the context, as it does for
Web API devices. If enabling shuffle fails, playback does not start.

Individual and album queue additions use the same Connect route, one song at
a time. A later addition waits for the whole album, repeated songs keep their
places, and a failed write stops the remaining songs. Signing out cancels
pending commands and forgets the account's restricted-device state. The
playback session must belong to the verified Web API account before it can
control another device.

A Sonos is recognised by its receiver endpoint (`/spotifyzc` on port 1400)
and is offered in the picker from the network even while Spotify does not list
it. Its receiver asks for an OAuth authorization code instead of the librespot
credential. Siphon does not send a login blob or access token to that HTTP
endpoint. Transfer and player commands go through Spotify using the existing
playback session. Other receivers keep the encrypted login blob described above.

## Google Cast devices

Cast speakers, displays and speaker groups announce `_googlecast._tcp`, not
`_spotify-connect._tcp`. They do not run Spotify until a sender starts it.
Siphon lists them under their Cast name (the `fn` record) without probing
them, because probing one would start Spotify on it.

The picker shows the first resolved Cast announcement immediately while its
three-second browse continues, batching subsequent changes at most every 100 ms.
It retains at most 128 Cast services and one pending UI update, ignores unchanged
advertisements, and bounds provisional rows during receiver churn.
Cast rows do not wait for the subsequent
Connect receiver probes. Reopening or refreshing the picker during that work
shares the scan. Existing rows remain available during refresh; the completed
scan removes departed devices and reconciles Connect/Cast duplicates as before.
If Connect probe setup fails, current Cast results still complete the scan and
remove stale rows.
No receiver address is saved to disk or assumed reachable on the next launch.

The active output stays first. Other outputs are ordered by how often they
occur among the last 32 explicit picker selections, most recent first when
counts match, then by name. This combines signed-in devices and receivers
waiting on the network. Only preference keys and their account ID are saved in
`session.json`; another account does not use that ranking, and sign-out clears
it. Choosing an output records the selection, including an attempt that fails;
background discovery and polling never increase its count. There is no new
setting or network request for ranking.

Signed-in outputs use their Spotify device IDs. A waiting Cast receiver uses a
separate hash of its transfer ID, address and port, so another endpoint with the
same advertised name does not inherit that ranking. No raw address is stored;
an address or port change resets this preference. Waiting and signed-in Cast
rows have separate histories. This is an ordering hint, not authenticated
device identity; authentication still happens only on selection.

Starting Spotify on a Cast device needs local playback enabled, because the
playback session obtains the token. When a Cast device is selected, Siphon
follows the steps of Spotify's own apps:

1. It opens a Cast v2 connection to the device, checks that the device is a
   genuine Cast device (see below), and launches Spotify's Cast receiver.
2. The receiver's `getInfo` reply names the Spotify client it runs as.
3. The librespot session asks Spotify for a token issued to that client and
   to the device's ID (`/device-auth/v1/refresh`, an internal endpoint).
4. Siphon sends that token to the receiver with `addUser`.

The device ID is the MD5 hash of the Cast name, as in Spotify's apps. The
device then appears in Spotify's device list, and the Web API controls it
like any other device. Right after an earlier sign-in, a receiver can
refuse the first attempt, so Siphon tries once more. A device that does
not answer within 20 seconds is reported as not answering.

A Cast device presents a TLS certificate of its own, which system trust stores
do not hold, so the connection accepts any certificate. Since 0.13.1, before
sending anything else, Siphon asks the device to prove it is genuine, as
Chrome does. It
sends a random challenge on Cast's `deviceauth` channel. The device signs the
challenge and the certificate of this connection with its device key, and
sends that key's certificate chain. Siphon checks that the chain leads to
one of Google's two Cast root certificates, which it carries, that the device
certificate is one for signing, and that the signature is valid. Because only
that signature vouches for the connection's certificate, the connection's
certificate must also be valid now and for no more than four more days, as
Chrome requires. If any check fails, Siphon stops. It does not start
Spotify on the device or ask for a token, and it reports that the device could
not prove it is genuine. As in Chrome, older devices that sign with SHA-1 are
accepted, and the revocation list a device may send with its answer is not
checked (Chrome only checks it when told to require one). Siphon 0.13.0
made no such check: whatever answered at the address of the selected device
received the token.

The token is issued for the Spotify client and device ID that the receiver
names in its `getInfo` reply, not the reusable playback credential. Siphon
does not save or log the token.

## The engine

The pinned librespot player scans the configured local files folder on its
decoder thread before constructing the shared output or processing commands.
A large folder containing videos, such as Downloads, can delay both Spotify
and SoundCloud playback for minutes. Spotifast keeps playback connecting until
that output is ready, explains the wait, and retains the latest playback
request and pause intent. This disk initialization is separate from Spotify's
75-second network connection deadline. Use a dedicated music folder, or
**Remove** the local files folder in Settings if you only stream music.

The app separately indexes playable local rows, covers and lyrics on a blocking
worker. That index skips `__MACOSX` directories and AppleDouble `._*` files
before probing them, and logs malformed audio files only at debug level.
The pinned player's startup scan is independent of that index; fixing its
decoder delay requires a librespot change.

Playback runs on a separate runtime. Librespot maintains the Spotify Connect
session, exposes this computer as a device, receives transfers, and reports
playback state. If the session drops, it reconnects with the stored credential.
On macOS, while the system reports no route to the internet at all, the
reconnection waits for one instead of retrying. Siphon asks the system
about the internet as a whole rather than about a Spotify host, so the check
looks up no name and sends nothing over the network.

Since 0.13.2, a playback connection that fails while the network is up, for
example with a connection reset after the computer wakes, is tried again with
the saved playback approval: after 5 and 15 seconds, 1, 2 and 5 minutes, and
then every 10 minutes until it connects. These attempts keep the error on
screen instead of flickering through "Connecting", and they stop when
Spotify rejects the approval, playback is set up again, or you sign out.
**Set up playback here** and **Try again** first reconnect with the saved
approval; the browser opens only when there is none or Spotify rejects it.

On macOS, local playback and track loading declare a user-initiated activity
so App Nap does not throttle them when another application covers Siphon.
Pausing, stopping, or an output error releases the activity; a song playing
on through a dropped session keeps it, and remote playback does not hold it. The activity permits idle system sleep
and does not keep the display awake.

Local playback and track loading also keep the computer from
sleeping when idle, released at the same moments (#962): on macOS an
activity with idle system sleep disabled (`pmset -g assertions`), on Windows
a system power request (`powercfg /requests`), and on Linux the desktop
portal's Inhibit request for suspend, or a systemd-logind `idle` inhibitor
when there is no portal (`systemd-inhibit --list`). None of them keeps the
display on, and a sleep you ask for still happens.

Since 0.9.0, selecting this computer in the device picker asks
librespot to transfer playback from the active Connect device. Spotify supplies
the current song, position, playing or paused state, context, and queue together.
This uses the existing playback session's Connect transfer request and needs
no additional authorization. An old or unavailable Web API playback snapshot
does not cause the previous local song to restart or replace the remote queue.

The engine prepares the next two songs of the queue while one plays, so Next
starts the following song without waiting for it to load. For each, it reads
the song's metadata and fetches the first 128 KB of its file from Spotify's
CDN, about three seconds of audio at 320 kbit/s, and keeps them in memory; for
the next song it also asks for the audio key. A song already in the audio
cache is not fetched again. Nothing is wasted when the song then plays: its
load uses what was fetched. Skipping further than two songs ahead loads the
song as before, and a song skipped past before it has loaded stops loading.
These requests go through the playback session and use no Web API quota.

Audio keys are asked for one at a time, at least 200 ms apart. When Spotify
refuses one, the session waits 3 seconds before asking for any key, then 5,
then 10 after each further refusal in a row, and a key that arrives ends the
wait. The song being loaded asks again after each wait, up to three times,
before Siphon reports the refusal; the next song's key is not prefetched
during a wait.

Local playback has one output on every platform, fastframe-audio: CoreAudio on
macOS, WASAPI on Windows, and on Linux PipeWire when it is running, otherwise a
PulseAudio server, otherwise ALSA directly. It talks only to the local sound
system. On PipeWire and PulseAudio the stream is named **Siphon** in system
mixers (`application.name`, with the `siphon` icon), with **Spotify
playback** as its media name and no media role, so its volume is remembered
for Siphon rather than shared with other music players.
The same session checks releases that the Web API calls `single`, so confirmed
EPs can carry their precise label. Siphon deduplicates these checks while
the app session is active. If the engine reconnects, an interrupted check may
be tried again; if metadata is unavailable, its label stays `Single`.

The engine discovers access points through `apresolve.spotify.com` and
connects over TCP in the resolver's preference order: port 4070 first,
falling back to 443 and 80. Only outbound connections are needed; no
inbound ports have to be open.

Each socket setup and handshake shares a five-second deadline. The pinned
librespot version can try up to six access points and retry each connection
once. Siphon allows 75 seconds for the whole engine connection, giving
stalled endpoints more time to fall back. Resolving access points,
authentication, and other setup also use that outer deadline, so reaching
every fallback endpoint is not guaranteed.

Since 0.8.0, the access-point and Dealer TCP connectors resolve
names off the playback runtime thread and try all returned addresses. If
the preferred IPv4 or IPv6 route stalls, the other family starts after
300 ms. DNS, TCP setup and any HTTP proxy tunnel share a five-second limit.
The access-point handshake still shares its existing five-second budget;
the Dealer's WebSocket TLS verification is unchanged.

When a proxy is configured, only its name is resolved locally. The target
name is sent through CONNECT, and a proxy failure never falls back to a
direct connection. Proxy URLs and credentials are not logged by this
connector. The change adds no destination or background polling.

## Proxy

Since 0.9.0, **Settings → Network** has four proxy modes:

- **Off**: a direct connection. Environment proxy variables are ignored.
- **System**: `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`, and on macOS and
  Windows the OS proxy. This is the default.
- **HTTP**: a configured HTTP proxy: host, port, and optional login.
- **SOCKS5**: a configured SOCKS5 proxy: host, port, and optional login.
  Spotify hostnames are resolved by that proxy.

The mode selects the protocol. Host and port are separate fields.
These settings apply to Siphon's requests. The external browser used
for Spotify approval keeps its own network and proxy settings.



Local playback can only use an unauthenticated, plaintext HTTP proxy: that is
what librespot's CONNECT client supports. Proxy login still covers catalogue
and control, but the engine then connects to Spotify directly. SOCKS5 behaves
the same way for local playback. System uses the same proxy reqwest would
(environment variables, and the OS proxy on macOS and Windows) only when it
is an unauthenticated `http://` endpoint; authenticated, `https://`, and SOCKS
system proxies are ignored by the engine. Applying a proxy choice restarts
local playback when it changes the endpoint used by the current connection,
including when the system proxy has changed since that connection started.

Off and System apply immediately. HTTP and SOCKS5 apply when you press
**Apply settings**. The same choice is on the sign-in screen, so it can be
set before the first grant. The expanded sign-in form scrolls in short windows.
Manual edits remain drafts until the backend
accepts Apply or Sign in. Saving another preference does not save those drafts.
A configuration that cannot be built produces an error without silently
switching to a direct connection. Applying a valid configuration repairs it.

On startup, network work waits for the protected proxy password to be restored.
That lookup runs on the credential worker and does not block the interface or
shutdown. The password belongs to its host, port, and username; editing any of
these fields clears it. See [password storage and migration](/settings-and-files/).

## Browsing SoundCloud and YouTube

Neither needs an account to browse. Opening a SoundCloud page or searching it
reads SoundCloud's API with its public client id: profiles and their tabs, sets,
trending playlists, its own selections and related tracks. Following someone there
is a write, and only happens with a connected session.

YouTube pages and searches run the helper's yt-dlp, which reads YouTube directly;
see [YouTube audio](/youtube/). Playing a YouTube song asks the same yt-dlp
for its audio link once, sending only its video ID; the link stays in memory
until it expires. While a YouTube song plays, the links of the queued YouTube
songs it leads into are found ahead of time: the next one as a preload, and
the one after that as a link lookup. Browsing may occupy at most three of the
five concurrent yt-dlp processes, so a song waiting to play is never queued
behind a search or a channel page.
**New uploads** asks YouTube's public feed
(`youtube.com/feeds/videos.xml`) about each channel followed when the page opens,
through the configured HTTP client. Which channels are followed stays on this
computer, but those requests do tell YouTube their ids. No browsing request carries
a Google or Spotify credential.

A listener can also connect their YouTube account, through their own Google project
(see [YouTube audio](/youtube/)). That sends their subscriptions and likes both ways
between this computer and `www.googleapis.com`, with tokens from
`oauth2.googleapis.com`. No grant ever leaves this computer otherwise.

## Home's recommendations

Opening Home at most every half hour reads the listening log on this computer, and
asks SoundCloud for tracks related to up to 4 of your most played or liked songs, and
yt-dlp for YouTube mixes of up to 3. The log itself is never sent; those requests
reveal only the songs asked about. Neither service gets plays from Encore, so its own
recommendations on its own site aren't changed by listening here, only by likes and
follows on a connected account.

Home recommends only beats from YouTube. For each video it would show, from a mix's
seed or a followed channel's feed, it asks YouTube's player endpoint
(`www.youtube.com/youtubei/v1/player`, without a sign-in) which category the uploader
filed it under, and keeps those filed under Music. The upload must also read as a
beat: a beat word, a producer's channel or a beat's genre in its title or channel,
and a length between 45 seconds and 10 minutes when YouTube gives one. Each answer
is remembered until Encore closes. A video YouTube gives no answer about is left out.

Home's new albums, EPs and singles come from up to 64 of the artists you play and
like most, shared out among the sources by how much of your listening each gets, so
a source you rarely use is rarely asked. Each artist is asked about on the source
you play them on: Spotify through the playback session's artist overview (the
Pathfinder `queryArtistOverview` read Spotify's artist pages make, never the Web
API's quota), SoundCloud for the account's newest sets and uploads, YouTube through
the channel's public feed. Without local playback Spotify isn't asked, and its
followed artists' new releases stand in. What an artist has out is kept for three
hours. These requests reveal only the artists asked about.

## Web links

When Encore is the Windows handler for web links, a clicked normal YouTube video
link sends that video's address to YouTube's public oEmbed endpoint to decide
whether it is a beat. No other link causes a request. See
[Web links](/web-links/).

## Upcoming albums and countdown links

`spotify:prerelease:` and Spotify prerelease share links require the same-account
local playback session. The session's extended metadata kind 138 resolves the
prerelease URI to its real album URI, cover, artist and release instant. They
are different IDs. Pathfinder `getAlbum` reads the ordered track preview and
playability using Login5 and the client token through the existing configured
HTTP client. These reads do not use Web API quota. Hidden positions
remain visible, and unavailable rows never enter playback or shuffle lists.

Collection membership uses `/collection/v2/contains`. Pressing Pre-save or
Pre-saved sends one explicit `/collection/v2/write` for the resolved album URI and
then checks membership. Writes use the configured proxy with transport retries
and redirects disabled. Opening the page never changes the library. Both use
the existing session's authorization, with no new OAuth permissions or stored
credentials. Failed confirmation leaves state unknown and offers a fresh read;
it never automatically repeats a mutation. Requests have a 20-second deadline.
Sign-out cancels work, stale session/page generations are ignored, and a new
link or history navigation cannot be overwritten by an older response.

An artist's page finds their upcoming release in the same Pathfinder
`queryArtistOverview`, asked with `includePrerelease: true`. Its `preRelease`
names the countdown page, cover, kind and release instant; the resolved album
URI comes from the countdown content or the artist's pinned pre-release when
Spotify gives it. Each known album's membership is read with the same
`/collection/v2/contains` call, so the button starts in the right state. A
release Spotify names without an album stays on the page but offers no
pre-save. Opening an artist page reads only; a press writes, and a phone's
`presave` command for a resolved album URI uses the same write, confirmation
and stale-answer protection.

## Removing one copy of a repeated song

Removing a song from a playlist uses the Web API's `DELETE
/playlists/{id}/items`, which removes every copy of the song. When the
playlist holds the removed song more than once, Siphon instead reads the
playlist's rows and revision over the session (`/playlist/v2/playlist/{id}`)
and sends one `/playlist/v2/playlist/{id}/changes` request through librespot
that removes the picked rows by index, based on that revision, with the
session's own authorization. Spotify refuses the change if the playlist
changed since. The request is sent once, never retried, and has a 20-second
deadline. A row that is no longer
in the playlist removes nothing; the playlist reloads and shows the error.

## Optional Soloist player

Enabling [Soloist](soloist.md) downloads directly from
`soloist-builds.spotifycdn.com` over HTTPS. The owned child process streams
from Spotify and exposes a loopback-only WebSocket control API. Its device
must match exactly one device in the signed-in account before control begins.
Its own streaming connections do not use Siphon's proxy setting. Signing out
stops it, revokes its key and removes its account pairing files.

Soloist answers a Liked Songs context (`spotify:user:…:collection`) with
404 (#1464). Played on Siphon's own Soloist, Liked Songs are sent as a list
of up to 500 of the loaded songs around the chosen one, which plays first;
before they have loaded, the chosen song is sent alone. This computer and
other Connect devices still receive the Liked Songs context.
