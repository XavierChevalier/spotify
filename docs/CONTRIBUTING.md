# Contributing

## Workflow

1. **Red**: write a failing test that states a behavior. 2. **Green**: the simplest code that passes. 3. **Refactor**.
2. Before pushing: `scripts/check.sh` (format, clippy, tests, visual regression).

## Tests

FIRST: fast (a crate's unit tests finish in seconds), isolated (no shared state, no order), repeatable (no real clock, network, random or sleep: use the fakes in `sillon_application::testing`), self-validating, timely.

- Name tests after the behavior: `repeat_one_only_applies_when_the_track_ends_by_itself`.
- Assert on outcomes, not on which calls were made. Prefer the shared fakes to mocks.
- One reason to fail per test. Tables for variations, properties (`proptest`) for invariants.
- A bug fix starts with a test that reproduces it.
- Adapters are tested against a real counterpart when possible (real SQLite file, real HTTP server on localhost, real encoded audio).
- Fixtures are invented: no real artist, title, lyrics or artwork.

## Code

- SOLID, applied where it pays: small traits owned by their consumer, constructor injection, no global state, no singletons.
- Errors are values the caller can act on (`PortError`). No `unwrap`/`expect`/`panic` outside tests.
- `unsafe` is forbidden, except in `android` where JNI requires it, with a `SAFETY:` comment.
- Comments say why, not what. Public items have a doc comment when the name is not enough.
- No dead code, no speculative options, no TODO.
