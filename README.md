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

Movroot is a local-first desktop app. Point it at a folder to understand supported files, find them by what they contain, and review a plan to rename or move them. Muse Ember analyzes bounded excerpts and prepared images. Its per-token pricing keeps the cost tied to the content processed, and Movroot reuses compatible results locally. [Muse Ember pricing](https://dev.meta.ai/docs/pricing-rate-limits#muse-ember-pricing)

## Tested local workflows

| Native test                                                    | Verified scope |
| -------------------------------------------------------------- | -------------: |
| Discover and page through a synthetic folder                   |   40,001 files |
| Apply and undo file organization against independent manifests |   10,001 files |

These offline tests measure discovery and filesystem operations. [Engineering evidence](agent-notes/acceptance/m8-release-acceptance.md)

## Install and verify

Both installers and their SHA-256 checksums are on the [latest GitHub Release](https://github.com/abishek1303/movroot/releases/latest). Compare the downloaded file with its checksum using `shasum -a 256` on macOS or `Get-FileHash -Algorithm SHA256` on Windows. For an attested release, verify the intended commit and packaging workflow using the [release verification procedure](agent-notes/plans/hackathon-submission.md#release-and-installer-safety).

1. Download and install Movroot. On macOS, open the DMG and drag Movroot to Applications. On Windows, run the downloaded installer.
2. Launch Movroot.
3. Enter your Meta Muse Ember API key and select **Save key**. You can create a project key with Muse Ember access in the [Meta Model API dashboard](https://dev.meta.ai/).
4. Start organizing or searching files. To search, add files or folders to your Library first.

Apple Silicon with macOS 26 or later is the primary release target. Windows x64 is also a release target. Intel macOS and Linux are currently unsupported.

- **macOS** — The app is ad-hoc signed and unnotarized. Gatekeeper may block a downloaded copy. If macOS offers **Open Anyway** under **System Settings → Privacy & Security**, use it only after confirming you downloaded Movroot from this repository. Clean-user launch and live Meta API use with the distributed installer are unverified.
- **Windows** — The installer is unsigned. Microsoft Defender SmartScreen may warn or block it. The current-user installer downloads WebView2 if it is missing. Installation, launch, and live Meta API use with the distributed installer are unverified.

Press **Esc** to close the key prompt and use local features. To add, rotate, or remove a key, open **Settings**.

## Use Movroot

1. **Organize** — Choose a folder and select **Analyze** to process its eligible contents recursively and enable Library sync. Use the file or folder’s contextual action in Discover to exclude it, or exclude an analyzed file from the proposal in its details. Open **Organize** to review or edit suggestions. Choose **Accept changes** and review the confirmation before Movroot applies edits. Open **History** to inspect a run or undo verified changes.
2. **Search** — Ask across your indexed Library. Mention a filename, folder, or file type to narrow your question. Open the supporting files to check the answer, or choose **Add context** to go to Library.
3. **Library** — Use **+ Add** to pick files or a folder. Movroot discovers, analyzes, and indexes them automatically. Search the table, open a file’s analysis and tracking options, or rescan one file or the whole Library. Tracking changes leave physical files in place. Older workspaces may ask you to reconnect.

## Data and charges

Movroot stores keys in macOS Keychain or Windows Credential Manager. The catalog, analysis, and operation history are saved locally. File analysis sends supported content to Meta. Search sends your question and eligible summaries. Organization sends eligible summaries and permitted file or folder labels. Meta’s data and billing terms apply. Settings offers an optional limit covering recorded usage estimates and outstanding requests. Local sync updates the catalog. Moving and renaming files require your approval.

## Development

See [Architecture](ARCHITECTURE.md#development-and-verification) for build prerequisites and [Meta Model API integration](docs/meta-api.md) for provider details.
