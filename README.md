<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Movroot icon"></p>

<h1 align="center">Movroot</h1>

<p align="center">Search and organize the files you already have, even when their names tell you nothing.</p>

<p align="center">
  <a href="https://github.com/abishek1303/movroot/releases/latest/download/Movroot-macos-arm64.dmg"><strong>Download for macOS</strong></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/abishek1303/movroot/releases/latest/download/Movroot-windows-x64.exe"><strong>Download for Windows</strong></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/abishek1303/movroot/releases/latest/download/SHA256SUMS">SHA-256 checksums</a>
</p>

## Install Movroot

### macOS

Apple Silicon with macOS 26 or later.

1. Download and open the DMG, then drag Movroot into **Applications**.
2. Open Movroot from **Applications**.
3. If macOS says it can’t verify Movroot, click **Done** and verify your download. Then go to **System Settings → Privacy & Security** and select **Open Anyway** for Movroot if available.
4. Confirm by clicking **Open**. [Apple’s first-launch guidance](https://support.apple.com/en-us/102445)

### Windows

Windows x64. The installer downloads WebView2 if needed.

1. Download and run the EXE installer.
2. If SmartScreen warns that the app is unrecognized, verify your download. Select **More info → Run anyway** if available, then finish installation.
3. Launch Movroot. [Microsoft’s SmartScreen guidance](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)

The Mac app lacks Apple Developer ID signing and notarization, and the Windows installer is unsigned. These verification and reputation warnings alone don’t indicate detected malware. If the system reports malware or offers no override, stop. [Verify the installer checksum and build provenance](agent-notes/plans/hackathon-submission.md#release-and-installer-safety)

Once Movroot opens, enter your Meta Model API key and select **Save key**. Choose a folder to start organizing, or add files to your Library to search them. Press **Esc** to use local features without a key. You can manage your key in **Settings**. [Get a key from Meta](https://dev.meta.ai/)

Intel macOS and Linux are currently unsupported.

Movroot is a local-first desktop app. Point it at a folder to understand supported files, find them by what they contain, and review a plan to rename or move them. Muse Ember analyzes bounded excerpts and prepared images. Its per-token pricing keeps the cost tied to the content processed, and Movroot reuses compatible results locally. [Muse Ember pricing](https://dev.meta.ai/docs/pricing-rate-limits#muse-ember-pricing)

## Live Muse Ember benchmark

Movroot analyzed **2,203 unique public files** in **8 minutes 14 seconds**, at **4.46 fresh analyses per second**. The corpus combines Library of Congress files with NOAA climate tables, including CSV, TSV, PNG and JPEG. The timed analysis windows include local quota pauses.

| Metric                                                 |            Measured result |
| ------------------------------------------------------ | -------------------------: |
| Discovered corpus                                      |     2,204 files · 262.9 MB |
| Fresh results published                                |                      2,203 |
| Schema validation failures                             |                          1 |
| Input tokens                                           |                 11,610,259 |
| Output tokens                                          |                    967,695 |
| Estimated file-analysis cost                           |                    $1.2989 |
| Estimated analysis cost per 1,000 fresh files          |                    $0.5896 |
| Estimated total including searches and proposal sample |                    $1.3200 |
| Warm rescan                                            | 2,203 reused · 0 API calls |

Token counts and file-analysis cost cover the 36-file pilot and the full corpus. The total adds the original searches and separate 36-file proposal sample.

**Follow-up on the saved analyses.** The 36-file sample produced a reviewable plan with **5 folders and 25 proposed moves** in **7.06 seconds** of recorded generation time. All three searches returned their expected NOAA files, including Houston and Indianapolis in one answer. The original results and follow-up are recorded separately.

[Benchmark report](agent-notes/acceptance/hackathon-live-benchmark/report.md) · [Machine-readable results](agent-notes/acceptance/hackathon-live-benchmark/results.json) · [Follow-up verification](agent-notes/acceptance/hackathon-live-benchmark/verification.md)

## Tested local workflows

| Native test                                                    | Verified scope |
| -------------------------------------------------------------- | -------------: |
| Discover and page through a synthetic folder                   |   40,001 files |
| Apply and undo file organization against independent manifests |   10,001 files |

These offline tests measure discovery and filesystem operations. [Engineering evidence](agent-notes/acceptance/m8-release-acceptance.md)

## Use Movroot

1. **Organize** — Choose a folder and select **Analyze** to process its eligible contents recursively and enable Library sync. Use the file or folder’s contextual action in Discover to exclude it, or exclude an analyzed file from the proposal in its details. Open **Organize** to review or edit suggestions. Choose **Accept changes** and review the confirmation before Movroot applies edits. Open **History** to inspect a run or undo verified changes.
2. **Search** — Ask across your indexed Library. Mention a filename, folder, or file type to narrow your question. Open the supporting files to check the answer, or choose **Add context** to go to Library.
3. **Library** — Use **+ Add** to pick files or a folder. Movroot discovers, analyzes, and indexes them automatically. Search the table, open a file’s analysis and tracking options, or rescan one file or the whole Library. Tracking changes leave physical files in place. Older workspaces may ask you to reconnect.

## Data and charges

Movroot stores keys in macOS Keychain or Windows Credential Manager. The catalog, analysis, and operation history are saved locally. Analyze sends supported content to Meta. For other eligible files, it may send basic file details and a filtered filename to generate a summary. Search sends your question and eligible summaries. Organization sends eligible summaries and permitted file or folder labels. Meta’s data and billing terms apply. Settings offers an optional limit covering recorded usage estimates and outstanding requests. Local sync updates the catalog. Moving and renaming files require your approval.

## Development

See [Architecture](ARCHITECTURE.md#development-and-verification) for build prerequisites and [Meta Model API integration](docs/meta-api.md) for provider details.
