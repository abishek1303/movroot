# Movroot

Movroot helps you understand, search, and organize files on your computer. It uses your own Meta Model API key.

## Install and connect

- **macOS Apple Silicon** — Open the DMG, drag Movroot to Applications, then open it from Applications. Image integrity, mounting, and the app signature were verified on macOS 26.6.2 for version 0.2.0. Clean-user launch is unverified. The app is ad-hoc signed and unnotarized, so Gatekeeper may block a downloaded copy.
- **Windows x64** — Windows installation and runtime support are unverified. The current-user installer configuration obtains WebView2 online if the runtime is missing.
- In Movroot, select **Get an API key** to open the [Meta Model API dashboard](https://dev.meta.ai/). Create a project key with access to Muse Ember, paste it into Movroot, and select **Validate and save**. **Use offline** opens local features. To rotate or remove a key, open **Settings**.

## Use Movroot

1. **Organize** — Choose a folder, select files, and select **Analyze**. Open **Organize** to review or edit suggestions. Choose **Accept changes** and review the confirmation before Movroot applies edits. Open **History** to inspect a run or undo verified changes.
2. **Search** — Ask a question in the footer. Choose all files or a specific workspace. Open the supporting files to check the answer. Add files or a folder from the scope menu to analyze that context.
3. **Library** — Use **Files** to find analyzed files and **Sources** to rescan or remove sources. Adding a source authorizes analysis and sync while Movroot is open. In Organize, use **Keep this folder synced with Library** to enable ongoing analysis of that folder. Removing a source leaves physical files intact. Older workspaces may ask you to reconnect.

## Data and charges

Movroot stores keys in macOS Keychain or Windows Credential Manager. The catalog, analysis, and operation history are saved locally. File analysis sends supported content to Meta. Search sends your question and eligible summaries. Organization sends eligible summaries and permitted file or folder labels. Meta’s data and billing terms apply. Settings offers an optional limit covering recorded usage estimates and outstanding requests. Local sync updates the catalog. Moving and renaming files require your approval.

## Development

See [Architecture](ARCHITECTURE.md#development-and-verification) for build prerequisites and [Meta Model API integration](docs/meta-api.md) for provider details.
