# Run and report the Movroot benchmark

The production app performs discovery, file analysis, Search, and Organize. The report reads an isolated catalog and optional timing log. Use a fresh profile for every campaign.

## Before the first live call

1. Reconcile the hackathon's prior charges and unresolved exposure against the Meta dashboard. Obtain explicit approval for the corpus, project, and cumulative ceiling within the remaining $10 campaign allowance. Reserve headroom for Search, Organize, and the demo.
2. Verify the installer and launch the packaged executable from a terminal. The benchmark profile uses a separate catalog and keychain entry. Use the same profile directory and launch flags each time.
3. Save a positive **AI Spending** limit before entering the approved key. Leave enough headroom for at least one conservative file reservation. Start with 25–50 screened, unique files in a fresh working folder. Analyze through the app. After settlement, add the remaining approved files to that same folder, then analyze the larger scope.

On macOS after installing the DMG:

```sh
profile="$(pwd)/.movroot-local/benchmark/live-profile"
mkdir -p "$profile"
MOVROOT_BENCHMARK=1 MOVROOT_BENCHMARK_DIR="$profile" \
  /Applications/Movroot.app/Contents/MacOS/movroot 2>>"$profile/transport.log"
```

On Windows set `MOVROOT_BENCHMARK=1` and `MOVROOT_BENCHMARK_DIR` to an absolute existing directory in PowerShell, launch the installed `movroot.exe` directly and redirect stderr to a log. The local budget and read-only catalog report work without a transport log. Concurrency and observed HTTP statuses then remain unavailable.

Run the proposal and three frozen searches only within the independently checked campaign headroom. Use the full corpus proposal when it fits. Record the scope if using a smaller subset. Keep the app closed while exporting the final result. If financial exposure is unknown, preserve it in the ledger and reconcile it before retrying.

## Export evidence

```sh
python3 scripts/benchmark/report.py "$profile/persistence/movroot.sqlite3" \
  --trace "$profile/transport.log" --out "$profile/evidence" \
  --commit "$release_commit" --installer-sha256 "$installer_sha256" \
  --manifest "$corpus_manifest"
```

The program writes `results.json` and `report.md` into a new evidence directory. Supply `--workspace` if there is more than one, and `--provider-usd` only for an attributable dashboard charge. Search attempts are catalog-wide, so keep unrelated activities out of the benchmark profile.

The report chooses the largest recorded discovery snapshot in the workspace for corpus totals and uses durable completion sources to distinguish fresh publication and reuse. Possible sends come from SQLite markers. Observed transport starts, retries, HTTP statuses and concurrency come from the optional log. A partially captured log is evidence only for the events it contains. Analysis throughput uses the union of completed run windows. Search latency is end-to-end for provider answers that made it through publication. Organization elapsed time covers the logged run from initialization through settlement.

Attach the screened manifest, three verified search questions with their supporting file IDs, and a proposal screenshot or summary to the two exported reports. Keep private catalogs, source files and full logs out of Git.
