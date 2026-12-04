//! Music links as they arrive from outside: the desktop's URL handler,
//! the command line, and a second launch handing one to the running
//! instance.
//!
//! Every shape Spotify hands out comes back as the one canonical URI,
//! `spotify:<kind>:<id>` or `spotify:search:<encoded query>`, or nothing
//! when it is not something the app can open.
//! SoundCloud links retain their public URL for asynchronous `/resolve`.

/// Resource pages. Search links carry text instead of a resource id.
const KINDS: [&str; 7] = [
    "track",
    "album",
    "artist",
    "playlist",
    "show",
    "episode",
    "prerelease",
];

/// The web page that opens a party in Encore. Chat apps make it clickable, which
/// they don't do for `siphon://`.
pub const PARTY_PAGE: &str = "https://siphon-friends.vercel.app/party/";

/// The group and party a `siphon://party/GROUP/PARTY` link names. Both are the
/// service's UUIDs; anything else is not such a link.
pub fn party(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    let rest = text
        .strip_prefix("siphon://party/")
        .or_else(|| text.strip_prefix(PARTY_PAGE))?;
    let (group, party) = rest.trim_end_matches('/').split_once('/')?;
    let uuid = |id: &str| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    (uuid(group) && uuid(party)).then(|| (group.to_ascii_lowercase(), party.to_ascii_lowercase()))
}

/// The extension bridge accepts songs and whole collections, never navigation
/// links or arbitrary hosts. Keep the result safe for the line-based IPC.
pub fn playlist_item(text: &str) -> Option<String> {
    let text = text.trim();
    if text.len() > 4096 || text.chars().any(char::is_control) {
        return None;
    }
    if let Some(uri) = crate::youtube::parse(text) {
        return Some(uri);
    }
    if text.starts_with("spotify:") {
        let uri = parse(text)?;
        return matches!(
            crate::util::uri_kind(&uri),
            Some("track" | "album" | "playlist")
        )
        .then_some(uri);
    }
    let url = reqwest::Url::parse(text).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    match url.host_str()? {
        "open.spotify.com" => {
            let uri = parse(url.as_str())?;
            matches!(
                crate::util::uri_kind(&uri),
                Some("track" | "album" | "playlist")
            )
            .then_some(uri)
        }
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" => {
            let parts: Vec<_> = url
                .path_segments()?
                .filter(|part| !part.is_empty())
                .collect();
            let reserved = [
                "sets",
                "tracks",
                "albums",
                "likes",
                "reposts",
                "popular-tracks",
                "followers",
                "following",
            ];
            if !matches!(parts.as_slice(), [_, track] if !reserved.contains(track))
                && !matches!(parts.as_slice(), [_, "sets", _])
                && !matches!(parts.as_slice(), [_, _, secret] if secret.starts_with("s-"))
                && !matches!(parts.as_slice(), [_, "sets", _, secret] if secret.starts_with("s-"))
            {
                return None;
            }
            soundcloud_url(text)
        }
        _ => None,
    }
}

/// The canonical form of a context URI Spotify reports as playing.
/// Personalized playlists report their context with the owner embedded,
/// `spotify:user:NAME:playlist:ID`, while the app's models hold the plain
/// `spotify:playlist:ID`; strict comparisons need the one shape.
///
/// An account's Liked Songs, `spotify:user:ID:collection`, comes back with
/// the id percent-encoded as [`liked_songs_uri`] writes it, so a raw and an
/// already-encoded id name the same collection.
pub fn canonical_context_uri(uri: &str) -> String {
    if let Some(rest) = uri.strip_prefix("spotify:user:") {
        const PLAYLIST: &str = ":playlist:";
        if let Some(at) = rest.find(PLAYLIST) {
            let id = &rest[at + PLAYLIST.len()..];
            if !id.is_empty() && !id.contains(':') {
                return format!("spotify:playlist:{id}");
            }
        }
        if let Some(raw) = rest.strip_suffix(":collection")
            && !raw.is_empty()
            && !raw.contains(':')
            && let Ok(user_id) = percent_encoding::percent_decode_str(raw).decode_utf8()
        {
            return liked_songs_uri(&user_id);
        }
    }
    uri.to_owned()
}

/// The URI of an account's Liked Songs. Spotify user ids can hold any
/// character, so everything but the RFC 3986 unreserved set is
/// percent-encoded and the id can never break the URI's `:` structure.
pub fn liked_songs_uri(user_id: &str) -> String {
    const USER_ID: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    format!(
        "spotify:user:{}:collection",
        percent_encoding::utf8_percent_encode(user_id, USER_ID)
    )
}

/// The canonical `spotify:<kind>:<id>` behind `text`, or `None` when it is
/// not a link to a track, album, artist, playlist, show, episode, prerelease, or search.
///
/// Accepted: `spotify:track:ID`, the old `spotify:user:NAME:playlist:ID`,
/// `siphon://party/GROUP/PARTY` stays as it came: it names no music, only a door.
/// `spotify://track/ID`, and `https://open.spotify.com/track/ID` with or
/// without a locale segment (`/intl-de/`), a query string, or the old
/// `/user/NAME/playlist/ID` shape.
pub fn parse(text: &str) -> Option<String> {
    if party(text).is_some() {
        return Some(text.trim().to_owned());
    }
    if let Some(uri) = crate::youtube::parse(text) {
        return Some(uri);
    }
    if let Some(url) = soundcloud_url(text) {
        return Some(url);
    }
    if crate::soundcloud::track_id(text.trim()).is_some()
        || crate::soundcloud::playlist_id(text.trim()).is_some()
    {
        return Some(text.trim().to_owned());
    }
    if let Some(query) = search_query(text) {
        return Some(format!(
            "spotify:search:{}",
            percent_encoding::utf8_percent_encode(&query, percent_encoding::NON_ALPHANUMERIC)
        ));
    }
    let text = text.trim();
    let mut segments: Vec<&str> = if let Some(rest) = text.strip_prefix("spotify://") {
        // The URL shape of the URI: `spotify://track/ID`, or the web
        // address with its scheme swapped.
        let mut segments = path_segments(rest);
        if segments.first().is_some_and(|host| is_web_host(host)) {
            segments.remove(0);
        }
        segments
    } else if let Some(rest) = text.strip_prefix("spotify:") {
        rest.split(':').filter(|part| !part.is_empty()).collect()
    } else {
        let rest = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))?;
        let mut segments = path_segments(rest);
        if !segments.first().is_some_and(|host| is_web_host(host)) {
            return None;
        }
        segments.remove(0);
        segments
    };
    // Old playlist links carry the owner: spotify:user:NAME:playlist:ID.
    if segments.len() >= 4 && segments[0] == "user" && segments[2] == "playlist" {
        segments.drain(..2);
    }
    // The web address may start with a locale: open.spotify.com/intl-de/…
    if segments
        .first()
        .is_some_and(|first| first.starts_with("intl-"))
    {
        segments.remove(0);
    }
    let [kind, id, ..] = segments.as_slice() else {
        return None;
    };
    let kind = kind.to_ascii_lowercase();
    if !KINDS.contains(&kind.as_str()) || !is_id(id) {
        return None;
    }
    Some(format!("spotify:{kind}:{id}"))
}

/// Retain a public SoundCloud link for asynchronous /resolve. Credentials and
/// arbitrary hosts are never accepted by the external-link handler.
pub fn soundcloud_url(text: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(text.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || !matches!(
            url.host_str(),
            Some(
                "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com"
            )
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.path().trim_matches('/').is_empty()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// Decodes a search link once. A path's `+` is literal, not a form-encoded
/// space. Canonical links encode the whole query so delimiters and Unicode
/// survive command-line, D-Bus, Apple Event and line-based socket delivery.
pub fn search_query(text: &str) -> Option<String> {
    let text = text.trim();
    let encoded = if text.starts_with("spotify:") && !text.starts_with("spotify://") {
        let (kind, query) = text.strip_prefix("spotify:")?.split_once(':')?;
        if !kind.eq_ignore_ascii_case("search") {
            return None;
        }
        query
    } else {
        let path = if let Some(rest) = text.strip_prefix("spotify://") {
            match rest.split_once('/') {
                Some((host, path)) if is_web_host(host) => path,
                _ => rest,
            }
        } else {
            let rest = text
                .strip_prefix("https://")
                .or_else(|| text.strip_prefix("http://"))?;
            let (host, path) = rest.split_once('/')?;
            if !is_web_host(host) {
                return None;
            }
            path
        };
        let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
        let path = if path.starts_with("intl-") {
            path.split_once('/')?.1
        } else {
            path
        };
        let (kind, query) = path.split_once('/').unwrap_or((path, ""));
        if !kind.eq_ignore_ascii_case("search") {
            return None;
        }
        query
    };
    let query = percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .ok()?;
    (!query.chars().any(char::is_control)).then(|| query.into_owned())
}

/// The path of a web address split at slashes, its query and fragment
/// dropped, empty segments (a trailing slash) with them.
fn path_segments(rest: &str) -> Vec<&str> {
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    rest[..end]
        .split('/')
        .filter(|part| !part.is_empty())
        .collect()
}

fn is_web_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "open.spotify.com" | "play.spotify.com"
    )
}

/// Spotify ids are base62; anything else on a link is not one, whatever
/// hands it over.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_party_invite_opens_from_the_web_page_too() {
        let group = "11111111-1111-4111-8111-111111111111";
        let party_id = "22222222-2222-4222-8222-222222222222";
        let page = format!("{PARTY_PAGE}{group}/{party_id}");
        assert_eq!(party(&page), Some((group.to_owned(), party_id.to_owned())));
        assert!(party("https://siphon-friends.vercel.app/party/x/y").is_none());
        assert!(party("https://example.com/party/x/y").is_none());
    }

    #[test]
    fn playlist_items_accept_tracks_and_complete_collections() {
        for (input, expected) in [
            (
                "https://open.spotify.com/track/abc?si=share",
                "spotify:track:abc",
            ),
            (
                "https://open.spotify.com/intl-nl/album/abc/",
                "spotify:album:abc",
            ),
            (
                "https://open.spotify.com/intl-de/playlist/abc#top",
                "spotify:playlist:abc",
            ),
            ("spotify:track:abc", "spotify:track:abc"),
            ("spotify:album:abc", "spotify:album:abc"),
            ("spotify:user:owner:playlist:abc", "spotify:playlist:abc"),
            (
                "https://soundcloud.com/artist/song?si=share",
                "https://soundcloud.com/artist/song?si=share",
            ),
            (
                "https://soundcloud.com/artist/sets/collection#top",
                "https://soundcloud.com/artist/sets/collection",
            ),
            (
                "https://soundcloud.com/artist/song/s-secret",
                "https://soundcloud.com/artist/song/s-secret",
            ),
        ] {
            assert_eq!(playlist_item(input).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn playlist_items_refuse_unsupported_urls_and_ipc_injection() {
        for input in [
            "https://example.com/track/abc",
            "https://soundcloud.com.evil.invalid/artist/song",
            "https://open.spotify.com.evil.invalid/track/abc",
            "https://evil@open.spotify.com/track/abc",
            "https://user:password@soundcloud.com/artist/song",
            "https://soundcloud.com:8080/artist/song",
            "http://soundcloud.com/artist/song",
            "http://open.spotify.com/track/abc",
            "https://open.spotify.com/artist/abc",
            "https://open.spotify.com/show/abc",
            "https://open.spotify.com/episode/abc",
            "spotify:search:music",
            "spotify:local:artist:album:song:123",
            "spotify:artist:abc",
            "https://soundcloud.com/artist",
            "https://soundcloud.com/artist/sets",
            "https://soundcloud.com/artist/likes",
            "https://soundcloud.com/artist/reposts",
            "soundcloud:track:123",
            "spotify:track:abc\nshow",
            "https://soundcloud.com/artist/song\r\nshow",
            "",
        ] {
            assert!(playlist_item(input).is_none(), "{input}");
        }
        assert!(playlist_item(&format!("https://soundcloud.com/a/{}", "x".repeat(4096))).is_none());
    }

    #[test]
    fn prerelease_web_and_protocol_links_keep_the_prerelease_id() {
        for link in [
            "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL",
            "spotify://prerelease/0kRaNkRxpO16BjxJU0IQAL",
            "https://open.spotify.com/prerelease/0kRaNkRxpO16BjxJU0IQAL?si=ignored&go=1",
            "https://open.spotify.com/intl-ru/prerelease/0kRaNkRxpO16BjxJU0IQAL",
        ] {
            assert_eq!(
                parse(link).as_deref(),
                Some("spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL")
            );
        }
        assert!(parse("https://open.spotify.com/prerelease/invalid-id").is_none());
    }

    /// Every shape Spotify's own apps and site hand out lands on the one
    /// URI the app navigates by.
    #[test]
    fn every_link_shape_becomes_the_one_uri() {
        // #given / #when / #then
        for (link, uri) in [
            (
                "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
                "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            ),
            (
                "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
                "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            ),
            (
                "spotify:user:carmine:playlist:37i9dQZF1DXcBWIGoYBM5M",
                "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            ),
            (
                "spotify://album/1DFixLWuPkv3KT3TnV35m3",
                "spotify:album:1DFixLWuPkv3KT3TnV35m3",
            ),
            (
                "spotify://open.spotify.com/artist/4Z8W4fKeB5YxbusRsdQVPb",
                "spotify:artist:4Z8W4fKeB5YxbusRsdQVPb",
            ),
            (
                "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
                "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            ),
            (
                "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=abc123&nd=1",
                "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            ),
            (
                "https://open.spotify.com/intl-it/album/1DFixLWuPkv3KT3TnV35m3/",
                "spotify:album:1DFixLWuPkv3KT3TnV35m3",
            ),
            (
                "https://open.spotify.com/user/carmine/playlist/37i9dQZF1DXcBWIGoYBM5M",
                "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            ),
            (
                "http://play.spotify.com/show/4rOoJ6Egrf8K2IrywzwOMk",
                "spotify:show:4rOoJ6Egrf8K2IrywzwOMk",
            ),
            (
                "https://OPEN.SPOTIFY.COM/episode/512ojhOuo1ktJprKbVcKyQ#top",
                "spotify:episode:512ojhOuo1ktJprKbVcKyQ",
            ),
            (
                "  spotify:Artist:4Z8W4fKeB5YxbusRsdQVPb\n",
                "spotify:artist:4Z8W4fKeB5YxbusRsdQVPb",
            ),
        ] {
            assert_eq!(parse(link).as_deref(), Some(uri), "{link}");
        }
    }

    /// What is not a page here, or not Spotify's at all, is refused rather
    /// than guessed at.
    #[test]
    fn what_is_not_a_page_is_refused() {
        // #given / #when / #then
        for link in [
            "",
            "spotify:",
            "spotify:track",
            "spotify:track:",
            "spotify:user:carmine",
            "spotify:search:bad%0Aquery",
            "spotify:station:track:4uLU6hMCjMI75M1A2tKUQC",
            "spotify:local:Artist:Album:Song:180",
            "spotify:track:4uLU6hMCjMI75M1A2tKUQC/../etc",
            "spotify:track:a b",
            "https://example.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/",
            "https://open.spotify.com/user/carmine",
            "https://open.spotify.com/intl-it/",
            "file:///etc/passwd",
            "4uLU6hMCjMI75M1A2tKUQC",
        ] {
            assert_eq!(parse(link), None, "{link:?}");
        }
        let long = format!("spotify:track:{}", "x".repeat(65));
        assert_eq!(parse(&long), None);
    }

    #[test]
    fn search_links_preserve_the_query_across_normalization_and_delivery() {
        for (link, query) in [
            (
                "https://open.spotify.com/search/here%20comes%20the%20sun",
                "here comes the sun",
            ),
            (
                "https://open.spotify.com/intl-de/search/artist%3ABj%C3%B6rk?si=share#top",
                "artist:Björk",
            ),
            (
                "spotify:search:artist:Radiohead year:1997",
                "artist:Radiohead year:1997",
            ),
            ("spotify://search/%E6%9D%B1%E4%BA%AC", "東京"),
            ("spotify://open.spotify.com/search/AC%2FDC", "AC/DC"),
            ("http://play.spotify.com/search/C%2B%2B+100%25", "C+++100%"),
            ("spotify:search:%2520", "%20"),
            ("https://open.spotify.com/search", ""),
            ("https://open.spotify.com/search/", ""),
            ("spotify:search:", ""),
        ] {
            assert_eq!(search_query(link).as_deref(), Some(query), "{link}");
            let canonical = parse(link).unwrap();
            assert_eq!(search_query(&canonical).as_deref(), Some(query));
            assert_eq!(parse(&canonical).as_ref(), Some(&canonical));
            assert!(canonical.is_ascii() && !canonical.contains(['\n', ' ']));
        }
        for invalid in [
            "https://example.com/search/song",
            "https://open.spotify.com.evil/search/song",
            "https://user@open.spotify.com/search/song",
            "file:///search/song",
            "spotify:search:bad%FFutf8",
            "https://open.spotify.com/search/line%0Abreak",
            "spotify:search:zero%00byte",
        ] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn liked_songs_uri_encodes_everything_but_unreserved_characters() {
        assert_eq!(
            liked_songs_uri("Plain-user_1.2~3"),
            "spotify:user:Plain-user_1.2~3:collection"
        );
        assert_eq!(
            liked_songs_uri("a b"),
            "spotify:user:a%20b:collection",
            "a space"
        );
        assert_eq!(
            liked_songs_uri("Jürgen"),
            "spotify:user:J%C3%BCrgen:collection",
            "UTF-8 bytes"
        );
        assert_eq!(
            liked_songs_uri("x:y/z?#%+"),
            "spotify:user:x%3Ay%2Fz%3F%23%25%2B:collection",
            "punctuation, including the URI's own separator"
        );
    }

    #[test]
    fn raw_and_encoded_liked_songs_contexts_share_one_uri() {
        for id in ["plain", "a b", "Jürgen", "x/y?#%+", "名前"] {
            let encoded = liked_songs_uri(id);
            let raw = format!("spotify:user:{id}:collection");
            assert_eq!(canonical_context_uri(&raw), encoded, "raw {id}");
            assert_eq!(canonical_context_uri(&encoded), encoded, "encoded {id}");
        }
        assert_eq!(
            canonical_context_uri("spotify:user:a%3Ab:collection"),
            "spotify:user:a%3Ab:collection",
            "an encoded separator stays encoded"
        );
        for unchanged in [
            "spotify:user::collection",
            "spotify:user:a:b:collection",
            "spotify:user:bad%FFutf8:collection",
        ] {
            assert_eq!(canonical_context_uri(unchanged), unchanged);
        }
        assert_eq!(
            canonical_context_uri("spotify:user:me:playlist:abc"),
            "spotify:playlist:abc"
        );
    }
}
#[test]
fn soundcloud_links_keep_the_resolve_target_and_reject_foreign_hosts() {
    for address in [
        "https://soundcloud.com/u/song",
        "https://m.soundcloud.com/u/sets/list",
        "https://on.soundcloud.com/short",
    ] {
        assert_eq!(parse(address).as_deref(), Some(address));
    }
    for address in [
        "https://soundcloud.com.evil/u/song",
        "https://user:password@soundcloud.com/u/song",
        "https://soundcloud.com:444/u/song",
        "https://example.com/u/song",
        "https://soundcloud.com/",
    ] {
        assert_eq!(soundcloud_url(address), None);
    }
    assert_eq!(
        parse("soundcloud:track:7").as_deref(),
        Some("soundcloud:track:7")
    );
}
