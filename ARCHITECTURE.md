# Movroot architecture

## Implemented foundation

Movroot is a single Tauri 2 desktop app. It renders bundled React views for device access and synthetic inference. Zod validates TypeScript runtime contracts. The desktop identifier is `app.movroot.desktop`. Installed builds load local assets and run as a standard user.

```mermaid
flowchart LR
  UI[React views] --> UseCase[Portable TypeScript use cases]
  UseCase --> Contracts[Consumer-owned interfaces and Zod contracts]
  Composition[App composition] --> UseCase
  Composition --> Adapters[Infrastructure adapters]
  Adapters --> Contracts
  Adapters -->|Scoped IPC| Rust[Rust execution]
  Rust --> OS[OS permission and resource APIs]
```

The device and inference features use these dependencies. Future feature UI and application logic go under `src/features/<feature>/ui/` and `application/`. Shared models and contracts can move to `src/core/`. Concrete device, AI, and persistence adapters belong in `src/infrastructure/`. Keep unit tests beside their modules and add integration fixtures under `tests/` or `src-tauri/tests/` when needed. Native command handlers should delegate to Rust modules grouped by operation. Isolate OS differences beside the native operation. Use Kotlin or Swift when a future mobile capability needs it.

ESLint restricts static imports from portable code into React, Node, Tauri, composition, and infrastructure. Feature views cannot import Tauri or concrete infrastructure. Composition can instantiate implementations and infrastructure can import consumer-owned interfaces. There are no configured import aliases. Review indirect dependencies and cycles during code review.

## Trust boundaries

The webview and TypeScript request work. User approval expresses intent and Zod validates data shape. Rust independently authorizes operations using OS permissions, native grants, and current resource state. Provider responses and file contents are untrusted data.

- The local main capability grants scoped device commands, inference credential settings, synthetic inference, and cancellation. The native dialog Rust plugin is registered without any frontend dialog grant. Its transitive filesystem plugin is not registered. The production CSP permits bundled content and the Tauri IPC transport only, and forbids frames and objects. Development uses a separate policy for loopback Vite and HMR. The native window enforces the configured origin and denies new windows.
- Future native grants must constrain the resource and operation. Reject traversal, out-of-scope symlinks and reparse points, and stale grants. Recheck identity and expected state at execution time, including after approval. Default to no overwrite and honor destination filesystem rules.
- Bound file reading, decompression, and parsing. Keep prompt injection and untrusted structured output away from command execution and authority decisions. Require informed consent and minimize data sent externally. Keep credentials and raw content out of logs.
- Before adding filesystem mutation, implement durable operation intent and outcomes, source and destination checks, and reconciliation after interruption. A database transaction cannot make a filesystem operation atomic. Verify destinations before deleting sources in cross-volume workflows.

## Planned integrations

Device adapters use opaque IDs, normalized metadata, and explicit per-item capabilities. IDs need not be paths or permanently valid. Desktop implementations can share Rust logic. Mobile providers may have revocable grants, incomplete metadata, and streaming-only access. Start with read-only discovery.

SQLite is planned for settings, metadata, analysis, proposals, history, and undo or recovery state. Select bindings and schema with the first durable use case. File discovery and reading are implemented in M1. Mutation, AI, persistence, authentication, mobile integration, background agents, and updates are outside M1.

## Development and verification

Use the version in `.node-version` and npm `11.19.1` bundled with that release. Install rustup and use the repository's `rust-toolchain.toml`. On macOS install Apple Command Line Tools. On Windows use x64 MSVC C++ Build Tools, the Windows SDK, and WebView2. Activate a project-local or user-level Node installation before running the commands.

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
npm run tauri -- dev
```

GitHub Actions verifies macOS ARM64 and Windows x64. CI compilation, installer generation, installation, and successful launch are separate checks. The initial Apple Silicon packaging command is:

```sh
APPLE_SIGNING_IDENTITY=- npm run tauri -- build --target aarch64-apple-darwin --bundles dmg -- --locked
```

The DMG is unsigned and its app is ad-hoc signed. Verify with `hdiutil verify`, mount, copy to a fresh user-writable location, eject, and launch with Vite stopped. Use `lipo -archs` to check the executable. For distribution, build a universal DMG on macOS and an x64 NSIS installer on Windows. Test clean client machines, including WebView2 availability, Intel Mac launch, Gatekeeper, and SmartScreen. Production signing, notarization, publication, and minimum supported OS versions are deferred.

## Initialization verification

The pinned direct dependencies are in `package.json` and `src-tauri/Cargo.toml`. Registry metadata was checked before installation. ESLint 10.15.0 and typescript-eslint 8.74.0 replace the initially evaluated 10.5.0 and 8.72.1 because the updated versions cleared the npm audit advisories without changing the supported TypeScript range. Both lockfiles are included as source inputs. The npm lockfile includes macOS ARM64 and Windows x64 native dependency entries. No global package install or shell profile change was needed on the development host.

- Apple Silicon, macOS 26.6.2: clean npm install, lint, formatting, TypeScript, React smoke test, frontend production build, Rust formatting and origin test, and native release compilation passed. Eleven representative ESLint boundary cases passed through stdin. The native development window rendered the Movroot heading from loopback Vite.
- The regular DMG command reached ad-hoc app signing, then Finder timed out customizing the disk image. Rebundling the ARM64 build with `CI=true APPLE_SIGNING_IDENTITY=- npm run tauri -- bundle --target aarch64-apple-darwin --bundles dmg` produced the unsigned DMG. Its checksum, mount, copy, eject, ARM64 executable, code signature, and installed launch passed. The successful copy used a fresh temporary installation directory outside the workspace's File Provider location. The installed window rendered from `tauri://localhost` with the Vite port closed.
- The Rust test exercises the release and development origin checks. New-window denial and the empty IPC capability were inspected in code and configuration. A standalone browser-level denial test remains unverified.
- GitHub Actions records the macOS ARM64 and Windows x64 build results for each commit. Windows x64 runtime behavior, Intel compatibility, and public distribution remain unverified. Standalone webview denial checks are deferred to the relevant native integration milestones.

## M1.1 device access checkpoint

The main webview can invoke `select_device_scope({ request: {} })` and `clear_device_scope({ request: { scopeId } })`. At the M1.1 checkpoint, the native picker is parented to the requesting window. Rust accepts the picker result, validates the root, and publishes an opaque UUID with a display label and an empty operation-capability list. The adapter validates the result with Zod and normalizes errors. It keeps native paths and handles outside the renderer contract.

Rust holds one active grant and one pending picker ticket per main webview session. Selection cancellation keeps the existing grant. Successful replacement revokes the old ID. Clear requires the expected ID and invalidates in-flight replacement. Native navigation and page-start events revoke the grant and disable admission until the page finishes loading. A late picker completion cannot restore a revoked scope. The native worker opens the folder outside the state lock, and a worker join failure releases its picker ticket. The grant is in-memory and the owned handle closes on revocation or exit.

The macOS implementation opens directory components relative to descriptor handles without following symlinks. It accepts ordinary local APFS paths and filters known cloud roots, dataless entries, and broad locations. The Windows implementation walks a local fixed NTFS drive with handle-relative NT opens, rejects reparse and recall attributes, and uses owning Rust handles. API access flags and bounded UTF-16 names are checked in the Windows module. The scope authorizes the pinned directory object, including after a rename or move. Its display label may become stale. Relative access stays on the pinned directory, even if a different directory takes its former path. Replacement or revocation invalidates the previous identifiers. The picker supplies a path, which leaves a residual interval between selection and acquiring the handle. These checks are not a filesystem snapshot or a comprehensive provider detector. No filesystem content is opened by the M1.1 commands.

M1.1 adds the Tauri JavaScript invoke API, the Rust dialog plugin, Serde and UUID for narrow contracts and identifiers, rustix for macOS descriptor-relative calls, and windows-sys for the Windows handle APIs. The macOS unit tests cover grant replacement, clear during a pending picker, reload, cancellation, replay, and handle-relative lookup and replacement. The packaged macOS app selected and cleared a synthetic scope, and the development webview exercised native picker cancellation. TypeScript adapter tests cover cancellation, response shape and error normalization. The Windows FFI module and native probe tests type-checked for x64 MSVC in isolation. Running those tests requires Windows. The full app cross-check on macOS stopped at the Windows resource compiler.

The M1.1 Windows filesystem gate passed on the Windows x64 runner, including native enumeration, relative opens, directory replacement and file replacement, junction and out-of-scope rejection, handle cleanup, and the complete Tauri build. M1.2 adds bounded immediate-directory discovery. Both M1.2 CI jobs passed. The packaged macOS app listed a synthetic fixture. Interactive Windows verification and behavioral denial checks for unauthorized invokes and popups remain open.

## M1.2 discovery

`discover_device_files` lists eligible immediate regular files through the pinned root handle. `cancel_device_operation` addresses the live operation or the next sequential request on the active scope. The native session retains one worker, one bounded listing and one bit for cancellation arriving before admission. Scope replacement and revocation invalidate the IDs and signal the worker. The two-second deadline is cooperative.

Each scan examines at most 2,000 entries, returns at most 500 files, and caps the serialized response at 512 KiB. Listing IDs are regenerated on successful refresh. Metadata supplies names, optional extensions and sizes. Missing fields remain optional. Results distinguish complete, partial, truncated and cancelled scans. The React screen requests discovery explicitly and drops stale responses. No scan reads file content.

## M1.3 bounded reads and previews

`read_device_file` accepts a scope ID, listing file ID, sequential request ID, mode and byte cap. It admits at most one worker before scheduling blocking I/O, shares cancellation with discovery, and rejects stale resources. The native read is bound to the authorized directory handle and verifies file identity and metadata before and after reading. It rejects links, non-regular files, multiply linked files and changed resources. These checks detect ordinary replacement and concurrent modifications. They are not snapshot semantics. The three-second budget is cooperative and cannot force an OS call or decoder to return.

The native input cap is 8 MiB. Explicit preview requests accept PNG and JPEG signatures, limit dimensions to 4,096 pixels per axis and 8 megapixels, and use a best-effort 64 MiB decoder budget. Rust returns an encoded PNG thumbnail of at most 512 pixels per side and 2 MiB. The renderer displays a Blob URL scoped by `img-src` and revokes it on replacement, refresh, clear or unmount. No original image is rendered directly, and preview work starts only on request.

The Tauri binary response is validated as an ArrayBuffer before the adapter yields portable bytes. A temporary packaged WKWebView experiment returned the exact four synthetic bytes and a structured limit error with a three-byte cap. Array-shaped responses are rejected, including the Tauri JSON fallback. No fallback is configured. Windows WebView2 and Windows installation are unverified pending an interactive Windows host.

### M1 verification

The implementation at `0d464c96ebfd78e5eccc3344069ba0c9fb4e7053` passed [macOS ARM64 and Windows x64 CI](https://github.com/abishek1303/movroot/actions/runs/45427726548). The Windows filesystem gate executed and passed on Windows. Both jobs passed the full Rust suite and native Tauri compilation. The local macOS suite passed five TypeScript tests and ten Rust tests.

The macOS development webview rendered a generated PNG thumbnail and rejected an unsupported file with a PNG extension. The Apple Silicon DMG passed its integrity check. The app was copied from the mounted image, the image was ejected, and the copied ARM64 app launched with Vite stopped. Its packaged webview discovered the synthetic fixture, rendered a thumbnail generated from JPEG, and removed the preview on clear. The exact-byte IPC probe was run separately in a temporary packaged build. Windows interactive picker, WebView2 byte representation, installer and launch checks remain pending.

## M2 synthetic inference

The portable inference use case owns session admission, result lifetimes and cumulative estimates. App composition wires a Muse Ember adapter and native transport into the diagnostic panel. The provider adapter builds requests, validates structured responses and normalizes usage. Device discovery, file reads and previews have no path into inference. Inference output cannot trigger native actions. The [Meta API reference](docs/meta-api.md) records the wire format, diagnostics and pricing.

Rust accepts only the two bundled examples and their versioned prompt and response schema. Native transport owns the fixed HTTPS endpoint, deadlines and byte limits. macOS Keychain and Windows Credential Manager store the credential by application identity. Native credential resolution exposes only the source to the renderer and supplies the key to native transport. Debug Tauri development resolves a nonempty native `META_API_KEY`, then the repository-local `.env`, then the OS vault. Packaged builds use the vault exclusively. Environment credentials are never persisted by the resolver. One shared lease serializes credential operations with inference, and navigation revokes the current session. Request IDs scope cancellation to the active or next sequential request. The ten-dispatch process limit survives reload and credential replacement. The renderer separately stops initiating work once reported estimates reach the diagnostic spending threshold.

M2 passed lint, formatting, TypeScript type checking, the frontend build, 21 TypeScript tests and 17 macOS Rust unit tests. Two focused Rust tests also passed with the bundled asset protocol enabled. Vite denied direct access to `.env`. On macOS, the Tauri development webview resolved the configured development credential and completed one live synthetic request per modality. The [Meta API reference](docs/meta-api.md) records observed usage. The local arm64 debug bundle loaded bundled assets and displayed its normal key-entry workflow with both a repository dotenv file and a dummy process key present. Secure-store save and removal, a release-profile installer, Windows runtime behavior, and billing reconciliation remain pending.

## M3 semantic file analysis

The discovery screen accepts up to five selected IDs. An explicit local check reuses the pinned device scope, current listing, scoped reader and cancellation. Rust retains one in-memory preparation plan and returns a metadata manifest. The native confirmation lists each eligible file and the prepared data Meta will receive. It replaces unsafe display characters without changing resource identity. A two-minute review grant and a five-minute approved dispatch window bind the exact prepared content to the current window session, scope, listing, and bundled Ember analysis configuration. Each item is single-use. Clear, replacement, refreshed discovery, navigation, expiry and cancellation revoke the plan. Native code reopens and checks resource state before dispatch. These checks do not provide filesystem snapshot semantics.

PNG and JPEG are recognized by content and decoded under the 8 MiB source ceiling, 4,096 pixels per axis, 8 megapixels and a best-effort 64 MiB decoder budget. Static images retain their full frame, apply decoder-supported orientation, and are re-encoded without source metadata. Analysis images start at up to 2,560 pixels on the long edge with 2,048 and 1,600 pixel fallback targets and a 2 MiB encoded limit. M1 preview remains a separate operation. UTF-8 text, Markdown, JSON and CSV use an allowlisted suffix after byte checks, accept an optional BOM, normalize line endings and submit up to 16 KiB with original coverage and normalized byte counts. JSON is parsed locally up to 256 KiB. CSV is literal source with no dialect validation. PDF, audio, video, archives, executables, and Office documents are deferred.

TypeScript owns serial batch scheduling, Zod validation, presentation versus semantic classification, filename proposals and usage accounting. Rust owns consent, content preparation, bounded request construction and execution. There is one active provider request, with a shared native process default of 20 dispatches, a startup policy ceiling of 30, and a native rate-limit cooldown. File-analysis session estimates and provisional reserves are shown separately. The default local threshold is $0.01 and the initial provisional reserve is $0.002912. Synthetic diagnostics retain their separate estimated spending display and share the native dispatch admission.

The local macOS implementation checkpoint passed TypeScript, lint, formatting, 25 TypeScript tests, 21 Rust tests and a native release build without bundling. A fake IPC transport exercised a priced semantic result, and native synthetic fixtures exercised preparation and rejection of unapproved, replayed and stale dispatches. Comprehensive adversarial testing, live semantic output quality, screenshot readability, billing reconciliation, Windows runtime and packaged verification remain pending.

### M3 targeted local verification

The macOS development workflow discovered seven synthetic files in a temporary folder, rendered an existing image preview, prepared five supported files, and excluded a malformed PNG and a deferred PDF. The native review showed the eligible names, image re-encoding, dimensions, text excerpt coverage, provider, and charge notice. A controlled decline left the native attempt count unchanged. An earlier attempted decline sequence was ambiguous and resulted in two synthetic sends. Those sends are included in the five-dispatch total. Environment credential status and refresh worked. Save, replace, and remove remain outside this check.

All five live responses completed at Meta and provided billable token counts. Local semantic validation rejected all five in their sending builds. Field-level diagnostics identified local display bounds on tags, summary, observations, and entities. Bounded normalization now preserves a compact display for these fields. The final correction has offline regression coverage. A development hot update also reset renderer request sequencing and caused a confirmed local rejection; restarting the development app restored sequencing for subsequent checks. The measured usage and cost are recorded in the [Meta API reference](docs/meta-api.md#m3-file-analysis).

The fake transport checks cover no dispatch before approval, after decline or clear, or on replay. Batch tests cover isolation, queued cancellation, accounting on invalid output, and ambiguity. Live screenshot interpretation and source-grounded semantic results require a follow-up before M3.1. Windows, installer behavior, release credential isolation, and provider billing reconciliation remain outside this run.

### M3 staged live retest

A clean development restart and controlled native decline preserved 20 remaining dispatches and zero reservations. The receipt, Markdown, procedural JPEG, and CSV returned useful validated results. On the receipt, the model read the synthetic order ID, date and time, and total. Earlier results remained visible after the second batch, and the long-text failure left the subsequent CSV result usable. All five attempts completed at Meta and reconciled locally for an estimated $0.001555900. [Staged measurements and semantic review](docs/meta-api.md#m3-staged-live-retest)

Sanitized response diagnostics now report normalization by field name. The final correction preserves long and multiple uncertainty notes, deduplicates sensitivity flags and drops oversized filename proposals. Structural checks still reject invalid types, missing fields and unsupported enum values. The earlier Markdown, JPEG, and CSV failures came from local display limits, as did the staged long-text rejection. The exact validation fields for the previous receipt and long-text responses were never captured. No wire schema, prompt or generation setting changed. Hold M3.1 until live verification confirms the corrected long-text path and its caveats.

### Final M3 targeted validation checkpoint

On November 25, 2026, one native-approved macOS development dispatch validated the long-text fixture. Combined with the four useful results from the staged run, this completes M3's targeted functional verification. The long-text result recognized the log and its repeated instruction, expressed uncertainty about the excerpt, and retained the original filename extension. Usage reconciled locally for an estimated $0.000488300. No provider configuration changed. [Checkpoint measurements](docs/meta-api.md#final-m3-long-text-checkpoint)

Semantic response structure is validated independently from processing limits and presentation. The app preserves accepted prose and lists, with expandable previews for ordinary long fields. Uncertainty and sensitivity remain visible in full, with duplicate sensitivity labels collapsed. Native submission metadata supplies source and prepared byte counts, original and transmitted dimensions, and preparation transformations. The UI separates this metadata from labeled model interpretations, including any contradictory coverage statements, without rewriting the model's prose.

Targeted readiness supports M3.1 planning. Windows and packaged verification, credential lifecycle and release isolation, provider billing reconciliation, and comprehensive adversarial and semantic-quality testing remain separate.

### M3.1 original-byte ingestion experiment

Native-approved bare base64 worked for the synthetic PNG, JPEG, and one-page PDF. The PDF result identified both known text and graphical content without local extraction. Bare Markdown was rejected and the same bytes succeeded as a typed `text/plain` inline file. The generic `application/octet-stream` data URL was rejected for the PNG. The seven-dispatch experiment completed in one session with consent and usage reserves intact. [Probe measurements and accounting](docs/meta-api.md#m31-synthetic-original-file-probes)

For production, prefer original-byte submission for supported images and bounded PDFs when local policy and explicit consent allow it. Use content evidence rather than extensions when admission depends on type. Decode text as bounded UTF-8 and send it as `input_text`, keeping parsing out of the semantic path unless a product requirement needs it. Delegate PDF extraction to the provider and disclose the difference between submitted bytes and verified page coverage. Retain local preparation for privacy, safety, compatibility, or resource limits. A change of representation requires fresh consent and a separately accounted request. Model sensitivity flags are advisory. Native privacy controls apply independently. The production refactor has not started.

### M3.1 production ingestion

Production uses one native file plan and three representations. PNG and JPEG default to locally prepared media. The user can select original images before preparing the plan. Original images require supported byte signatures, bounded decoder headers and dimensions, a file terminator, and a 2 MiB maximum. Meta decodes the original payload. Unsupported image formats and animation remain outside the initial policy. Files with other names can be analyzed as bounded UTF-8 text if their bytes pass the text checks. Text ingestion has no required suffix allowlist or JSON parse. Text label hints are derived from suffixes only after admission.

PDF uses bare original bytes through the same provider adapter. Native admission accepts a conservative classic single-subsection cross-reference envelope with at most 64 entries and 256 KiB of source bytes. Encryption markers, escaped names, incremental or hybrid cross-reference indicators, and object streams are excluded. The checks do not validate the page tree, render, decompress, or extract local PDF content. Provider-side parsing can still reject malformed objects. The manifest states that all approved bytes will be submitted and that PDF page coverage is uncertain. The PDF in-flight reserve is $0.006 and retains the existing accounting rules for unresolved usage. It is a planning allowance rather than a billing ceiling.

The native consent grant covers the exact bytes and representation, with a metadata disclosure for original submissions. Changing image mode invalidates any prepared review. Model sensitivity flags stay advisory. Five files per batch and sequential inference remain in place. The synthetic-only selector and native probe branches were removed. Findings and cumulative experimental spend and reserves remain in the Meta API reference.

Offline macOS verification passed 25 Rust and 30 TypeScript tests, type checking, lint, formatting, the frontend production build, and the native release check. The release check reported the existing unused development-only dotenv dependency warning. Broader PDF coverage and Windows runtime behavior remain unverified.

### M3.1.5 Slice 1 desktop workflow

The application shell presents Organize and History as local views. The Organize subtree stays mounted when hidden so its existing discovery and analysis owners retain pending operations, results, and cancellation handles. The composition root retains the file-analysis workflow and cumulative usage across folder and tab changes. Native picker approval starts bounded local discovery. File preparation and native consent remain separate from discovery. Review projects validated results over immediate discovered files using a replaceable category mapping and supports inspection only. History has an empty state until durable operation records exist. The shell uses semantic CSS tokens and system appearance with a Lavender accent. Appearance customization, animation, discovery contract changes, and batch scaling are deferred.

Slice 1 verification passed lint, formatting, TypeScript, the production frontend build, 32 Vitest tests, Rust formatting, 25 macOS Rust tests, and the native release-profile check with the custom protocol enabled. The native release check reported the existing unused `dotenvy` warning. An isolated headless browser used fake Tauri responses to exercise tab switches during discovery, local preparation, and inference, declined consent with zero dispatches, and verified the current and proposed review views. Interactive native picker and packaged UI checks on macOS and Windows remain open for this slice.

### M3.1.5 Slice 2 review, appearance, and settings

Review keeps session-local include/exclude choices and destination/name edits keyed by the discovery file ID. The same immutable listing feeds both views. Current shows the original listing, while Proposed projects only included drafts that pass local validation. Selection follows logical folder membership, including collapsed descendants. Blocked, excluded, failed, and unresolved files keep their original location. The category mapper is replaceable. Destination changes are limited to the original folder and available draft categories. Collision checks are conservative and limited to discovered names and draft destinations. The native image preview remains a scoped read of the original file. The review has no execution capability.

Appearance uses versioned, validated webview storage for mode, accent, and reduced motion. CSS resolves system settings and exposes semantic color and motion tokens. Opening either header control leaves the Organize session mounted. Settings initializes provider controls when first opened, and closing it preserves diagnostic state while clearing unsaved credential input. Provider admission and cancellation remain native.

Verification passed 40 Vitest tests, 25 macOS Rust tests, lint, formatting, TypeScript, the production frontend build, Rust formatting, and the native release-profile check. The release-profile check reported the existing unused `dotenvy` warning. The fake-provider browser smoke test verified tab continuity, consent decline, live appearance updates and opening Settings during inference, draft validation and projection, focus restoration, and contrast checks for all 12 light/dark accent combinations. Isolated Chrome keyboard checks exercised Tab, Enter, Space, Page Down, and Escape, and live system appearance and motion changes. Packaged WKWebView and WebView2 checks remain open.

To run the standalone browser smoke test, serve this checkout with `npm run dev -- --port 5174` and open `/tests/slice2-browser.html` on that server. The fixture uses in-memory preferences and installs a fake Tauri bridge before loading Movroot. The page title reports the result.

### M3.1.5 Slice 3 motion

The renderer uses pinned GSAP and its React integration for discovery and analysis SVG artwork. The initial folder-selection view remains static. Discovery shows an indeterminate state while the existing scan is pending and reveals a bounded sample from the settled listing. Analysis observes the existing per-file lifecycle callback. Only validated, mapped results appear as destinations, using the same default category mapping as review. Counts, accounting, cancellation, and navigation remain driven by the workflow.

The analysis scene uses eight reusable SVG file glyphs and a one-frame buffer that keeps the latest event per file. The scene drops surplus events when its glyphs are busy. It renders up to five destination slots and groups overflow visually. MotionPath uses shared SVG viewBox coordinates. Review uses a short Flip transition into the existing draft tree. Tab visibility, reduced motion, cancellation, and cleanup release pending visual work without cancelling analysis. Returning to Organize restores the current scene from the results. Animation never gates progress or review.

Verification passed TypeScript, lint, formatting, the production frontend build, 44 Vitest tests, Rust formatting, 25 macOS Rust tests, the native release-profile check, and the isolated macOS Tauri release build. The existing unused `dotenvy` warning remains in the native release check. The standalone fake-provider browser fixture also exercised empty, cancelled, and partial discovery, analysis cancellation and partial failure, consent decline, appearance changes, tab suspension, accounting, and the Flip handoff. Isolated Chromium checks covered resize, theme and motion settings, keyboard navigation, and scrolling. Run the animated portion of the fixture with system motion enabled. No live inference was used.

The isolated build also produced a macOS `Movroot.app` bundle. A separate nonpersistent WKWebView loaded the fake-provider fixture with the production CSP and reached analysis. The background WebKit view reported zero animation frames, so that check did not exercise the GSAP timelines. Installed-app motion on macOS and Windows/WebView2 runtime coverage remain open.

### M3.1.5 final desktop refinement

The Organize view displays the listing count and an extension-based breakdown once. A listing that fits the batch cap defaults to all candidates, and larger listings require a file selection. The primary action prepares the selection and then opens the existing native consent dialog, which shows the actual submission representation. Eligibility still comes from native preparation. The existing budget and provider admission checks remain in the dispatch path.

Start over confirms when there is active work or a populated listing, requests cancellation, waits for the existing operation to settle, and clears the native scope before dropping the folder, manifest, and draft view. A clear failure leaves the folder available for retry. The workflow instance retains cumulative estimates, unresolved reserves, and dispatch restrictions across resets. The confirmation and sticky header remain available independently of the analysis visualization.

Appearance migrates the stored version 1 accent names to the six version 2 presets while preserving mode and motion settings. CSS owns simple press, disclosure, and color transitions. Scoped GSAP effects animate the tab indicator, popover entrance, and stage changes. Settings reports configured credentials separately from a successful diagnostic. Development environment credentials remain authoritative, and the UI offers vault editing only when the vault is the effective source or no key is configured.

TypeScript, lint, formatting, 45 Vitest tests, 25 macOS Rust tests, the production frontend build, native release check, and release application bundling passed. The existing release-profile unused `dotenvy` warning remains. The isolated foreground macOS package opened the real picker, discovered two synthetic files, preselected both, and presented native submission coverage. Declining consent returned to Analyze, and Start over returned focus to Choose folder. A separate foreground WKWebView with production CSP and fake provider replies verified GSAP playback, twelve theme combinations, reduced motion, review, credential editing, and reset after review, during discovery, during preparation, and during inference. It confirmed that in-flight cancellation settles before scope clearing and dispatched reservations survive a reset. Chromium automation also exercised resizing, keyboard focus, scrolling, and appearance controls. Windows runtime and live credential writes remain unverified. The browser fixture's `?reset` option runs the extended reset and credential scenarios.

### M3.1.5 visual polish and analysis recovery

The renderer checks the effective credential through the existing status command before preparing a manifest. A missing key opens the Settings recovery path without preparation, approval, or dispatch. The native approval dialog remains the trusted user action. A renderer-only button or IPC flag cannot replace it under the current trust model. A future single-action design could prepare locally and put a manifest-aware Analyze control in trusted native UI, issuing the current one-use approval only from that control.

The active view measures settled work and reports successful, failed, skipped, cancelled, and processing counts separately. Settlement stops the scene and replaces the progress bar with the result summary. Retry uses only retryable file IDs from the last batch and preserves earlier results and accounting. Discovery and analysis share gradient SVG glyphs, with the same eight motion slots and per-frame coalescing. Appearance separates dark action fills with white labels from brighter artwork tokens.

Type checking, lint, formatting, 45 Vitest tests, 25 Rust tests, production frontend build, native release check, and isolated macOS app bundling passed. Foreground WKWebView under the production CSP verified all twelve theme combinations, motion, missing-key preflight without dispatch, native-approval IPC flow with fake replies, cancellation, retained reserves, retry selection, full and partial completion, and read-only review. The packaged macOS app picked four local synthetic files, showed the correct type breakdown, and opened Settings from its real missing-key state without dispatch. Windows runtime remains unverified. Vite reported a roughly 504 kB minified application chunk, and the existing native release-profile `dotenvy` warning remains.

### Discover, Analyze, Organize presentation

Discover presents the native listing, known aggregate size, format distribution, and selectable file browser. Analyze begins after native approval, keeps a stable eligible-batch list, and distinguishes validated success from settled work. Its category filters reuse the existing classification mapping. Organize renders only the projected destination tree, with original names and locations in the inspector. Counts for moves and renames overlap where appropriate. All proposal changes remain read-only.

The three stages share a filesystem viewport and search controls. File lists render at most 80 leaves per page, format and category breakdowns show at most six groups before overflow, and image previews remain explicit native reads. Folder selection in the proposal uses full descendants across filtered and paged views. GSAP animates stage changes, distribution updates, disclosures, and the proposal handoff. Numeric totals remain driven by real state. The renderer uses the existing native picker, consent, cancellation, and provider adapters with the same processing caps.

Type checking, lint, formatting, 45 Vitest tests, 25 Rust tests, frontend build, native release check, and isolated macOS application bundling passed. Foreground macOS WKWebView with production CSP and fake provider replies verified 500 synthetic discovery entries, the 80-row page cap, eight format groups, format and category filters, contextual preview, dock bounds at 920 × 720 and 620 × 580, cancellation and retry, appearance, and draft editing in the proposed-only tree. The macOS app bundle was built separately. Windows runtime remains unverified. The existing release-profile `dotenvy` warning and Vite's 500 kB chunk warning remain.

Discover now keeps folder actions in an overflow popover. Its action group sits in a reserved row below the independently scrolling file list. Budget, original-image handling, and usage estimates are available through the Analysis options icon. Native approval remains the point where the exact submission and potential charges are disclosed. Foreground WebKit with fake provider responses verified the compact layout, Escape focus restoration, and the existing three-stage workflow.

### Analyze authorization

Analyze starts local preparation with a snapshot of the selected file IDs, image representation, and session budget. Selection and submission settings are locked until the attempt settles. Each attempt gets a new native plan. Replacement, cancellation, scope changes, and expiry invalidate the old plan. The native preparation, approval, and dispatch gates continue to bind the session and scope, and dispatch accepts only the native-held representation for a claimable item. Budget reservations and accounting remain in the existing application workflow.

The first eligible submission requires a native disclosure about Meta processing and potential charges. Rust stores a versioned acknowledgment for prepared images and normalized text in the app configuration directory. Missing, outdated, unreadable, and corrupt records require the disclosure again. Rust determines sensitivity from actual prepared content. Original images and PDFs still require concise native batch consent even after first use. The image preference persists separately in local webview settings and grants no permission to send originals. Analysis options explains the representations and shows the latest prepared details. Discovery does not prepare or send content.

The standing acknowledgment delegates the ordinary Analyze action to the renderer. Rust can validate the plan and the scope but cannot attest to a physical click on a webview button. A compromised renderer could request ordinary processing inside an active user-picked scope after acknowledgment, within the existing native admission limits. Native consent remains mandatory for original content. The acknowledgment version must change if the provider or the sensitivity of the ordinary representations changes.

Offline verification passed 45 TypeScript tests, 27 macOS Rust tests, lint, TypeScript checking, and the frontend production build. The fake IPC path verified plan binding and usage accounting. Native tests covered acknowledgment storage, sensitive representation confirmation policy, expiry, and stale-scope rejection. Native dialog interaction and Windows runtime were not exercised.

### Analyze visual refinement

Analyze uses the Discover scroll shell and reserved action row. Settled-file progress drives the ring independently of animation. Validated results feed the existing category mapping, with up to three ranked cards and an overflow popover. Category display updates coalesce at 100 ms while motion is enabled. The shared file browser retains its bounded page size, uses viewport-aware status animations, and requests image previews through the existing scoped native read when the user opens a preview.

The file classification request now includes a nullable semantic icon suggestion in its strict response schema. The application accepts legacy classifications and drops malformed or unrecognized suggestions. A curated set of statically imported Lucide icons maps identifiers to artwork. Category-level voting with deterministic ties resolves inconsistent hints, and the application supplies fallback icons and colors. The submission, provider admission, and accounting paths are unchanged.

Verification passed 47 TypeScript tests, including a 10,000-item category ranking case, and 27 macOS Rust tests, lint, formatting, type checking, and the production frontend build. A foreground macOS WKWebView with production CSP and fake IPC verified running and completed Analyze states, category filtering, summary disclosure, reduced motion, and the extended regression flow with 500 discovery entries. Packaged app, Windows runtime, and live provider acceptance of the updated schema were not exercised.

Analyze category cards use the validated semantic type, normalized for case and spacing. The organization mapping continues to use presentation and uncertainty, so a file can have a semantic category while remaining at its source in the proposal. A successful result without a usable semantic type remains filterable as Unclassified and does not contribute to category rankings. The existing classification prompt asks the model to match its icon hint to the semantic type.

## M3.2 SQLite persistence

A Rust-owned worker opens a bundled SQLite database in the platform-local application data directory. It holds an exclusive sibling lock and serializes repository work through a bounded queue. The store uses rollback journaling, EXTRA synchronization, foreign keys, an application ID, and transactional schema versions. Startup recovery interrupts unfinished work while preserving staged results and accounting. Native commands expose scoped operations and keep SQL, native identities, and credentials out of the renderer.

The catalog distinguishes the workspace root, file object, and immutable file revision. The existing native picker and APFS/NTFS admission rules remain the source of filesystem authority. Discovery reconciles observed entries in one transaction and infers absence only after a complete scan. Native listing pages carry ephemeral IDs under the live scope. Discovery is bounded to 10,000 returned files, 40,000 examined entries, and a ten-second cooperative deadline. The adapter assembles pages of at most 256 files for the existing view.

The portable analysis controller owns batch preparation, consent sequencing, retry progression, and cache hydration. Native plans continue to use the device state lock for grant and plan checks. A native plan binds ledger items to approved file revisions before dispatch. The persistence service owns transactions and recovery. Cache lookup selects the current provider, model, schema, pipeline revision, and representation. Rust hashes source bytes through the existing scoped reader before reuse and before dispatch. TypeScript validates semantic data with Zod. Rust stages the provider-originated object with usage settlement. Publication uses an opaque receipt and rechecks the active scope, source digest, and database revision. Raw provider envelopes and file bytes are transient.

Paid file analysis requires the store. Native reservation and settlement are authoritative, and the renderer displays an aggregate of the ledger. The per-process budget uses current-process estimates and unresolved reserves carried across process restarts. Existing native consent, cap, cooldown, and synthetic diagnostic behavior remain in use. Existing filesystem mutation restrictions continue to apply.

The local macOS storage tests exercised reopening, migration refusal, reservation recovery, competing budget admission, duplicate settlement, and process exit after provider-result staging. In a standalone SQLite fixture, reconciling 10,000 entries took about 357 ms. Querying 3,000 compatible result references took about 61 ms. The SQLite fixture with both sets of records occupied about 15.4 MB. Those measurements exclude UI rendering, IPC hydration, and hashing real files. The macOS native suite also exercised metadata enumeration and paging with 10,000 on-disk files. Windows target checking on macOS could not compile the Windows C dependencies without the MSVC SDK. Windows CI and an installed Windows run remain open for this working-tree change.

The macOS Rust suite passed 40 tests, including subprocess checks before reservation, after reservation, after staging, and after publication. A native coordinator test used a fake provider to modify a file during inference and verified that the staged reply could not pass current-source verification while the estimate remained recorded. SQLite disk-full injection rolled back an uncommitted write. The frontend passed 51 tests, type checking, lint, formatting, production bundling, and the extended fake-provider browser fixture in headless Chromium with normal animation timing. The ad-hoc signed macOS app bundled and an isolated copy launched from its local webview. The isolated database reported version 1 and passed SQLite quick check.

### Packaged macOS acceptance

An ad-hoc signed acceptance bundle ran in a separate application-data directory. Its temporary source copy replaced outbound provider calls at build time and returned deterministic replies. The normal production source and bundle have no fake-provider switch. Native picker and consent selected and analyzed three synthetic files. SQLite recorded three publications and one completed run. After process termination, the same folder was selected in the native picker with the test credential disabled. Organize showed all three files, and the fake provider's dispatch counter stayed at three.

After changing the fixture, the catalog retained both the edited file's and renamed file's object IDs, advanced their revisions, tombstoned the removed file, and recorded the added file as new. The rename advanced the revision because APFS changed the native stamp, even though the bytes were identical. The old publication stayed in history. A second batch published three results before a fourth fake request was interrupted by process termination. Reopening recovered those three results, recorded the interrupted run, and preserved the fourth request's 2,912,000-nanodollar outstanding reserve.

The benchmark used seeded, valid result rows for 100, 1,000, and 3,000 local text files, each about 4–9 KB. The isolated bundle automated folder selection for timing while retaining native root opening, discovery, reconciliation, digest checks, IPC, and React rendering. Figures are medians of three trials. Render milestones are measured from the start of the native discovery request. The visible milestone is the first render that has received at least one list page of restored results, or all results if there are fewer. Cache IPC time includes native repository, verification, scheduling, and serialization work. RSS measures the main app process and excludes separate WebKit child processes.

| Files | Native discovery | First verified IPC result | First restored render | Visible milestone | All results rendered | Cache IPC total | Native hash work | Cache calls | Peak RSS |
| ----: | ---------------: | ------------------------: | --------------------: | ----------------: | -------------------: | --------------: | ---------------: | ----------: | -------: |
|   100 |             7 ms |                     71 ms |                105 ms |            123 ms |               123 ms |           49 ms |            11 ms |           7 |  106 MiB |
| 1,000 |            28 ms |                    107 ms |                138 ms |            195 ms |               657 ms |          508 ms |           173 ms |          63 |  106 MiB |
| 3,000 |            59 ms |                    167 ms |                223 ms |            285 ms |             1,918 ms |        1,679 ms |           553 ms |         188 |  109 MiB |

A four-file page baseline used 750 cache IPC calls for 3,000 results and completed in about 2.1 seconds. Verification now permits up to 16 files per page, subject to 32 MiB of native read allowance and the existing 512 KiB response cap. This reduced the page count to 188. The three 3,000-file runs took 1.70–2.06 seconds. These samples show a reduction in IPC crossings. They do not establish an equivalent reduction in wall time. An adapter regression test verifies that early native page stops advance the cursor by the number actually examined.

In a separate 3,000-file run, Settings opened in 16 ms while hydration was active. Start over returned to Choose folder 24 ms after confirmation, and no stale review reappeared. During fake inference, the progress ring entered its running state with active animations, then switched to cancelled and returned to Choose folder via Start over. These timing trials did not cover image-heavy folders, cold filesystem caches, or isolated WebKit memory. Windows compilation and runtime acceptance remain pending.

### M3.2.1 Workspace and Scan History

Migration 2 records accepted discovery runs and file membership in the catalog reconciliation transaction. Each membership preserves the displayed filename and size and references an existing file revision. Complete, partial, and truncated scans record their counts, while cancelled or failed scans before acceptance leave no snapshot. Migration preserves the existing catalog and analysis history and creates no historical scans for previous listings.

History reads the local SQLite catalog independently of a live folder grant or credential. It uses scoped query types and 25-row cursor pages. File summaries refer to published results for the recorded revision. Analysis runs show outcomes and recorded cost estimates and reserves. New run items capture their displayed names. Older analysis items show their catalog names and label that fallback. Reopening starts a new native folder picker without treating historical IDs or labels as authorization.

### M3.3 ledger groundwork

Schema 3 preserves run row IDs and adds nullable parent-run and cache-result provenance. Its migration keeps legacy reservations outstanding because the previous transport path could have sent them. File analysis now commits a possible-send marker before transport. Startup releases v3 reservations that never reached that marker and retains marked attempts with unknown usage. Connection-local SQLite aggregates track outstanding reserves and reconciled estimates transactionally with the durable ledger.

The macOS Rust suite passed 41 tests, including concurrent budget admission, duplicate send marking, legacy migration and crashes before and after the marker. The current application still uses the five-file serial dispatch flow. The scalable scheduler, run IPC and explicit continuation in the M3.3 plan remain open.

The current file-analysis route now requires a new native confirmation for each paid batch, including standard files. Native transport checks the full source digest again before marking the attempt as potentially sent. File and diagnostic requests share 500 ms minimum start spacing under the existing serial lease. A later rate-limit response can extend an active cooldown. The native consent and timing changes are covered by offline tests.

### M3.3 native analysis execution

Analyze now starts a listing-bound native run. The main window can supply selected opaque IDs, a budget preset, image mode, and optional History and paid-retry intent. Rust preflights the cohort and owns native consent, preparation, paced admission, digest verification, ledger settlement, and drain. The old per-file paid IPC and renderer serial loop have been removed. Diagnostics retain their independent dispatch cap and share provider pacing and cooldown.

The run holds up to eight active file jobs, with two preparation/read slots, one image operation, one encoder, and up to four dispatch slots. The writer serializes reservations and records the possible-send marker before transport admission. TypeScript polls compact progress, validates staged candidates and sends receipt verdicts. A verified publication advances visible success. The History picker path matches native catalog identity and confirms digest and representation before reusing a result or authorizing a new child run.

Implementation verification and remaining differences from the approved design are recorded in the [M3.3 plan](docs/m3.3-scalable-inference-plan.md).

## M4 semantic organization

Organize now opens a scoped Current and Proposed review. Generate reads digest-verified, published analyses from the active discovery snapshot, holds flagged or excluded files locally, and asks for native consent before sending compact semantic evidence. Rust selects direct, census, or sharded reasoning from the encoded request and output budgets. Larger runs use one taxonomy and bounded assignment batches. Organization shares the Analyze credential lease, governor, fixed Responses client, SQLite ledger, and possibly-sent and settlement rules. It has its own dependency orchestration. Native code validates the model response and references, then receives a Zod verdict against the exact staged candidate before publication. No provider result can edit the filesystem.

Plans persist original model intent and user choices separately. Users can retain original names, accept or reject suggestions, add destination folders, and explicitly bind an existing directory. Native destination checks use the live granted root and reverify source revisions and digests. Approval rechecks the exact saved validation before writing the immutable `ApprovedOrganizationPlanV1` and its digest. The payload has stable file revisions and relative destination components plus native identity or absence preconditions. M5 will need its own execution authorization and current-resource checks.

History pages organization runs and proposal members. Reopen and Continue require the native picker. Continue checks matching member and projection fingerprints, revalidates saved candidates under the child run, and reuses exact request hashes. The native prompt discloses potentially billable retries when new work is needed. Restart performs no external inference. Incremental generation freezes still-compatible accepted and rejected decisions and preserves folder identities. Fresh generation is available when evidence changes.

Implementation differences from the [M4 plan](docs/m4-semantic-organization-plan.md) include a combined start and native consent command with scoped receipt polling, an unpaged live plan overlay, and a single native consent choice for potentially billable retries. History remains paged. Existing directories are resolved through exact user-selected paths. The Current tree displays immediate discovered files, and destination checks probe only named targets. Organization does not list directory contents. This implementation uses the already resolved ICU normalizer with conservative case comparison because the planned normalization crates were unavailable in the local registry cache.

Offline verification on macOS ARM64 passed 56 TypeScript tests and 51 Rust tests, plus type checking, lint, formatting, frontend production build and native release compilation without bundling. The focused native fake-provider test covers staged result validation, publication, edit and saved approval. A pure planning test checks that the sharded graph covers all 10,000 eligible references. These checks do not establish model quality, performance, or Windows runtime behavior. Packaged acceptance, end-to-end testing, benchmarking and live-provider evaluation remain deferred until after M5.

## M5 filesystem execution

Organize applies an immutable `ApprovedOrganizationPlanV1` through separate native confirmation. The same executor creates approved directories, moves and renames files among the workspace root and verified nested directories, and reverses eligible file changes through Organize or History. The renderer supplies only opaque plan, scope, file, and execution identifiers. The native lease and SQLite persist authority and intent independently, and execution uses no inference.

Schema 5 records runs, directory and file steps, armed intent, durable observations, and inverse lineage. Schema 6 exposes verified relocation links to the analysis cache. Schema 7 indexes completed directory dependencies. Directory creation is exclusive, recorded before the syscall, and settled individually before a dependent move is armed. Up to 16 independent file intents commit together, filesystem mutations run serially, and observed outcomes settle together with file revisions and catalog changes. Cancellation admits no further syscalls after the stop check and drains admitted work. A failed settlement stops mutation. A crash can leave an armed group, which recovery inspects without replaying it.

macOS checks the APFS exclusive-rename capability, opens directory components without following symlinks, and uses the approved root-relative Darwin rename flags. It uses descriptor-relative exclusive mkdir and re-walks the parent around mutation. Windows uses handle-relative directory opens and creates, excludes reparse and recall resources, and renames an opened file with replacement disabled. Persisted parent proofs bind tracked locations to native volume and directory identities. The existing filesystem restrictions still exclude cross-volume moves, alias and case-only renames, replacement, directory moves, and cyclic dependencies. Darwin cannot compare the source inode or checked destination-directory identity atomically in the rename syscall. The documented source and parent races remain, including reparenting around mkdir. Contradictory observations stop mutation and remain unresolved.

Discovery verifies tracked paths recorded by settlement after a new picker grant. It does not scan unrelated nested files. Root and nested observations share stable object identities, and a missing directory or changed directory identity never authorizes its replacement. Settlement appends revisions and exposes the original result only when content and preparation remain compatible. Subsequent proposals retain verified accepted placements and bind previously created folders only while their recorded identity still matches. Current and Proposed show nested locations, and the inspector can bind a file's current directory as a destination.

Undo follows current verified file heads and recorded parent proofs in reverse Apply order. It retains all directories. An interrupted rename can settle from matching identity and digest at the intended location with source absence proved. A directory found after an unsettled mkdir has uncertain provenance and is never adopted. Recovered file effects without a verified immediate post-state do not grant a new Undo head. History lists verified operations separately from unresolved effects and routes rechecks, explicit closure, and Undo through the matching-root picker.

Implementation details that differ from the [M5 plan](docs/m5-filesystem-execution-plan.md) include a direct IPC response for explicit reconciliation. Pending effects fence their source object and overlapping relative paths. Excessive pending rows conservatively block admission. Directory prerequisites are prepared for the next bounded group. A cancelled run can therefore leave an empty folder for a move in that group that never started. Comprehensive packaged acceptance, desktop automation, Windows runtime acceptance, full 10,000-file filesystem benchmarks, and live-provider evaluation remain deferred.

Implementation-stage verification passed 63 Rust tests and 56 TypeScript tests. Isolated APFS fixtures cover hierarchy creation, nested move and rename, fresh-picker rediscovery, symlink substitution rejection, cancelled syscall admission, retained directories on Undo, and reconciliation of an unsettled nested inverse and mkdir. A separate SQLite fixture queues 10,000 file steps and checks rollback of a failed 16-step intent transaction. The Windows filesystem module type-checked against the MSVC target in isolation. A whole-app Windows build requires SDK headers unavailable on the macOS host.

## M6.1 acceptance remediation

Migration 0008 rebuilds the constrained organization stage table before startup recovery. The durable kinds for new writes are Direct, Evidence, Taxonomy and Assign. Census and Consolidate remain readable as historical stored values. The rebuild preserves stage and attempt identities, the dependent owner view, and ledger initialization. Policy, consent, request fingerprints and proposal approvals keep their existing contracts.

Organization returns bounded validation categories for wire shape, folder graphs, assignments and renderer rejection. It continues to settle reported usage even when the proposal fails validation. Ember envelope handling accepts existing supported variations such as commentary and split final text. Proposal identity, topology and privacy rules remain strict. The manual Direct rejection remains undiagnosed at the individual-rule level because its response was discarded.

Analyze presentation uses typed native exclusions and reports restored and newly analyzed results separately from unsupported or unresolved work. The History picker checks the disclosed opaque workspace association before attaching a historical action to the view. Native scope and execution checks remain authoritative. Shared popover dismissal follows the item's action, and the review dock uses normal flow to keep rows clear.

Implementation tests cover populated migration and rollback with bundled SQLite, receipt-bound Direct and 320-member census and 1,600-member sharded publication, exact checkpoint continuation after reopening the store without another attempt, repeat recovery, Ember-shaped Direct input and output constraints, usage settlement on an invalid assignment, and cached-only summary counts. The full process-exit continuation combinations, broader filesystem and inference fault matrix, packaged focus and layout, Windows runtime, and full performance measurements remain open. See the [M6.1 acceptance remediation plan](docs/m6.1-acceptance-remediation-plan.md).

Offline verification used the pinned toolchains. The suites passed 57 TypeScript and 68 Rust tests. Formatting, lint, type checking, locked offline installation, frontend production build and the macOS ARM64 release build without bundling passed. Vite reported a chunk above 500 kB. The build used an isolated source copy with dotenv inputs excluded.

## M6.1 workflow simplification

The shared file browser uses visible search and filters. Discover displays a compact folder context and paginates the selected listing without changing its selected IDs. Discover keeps the file-type distribution and uses a short GSAP reveal on the existing file rows. Analyze projects bounded native progress packets as batches into the restored radial meter, category cards and viewport-aware status marks. The scrollable stage body and shared in-flow action footer use separate layout rows. The footer holds folder navigation and the stage action. Analyze and Organize entry points disclose possible AI charges in a modal. At compact widths the Analyze meter sits above a swipeable category row. Organize opens the saved draft or generates a proposal on entry. Complete is its sole footer action. It accepts eligible pending suggestions when present and submits the resulting revision for native validation and execution. The proposed tree retains revision-bound preflight issues beside it. History searches the scoped catalog before pagination and reloads when opened or when execution settles.

React actions use existing Tauri IPC adapters. Regular Analyze, Organize, Finalize and Undo use scoped commands without follow-up approval dialogs. The main window capability remains explicit and the packaged CSP stays restrictive. File preview IPC returns native-generated images only. A compromised renderer can invoke its available commands within a live scope and native limits. The local-first threat model assumes a functioning, uncompromised OS. The native picker and unresolved recovery review remain in place.

The latest published workspace plan is the only editable draft. Regeneration replaces it on successful publication, with older plans retained in History. Finalize uses the mutation lease during validation and execution. New approval and the exact checked batch are admitted in one SQLite transaction. Preflight failures leave the draft editable. Exclusion repairs change only the selected decisions and revision. Rescan refreshes the listing and flags stale members without rebinding saved source versions or starting inference. The existing executor rechecks source and destination facts before each mutation and retains durable Undo and recovery records. Apply completion and the History refresh do not wait on another scan.

The intended workflow and regression scope are recorded in the [M6.1 implementation plan](docs/m6.1-ui-simplification-plan.md). Packaged acceptance, Windows runtime, and ceiling-scale rediscovery and Undo remain separate follow-up work.

Offline verification on macOS ARM64 passed 57 TypeScript tests, 68 Rust tests, type checking, ESLint, Prettier, Rust formatting, the production frontend build, and native release compilation without bundling. Synthetic native fixtures cover successful fresh-draft Finalize, collision and stale-revision rejection, repair rollback, preservation of another placement’s edits, scoped literal History search, and existing Undo/recovery paths. A separate headless fake-IPC smoke check exercised a 500-file Discover listing at 800 × 600, including pagination, search beyond the first page, and selection retained outside a filter. The proposal tree groups a page of matching files under their folders. Per-folder pagination and the full desktop accessibility and responsive audit are still pending. The older slice-two browser harness still references the previous UI.

Visual restoration passed type checking, lint, formatting, 57 frontend unit tests and the frontend production build. Synthetic component screenshots cover Choose Folder, Discover, Analyze in progress and complete, and Organize at 800 × 600 or 630 × 580. The pass did not run an end-to-end or packaged workflow.

### Settings and shared folder explorer

Settings uses the main content area. The workspace stays mounted, so returning from Settings retains the active stage, selection, analysis and draft. The existing credential IPC exposes status and accepts replacements through the secure store. The show control applies to the replacement input. Saved and development-managed keys remain inaccessible to the renderer. Provider diagnostics are available in development via `?diagnostics`. The normal Settings screen exposes provider credentials and appearance. Existing image preferences, internal budgets and native enforcement still govern analysis. Budget stops offer contextual recovery in the workflow.

Discover and Organize share one keyboard-navigable explorer. Search evaluates the complete available listing or proposal before the explorer flattens expanded branches. The scroll viewport mounts a small range of rows and uses the same structure for both stages. Discover's header checkbox operates on matching files, and a folder checkbox operates on its eligible descendants even when collapsed or filtered. Organize groups both unchanged files and proposed placements by their displayed destinations. The preview shows pending moves in proposed locations only when Complete will accept that pending batch. A failed generation with no draft shows a status message without a tree or search. Analyze keeps its visual summary and paginates the filtered flat collection at 25 rows. History retains native cursor pagination.

The `invalidFolderGraph` response comes from native validation of the direct or taxonomy proposal. It covers invalid names, aliases, references, duplicates, hierarchy depth and folder-count limits. The code alone does not identify which condition the original response violated. Validation and provider integration are unchanged.

This refinement passed frontend unit tests, type checking, lint, formatting and the production frontend build on macOS ARM64. The fake-IPC browser harness was updated for 10,000 synthetic files, collapsed-folder search, keyboard navigation and Settings state retention. Runtime execution and screenshot capture were deferred at the user's request.

### Visual consistency and proposal diagnostics

Discover and Organize use alphabetical folder-first ordering in their shared bounded explorer. Discover's distribution shows the three most common types and groups remaining types in an interactive Others control. Analyze and History use the same collection search and pagination controls. History keeps its native cursors. Settings uses responsive rows and retains the existing credential and appearance behavior.

Folder graph validation preserves the provider contract and native limits. The native validator now records a static reason code for the first failing rule, including naming, duplicate IDs or sibling names, evidence references, missing parents, cycles, depth, and total or Direct folder-count limits. The workflow and History can display these reasons without receiving provider output. Older entries that recorded only `invalidFolderGraph` continue to display the combined message.

### Organization details and recorded History

The Analyze collection opens a modal for a file’s full summary and optional submission coverage. Organization generation uses the existing SVG artwork and GSAP lifecycle. The generation interface reports the operation state without estimating progress.

History shows organization sessions and distinguishes proposal publication from filesystem completion. Its list and snapshots reuse scoped native history reads. Before uses immutable member paths and journal source paths. After uses verified journal destinations and original paths for members with no executed move. Ambiguous outcomes are omitted and identified as incomplete evidence. The snapshot shows the original Apply outcome even if subsequently undone. The existing commands still handle Undo, reconciliation, and continuation. History displays reconciled organization estimates only. Analysis may have been reused across runs and is not attributed to an organization session.

Provider folder IDs are response-local references. Native validation checks the graph and rewrites new aliases to deterministic application-owned IDs before verdict, persistence, or downstream assignment. Folder and path safety rules remain in force.

The `f54341f` baseline passed offline verification on macOS ARM64 with 57 frontend tests and 72 Rust tests. Type checking, ESLint, Prettier, Rust formatting, the frontend production build, and the locked Tauri release build without bundling passed. Vite reported a 564 kB JavaScript chunk. The 10,000-file fake-IPC browser fixture passed in headless Chromium at 800 × 600 after its file-row selectors were updated to include the visible extensions. It covers collapsed-folder search, selection across filters and Settings, and keyboard navigation through the virtualized Discover tree. Native tests used synthetic fixtures and fake providers. Packaged desktop acceptance and live inference remain unverified for this baseline.

Migration 0009 indexes filesystem heads by Apply step for both rediscovery invalidation predicates. Discovery checks cancellation before catalog reconciliation and before handing its transaction back for commit, and still fences listing publication after a late cancellation. On macOS ARM64 both production statements selected the index in the bundled SQLite plan regression. The focused persistence suite and a representative nested inverse passed. The populated diagnostic copy preserved its heads, journal steps and approvals after the migration SQL. A 10,000-head seeded regression measured catalog writer reconciliation at 406 ms and distinguished partial from confirmed absence. Full rediscovery timing and packaged verification remain open.

## Recursive discovery and organization completion

Native discovery traverses same-volume directory handles, bounds enumeration, uses generation-local parent references and keeps identity proofs native. File and folder rows share the existing paged scoped listing. Folder selection changes only listed file IDs. A missing tracked object requires complete same-parent evidence or a separate scoped absence probe.

Organization uses an exact selected cohort or the proved membership of an interrupted run. The versioned Ember contract distinguishes current-folder rename, explicit root, known destination, keep and review. Directory labels and filename stems are privacy-filtered before dispatch. Approved V1 data remains readable. New V2 approvals permit bounded existing nesting. Migration 0010 preserves historical draft behavior and records explicit new operations, including root moves. A matching prior keep, rejection or verified settled operation can prevent a repeat paid request. The contextual analysis allowance uses existing presets and ledger limits. History preserves recorded outcomes alongside current verification.

The macOS offline implementation exercises native SQLite, filesystem and fake-provider paths. Windows cross-compilation from the Mac reached the target dependencies and stopped at missing MSVC C runtime headers. NTFS runtime, live Ember and packaged acceptance remain separate gates. See the [implementation evidence](docs/product-completion-checklist.md).

Integrated acceptance found a schema mismatch in canonical folder-ID rewriting. Taxonomy now retains its folder-only response shape while Direct still rewrites existing choice destinations. The corrected installed ARM64 fake app published a sharded 10,000-file proposal through Rust and Zod and completed Apply, rediscovery and Undo with an exact independent file-manifest match. The separate production image passed installed startup. The disposable-vault lifecycle, Windows verification and other open workflow gates are recorded in the [integrated acceptance report](docs/m6-product-acceptance-report.md#integrated-product-acceptance).

### Collective organization acceptance

The Organize tree projects the selected draft onto the current scoped listing. The same native predicate determines which draft rows appear as included and which pending suggestions are accepted. Preview and native preflight also share effective filename construction. The footer accepts the displayed revision and starts the existing native Apply workflow. Any preflight issue keeps the proposal available for correction or exclusion. Files with keep, held or uncertain decisions stay in place by default. A complete proposal with no effective changes can finish without starting a filesystem run.

Offline macOS verification passed 59 frontend tests, the 83-test native suite, and a new native regression for bulk acceptance with held, uncertain and excluded members. A focused headless Chromium test with a fake backend covered the proposed tree, exclusion, single-action revision handoff, validation failure and the no-change state. Type checking, lint, formatting, the frontend production build and the locked native release build without bundling passed.

## M7 Ask Movroot

Search uses portable TypeScript and Zod for the application contract, with
narrow native IPC for catalog queries, inference and desktop file actions.
Migration 0011 derives a rebuildable SQLite FTS5 index from current compatible
published analyses, including the verified relocation references maintained by
Apply and Undo. Committed catalog, result and organization-decision changes
invalidate the derivative. Each resource contributes its newest compatible
result. Scopes with up to 24 eligible results use the bounded complete set.
Larger scopes use FTS5 BM25 over filename, location and semantic fields with
stemming and a small synonym list. Native inference accepts at most 48
candidates before the request byte cap and displays up to 12 matches.

Native projection excludes sensitive and held results and the latest applicable
explicit rejection. It applies the existing privacy checks to outgoing prose
and filename cues. The request identifies evidence by temporary aliases and
includes coverage and verification status. Rust binds every result alias to a
candidate, checks the current result and file version again, and returns local
names and locations. An inactive workspace is labeled as indexed. With a
matching grant, the native reader rewalks identity-checked parents and compares
the current object and stat stamp. Changed, missing or externally moved files
require rediscovery. Verified Apply and Undo locations are searchable
immediately from settlement records.

Open, Show in folder and image preview take opaque file, version and result
IDs. The original picker root identity must match, and the action compares
the file digest before use. A matching-root restore check runs before replacing
the active native grant. Desktop handoff requires a pathname, leaving an
interval between the final path check and the operating system opening the
file. Preview uses bounded native image generation. Search ingestion reuses
the single workspace grant, recursive discovery and the analysis controller behind an in-place progress dialog. An individual
file selection binds exact identities from one parent, reconciles a partial
observation without sibling recovery or mutation authority, and limits
search evidence and file actions for that active file grant to its selected
objects. Published analyses remain in the parent workspace catalog.
An authorized draft continuation uses the same allowance as ingestion and
passes through native admission. Search and Settings navigation preserve the
mounted Organize and Search views.

Search uses the existing Responses transport, dispatch governor, native
credentials, cancellation and shared durable attempt ledger. Migration 0011
adds Search as an attempt owner. The existing admission totals and restart
recovery include its reported costs and unresolved sends. The ledger keeps
accounting state without storing the question, submitted evidence or answer.
On macOS ARM64, 59 frontend tests, 89 Rust tests, both formatting checks,
type checking, lint, the production frontend build and the locked native
release build without bundling passed. Headless Chrome passed the M7 and
M6.1 fake-IPC fixtures. The new Windows shell code type-checked in isolation.
The full Windows cross-check stopped at missing MSVC and Windows SDK
headers. Live Ember and packaged acceptance remain separate gates.
See the [M7 implementation record](docs/m7-ask-movroot.md) for the
synthetic corpus and verification details.
