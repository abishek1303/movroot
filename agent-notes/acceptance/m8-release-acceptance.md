# M8 release acceptance

## Separate release acceptance

Use the final installer and a disposable standard user account on each advertised platform. Keep Vite stopped, use synthetic files, and use a separately authorized Meta key and spend limit for the controlled live test.

1. Install and launch. Verify first-launch validation, restart with the saved key, reject an invalid replacement, replace the key successfully, remove it, and launch again. On a separate profile, upgrade a populated v11 database and compare History, approvals, and analysis.
2. Analyze a small mixed text, image, and supported PDF corpus. Add files and folders from both Search and Library. Verify the Library source filter, pagination, file details, Open and Show in folder, and scoped Search answers against known expected files. Check that warm analysis incurs zero new file-analysis requests.
3. Add, modify, rename, and delete fixture files. Check watcher and manual rescans, disconnect and reconnect a source, and remove one source. Verify stale evidence disappears from answers and physical files survive source removal.
4. Quit during Analyze and proposal review. Reopen and verify completion reuse, unresolved requests, and the editable draft. In a separately identified QA build, inject interruption during Apply and Undo. Compare independent paths, file identities, and hashes. Exercise large cold discovery and warm reopening offline before attempting any large paid run.
5. Record the candidate SHA, installer SHA-256, architecture, install and launch result, signing and Gatekeeper or SmartScreen behavior, and actual OS versions. Keep the installed release, QA, and live evidence labeled by artifact.

## Implementation-pass verification

On macOS 26.6.2 ARM64 with Node 24.22.3, npm 11.19.1, and Rust 1.100.0, type checking, lint, formatting, all 61 Vitest tests, and the locked production Tauri build passed. All 91 Rust tests passed, including a populated catalog migration, 40,001-file discovery, and a 10,001-file Apply and Undo round trip with independent manifests. The fake-IPC browser runs exercised the existing Organize and Search flows, first-launch key rejection and save, Library pagination and source status, and Search ingestion cancellation. The Library layout was inspected at 800 × 600.

The Apple Silicon DMG passed image verification, read-only mount, copy, eject, strict code signature verification, and architecture inspection. The app is ad-hoc signed. The candidate DMG SHA-256 is `ab1ee0b50abd71db523becba52d78a6d5434f77698d593f7f9857307a22827bb`. Neither the release frontend assets nor the native executable contained the diagnostic fixture markers checked during packaging. Developer ID signing, notarization, interactive Windows acceptance, clean-user installed launch, and controlled live Ember remain open. See the acceptance procedure above.

Library renders bounded catalog pages, and source ingestion resolves the full selection natively. Foreground Organize still materializes the active workspace listing, and approvals retain the existing 8 MiB serialized record bound. A separately selected file that is externally renamed or moved can require selection again. The installed test matrix needs to verify watcher behavior, recovery, and native vault interactions on each advertised platform.
