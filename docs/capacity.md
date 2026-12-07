# Preliminary CAS capacity evidence

Run the fixture on HOME with a disposable PostgreSQL 16 installation and an
idle build runner. It opens a private database socket and uses only simulated
mint and relay behavior. It exercises actual enrollment signatures, LNURL
handlers, encrypted journal writes and fsync, quote verification, settlement
polling, proof validation, durable private envelopes, relay refusals and queue
catch-up. It also takes a PostgreSQL logical backup and restores it into a
second isolated database to compare issuance row counts.

```sh
tools/benchmark/run.sh /usr/lib/postgresql/16/bin /path/to/new-capacity-output
python3 tools/benchmark/merge.py /path/to/new-capacity-output/application.json
```

The report identifies the commit, sample window, available logical CPUs,
filesystem, operation counts, p95 and p99 durations, and measured fixture
costs. The runner samples process-tree proportional set size (PSS) and file
descriptors approximately every 50 ms. CPU totals reflect sampled processes
and are a lower bound for children that exit between samples. Relay bytes are
encoded event sizes and omit WebSocket, TLS and TCP overhead. Per-payment
size estimates reflect page allocation and concurrent queue jobs in this
fixture. Keep the raw report with the candidate revision.

The benchmark uses two concurrent callbacks for steady activity, eight for
a burst, and 24 to exercise overload admission. The synthetic mint settles
payments after a small fixed delay. Relay refusal and catch-up form separate
bounded phases. The method excludes production Nginx, SSH, network RTT,
steal, independent relay latency, long-term DB bloat and scenario-specific
backup retention. A logical restore of the fixture is different from the
independent journal replay drill.

## Handoff and fit decisions

lg1 supplies current edge measurements and jointly measured scenario peaks.
The HOME mint owner supplies a transferable mint and reserve report. Use
`--lg1` and `--home-mint` to identify those input JSON files in the merge.
lg1 may populate available `capacity` and measured `joint_peak` for
`edge`, `edge_cas`, and `edge_cas_mint` under `scenarios`. Units are
`cpu_cores`, `ram_bytes`, `disk_bytes`, `iops`, and
`egress_bytes_per_second`. Each scenario records `measured_joint_window`
and gates for edge latency, memory pressure, backup/restore space and backlog
drain. The initial example reserve threshold is 25 percent so operators
can accommodate short bursts and verify operational space. It is a reporting
criterion. Effective unit limits need staging measurements.

The merge leaves missing inputs unknown. It uses observed joint peaks and
reports raw and fractional margins without summing unrelated percentiles.
The provisional pilot fit and future mint fit remain **UNKNOWN**. The future
case also needs a separate assessment of common-host failure, operator and
provider access, credential isolation, off-host recovery and measured outage
benefit. The optional working-data projection is a lower bound. WAL retention,
logs, staging, backup copies, scratch space and observed retry history must
be added before a six- or twelve-month capacity decision.
