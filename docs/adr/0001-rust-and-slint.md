# 1. Rust everywhere, Slint for the interface

**Status**: accepted, December 2026.

**Context.** The preference is Rust. The interface must be fluid on Android and covered by visual regression tests that run without a device.

**Decision.** Slint draws the interface with Skia. Its official Android backend handles touch, the soft keyboard and safe areas. The same renderer runs headless with a simulated clock, so screens and animation frames are compared pixel by pixel in CI. Kotlin is limited to what only the platform offers: foreground service, media session, keystore.

**Consequences.** One language and one test tool chain. The binary carries Skia (about 10 MB). Accessibility relies on Slint's support on Android, less complete than native views.
