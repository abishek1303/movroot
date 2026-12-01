# M7 Ask Movroot implementation record

> Historical development record. Follow the current repository policy in [AGENTS.md](../../AGENTS.md).

Branch `feat/product-completion` started at `83c032f`.

## Checkpoints

- [x] Verify collective organization acceptance. The focused native test
      confirms pending eligible changes enter the same revision used by Apply,
      while held, review and rejected files remain in place. Existing no-change,
      History, move-only and rename-only coverage remains in the native suite.
- [x] Integrate local retrieval with current published analysis and verified
      relocation references. Populate a version 10 synthetic database before
      migration to exercise legacy compatibility. Measure bounded retrieval on
      a 10,000-file fixture.
- [x] Rank and answer through the Ember transport and ledger. Exercise fake
      reply grounding, insufficient evidence, malformed references, privacy,
      budget admission and cancellation.
- [x] Reuse the picker, recursive discovery, existing cache and analysis
      allowance for the explicit Search folder workflow.
- [x] Add Search navigation, scope selection, the answer and file details,
      native file actions, cost feedback and reduced-motion behavior.
- [x] Run the full frontend and Rust suites, locked release build and targeted browser verification.

## Offline verification

The final working tree passed on macOS 26.6.2 ARM64 with Node 24.22.3,
npm 11.19.1 and Rust 1.100.0. Both lockfiles were preserved.

- `npm run typecheck`, `npm run lint`, `npm run format:check`, `npm test`
  and `npm run build` passed. Vitest passed all 59 tests. The production
  JavaScript bundle was 587.39 kB and Vite issued its chunk-size warning.
- `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` and
  `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml -- --nocapture`
  passed. All 89 tests passed, including the physical 10,000-file native
  Apply, rediscovery and Undo fixture. It took 102.7 s, 1.43 s and 38.3 s
  respectively and preserved the independent identity, path and byte manifest.
- `CARGO_NET_OFFLINE=true npm run tauri -- build --no-bundle -- --locked`
  passed. The resulting executable is ARM64.
- The bundled SQLite 10,000-file fixture built the derivative index and
  retrieved semantically matching records in 364 ms. A warm high-match
  query returned the bounded 48-candidate set in 247 ms. The fixture
  starts from a populated version 10 database and checks privacy filtering,
  synonym expansion, both scope modes and removal of superseded results.
- Headless Chrome passed [the M7 fixture](../../tests/m7-browser.html) at
  1024 × 768 and [the M6.1 fixture](../../tests/m61-browser.html) at 800 × 600.
  The populated Search layout was also captured and inspected at 1536 × 1024
  and 800 × 600. M7 exercises the actual React app and Tauri adapters with
  fake IPC for navigation, Settings, Search, explicit analysis, details,
  cancellation, budget and credentials, and matching-root file actions.
  Native tests use a synthetic APFS workspace and a substitute OS launcher
  to check that invalid or revoked resources never reach the launcher.
- The new Windows shell code type-checked in isolation against
  `x86_64-pc-windows-msvc` with the pinned Windows bindings. The full
  cross-check stopped in locked native dependencies on missing MSVC and
  Windows SDK headers, including `stdlib.h` and `windows.h`. Windows
  compilation of the complete app and NTFS runtime remain open.

All provider tests used fake replies. Live Ember spend was zero. Semantic
quality, full packaged acceptance and Windows runtime remain separate gates.

## Synthetic evaluation corpus

Use the contents of [fixtures/m7-demo](../../fixtures/m7-demo) in an isolated test
workspace. Its tickets, venue and booking are fictional and the marks on the
passes cannot be redeemed. For additional cases, copy the existing
[apple image](../../fixtures/ingestion-experiment/apple.jpg) as `frame-017.jpg`
and the [synthetic receipt](../../fixtures/ingestion-experiment/receipt.png) as
`record-0427.png` into the same workspace. For cross-workspace testing,
analyze Exhibit and Logistics as separate folders and use All files.

| Question                                                                     | Expected evidence or behavior                                                                                                |
| ---------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| Find the screenshot of my concert tickets.                                   | `orbital.png` ranks above the confirmation. The filenames omit “concert tickets.”                                            |
| Where is the confirmation for Midnight Orbit?                                | `weekend.jpg` contains the booking confirmation.                                                                             |
| Which documents relate to Lantern Lab and what should I do before rehearsal? | The field notes and checklist support a grounded summary across folders.                                                     |
| What text size did visitors need?                                            | The notes support “at least 18-point text” when the analysis preserves that detail.                                          |
| Where is the picture of a red apple?                                         | `frame-017.jpg` matches on visual analysis.                                                                                  |
| What was the total on my purchase receipt?                                   | The synthetic receipt shows $21.15. If the analysis is flagged financial or omits that figure, report insufficient evidence. |
| What is the observatory’s street address?                                    | The corpus does not supply an address.                                                                                       |
| Find my car insurance policy.                                                | No matching file.                                                                                                            |

For live evaluation, record result order, whether each answer claim follows
from its supporting summaries, whether sensitive evidence was withheld,
request count, latency, reported usage and the estimate. Compare the same
queries before and after a test Apply and Undo. Include an externally modified
copy, an inactive root, and one new folder with both cached and unanalyzed
files. Run live evaluation and packaged acceptance as separate gates.

## Known limits

- Large scopes use lexical retrieval over rich semantic fields. A question
  with no overlap in either text or the small synonym set can miss a relevant
  record. Natural-language interpretation is applied to the candidates.
- Search uses saved summaries and coverage. It has no deeper on-demand
  inspection step. Sensitive files can be absent from answers even when
  previously analyzed. Search can report what is missing.
- Saved evidence from inactive workspaces is historical until matching scope
  access permits verification. Changes made outside Movroot may need a scan.
- The native shell receives a checked path for Open and Show in folder, so
  external replacement after the final check remains a platform limitation.
