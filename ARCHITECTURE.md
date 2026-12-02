# Movroot architecture

Movroot is a desktop application built with Tauri 2, Rust, React, and TypeScript. The app identifier is `app.movroot.desktop`. Release builds serve bundled web assets and run under the current OS user account. Rust owns native filesystem access, SQLite persistence, and requests to the Meta Model API.

## Application layers

```mermaid
flowchart LR
  Views[React views] --> Workflows[Portable TypeScript workflows]
  Workflows --> Ports[Consumer-owned ports and Zod contracts]
  Composition[App composition] --> Workflows
  Composition --> Adapters[Infrastructure adapters]
  Adapters --> Ports
  Adapters -->|Scoped IPC| Native[Rust commands and services]
  Native --> Filesystem[OS filesystem and secure storage]
  Native --> SQLite[Local SQLite catalog]
  Native --> Provider[Meta Model API]
```

Feature UI and workflows live in `src/features/`. Portable workflows own their adapter interfaces and runtime contracts. `src/app/` wires concrete implementations from `src/infrastructure/`. ESLint enforces import boundaries for portable code and feature views. Native command handlers in `src-tauri/src/commands/` delegate to the corresponding Rust services.

## Trust and filesystem access

The webview, input files, and provider responses cross trust boundaries. Rust checks the requested operation, scope, current resource identity, and consent independently of the renderer. IPC carries opaque identifiers and typed request data. The main window is origin-restricted, denies new windows, and uses a release content security policy for bundled assets and IPC. Native dialogs run through Rust with no general renderer filesystem grant.

Native pickers pin a folder or the exact files selected by the user. macOS resolves components relative to directory descriptors and checks volume and object identities. Windows uses handle-relative opens on supported local NTFS volumes and rejects reparse and recall resources. Both platforms check for resource replacement and reject unsafe paths and unsupported files. Reads and previews have size and decoding limits. Analysis and file actions recheck the current resource before using it.

## Catalog, Library, and recovery

A single Rust-owned worker serializes SQLite work through a bounded queue. The database lives in the platform-local app data directory and is protected by an exclusive sibling lock. SQLite uses transactional migrations, foreign keys, rollback journaling, and durable synchronization. The catalog distinguishes workspaces, native objects, and file revisions. Reconciliation records complete and partial scans and requires sufficient evidence before treating an entry as removed.

Discover, Analyze, Library, Search, and History use the same catalog. Library pages file records and reads scan timestamps from successful file observations in the discovery history. Library ingestion and rescans use an auxiliary native scope, allowing Organize to retain its foreground selection. Whole-source analysis passes a listing generation to Rust, which resolves the cohort against the native listing. An individual file rescan verifies its registered root, parent chain, and object identity and reconciles a partial scan. Discover receives bounded native metadata batches and filters only the displayed tree. Native reconciliation publishes the authoritative listing before analysis can begin. Recursive discovery skips known operating-system metadata, repository internals, and recognizable generated dependencies and caches. A `target` directory is skipped when its parent has a Rust manifest. Users can explicitly select a skipped directory as a root. Workspace exclusions use durable file or directory identity. Analysis and source sync honor file and directory exclusions, while proposal-only exclusions leave cached analysis and Library records intact.

Native locators and identity proofs stay in SQLite. A source can be available for verified local Search while background analysis is disabled. Ongoing processing requires explicit consent. Native watcher events trigger coalesced reconciliation, backed by startup and periodic rescans while the app window is open. Rescans verify the original grant and reuse the catalog and scheduler. Background work holds a read fence against foreground mutations. Removing a source revokes its registered access while preserving physical files and historical records.

Organize opens at Discover with no active workspace. Selecting a folder creates a fresh scope and discovers its current files. The native analysis scheduler verifies eligible file versions and reuses compatible cached analysis independently of foreground workflow state. History is a paginated read of recorded outcomes. Historical identifiers alone convey no filesystem authority.

## Inference and proposals

Rust validates a Meta credential before saving it to macOS Keychain or Windows Credential Manager. Release builds resolve credentials from the OS vault. Provider traffic uses a fixed native HTTPS transport. The [Meta Model API integration reference](docs/meta-api.md) describes payloads, limits, credentials, and accounting.

Analyze records the selected native cohort before dispatch. Four preparation workers and a 64-job work window prepare, send, and publish individual files without waiting for the entire cohort to finish preparation. Pending cohort entries preserve resume eligibility across a restart. A transaction reserves exposure before dispatch. The durable possible-send marker distinguishes safely unsent work from requests that may have reached Meta. Unknown exposure remains outstanding, and a repeat send requires a deliberate retry. The optional spending limit counts recorded estimates and outstanding exposure across launches. Analyze, Library indexing, Search, and proposal generation share request and estimated token budgets. Provider quota headers and measured responses inform pacing and adaptive concurrency. Weighted permits bound preparation inputs and queued or in-flight payloads; the image decoder has separate limits.

Provider output is staged before publication. Rust checks the response and its scoped references, while TypeScript validates the staged value with Zod and returns a receipt-bound verdict. Publication rechecks the current revision and source digest. Reuse requires compatible content, preparation, provider, model, schema, and pipeline revision.

Ask Movroot searches the eligible Library by default. It applies recognizable filename, folder, and file type constraints locally, retrieves a bounded evidence set from SQLite, and checks current eligibility before dispatch and again before presenting supporting references. Organization uses a direct or staged proposal pipeline. Larger sets use bounded evidence and assignment batches with a shared taxonomy. Durable stage checkpoints bind to the request fingerprint. The workspace maintains one editable draft, with original model intent and user decisions recorded separately. Saved approvals and execution records remain historical.

## Apply, Undo, and crash safety

**Accept changes** requests native approval for the exact proposal revision. Execution checks the persistent root, source identity and digest, destination identities or absence, and validated relative names. Supported mutations are approved directory creation and same-volume file moves and renames. Operations use exclusive or no-replacement primitives. Cross-volume moves, directory moves, and alias or case-only renames are outside the supported mutation model.

SQLite journals intent before the filesystem call and records observed outcomes afterward. Independent moves can be armed in bounded groups. Directory creation settles before dependent moves begin. Cancellation drains admitted work, and failed settlement stops further mutation. Reconciliation observes source and destination proofs instead of replaying uncertain operations. Contradictory evidence stays unresolved. OS rename and directory-creation calls leave a residual interval between identity verification and mutation.

Undo follows verified file heads and recorded parent proofs in reverse Apply order. It retains created directories and refuses to overwrite occupied paths. Recovery of an unsettled directory creation does not establish provenance. Analysis can follow a verified relocation when the content and preparation are still compatible. The serialized approval record is bounded to 8 MiB.

## Development and verification

Use the Node version in [`.node-version`](.node-version), the npm version in [`package.json`](package.json), and the Rust toolchain in [`rust-toolchain.toml`](rust-toolchain.toml). Install Apple Command Line Tools on macOS. On Windows, use x64 MSVC C++ Build Tools, the Windows SDK, and WebView2.

Run the pinned checks from the repository root.

```sh
npm ci
npm run typecheck
npm run lint
npm run format:check
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm run tauri -- build --no-bundle -- --locked
```

Use `npm run tauri -- dev` for desktop development. Use synthetic inputs and provider fakes for offline tests. Installation, code signing, clean-user launch, and live-provider acceptance each require separate evidence. See the [verification workflow](.github/workflows/verify.yml) and [installer workflow](.github/workflows/package.yml).
