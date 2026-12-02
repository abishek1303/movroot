# Meta Model API integration

Movroot uses `muse-ember-1.0` through the native HTTPS Responses client at `https://api.meta.ai/v1/responses`. The webview calls scoped Rust commands. Production requests use strict JSON schemas and disable response storage, streaming, and background processing. Provider retention is governed by Meta’s terms.

## Credentials and connection checks

Users create a project key in the [Meta Model API dashboard](https://dev.meta.ai/). The app checks the key with an authenticated request for `/v1/models/muse-ember-1.0` metadata before saving it. The check sends no file data or inference prompt. The native vault adapter stores the key in macOS Keychain or Windows Credential Manager. The renderer receives credential status and sanitized errors. The first-launch prompt and Settings mask the key by default and can reveal it during entry.

The OS vault takes precedence. When the vault has no key, debug builds can fall back to `META_API_KEY` from the native process environment or the repository’s local `.env` file. Development-only synthetic diagnostics use fixed examples. Keep credentials out of source control, SQLite, renderer storage, and logs. [Credential resolver](../src-tauri/src/inference/credentials.rs) · [Native credential commands](../src-tauri/src/commands/inference.rs)

## Request profiles

| Workflow    | Evidence sent                                                                                                                                                                                                                                                        | Response contract                                                                                                                                               |
| ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Analyze     | Bounded normalized UTF-8 or locally extracted text, a prepared image, or an approved bounded original PNG, JPEG, or PDF. Prepared images use inline image input. Original bytes use bare base64 in `input_file.file_data`. Original filenames and paths are omitted. | `file_semantic_v1` with minimal reasoning and up to 1,024 output tokens. Serialized requests are capped at 3 MiB.                                               |
| Organize    | Compact cards built from eligible published analyses. They may include filtered filename stems and folder labels plus request-local references. Source bytes, absolute paths, excluded content, and durable file identities are omitted.                             | Strict Direct, Evidence, Taxonomy, and Assign schemas. Rust validates references and topology and assigns canonical IDs before publishing.                      |
| Ask Movroot | The user’s question and a bounded set of currently verified evidence with request-local references, coverage, and semantic details. Original contents, workspace paths, and evidence rejected by native privacy checks are omitted.                                  | `movroot_search_v1` with low reasoning, up to 1,536 output tokens, and a 64 KiB serialized request limit. Unknown or repeated evidence references are rejected. |

The native client caps response bodies at 256 KiB. Analyze bounds original images to 2 MiB and admits PDFs up to 256 KiB only when they meet the supported parser constraints. Original files may include embedded metadata. Coverage records distinguish complete text, bounded text excerpts or local samples, prepared images, and original bytes. Plain text, source code, and text data use a 32 KiB prefix and send up to 16 KiB. Office Open XML and OpenDocument samples use selected XML members, limited to 512 KiB per member and 16 KiB of transmitted text. Larger classic PDFs up to 4 MiB can use bounded plaintext samples when supported operators and unencrypted structure are present. PNG and JPEG preparation reads up to 16 MiB, retains the 8-megapixel decoder ceiling, and sends at most 2 MiB.

Content evidence uses a complete source hash for files up to 64 MiB. ZIP enumeration inspects at most 256 entries from at most 1 MiB of the central directory. Archives, media without a decoder, unsupported binaries, and files beyond the content budget can receive local metadata classification without a provider request. Metadata-only results provide no searchable content evidence. [File request implementation](../src-tauri/src/inference/file.rs) · [Organization schemas](../fixtures/organization-v2.json) · [Search request implementation](../src-tauri/src/inference/search.rs)

## Accounting and publication

The native scheduler starts at 16 concurrent inference requests and can increase to 32 as successful responses arrive under load. The shared governor spaces starts according to the advertised request budget, estimates token use, and uses returned quota and Retry-After values. Throttling reduces concurrency and pauses new starts for the longer of Retry-After or jittered exponential backoff. Analysis also waits for capacity when the request or token window is exhausted. Healthy, saturated traffic gradually restores concurrency. A single slow request occupies its own slot. The HTTP client disables automatic retries. The file scheduler can retry a complete HTTP 429 error without usage up to three times. Each retry rechecks the source and makes a fresh reservation. The rejected HTTP attempt stays visible in accounting. Before sending, Rust records both the reserve and a durable possible-send marker. Usage reported on a failure can still settle an attempt. A potentially sent request with unknown usage retains its exposure until reconciled, and retry requires deliberate authorization. The pricing fixture supplies local estimates. Meta’s usage and billing records are authoritative for actual charges.

Rust stages valid results before publication. Zod checks the staged candidate, and Rust verifies the receipt, current resource, and relevant digest before making the result available. Compatible published results can be reused locally without another provider request. [Transport](../src-tauri/src/inference/transport.rs) · [Pricing fixture](../fixtures/muse-ember-pricing.json)

## Provider references

- [Authentication](https://dev.meta.ai/docs/authentication)
- [Muse Ember](https://dev.meta.ai/docs/muse-ember)
- [Retrieve a model](https://dev.meta.ai/docs/api-reference/models/retrieve-model)
- [Responses protocol](https://dev.meta.ai/docs/protocols/responses)
- [Structured output](https://dev.meta.ai/docs/structured-output)
- [Pricing and rate limits](https://dev.meta.ai/docs/pricing-rate-limits)
