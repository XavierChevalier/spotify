# 2. Two playback engines

**Status**: accepted, December 2026.

**Context.** Playing inside the app needs librespot, which is unofficial. Since late 2025 the service refuses audio keys to some accounts, with no known workaround. The official way to play from a third-party app is to control a Spotify player.

**Decision.** Both are implemented behind one interface. The user chooses *Automatic* (default), *In Sillon* or *Another player*. Automatic uses the in-app engine when the user has enabled it and switches to remote control as soon as a key is refused, resuming at the same track and position.

**Consequences.** Every Premium account can use the app. Queue editing, crossfade and the equalizer exist only with the in-app engine; `Capabilities` tells the UI. Sillon does not try to get around a refusal, does not store keys and does not export audio.
