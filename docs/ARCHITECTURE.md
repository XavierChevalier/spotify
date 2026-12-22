# Architecture

Sillon is a minimalist Android music client for a Spotify Premium account, written in Rust. It has its own name, logo, colors and layout; it is not affiliated with Spotify.

## Layers

Dependencies only point downwards. `cargo` enforces it: a crate cannot use what its manifest does not list.

```
      android                 entry point, platform adapters
         |
      runtime                 composition root: threads, wiring
     /   |   \------------------------------.
   ui    |    \                              \
    \    |     web-api   session   storage   audio     adapters
 presentation       \        |        |       /
      \              application (use cases + ports)
       \------------------.  |
                          domain
```

| Crate | Responsibility | Must not |
|---|---|---|
| `domain` | Entities, play queue, lyrics timing, text matching | do I/O, read a clock, draw random numbers |
| `application` | Use cases, `ports` (traits), `testing` (fakes) | know HTTP, SQL, librespot, Slint, Android |
| `web-api` | Official Spotify Web API, OAuth PKCE | hold business rules |
| `session` | librespot: audio streams, lyrics, radio, artist insights | play audio |
| `audio` | Decoding, DSP, gapless, crossfade, output | know where bytes come from |
| `storage` | SQLite library copy, page cache, state | know the network |
| `presentation` | Intents in, view models out. Navigation, formatting | know Slint |
| `ui` | Slint components, view model binding | hold application logic |
| `runtime` | Creates everything, owns the threads | hold business rules |
| `android` | `android_main`, JNI bridge to the Kotlin shell | decide anything |

## Principles

- **Local first.** The library is copied into SQLite. Screens show the local copy at once, then refresh.
- **Unidirectional.** UI → `Intent` → controller → use case → `AppEvent` → view model → UI.
- **Two playback engines, one interface.** In-app (librespot + our audio engine) or remote (Spotify Connect through the Web API). When the service refuses an audio key to the account, Sillon switches to remote playback and says so. There is no attempt to obtain keys another way.
- **Blocking ports, explicit threads.** Ports block. The controller lives on one *core* thread; slow calls go through `JobRunner`. The audio callback never allocates, locks or does I/O.
- **Secrets** use the `Secret` type (redacted, zeroized) and the platform keystore. They never reach logs, SQLite or URLs.

## What the service imposes (December 2026)

- Web API development mode: Premium owner, five users, search pages of ten, no batch reads, no artist top tracks, no recommendations, no browse categories; library writes go through `/me/library`, playlist content through `/playlists/{id}/items` and only for playlists the user owns or shares.
- librespot audio keys are refused to some accounts, mostly recent ones (librespot issue 1649).
- Offline playback is not offered: every track needs a key from the service.

Left out on purpose: ads, podcasts, videos, SongDNA, social features, and any mode without an account.
