# fv-overview promise kinds

Generated from `fv-promises.json` by `cargo test` (`UPDATE_SCHEMA=1` rewrites it). `fv extract` suggests a promise when the group's code has its facts; the model writes its formula. `Terminates` is written by the CLI when a transaction has a lock timeout.

| Promise | Severity | Suggested when | Promise text | Hint for the formula |
| --- | --- | --- | --- | --- |
| SettledAtMostOnce | critical | status-credit | A pending row is settled at most once. | a formula over your state variables: no row is settled (and credited) by two processes or twice by one |
| BalanceMatchesSettled | critical | status-credit | The committed balance equals the sum of the committed settled rows. | a formula: the committed balance equals the sum of the amounts of the committed settled rows |
| NoLostUpdate | critical | read-update | An update computed from a read never overwrites a concurrent committed update. | a formula: the committed value equals the result of applying every committed change, in some order |
| WindowCovers | low | cutoff | When a run that read rows older than its cutoff finishes, every committed row older than that cutoff has been handled. | a formula: for each finished run (it committed and did not fail), every committed row whose timestamp is before the run's cutoff is no longer pending |
