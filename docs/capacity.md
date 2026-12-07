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

## HOME measurement at 05:11 UTC on 2026-12-07

The clean signed revision `1b673ac4d15e9c6c313358c2b901fdf39f74e03b` ran
for 5.20 seconds on Linux x86-64 with disposable PostgreSQL 16 and temporary
storage. It exercised the 136-payment workload, including settlement, proof
issuance, relay refusal and queue drain. The public report omits the kernel
release. [Machine-readable evidence](evidence/capacity-1b673ac.json)

| Workload | Concurrency | Completed / attempted | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Steady invoices | 2 | 32 / 32 | 15.82 ms | 20.27 ms |
| Invoice burst | 8 | 96 / 96 | 14.07 ms | 20.70 ms |
| Invoice overload | 24 | 8 / 128 | 12.69 ms | 12.83 ms |
| Settlement batches | 1 | 17 / 17 | 51.76 ms | 51.76 ms |
| Proof issuance | 1 | 136 / 136 | 7.43 ms | 9.14 ms |
| Relay refusal processing | 1 | 136 / 136 | 3.60 ms | 4.78 ms |
| Delivery catch-up | 1 | 136 / 136 | 1.77 ms | 2.67 ms |

Steady and burst throughput reached 220 and 843 fixture invoices per second.
The 24-client phase refused 120 callbacks under the configured admission
limit. That phase finished between resource samples, so its resource peak
is unknown. The fixture drained all 136 queued deliveries in 128 ms after
the simulated relay resumed. Sampled peak PSS was 7.19 MiB for the
application process tree and 67.76 MiB for PostgreSQL.

The allocation estimates were 7.50 KiB per enrollment and 24.82 KiB of
database space plus 10.86 KiB of encrypted journal storage per payment.
The run generated 3.47 MiB of WAL. Its 2.45 MiB logical backup restored
with matching issuance counts. Merging the report with no host-side
measurements returned **UNKNOWN** for current pilot fit and future mint
colocation. These results apply to the short disposable workload on HOME.

## HOME measurement at 04:31 UTC on 2026-12-07

The clean `da59d9b19212b7b399f8abc2a88c89aa2d4db1e6` checkout ran with
PostgreSQL 16, Linux x86-64, and temporary storage. The 4.60-second
observation started at 04:31:19 UTC and recorded 88 resource samples for
each process tree. The shared report omits the host kernel release.
[Machine-readable evidence](evidence/capacity-da59d9b.json)

| Workload | Concurrency | Completed / attempted | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Steady invoices | 2 | 32 / 32 | 9.32 ms | 9.36 ms |
| Invoice burst | 8 | 96 / 96 | 10.71 ms | 14.41 ms |
| Invoice overload | 24 | 8 / 128 | 8.08 ms | 8.17 ms |
| Settlement batches | 1 | 17 / 17 | 37.04 ms | 37.04 ms |
| Proof issuance | 1 | 136 / 136 | 5.36 ms | 5.71 ms |
| Relay refusal processing | 1 | 136 / 136 | 1.43 ms | 2.51 ms |
| Delivery catch-up | 1 | 136 / 136 | 0.78 ms | 1.42 ms |

The steady and burst phases recorded 324 and 966 fixture invoices per
second. The overload phase returned no invoice for 120 callbacks. The
simulated publisher drained 136 queued deliveries in about 58 ms after
the relay resumed. The benchmark observed peak PSS of 7.29 MiB for the
application fixture and 67.19 MiB for PostgreSQL across their sampled
phases. The overload phase finished between resource samples, so its
resource peak is unknown. The process tree measurements do not establish the
per-unit budgets of a multi-process lg1 deployment.

The run allocated about 7.50 KiB per enrollment and 25.24 KiB of database
space plus 10.85 KiB of encrypted journal storage per payment. It generated
3.44 MiB of WAL over the benchmark. The 2.45 MiB logical backup restored
with the same issuance row count. These are short-run measurements on
temporary storage. Measure host filesystem and concurrent backup costs
before applying unit budgets or sizing backup retention for lg1.

## Handoff and fit decisions

The lg1 owner can collect short host observations with the read-only
`sample-host.py` tool. Choose the real locally mounted filesystem, one block
device per storage layer, and the intended egress interface. The command below
uses example selections. Store the report in the owner's private workspace.

```sh
python3 tools/benchmark/sample-host.py \
  --revision "$(git rev-parse HEAD)" --host-class lg1 --workload quiet \
  --samples 12 --interval 5 \
  --filesystem edge=/ --disk edge=vda --network public=eth0 \
  --unit ingress=nginx.service > lg1-quiet.json
```

Repeat during representative streaming, backups, restarts and catch-up using
the available workload labels. The sampler reads Linux counters and makes
bounded `systemctl show` calls for the selected units. It uses no traffic
generator and requires no service changes or elevated permissions. The output
contains only operator-selected labels, window, sample counts, and aggregate
metrics. It groups direct gauge readings separately from interval rates by
their metric names. Missing optional counters are omitted. Disk latency values
are interval means of completed reads and writes. A percentile of those means
describes the observed intervals. [Linux I/O counters](https://docs.kernel.org/admin-guide/iostats.html) · [Pressure stall information](https://docs.kernel.org/accounting/psi.html) · [Cgroup v2 counters](https://docs.kernel.org/admin-guide/cgroup-v2.html)

Review the sampled window before entering joint peaks for the corresponding
scenario in the merge input. The sampler leaves provider ceilings, historical
tunnel availability, externally measured edge latency, backlog drain, and
restore-space acceptance to the operator. Track disk and network limits with
their corresponding devices and avoid counting the same I/O through two layers
or the same traffic on two interfaces.

lg1 supplies current edge measurements and jointly measured scenario peaks.
The HOME mint owner supplies a transferable mint and reserve report. Use
`--lg1` and `--home-mint` to identify those input JSON files in the merge.
lg1 may populate available `capacity` and measured `joint_peak` for
`edge`, `edge_cas`, and `edge_cas_mint` under `scenarios`. Units are
`cpu_cores`, `ram_bytes`, `disk_bytes`, `iops`, and
`egress_bytes_per_second`. Each scenario records `measured_joint_window`
with UTC Unix seconds in `begin` and `end`, and a positive
`sample_count`. The gates `edge_latency_ok`, `memory_pressure_ok`,
`backup_restore_space_ok`, and `backlog_drain_ok` take JSON booleans.
The report lists which evidence each scenario still needs.
The initial example reserve threshold is 25 percent so operators
can accommodate short bursts and verify operational space. It is a reporting
criterion. Effective unit limits need staging measurements.

The merge leaves missing inputs unknown. It uses observed joint peaks and
reports raw and fractional margins without summing unrelated percentiles.
The provisional pilot fit and future mint fit remain **UNKNOWN**. The future
case also needs a separate assessment of common-host failure, operator and
provider access, credential isolation, off-host recovery and measured outage
benefit. The optional working-data projection reports the database and
independent journal separately. It is a lower bound. WAL retention,
logs, staging, backup copies, scratch space and observed retry history must
be added before a six- or twelve-month capacity decision.
