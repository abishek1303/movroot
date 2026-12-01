# Movroot

Movroot organizes files from a folder you choose. Choose Folder, select files, Analyze, then Organize. Choose Complete to accept all eligible suggested moves and renames. You can edit or exclude suggestions first. History shows recorded results and offers Undo when the original workspace and verified filesystem state still match.

Analyze sends selected supported files to Meta Model API unless compatible results are already cached. Organize sends selected eligible summaries, permitted filename cues and folder labels. Use the AI charges control to choose an analysis allowance and review estimates and outstanding exposure. API keys are configured in Settings.

Use the pinned toolchains and commands in [Architecture](ARCHITECTURE.md#development-and-verification). See the [completion checklist](docs/product-completion-checklist.md) for verification by platform and the separately tracked installed and live acceptance gates.

## Ask Movroot

Open **Search** and ask a question about the files you’ve analyzed. **All files**
searches saved analysis across workspaces. Choose a workspace to narrow the
question. Answers link to supporting files, with details, Open and Show in
folder actions. Results from an inactive workspace use saved evidence and may
require choosing the original folder again.

Choose **Add folder** or **Add files** from the Search scope menu. Confirm the
processing allowance disclosure, then make your selection in the native picker.
Analysis starts automatically and Search shows progress in a dialog. It reuses
saved analyses where possible. You can also submit a draft question after
analysis within the same allowance. Individual files must come from one folder.

The Search button submits your question and a bounded selection of eligible
saved summaries to Meta Model API. The screen displays the estimated question
cost when Meta reports usage. Sensitive and held analyses and explicitly
excluded files are omitted. If an answer needs facts beyond the saved
analysis, Movroot reports the missing evidence.
