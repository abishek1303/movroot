# Working on Movroot

Movroot is a desktop-first file organizer. The desktop targets are macOS and Windows. Build with React, TypeScript, Vite, Zod, npm, and Tauri 2 with Rust. Use Kotlin or Swift only for future native mobile capabilities. The catalog uses SQLite and inference uses Muse Ember.

- Keep views in React and product workflows in portable TypeScript. Use Zod for TypeScript runtime contracts. Keep Node, UI, IPC, filesystem APIs, and concrete adapters outside application and domain logic.
- Put adapter interfaces beside their consumers. Wire implementations in `src/app/`. Feature views call use cases rather than native commands or infrastructure. Add shared modules when there is demonstrated reuse.
- Treat the webview, file content, and provider output as untrusted at native boundaries. Rust independently enforces access, scope, resource identity, and operation safety. User approval and Zod validation are inputs, not native authorization.
- Keep commands and permissions narrow. Use opaque file IDs and explicit, revocable capabilities. Keep credentials and raw file data out of frontend bundles, source control, and routine logs. Obtain consent before sending file data to a provider.
- Use the pinned toolchains and commit both lockfiles with dependency changes. Use Context7 for library and tool documentation, and verify platform and version requirements against official sources. Keep changes scoped and review observable differences on macOS and Windows.
- Run the checks in `ARCHITECTURE.md`. Prefer portable unit tests with fakes and native tests for OS behavior. Require durable recovery records before introducing filesystem mutation.
- Preserve established decisions unless explicitly revisited.

Consult [the Meta API implementation reference](docs/meta-api.md) before changing the Muse Ember integration.

## Documentation policy

1. Place AI-generated development plans, implementation summaries, verification reports, and milestone notes in [`agent-notes/`](agent-notes/). Use `plans/`, `implementation/`, `acceptance/`, or `archive/` as appropriate.
2. Keep implementation summaries and chronological verification out of `ARCHITECTURE.md` and `README.md`.
3. Update architecture documentation only when architectural behavior or decisions change.
4. Update product documentation only when user-facing functionality or setup changes.
5. Create documentation after routine implementation work only when it serves a clear ongoing purpose.
6. Keep public-facing documentation concise, accurate, and independent of the AI-assisted development process.

Keep `README.md`, `ARCHITECTURE.md`, and `AGENTS.md` at the repository root. Use `docs/` for maintained product documentation, provider references, and technical guides. Keep `agent-notes/` out of bundled assets and installer resources. Use stable repository-relative links and keep credentials, private data, and machine-local artifacts out of documentation.

UX principle: Hide implementation complexity from the user. Internal scheduling, persistence, reconciliation, authorization and recovery states should be managed automatically wherever safely possible.

Every screen must provide an obvious next action. Do not introduce new controls, warnings, confirmations, status messages or explanatory text simply because a new backend state exists.

Prefer sensible defaults, existing components and automatic state transitions. Preserve the approved UI unless explicitly instructed otherwise.
