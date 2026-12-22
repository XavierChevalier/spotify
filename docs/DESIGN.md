# Design

Sillon means *groove*: the line a needle follows. The identity is original and stays so: no Spotify name, logo, green, icon, typeface, illustration or copied screen.

## Identity

- **Mark**: three concentric arcs, open at the lower right, with a dot where the needle lands.
- **Signature element**: the *groove*, a thin wavy progress line that flattens when paused. It is the seek bar of the player and the progress line of the mini player.
- **Voice**: short, plain, second person. English source, French translation. No exclamation marks.

## Tokens

| Token | Value | Use |
|---|---|---|
| `ink` | `#0F0D12` | background (warm near-black) |
| `surface` | `#1A171F` | cards, sheets |
| `surface-high` | `#262230` | pressed, chips, fields |
| `line` | `#FFFFFF14` | hairlines |
| `text` | `#F6F1EA` | primary text (warm white) |
| `text-dim` | `#A8A0B0` | secondary text, 7:1 on `ink` |
| `accent` | `#FF8A5B` | apricot: active state, primary action |
| `on-accent` | `#1C0E08` | text on accent |
| `danger` | `#FF5D6C` | destructive |

- Spacing: 4, 8, 12, 16, 24, 32. Radius: 8 (art), 14 (cards), 24 (sheets), full (pills).
- Type: Manrope. Display 28/800, title 20/700, body 15/500, caption 13/500.
- Touch targets: at least 48 px. Text contrast: at least 4.5:1.

## Layout

- Three places: **Listen**, **Search**, **Library**, in a floating pill at the bottom. The mini player sits on the pill and shares its shape.
- Lists are dense and quiet: art, two lines, one action. Everything else is in the sheet opened by a long press or the "more" button.
- The player tints its background with a color drawn from the artwork.

## Motion

- Durations: 120 ms (press), 220 ms (state), 340 ms (screen, sheet). Curve `cubic-bezier(0.2, 0.8, 0.2, 1)`.
- The player follows the finger: dragging the mini player up opens it, dragging down closes it, releasing settles from the current position.
- Motion explains a change of place or state; nothing moves for decoration. Reduced-motion settings are honored.
