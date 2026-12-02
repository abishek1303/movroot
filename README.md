# Movroot

Movroot helps you understand, search, and organize files on your computer. It uses your own Meta Model API key.

## Download

Downloading an installer is the recommended way for hackathon judges to try Movroot.

- [Download for macOS — Apple Silicon (.dmg)](https://github.com/abishek1303/movroot/releases/latest/download/Movroot-macos-arm64.dmg)
- [Download for Windows — x64 (.exe)](https://github.com/abishek1303/movroot/releases/latest/download/Movroot-windows-x64.exe)

Both installers and their SHA-256 checksums are on the [latest GitHub Release](https://github.com/abishek1303/movroot/releases/latest).

1. Download and install Movroot. On macOS, open the DMG and drag Movroot to Applications. On Windows, run the downloaded installer.
2. Launch Movroot.
3. Enter a Meta Model API project key with access to Muse Ember and select **Validate and save**. Use **Get an API key** to open the [Meta Model API dashboard](https://dev.meta.ai/).
4. Start organizing or searching files. To search, add files or folders to your Library first.

Apple Silicon with macOS 26 or later is the primary release target. Windows x64 is also a release target. Intel macOS and Linux are currently unsupported.

- **macOS** — The app is ad-hoc signed and unnotarized. Gatekeeper may block a downloaded copy. If macOS offers **Open Anyway** under **System Settings → Privacy & Security**, use it only after confirming you downloaded Movroot from this repository. Clean-user launch and live Meta API use with the distributed installer are unverified.
- **Windows** — The installer is unsigned. Microsoft Defender SmartScreen may warn or block it. The current-user installer downloads WebView2 if it is missing. Installation, launch, and live Meta API use with the distributed installer are unverified.

**Use offline** opens local features. To rotate or remove a key, open **Settings**.

## Use Movroot

1. **Organize** — Choose a folder and select **Analyze** to process its eligible contents recursively and enable Library sync. Use the file or folder’s contextual action in Discover to exclude it, or exclude an analyzed file from the proposal in its details. Open **Organize** to review or edit suggestions. Choose **Accept changes** and review the confirmation before Movroot applies edits. Open **History** to inspect a run or undo verified changes.
2. **Search** — Ask across your indexed Library. Mention a filename, folder, or file type to narrow your question. Open the supporting files to check the answer, or choose **Add context** to go to Library.
3. **Library** — Use **+ Add** to pick files or a folder. Movroot discovers, analyzes, and indexes them automatically. Search the table, open a file’s analysis and tracking options, or rescan one file or the whole Library. Tracking changes leave physical files in place. Older workspaces may ask you to reconnect.

## Data and charges

Movroot stores keys in macOS Keychain or Windows Credential Manager. The catalog, analysis, and operation history are saved locally. File analysis sends supported content to Meta. Search sends your question and eligible summaries. Organization sends eligible summaries and permitted file or folder labels. Meta’s data and billing terms apply. Settings offers an optional limit covering recorded usage estimates and outstanding requests. Local sync updates the catalog. Moving and renaming files require your approval.

## Development

See [Architecture](ARCHITECTURE.md#development-and-verification) for build prerequisites and [Meta Model API integration](docs/meta-api.md) for provider details.
