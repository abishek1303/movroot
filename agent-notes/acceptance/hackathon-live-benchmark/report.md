# Movroot benchmark evidence

Results from the supplied catalog. USD figures based on recorded usage are estimates.
Search attempts include the entire isolated catalog. Concurrency and 429 counts reflect observed transport events.

| Metric                                 | Value                                                                                                                                                                                                                                                                   |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Commit                                 | 4c4298eac258ce48cfe27df18f3a04697f0255e8 with local scheduler and credential changes                                                                                                                                                                                    |
| Installer SHA-256                      | 96d29da34d82f661cdae48dc4ed597cb4d0bc87573d643dad61b92b3919106c5                                                                                                                                                                                                        |
| Corpus manifest SHA-256                | 512c18dee35b82a8080f266e47693f6980336909441cb087d701a490b4b0a81a                                                                                                                                                                                                        |
| Discovered files                       | 2204                                                                                                                                                                                                                                                                    |
| Discovered bytes                       | 262936815                                                                                                                                                                                                                                                               |
| Formats                                | .csv (2110), .jpg (5), .png (49), .tsv (40)                                                                                                                                                                                                                             |
| Fresh published analyses               | 2203                                                                                                                                                                                                                                                                    |
| Cache reuse events                     | 2239                                                                                                                                                                                                                                                                    |
| Terminal outcomes                      | {'provider': 2203, 'skipped': 1}                                                                                                                                                                                                                                        |
| Skipped reasons                        | {'retryRequired': 1}                                                                                                                                                                                                                                                    |
| Analysis seconds including warm rescan | 537.232                                                                                                                                                                                                                                                                 |
| Fresh files/s including warm rescan    | 4.100649253953599                                                                                                                                                                                                                                                       |
| Possible API sends                     | 2244                                                                                                                                                                                                                                                                    |
| Tokens                                 | {'input_tokens': {'total': 11803733, 'reported_attempts': 2244}, 'cached_input_tokens': {'total': 3690208, 'reported_attempts': 2244}, 'output_tokens': {'total': 987808, 'reported_attempts': 2244}, 'reasoning_tokens': {'total': 270331, 'reported_attempts': 2244}} |
| Observed API starts                    | 2244                                                                                                                                                                                                                                                                    |
| Observed HTTP 429s                     | 0                                                                                                                                                                                                                                                                       |
| Observed retries                       | 0                                                                                                                                                                                                                                                                       |
| Peak analysis concurrency              | 18                                                                                                                                                                                                                                                                      |
| Average analysis concurrency           | 6.563119843940793                                                                                                                                                                                                                                                       |
| Estimated total USD                    | 1.320017332                                                                                                                                                                                                                                                             |
| Provider-reported attributable USD     | Unavailable                                                                                                                                                                                                                                                             |
| Outstanding USD                        | 0.0                                                                                                                                                                                                                                                                     |
| Estimated USD per fresh file           | 0.0005896065474353155                                                                                                                                                                                                                                                   |
| Estimated USD per 1,000 fresh files    | 0.5896065474353155                                                                                                                                                                                                                                                      |

## Scope and verification

The live corpus had 704 Library of Congress files and 1,500 NOAA Monthly Climate Normals tables. The catalog recorded 2,203 fresh publications and one schema rejection from 2,204 inference requests. The pilot and main analysis windows totaled 494.258 seconds, including local quota waits. Throughput across those windows was 4.46 fresh files per second. The 42.974-second warm rescan reused 2,203 results without a provider call. Its remaining file required an explicit retry because the original result failed schema validation.

The benchmark used an isolated local build, an $8 approved ceiling, and a $6 application analysis limit. Actual invoice attribution was unavailable at export time. The ledger reconciled every recorded request. The 36-file proposal sample used separate copies and incurred its own analysis charges. Those charges are included in total benchmark expenditure and excluded from the unique corpus counts and normalized analysis rates. Local estimates use the app’s recorded token usage and pricing rules.

## Organization

- failed in 4842 ms. 0 folders, 0 moves and 0 renames. Estimated USD 0.001529600.

The direct 36-file proposal stopped after the validator rejected missing or invalid file evidence for a folder. It published no draft or proposed actions.

## Search

- Query 1. 2173 ms end-to-end. Estimated USD 0.000762400.
- Query 2. 9390 ms end-to-end. Estimated USD 0.001050000.
- Query 3. 3199 ms end-to-end. Estimated USD 0.000873500.

See the JSON report for run status, accounting details and trace coverage.

## Verified search outcomes

- **Which file contains monthly climate normals for Anaheim, California?** Valid alternate Anaheim station. The expected Anaheim station was not cited. NOAA-US1CAOR0039.csv.
- **Where are the climate normals for the station near latitude 30.78 and longitude −83.28?** Nearby Valdosta station. The closest expected station was not cited. NOAA-US1GALW0008.csv.
- **Which two files summarize normals for Houston Sugar Land Memorial and Indianapolis NWFO?** No matching file. Neither expected reference was returned. No references.

[Follow-up diagnosis and verification](verification.md)
