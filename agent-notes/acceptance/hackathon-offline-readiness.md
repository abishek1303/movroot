# Hackathon offline readiness

## Candidate verification

- macOS Apple Silicon production DMG built with the locked toolchains. SHA-256 is `9ebb7c8fd69ca21b2c74bc797c8a6aba0612b8c7950a5d2582ae649aa633062a`.
- The local candidate passed disk-image verification, read-only mount, ARM64 binary inspection and strict ad-hoc signature verification. The copied app launched with Vite stopped and initialized a fresh isolated benchmark catalog. SQLite returned `ok` from `quick_check`. Browser-download Gatekeeper behavior, a separate standard OS account, Windows installation and GitHub attestation verification remain release acceptance checks.
- ClamAV 1.5.5, daily definitions 28199, reported zero detections on the local DMG and copied app. Gitleaks reported no hits in the release frontend and app tree. Its history hit was a fixture value in the fake-IPC browser test. Production dependency audits reported zero npm or RustSec vulnerabilities. RustSec retained informational warnings for two unmaintained dependencies, one yanked package and two unsoundness advisories. The Rustix warning covers xattr APIs unused by Movroot. The glib path is outside the shipped macOS and Windows targets.
- Frontend typecheck, lint, Prettier, Vitest (61 tests), and frontend production build passed. Rust formatting and 102 tests passed, including organization budget continuation, durable decode exclusions and the synthetic 10,001-file Apply/Undo test. Workflow YAML and shell syntax passed locally. The reporting utility exported a synthetic fixture to JSON and Markdown with the input catalog checksum unchanged.

## Screened corpus

The isolated local staging directory is `.movroot-local/benchmark/`. Its `screened/` folder contains 2,204 distinct SHA-256 entries totaling 262,936,815 bytes. The file formats are 2,110 CSV, 40 TSV, 49 PNG and 5 JPEG. Of these, 704 came from the Library of Congress and 1,500 are NOAA U.S. Monthly Climate Normals station tables. LoC bytes were checked against its published manifest. Source allowlists, type and size checks, image dimension checks, and ClamAV screening were applied. The scanner reported zero detections. Manifest entries retain provenance and a local digest. These are screened, format-compatible inputs. The production preparation path determines actual eligibility during the benchmark. [LoC source](https://data.labs.loc.gov/dot-gov/) · [NOAA data](https://www.ncei.noaa.gov/products/land-based-station/us-climate-normals)

`screened-manifest.csv` SHA-256 is `512c18dee35b82a8080f266e47693f6980336909441cb087d701a490b4b0a81a`. The `live-work/` folder contains the 36-file pilot listed in `pilot-manifest.csv`. Preserve these copies when growing the folder so the pilot results can be reused.

## Frozen pilot search references

| Question                                                                                 | Supporting file                                   |
| ---------------------------------------------------------------------------------------- | ------------------------------------------------- |
| Which file contains monthly climate normals for Anaheim, California?                     | `NOAA-USC00040192.csv`                            |
| Where are the climate normals for the station near latitude 30.78 and longitude −83.28?  | `NOAA-USW00093845.csv`, Valdosta Regional Airport |
| Which two files summarize normals for Houston Sugar Land Memorial and Indianapolis NWFO? | `NOAA-USW00012977.csv` and `NOAA-USC00124260.csv` |

These references were checked in the public CSVs offline. They are expected results for the later Search run.

## Remaining gates

Reconcile the team’s full Meta spend and unresolved exposure, approve the budget and data scope explicitly, and run the packaged application using the [benchmark procedure](../../scripts/benchmark/README.md). The live result, screenshot set and demo video belong to the subsequent submission pass. The final CI candidate still needs to build both installers and pass release provenance verification.
