# Organization and Search follow-up

The [original benchmark report](report.md) preserves the original outcomes and the successful 2,203-file analysis. Its macOS installer was built from `4c4298eac258ce48cfe27df18f3a04697f0255e8` with local scheduler and credential changes. The preserved DMG matches SHA-256 `96d29da34d82f661cdae48dc4ed597cb4d0bc87573d643dad61b92b3919106c5`.

## Direct organization diagnosis

The 36-file Direct step received HTTP 200 and reconciled its usage. Native validation stopped it at `proposalFolderEvidence`, before the renderer verdict or plan publication. That error can mean the evidence array had a count outside one to three or contained an unknown alias. The rejected response was discarded, so the records cannot distinguish those cases. The request and validator both use the references from the same set of cards. The original prompt asked Ember to use supplied references but omitted the field-level requirement of one to three exact `files[].ref` strings per new folder.

The Direct prompt now spells out that requirement. The first follow-up passed the evidence check but failed the separate description check. The native validator limits each folder's `rule` and `why` to 144 UTF-8 bytes combined, a constraint also missing from the original prompt. The revised prompt gives both limits. A reconciled rejection for either code allows one corrective attempt with fixed feedback and a new reservation under the same run and shared budget caps. Both attempts remain in the ledger. Regression tests cover empty and unknown evidence, overlong descriptions, publication through the verdict gate, insufficient budget, unknown usage, and the single retry limit.

## Search replay

Offline replay of the original questions over the preserved full-corpus catalog found relevant published analyses for all four expected files. The ranks below are from the SQLite candidate replay. Each analysis contained a long digit run in at least one field, which caused the production evidence projection to discard the candidate before Ember could rank it.

| Original question                                 | Expected file          | SQLite rank | In original Ember evidence |
| ------------------------------------------------- | ---------------------- | ----------: | -------------------------- |
| Anaheim normals                                   | `NOAA-USC00040192.csv` |           1 | No                         |
| Station near 30.78, −83.28                        | `NOAA-USW00093845.csv` |          26 | No                         |
| Houston Sugar Land Memorial and Indianapolis NWFO | `NOAA-USW00012977.csv` |           3 | No                         |
| Houston Sugar Land Memorial and Indianapolis NWFO | `NOAA-USC00124260.csv` |           1 | No                         |

Search keeps the relevant semantic text after redacting long digit runs. Existing guards still exclude sensitive analyses, private markers and disallowed file evidence. The request asks Ember to assess each named entity and acknowledge partial evidence. Offline tests cover a two-file answer with verified request references and confirm that the long identifiers and private email are withheld.

## Live follow-up

The first follow-up used a local macOS DMG built from clean commit `2497fe694f057c67847aa99873101f6dd8ef79c9` with SHA-256 `e314590bd1b4eda381fa411a9834258d774ecf8e1f975ce5955759ff8d13896a`. It reused a copy of the original catalog and restored all 36 sample analyses from cache. The Direct proposal ended in 5.407 seconds with `proposalFolderDescription` and published no plan. Its estimated cost was $0.0017253.

| Search                                            | Verified file references                                             | End-to-end time | Estimated cost |
| ------------------------------------------------- | -------------------------------------------------------------------- | --------------: | -------------: |
| Anaheim climate normals                           | `NOAA-USC00040192.csv` from both folders, and `NOAA-US1CAOR0039.csv` |        79.843 s |     $0.0016607 |
| Station near 30.78, −83.28                        | `NOAA-USW00093845.csv`                                               |        29.725 s |     $0.0015743 |
| Houston Sugar Land Memorial and Indianapolis NWFO | `NOAA-USW00012977.csv` and `NOAA-USC00124260.csv`                    |        15.569 s |     $0.0015921 |

All three expected search results were verified. Provider response times were 1.579–2.286 seconds. The larger times in the table are end-to-end observations from the app. The Anaheim hits include one physical copy in each test folder.

The second proposal used a local macOS DMG built from clean commit `ce5e9f8f11c0dcc7be79893ac3b14252e36945f5` with SHA-256 `2059e276cf8506eb2d874d53ce6ad16a8ca53d6e070daa4591b217225ae6c0fd`. The build passed disk image and ad-hoc signature integrity checks. The [GitHub release build](https://github.com/abishek1303/movroot/actions/runs/46940989402) packages the same final source revision with independently generated installer hashes.

The 36-file proposal published a complete plan and opened in Review changes on the first response. It proposed five folders, 25 moves and zero renames. The folders were Air Pressure and Wind, Historical Station Records, Ocean Stations and Tides, Precipitation and Snow, and Temperature Maps and Soundings. The recorded run took 7.060 seconds after admission, including 6.688 seconds for the provider response. A macOS Keychain wait preceded admission. The plan was reviewed and no filesystem changes were applied.

The follow-up made five paid calls across both clean builds and reused the published sample analyses with zero file-analysis calls. It recorded 49,721 input tokens, zero cached input tokens, and 6,109 output tokens including 3,473 reasoning tokens. It added an estimated $0.0080266 against the approved $0.18 increment, for $1.328043932 in cumulative local benchmark estimates and $0 outstanding exposure. Provider-attributed invoice totals were unavailable. [Follow-up JSON](followup.json)

## Published release

The packaging workflow verified both GitHub attestations against `ce5e9f8f11c0dcc7be79893ac3b14252e36945f5` and the expected workflow. Independent downloads matched the published checksums. [GitHub Release](https://github.com/abishek1303/movroot/releases/tag/movroot-ce5e9f8f11c0dcc7be79893ac3b14252e36945f5)

| Published installer | SHA-256                                                            |
| ------------------- | ------------------------------------------------------------------ |
| macOS ARM64 DMG     | `77e1512e6d32af258a60d84c64a3bd6194e90e034c6efd0f6b8aaed7a7419462` |
| Windows x64 EXE     | `673d2962fa91ce8cbed0f144b5033bc6e2ed38023c385df5a10a31b25a696b7e` |
