# Movroot product completion checklist

> Historical development record. Follow the current repository policy in [AGENTS.md](../../AGENTS.md).

Production changes for S1–S7 are integrated. Evidence is recorded by layer below. The corrected installed ARM64 candidate passed the physical ceiling round trip. Full offline, production vault, Windows and controlled live gates remain open. Follow the [product completion plan](../plans/product-completion-plan.md). Slice order is **S1 → S2 → S3 → S4 → S5 → S6 → S7**. Installed, live and distribution acceptance are tracked separately below.

## Operating and resumption rules

- Begin or resume from the first unchecked implementation gate. Read its linked plan section and evidence before changing code. Preserve unrelated worktree changes.
- In one continuing task, implement the entire slice, connect the production path, add and run its regressions, fix failures, verify the gate, and record evidence. Then take the next slice immediately. Routine implementation choices and slice boundaries require no approval.
- Check a box only after observable verification. Record commit or worktree fingerprint, OS and verification layer, exact commands, passing results or metrics, and a durable artifact reference where available. On interruption record the last completed gate, next unchecked item and reproducible command. Resume from that record. Rerun earlier tests when later changes affect their guarantees.
- Genuine blockers are a missing required execution environment, missing independent authorization, unavailable evidence required to resume a specific historical run, or a reproducible authority, data integrity, or accounting invariant failure that remains after targeted recovery. Record the specific failure, affected gates, and unblocked work. Continue independent safe work where possible. A skipped environment or a failed gate stays unchecked.
- Use pinned toolchains and existing test/fixture infrastructure. Use fakes and synthetic filesystem data in implementation. When touched, record material architectural decisions and actual platform verification in `ARCHITECTURE.md`. Review `docs/meta-api.md` before changing Ember integration.
- **Frontend check set:** `npm run typecheck`, `npm run lint`, `npm run format:check`, `npm test`, `npm run build`. Use `npm test -- <affected-test-file-or-pattern>` while iterating and the existing fake-IPC browser fixture when specified.
- **Native check set:** `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo test --locked --manifest-path src-tauri/Cargo.toml`, `npm run tauri -- build --no-bundle -- --locked`. Use the cargo command with the applicable existing module filter during iteration. Run `npm ci` when initializing a checkout. Use the [architecture verification instructions](../../ARCHITECTURE.md#development-and-verification) for platform prerequisites.

## S1 Catalog rediscovery

- [x] Fresh and populated v8 migration to 0009 preserve journal, approval and head data. Both bundled SQLite query plans use the reverse head index and give equivalent results for unchanged, changed, missing, incomplete, fenced and multi-head cases.
- [x] A 10,000-file post-Apply synthetic catalog rediscovery uses the native writer, finishes with the expected manifest and allows a representative inverse. Record enumeration, writer and publication timings. Target ≤5 s catalog reconciliation on a comparable local SSD for the unchanged case. Verify cancellation during rediscovery with no stale listing.
- [x] Run native checks, including catalog, migration and inverse regressions. Record OS, commands and evidence.

Evidence: macOS ARM64 bundled SQLite chose the reverse index for both real statements. Indexed and unindexed predicates agreed on unchanged, changed, missing, partial, fenced and superseded-head fixtures. Cancellation tests cover entry and rollback after SQL but before commit. A read-only v8 diagnostic copy migrated in memory through v10 with all original values preserved in 13,524 organization items, five plans, 13,208 journal steps and 10,000 heads. The seeded 10,000-head writer passed in 406 ms in isolation. The separate macOS 26.6.2 ARM64 physical operation fixture verified paths, device, inode and SHA-256 through Apply and inverse. The full native suite measured 78.23 s Apply, 1.50 s rediscovery and 36.13 s Undo. Post-Apply subphases were 142 ms enumeration, 1.23 s reconciliation and 3.66 ms listing publication.

## S2 Recursive discovery

- [x] Scoped recursive discovery returns stable-in-generation IDs for root, nested and empty directory nodes, tracks identity-checked parents and exposes exact eligible descendants through the normal picker, adapter, explorer and Analyze selection.
- [ ] Duplicate filenames, unrepresentable names, caps, opaque/hidden rules, reparses/links, external device or parent changes and partial/cancelled listings have synthetic coverage. Unseen files remain live without sufficient absence proof. Stale IDs cannot move between generations.
- [x] Run both check sets and fake-IPC browser selection/filter/refresh tests. Run native cases per available OS and label APFS/NTFS evidence separately.

Evidence: Native macOS recursive discovery passed the duplicate-leaf, empty-directory, dot-folder and opaque-folder round trip. The targeted 10,000-file fake-IPC Chrome test at 800 × 600 passed real-time selection, search, Settings, refresh, keyboard and allowance checks with directory records. The adapter also rejects malformed parent topology and accepts a directory-only page. Windows target check is blocked in aws-lc-sys and libsqlite3-sys by missing MSVC C runtime headers (stdlib.h) on this Mac. NTFS runtime remains unverified.

## S3 Scoped organization entry and drafts

- [ ] Normal deliberate Organize transmits exact selected membership, including a warm excluded-neighbor regression. First generation is explicit. Reopen, Settings, tab switch and History viewing yield zero sends.
- [ ] Editable reopen, successful and failed Regenerate, Continue across reopen, unreconstructable cohort/fresh alternative, Cancel/drain and possibly-sent stage controls all pass through the production port and fake provider. Restored, unsupported, unresolved, all-held and complete all-keep results display distinctly.
- [ ] Run both check sets, browser entry/refresh action tests and real-coordinator membership/legacy resume tests.

Evidence: The Tauri adapter regression verifies exact selected IDs and the native verdict handshake. The native coordinator fake tests validate eligible/held membership and restart continuation. Existing-draft and explicit retry controls are wired into the normal action with read-only view entry. Full normal-route replay across every failure mode is still open.

## S4 Context and operation semantics

- [x] Direct, census, Evidence and Assign publish through native and Zod using exact refs, bounded escaped payloads, deterministic canonical IDs, privacy filtering and disclosed metadata. Test malformed, interrupted and incompatible stages, including matching request digest and old approval reads.
- [x] Review, native approval, Apply and Undo agree for keep, review, current-parent rename, move-only, move-and-rename, existing/new folder and explicit root. Exercise deeper V2 verified chains, V1 compatibility, extension preservation, namespace/collision failure and omitted parent labels. Unselected resources and bytes remain intact.
- [x] Run both check sets, serialization and boundary regressions, fake review through the adapter and filesystem round trips. Verify any migration on populated previous data.

Evidence: The strict V2 Rust/Zod contract, V1/V2 depth rules, scope-bound directory proofs and Direct/shared/sharded fake coordinator tests passed locally. Dedicated coordinator fixtures exercised a four-level current-folder rename and an explicit root move, followed by native Finalize, Apply, rediscovery and inverse. The empty existing folder was present in the permitted context. Other native fixtures cover occupied destinations and legacy approvals. The nested rename fixture withheld a sensitive parent label from the provider and still bound the exact local parent for Apply and Undo. The installed review matrix remains open.

## S5 Incremental convergence

- [ ] Normal Organize reuses a compatible completed base and avoids repeat paid requests. Test new-only sends, exact keep/reject inheritance, retained user edits, external rename or relocation, changed/replaced/deleted members, unresolved or unapplied drafts, and preservation of immutable approvals.
- [ ] Run both check sets and normal-route synthetic warm/reopen, continuation and incremental tests with request logs and manifest assertions.

Evidence: A targeted native fake run published a keep decision, reconstructed its selected evidence and verified that the repeat required zero eligible sends and left the organization ledger at one attempt. Extending that same fixture kept the previous file, held the private receipt and exposed only the two additional eligible cards. The normal Organize action selects a compatible prior completed proposal and verified settled rows. Complete browser regression for all incremental and externally modified scenarios remains open.

## S6 Cost visibility and budget stop

- [ ] Normal Analyze passes the chosen existing preset and displays verified cache, misses, estimates, recorded usage, active reservations and unknown exposure separately. Budget-stop Resume preserves finished results and only admits unresolved eligible work.
- [x] Run both check sets and focused admission/ledger tests for earlier process spend, multiple active reservations, persistent unknowns, cache-only zero sends and retry. Record representative phase timings and assert existing pacing/concurrency/cancellation bounds.

Evidence: The contextual allowance uses the existing native presets. The standard Rust ledger, pacing, cancellation and cache-only tests passed. Real-time fake-IPC Chrome confirmed the selected allowance remains set when the control is closed and reopened. The controller test verifies delivery of the chosen $0.25 preset to the native port. Preset selection and Resume are wired to the existing selected analysis request. A dedicated UI budget-stop verification is still open.

## S7 Terminal outcomes and readiness

- [ ] Typed Complete outcomes, immediate History, immutable recorded Before/After with separate drift status, no-change, scoped/wrong-root Undo, recovery and restart pass through the normal workflow.
- [ ] Run the deterministic 16-case corpus at the relevant verification layers and the local native synthetic 10,000-file Apply → rediscover → Undo. Preserve independent identity/path/content manifests and measure phase durations. Record any untested platform variant.
- [x] Run both full pinned check sets, review README, architecture and disclosure updates, and record exact candidate/evidence and outstanding acceptance. Record applicable FS/IN invariants using the existing acceptance matrix. Verify the current working tree scope.

Evidence: Native History preserves settled Apply paths even after mutable verification changes, and tests cover historical no-change and partial snapshots. The physical 10,000-file native Apply/rediscover/Undo fixture passed with independent inode, path and SHA-256 manifests. The broad failure matrix through installed views and the separately authorized live quality evaluation remain open. Full packaged end-to-end tests were excluded by request.

## Local verification record

- Base `f54341f` on `feat/product-completion`, with existing unrelated edits preserved. macOS 26.6.2 ARM64, bundled SQLite and APFS.
- `npm run typecheck`, `npm run lint`, `npm test` (59 tests), `npm run format:check`, `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, and `npm run tauri -- build --no-bundle -- --locked` passed.
- `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml -- --nocapture` passed 82 tests, including the isolated native ceiling fixture. The affected focused native tests were rerun after final adjustments to the cancellation fixture, masked-parent assertion and History query. The local verification log was retained as `movroot-native-verified.log` outside the repository.
- Targeted `tests/m61-browser.html` fake-IPC verification passed with a fresh real-time headless Chrome profile at 800 × 600. It used a loopback-only Vite server and no provider transport.
- `cargo check --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc` stopped before checking Movroot's Windows target code. The installed Rust target was available, but the C compiler could not find the MSVC runtime header `stdlib.h` when compiling the locked AWS-LC and SQLite dependencies. A Windows build environment with MSVC C++ Build Tools and the Windows SDK is needed for that check and the NTFS runtime tests.
- No full packaged acceptance or live Ember traffic was performed. The unchecked installed workflow cases and Windows target checks are the boundaries of the current evidence.

## Integrated acceptance evidence

The [consolidated acceptance report](../acceptance/m6-product-acceptance-report.md#integrated-product-acceptance) records the clean `7657c3c` candidate and its Rust taxonomy correction. The corrected macOS ARM64 candidate passed 83 native tests. The 59 frontend tests and 10,000-row browser fixture passed with the same frontend. Installed QA exercised recursive discovery, first generation, corrected sharded publication, draft reopen, warm excluded-neighbor membership, Settings, budget stop and Resume, Complete, immediate History and Undo. A hidden-source placement is still rejected as changed even when its bytes and identity are stable. The full 16-case replay, regeneration/continuation and cancellation variants, incremental edit/reject and external-change variants, installed exposure-label checks, terminal/recovery matrix and Windows remain unchecked.

- [x] Installed ARM64 QA verified all 10,000 moves, recursive rediscovery and 10,000 inverses with independent file manifests, journal timings and zero failed moves. Apply took 27.874 s, and Undo took 28.010 s. The pre-Apply and post-Undo manifests are byte-identical.
- [x] Corrected production ARM64 disk image passed integrity, mount/copy/eject, signature and installed startup checks. The production executable omits QA markers, and the native release resolver test exercises vault-only resolution.
- [ ] Complete dummy credential save/restart/remove in a disposable macOS user vault. Complete any remaining packaged platform and safety gates before authorizing live work.

## Separate final acceptance

- [ ] Exact candidate installed offline macOS QA, production ARM64 installer and startup, vault and platform facts, UI workflow and real 10,000-file Apply → rediscover → Undo gate recorded under the [packaged acceptance plan](../plans/product-completion-plan.md#9-packaged-acceptance-and-submission).
- [ ] Separately authorized live Ember A and B complete within enforced exposure on the exact candidate. C must pass before claiming live shared quality. Record sample provenance, spend and rubric results. Sharded live work requires separate scope and approval.
- [ ] Windows full compile, NTFS and WebView2 installed path, current-user NSIS and clean launch verified before claiming Windows support. Gatekeeper/notarization and Intel or wider distribution checks apply to the advertised artifact scope.

## M7 targeted offline regression evidence

Search exercised the normal navigation and Settings state retention, explicit
folder analysis with the existing allowance, cost feedback and budget refusal,
and cancellation through the shared inference request binding. Opening Search,
History or Settings issued no inference. The macOS collective-acceptance fixture
additionally verified that Search omitted held and rejected members.
The existing native rename-only and move-to-root fixtures now check verified
Search locations immediately after Apply and Undo. These checks supplement the
broader installed workflow gates above. See the [M7 implementation record](m7-ask-movroot.md).
