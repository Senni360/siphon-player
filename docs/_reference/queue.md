---
title: The Queue's Rules
description: What the queue shows, what Add to queue does, and what the app promises about both.
nav_order: 2
---

The queue is the list of what plays next. It has two parts. On top,
under **Playing next**, are the songs you queued yourself. Below them,
under **Next up**, are the songs that come next in whatever playlist or
album is playing. Your songs always play first.

Above both, **Playing from** names where the playing song came from: the
playlist, album, artist, or podcast, which opens when clicked, Liked
Songs, or a radio named after the song, playlist, album, or artist it is
based on, which opens the radio's page. The line shows only while a song is
playing from a known collection, including this fork's local mixed playlists.

In this personal fork the same rules cover mixed Spotify, SoundCloud, and YouTube
playback. Mixed playlists, Spotify playlists with local insertions, and mixed
song lists use one queue on this computer. Shuffle and repeat belong to that
queue across both sources. Remote transfer is refused while it owns playback.
An existing Spotify queue can accept SoundCloud only when its full context and
current occurrence are known; otherwise the app asks you to start a mixed
playlist instead of dropping an unseen tail. Its complete saved queue restores
paused, and an unresolved context is fetched again on Play.

While a mixed context loads, Next immediately consumes any known manual song.
The full context is attached behind it when it arrives, without restarting that
song or bringing consumed rows back. Previous visits known manual history or
restarts a manual song after its first three seconds immediately, even while
the context is still loading.
Album additions keep loading across local
playback changes. Failed mixed rows are skipped once per occurrence until a
song actually plays; Repeat All cannot loop through a fully failing context.
Pause and Play retain the latest user intent through child-engine errors and
late transport snapshots. Seeking keeps the selected position visible while
playback catches up. An end-of-track event while that seek is pending retries
the same occurrence at the requested position without consuming the next row.
A Spotify audio-key refusal is a failed row like any other: it is
skipped and the song after it plays, so nothing stops and nothing asks. Three
in twenty seconds mean the session's key service is stale rather than the
songs, and Encore starts a fresh session.

These are the rules the app follows. The queue tests in `src/app.rs`
check every one of them.

Starting and resuming are separate actions. With Shuffle off, a playlist's
**Play** button starts at its first available song in the selected order.
Double-clicking a row starts there, including with Shuffle on. **Play** in
the player bar resumes the current song at its paused position.

Since 0.10.0, the Shuffle button on a collection page changes the
global playback mode without starting that collection. It can be selected
before a playback device is active; the next **Play** uses the selection.
While another collection plays, toggling Shuffle changes that playback's mode
without switching to the page's collection. The queue then reflects the new
play order.

Since 0.8.0, starting a playlist in its original order explicitly
names its first available song from the loaded prefix. If that prefix is not
loaded, it requests playlist position zero. A page loaded from the middle
never becomes the beginning. This keeps the full Spotify playlist context;
the app does not replace it with a shortened list of loaded songs. A request
waiting for local playback to reconnect keeps the song chosen at the click.

Sorted and filtered views omit unavailable songs, and local files the local
files folder does not hold, from their playback requests. A local row is
offered as playable while the folder hasn't been read yet; once it has, only
files it holds are. A file that has gone missing since is reported as
unavailable when it starts. The displayed rows keep their positions, and selecting a
repeated song starts that occurrence. In a playlist's original order, a song
that appears more than once among the loaded rows starts at the chosen copy's
playlist position, provided the rows load from the beginning and no missing
or local entry comes before it; otherwise it starts by name, which plays the
first copy. A song started from a row marks only that row as playing and
loading; other copies in the same list look like ordinary rows until another
song plays. A filtered playlist or Liked Songs view
plays its matching songs in displayed order, including duplicates. An empty or entirely
unplayable view disables Play instead of starting the unfiltered context.

Since 0.9.0, starting another song on this computer keeps the
selected Repeat mode, with Shuffle on or off. Loading a playlist no longer
silently disables repeat in the playback engine.

Since 0.9.0, silencing the old song during a local track change
keeps the decoder paced while the replacement loads. Cached audio no longer
races to the end and causes an unwanted extra skip during that handoff.

Since 0.9.0, an unexpected local playback disconnect retains the
engine's in-memory playback state before closing the session. Reconnection
restores the same song and position, paused or playing, with its playlist
context, exact shuffle order, manually queued songs (including duplicates),
repeat settings, and pending context pages. This also works when the current
song came from the manual queue rather than the playlist. Playback started
on the replacement engine takes precedence over recovery.

Since 0.9.0, switching from another Connect device back to this
computer transfers that device's current song, position, and queue, including
manually queued copies. A paused session stays paused. The handoff itself does
not consume a queue row or restore an older queue saved on this computer.

1. **The list shows the play order.** The top row plays next, followed by the
   rows below it.

2. **Add to queue adds a song to your part of the queue.** It goes after
   the songs you queued earlier and before the playlist's songs. Queue
   the same song twice and it plays twice. A double-click only counts
   once.

   **Play next** puts a song, or a selection of songs in displayed order,
   at the front of **Playing next**, before the songs already queued. It
   leaves the current song playing and keeps repeated songs as separate
   entries. Right-click a song or selection to find it beside **Add to queue**.
   It is enabled only while this computer is the active player, including
   when paused. Spotify does not let Siphon insert at the front of another
   device's queue.

   A local file from a playlist queues like any other song, but only while
   this computer is the active player and the local files folder holds it:
   Spotify's queue refuses local files, so this computer's player queues
   them itself. Otherwise **Add to queue** and **Play next** are disabled
   for it, and a selection queues its other songs.

   Since 0.9.0, an album's **Add to queue** adds its playable songs
   in album order, including repeated songs. This also works for singles and
   EPs. A fully loaded album appears immediately. Otherwise, a loading notice
   appears while all its track pages are fetched, then its songs are appended
   together after the songs already queued. A failed fetch adds no partial
   album. Clear queue and sign-out cancel an album still being fetched;
   changing playback devices asks you to add it again on the new device.

   On another device, a rate limit delays additions instead of dropping them.
   Siphon retries automatically after Spotify's requested wait and keeps
   later songs behind the album. Pending rows retain their known titles and
   durations. If Spotify permanently rejects an addition, only the rejected
   song and any unsent remainder of its album disappear; accepted songs stay.

3. **When a song starts, its row leaves the queue.** It doesn't matter
   how it started: the song before it ended, you pressed Next, you
   clicked its queue row, or another device skipped to it. Only that
   occurrence leaves: another copy you queued remains until its own turn.
   While the queue's own answer still names the song before it, the row at
   the top that holds the song already playing is that occurrence, not the
   next one, so the list leaves it out until the answer catches up.

4. **Next removes the top row right away.** The app doesn't wait for
   Spotify to confirm it.

5. **Playing a row from the queue skips to it.** The rows above it are
   skipped and removed, as if you had pressed Next down to it. The rows
   below it stay, and the playlist keeps going afterwards.

   Only the chosen song starts. On this computer the player first finds
   the chosen song in its own live upcoming tracks, leaving out the hidden
   marker librespot puts where a repeating playlist starts over. A row
   matches by the URI the Web API names or the one Spotify relinked it
   from, which is often the one the player holds. When the upcoming tracks
   begin with exactly the skipped rows, in order, and then the chosen one,
   the chosen song is there; when they differ, as when another device
   queued a song in between, it is the first upcoming song the chosen row
   may be. Every song before it is taken out of the upcoming tracks one at
   a time, each by its position and the player's own URI for it, and then a
   single Next plays the chosen one, so none of the skipped songs loads,
   plays for a moment or counts as played. A song before it whose URI the
   player would not read back the same is stepped over with one Next per
   song instead, and a chosen song further down than the upcoming tracks
   the player holds is reached with one Next per row shown. The queue
   this computer owns for mixed playback moves straight to the chosen
   entry. Another device, Soloist included, gets one Next per skipped row,
   the only skip Spotify's API offers.

   On this computer the click is acted on only while the list follows the
   song actually playing. A list that names another song as playing, such
   as one restored at close or answered before a skip, would take out the
   wrong rows: the click then asks for the live queue and plays nothing.

6. **Starting a playlist or album keeps your songs.** The rows underneath
   change to the new collection; your songs stay under **Playing next**
   and play before the collection continues. If you queue an album and then
   start it from the Library, its first song plays now and the separately
   queued album still follows. **Clear queue** removes those manual copies
   while keeping the playing album's remaining songs.

7. **Clear only removes your songs.** The trash button sits beside the
   *Playing next* heading and empties that section; the playlist's rows
   below stay. It only shows while this computer is the player, because
   that is the only queue the app can actually clear.

8. **Changes appear immediately.** Siphon updates the queue before Spotify
   confirms the change. For local playback, it updates its own player directly.
   Toggling shuffle rechecks the queue so the new playback order appears
   promptly without waiting for the song to finish.

9. **Closing the app keeps the queue.** Siphon saves it locally. When you
   resume the last song, it restores your queued songs and playlist position.

10. **Old answers from Spotify are ignored.** Queue responses can be a few
    seconds late. Siphon ignores stale responses and asks again. Your
    changes stay visible while it waits for confirmation.

Since 0.8.0, selecting several playlist rows and choosing
**Add to queue** preserves repeated occurrences in their selected order.
For example, selecting B, C, B adds all three rows. A repeated click still
counts once, and the notification reports only the rows actually added.

11. **Dragging within *Playing next* reorders it, only on this computer.**
    Neither the Web API nor librespot can reorder or insert into a live
    queue; the only way to change one is to clear it and re-add its songs
    in the new order, which reaches nothing but the engine actually playing
    them. So dropping a song, dragged from elsewhere, at a position in
    *Playing next* inserts it there, and dragging a row already in
    *Playing next* elsewhere in the same section moves it, only while this
    computer is the active player. Otherwise every drop still just adds to
    the end, exactly like **Add to queue**. *Next up* is never a drop
    target: it plays from the current context, not from a list Siphon
    can rewrite. While *Playing next* is empty, drop the song on the player
    bar's Queue button instead.

12. **A song you queued can be removed on its own, only on this
    computer.** Right-click a row under *Playing next*, or open its **…**
    menu, and choose **Remove from queue**. Only that row leaves: other
    copies of the song stay, and so does *Next up*. Like a move, this
    rewrites the queue by clearing it and re-adding the rest, so it is
    offered only while this computer is the active player. *Next up* rows
    have no such entry; they play from the current context.

## Listening together

Listening along with someone on the Group page plays what they play, on your
own account. They lead: Play, Next, Previous or seeking here, or starting
anything else, stops listening along and then does what you asked. Your own
queue stays as it was, and Add to queue still adds to it.

A channel has one queue, which belongs to everyone in it, and it lives in the
group's service rather than on any computer. While you are in one, Play, Next,
Previous and seeking change what plays for everyone, and **Add to queue**, **Play
next** and a dragged song add to the channel's queue instead of yours. Anyone can
reorder a row, remove it, or play it, which drops the rows above it as rule 5
does. A song's end moves the channel on once, however many listeners report it.
Starting anything else from your library leaves the channel. Spotify's autoplay
does not run while listening together: the session says what comes next.

## Optional Soloist

Spotify-only Soloist playback uses the existing remote queue rules: additions
and reads work; local queue removal, reordering and Play next are unavailable.
Starting mixed-source playback stops Soloist and restores the existing built-in
queue path. Enabling Soloist while a mixed queue is active is refused without
changing that queue. Its saved key is retained for later use.
