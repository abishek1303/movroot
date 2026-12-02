# Organization and Search follow-up

The [original benchmark report](report.md) preserves the original outcomes and the successful 2,203-file analysis. Its macOS installer was built from `4c4298eac258ce48cfe27df18f3a04697f0255e8` with local scheduler and credential changes. The preserved DMG matches SHA-256 `96d29da34d82f661cdae48dc4ed597cb4d0bc87573d643dad61b92b3919106c5`.

## Direct organization diagnosis

The 36-file Direct step received HTTP 200 and reconciled its usage. Native validation stopped it at `proposalFolderEvidence`, before the renderer verdict or plan publication. That error can mean the evidence array had a count outside one to three or contained an unknown alias. The rejected response was discarded, so the records cannot distinguish those cases. The request and validator both use the references from the same set of cards. The original prompt asked Ember to use supplied references but omitted the field-level requirement of one to three exact `files[].ref` strings per new folder.

The Direct prompt now spells out that requirement. A reconciled rejection for that specific validation code allows one corrective attempt with fixed feedback and a new reservation under the same run and shared budget caps. Both attempts remain in the ledger. Regression tests cover empty and unknown evidence, publication through the verdict gate, insufficient budget, unknown usage, and the single retry limit.

## Search replay

Offline replay of the original questions over the preserved full-corpus catalog found relevant published analyses for all four expected files. The ranks below are from the SQLite candidate replay. Each analysis contained a long digit run in at least one field, which caused the production evidence projection to discard the candidate before Ember could rank it.

| Original question                                 | Expected file          | SQLite rank | In original Ember evidence |
| ------------------------------------------------- | ---------------------- | ----------: | -------------------------- |
| Anaheim normals                                   | `NOAA-USC00040192.csv` |           1 | No                         |
| Station near 30.78, −83.28                        | `NOAA-USW00093845.csv` |          26 | No                         |
| Houston Sugar Land Memorial and Indianapolis NWFO | `NOAA-USW00012977.csv` |           3 | No                         |
| Houston Sugar Land Memorial and Indianapolis NWFO | `NOAA-USC00124260.csv` |           1 | No                         |

Search keeps the relevant semantic text after redacting long digit runs. Existing guards still exclude sensitive analyses, private markers and disallowed file evidence. The request asks Ember to assess each named entity and acknowledge partial evidence. Offline tests cover a two-file answer with verified request references and confirm that the long identifiers and private email are withheld.

## Live verification scope

Use the same published analyses in a copy of the benchmark catalog. Run one 36-file Direct proposal and the three frozen Search questions. Verify that the proposal opens in review and appears as a published plan, then verify returned files against the expected evidence. Preserve the original run records and measure the follow-up separately. Live verification and its installer provenance are pending.
