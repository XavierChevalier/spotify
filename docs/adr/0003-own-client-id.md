# 3. The user brings a client id

**Status**: accepted, December 2026.

**Context.** The Web API requires a registered application. In development mode an application serves five users and its owner needs Premium. Borrowing the client id of another application would share its quota and misrepresent Sillon.

**Decision.** At first launch the user registers an application on the developer dashboard and pastes its client id. Sign-in uses the authorization-code flow with PKCE and the redirect `sillon://callback`; there is no client secret. In-app playback asks for a second, optional authorization through librespot's own flow.

**Consequences.** Five minutes of setup, explained step by step in the app. No shared quota.
