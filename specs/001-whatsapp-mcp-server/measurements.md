# Performance measurements (SC-001..SC-003)

Release measurements on this Apple Silicon Mac, against the synthetic fixture from
`tests/support` (`MESSAGE_COUNT = 1_000_000`). No WhatsApp, Claude, or `wame`
app-data directory was read. No library code was changed.

Machine, collected by Claude (sysctl was blocked in this session):

- model: Mac17,3
- CPU: Apple M5, 10 cores
- memory: 24 GiB (25769803776 bytes)
- macOS: 26.7.3
- Cargo: 1.95.0 (`f2d3ce0bd 2026-03-21`), host `aarch64-apple-darwin`
- library commit: `d4ea9531a718f99506aa00d2c4438c38ddca81cb`

The benches call that commit. They are the only code added for this measurement.

## Commands

```bash
cargo bench --bench search
cargo bench --bench sync
```

`cargo bench --bench search` produced the SC-001 figures and exited 0. It was not
re-run after the sync-bench date spread. `cargo bench --bench sync` was re-run
after that spread and exited 0; its figures are SC-002 and SC-003 below.
Criterion printed `Gnuplot not found, using plotters backend`. Change percentages
compare with an earlier run stored in `target/criterion`. They are not a library
change. Scratch directories for both benches are under
`CARGO_TARGET_TMPDIR/t045-scratch`, inside the ignored build directory.

## What was timed

Fixture build and decode are setup. They are not part of the three figures.

- **SC-001.** Nearest-rank 95th percentile of individual `index::query::search::search`
  calls: rank `ceil(0.95 * n)` (`(n * 95).div_ceil(100)`), 1-based. Ties break by
  query index, then round. One untimed pass of the mix is excluded. Then 10 rounds
  of the 16 queries below (160 calls). `limit` is the product default (20) except
  where a filter is named. Criterion then times each query again (flat sampling,
  sample size 10, 200 ms warmup, 2 s measurement target).
- **SC-002.** `index::sync::full` of the decoded 1,000,000-message batch into an
  empty directory. Before decode, the bench sets `ZMESSAGEDATE` so those messages
  are evenly spaced from Unix `1605392000` through `1700000000` (1095 days, three
  365-day years). Flat sampling, sample size 10, 1 ms warmup, 1 s measurement
  target. Each call is one sample. The warmup call is excluded from the mean and
  median below. `now` for this rebuild is `1700000000`.
- **SC-003.** After `fixture::insert_message` appends 1,000 rows at the next
  1,000 seconds (`1700000001` through `1700001000`), `index::sync::incremental`
  on a copy of an index built from the original batch. The copy is outside the
  timed section. `now` is `1700001001`, one second after the newest appended row.
  `reply_window_days` is `cli::config::Index::default()` (14). Same sampling as
  SC-002. Scope is `cli::config::Scope::default()` (`all`, empty lists) for both
  syncs.

The 14-day re-read window then covers the end of that three-year span, not the
whole history.

## Setup (not the success-criterion figures)

| Step | search bench | sync bench |
| --- | ---: | ---: |
| Fixture build | 15.513 s | 17.494 s |
| Spread `ZMESSAGEDATE` | — | 0.721 s |
| Decode | 0.359 s | 0.382 s |
| One full sync | 17.007 s | 21.073 s (baseline for SC-003, not a sample) |
| Search warmup pass | 2.188 s | — |
| Append 1,000 messages | — | 0.071 s |

## SC-001 — search p95 < 200 ms

**Not met for ultra-common tokens — accepted by the owner as a known limit (2026-11-28).**
Pooled nearest-rank p95 of 160 calls: **931.104 ms** (`931104125` ns).

The synthetic token `mensaje` appears in every one of the 1,000,000 messages.
Date-ranked search on it is about 930 ms, relevance about 280 ms, the `mens*`
prefix about 300 ms, and filtered forms about 160–285 ms. Rare words, phrases,
OR, chat-scoped and miss queries are at most 0.2 ms. Real chats rarely have one
word in every message. No optimisation was attempted; the owner accepted this
limit on 2026-11-28.

That sample is a `date-rank` call (`mensaje`, ordered by date). That query is
1/16 of the mix. The ten slowest calls are all `date-rank` (max 955.224 ms), so
the 95th percentile falls in that group.

Per query, `n = 10`, so the nearest-rank p95 is the slowest of those ten calls.
The Criterion column is the point estimate from the later flat-sampling run.

| Query | Call | Slowest call | Criterion point estimate |
| --- | --- | ---: | ---: |
| rare-accent | `reunión` | 0.087 ms | 66.196 µs |
| rare-word | `mañana` | 0.077 ms | 66.856 µs |
| common | `mensaje` | 290.901 ms | 278.51 ms |
| two-terms | `mensaje 00042` | 9.599 ms | 9.4255 ms |
| phrase | `hola grupo` | 0.140 ms | 97.377 µs |
| miss | `zzqq-no-such-token` | 0.060 ms | 49.519 µs |
| chat | `reunión`, chat `Ana Pérez` | 0.092 ms | 71.244 µs |
| sender | `mensaje`, sender me | 161.889 ms | 157.47 ms |
| date-rank | `mensaje`, rank date | 955.224 ms | 929.10 ms |
| date-window | `mensaje`, ts in `[1700000100, 1700000200)` | 50.096 ms | 48.333 ms |
| prefix | `mens*` | 300.544 ms | 296.13 ms |
| either | `reunión OR foto` | 0.193 ms | 99.454 µs |
| kind | `mensaje`, kind `text` | 284.510 ms | 283.28 ms |
| direction | `mensaje`, direction in | 173.571 ms | 170.62 ms |
| named-sender | `hola`, sender name `Ana Pérez` | 0.148 ms | 54.898 µs |
| group-chat | `grupo`, chat `Familia` | 0.104 ms | 72.355 µs |

Selective queries are under 0.2 ms. Queries that match on the common token
`mensaje` (and the `mens*` prefix) are over 200 ms, except the narrow date window.

## SC-002 — full rebuild < 5 min

**Met.** Mean of the 10 measurement calls: **19.406 s** (Criterion point estimate;
95% CI 17.518 s .. 22.122 s). Median of those 10: **17.604 s**. Fastest 17.343 s,
slowest 27.551 s. Two calls (26.125 s and 27.551 s) pull the mean above the median.
Warmup call 18.338 s, excluded from the mean and median.

Measurement calls, in run order, nanoseconds:

`27551160500`, `26124927708`, `17766710833`, `17551618459`, `17624086167`,
`17583949250`, `17342859583`, `17498493791`, `17371055833`, `17647379625`.

## SC-003 — incremental after 1,000 new messages < 5 s

**Met.** Mean of the 10 measurement calls: **595.84 ms** (Criterion point
estimate; 95% CI 594.88 ms .. 596.85 ms). Median of those 10: **595.820 ms**.
Fastest 593.016 ms, slowest 598.819 ms. Warmup call 638.516 ms, excluded from
the mean and median.

Measurement calls, in run order, nanoseconds:

`598103916`, `594566958`, `596195375`, `594897333`, `596274750`,
`595597542`, `596042042`, `598819000`, `593016459`, `594930750`.

With the history spread over 1095 days, the 14-day window no longer covers every
row. No library code was changed.
