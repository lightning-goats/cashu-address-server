# Native staging and rollback

Use the [disaster recovery runbook](disaster-recovery.md) for a lost host or
stale database. Keep any restore-only operations on a compatible binary.

## Current Lightning Goats pilot

The owner chose a limited, browser-first production pilot. The private staged
Android acceptance test was waived for this pilot. Android compatibility has
its own evidence requirements. The examples below still describe an isolated
rehearsal and remain available for validating upgrades and recovery.

The current production pins are CAS web `1eed59dd060f`, four CAS workers at
`a7c76143a2d4`, wallet `4d4bf54395fc`, HOME issuer `7994dcdda0d4` and CAS
schema 28. The automatic inbox routes and wallet runtime settings are scoped
to the existing pilot owner and address. Broader enrollment, paid plans and
the announcement remain gated by the owner.

The [CAS activation record](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7633301951)
identifies the deployed CAS artifact and ingress checks. The
[wallet activation and rollback record](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7636843951)
identifies the current artifact and its rollback target, `e34d05e72ad7`.
After a wallet-only switch, reopen the existing profile online and verify
signed inbox sync, balance and Activity. If the wallet must be rolled back,
keep both sets of assets available to installed clients during the transition.
Leave the issuer, reserve and CAS database in place.

The
[paired HOME and CAS checkpoint](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7634271680)
restored off-host with matching migration and journal fingerprints, scoped
inbox and monitor grants, and 14 individually matched journal commitments.
This checkpoint covers the attended browser-to-Android Cashu transfer.
Reconcile later issuer and reserve activity before any restore, even when
the CAS journal has not changed.
The operator also verified that a spent receipt returned no export.
[Transfer, spent receipt and ingress checks](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7633978169)

The [address review and export tests](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7634146774)
used an inactive wallet and a newer CAS source revision. The deployed pilot
cannot register a second account. Before inviting anyone, verify both owners
can receive automatically, each can read only their own receipts, and an
uninvited account cannot register. Repeat the test against the selected
signed builds and retain a way to drain accepted invoices during rollback.

The [schema 32 guest inbox experiment](planning/guest-automatic.md)
exercises both owners in isolation with the optional guest permission.
The existing signed recovery pair remains manual-only for the guest.
Neither changes the pilot or releases the invitation hold.

[Local monitoring](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7633605800)
covers the pilot queue and service health. A quiet journal does not establish
backup freshness or legacy route parity. Check the latest restored pair and
compare feeder, unrelated Lightning Address and NIP-05 behavior with the
approved baseline before and after a change.

The operator reported live outgoing Lightning settlement, a Cashu receipt from
stock Android and automatic credit from a wallet-created Lightning invoice.
The operator deferred the attended fresh-profile restore. Disposable browser
tests cover funded restore and stale-proof reconciliation. The operator also
deferred the first-time participant observation on desktop and mobile. Only the operator
initiates live payments.
[Outgoing check](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7603534763) ·
[Android receipt](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7629576162) ·
[Invoice receipt](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7630678131) ·
[First-use evidence](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7630971021)

## Read-only operator report

After applying the migrations and grants, run the aggregate report through the
local PostgreSQL peer identity. Use the actual role, database and socket path
agreed with the host owner.

```sh
sudo -u cas_metrics env CAS_DB_SOCKET=/var/run/postgresql \
  CAS_DB_USER=cas_metrics CAS_DB_NAME=cashu_address \
  /opt/cashu-address/current/cashu-address-server report
```

The JSON reports queue counts and ages, pending sat totals, issuance backlog
by keyset, proof observation
counts, relay attempt outcomes, and the CAS database size. It runs one bounded
aggregate query with a three-second timeout. Treat payment aggregates as
operator data. Keep the report out of public HTTP responses and unattended
public logs. A relay acknowledgment indicates relay acceptance. Proof states
are the latest observations from the mint. Backup age, host storage, clock
drift and mint reachability require their own checks.

Use the [deployment issue](https://github.com/lightning-goats/cashu-address-server/issues/1)
for the selected artifact, owner acknowledgments, host baseline and staging
results. These templates prepare an isolated deployment. Current resource limits
still require the measured lg1 baseline and benchmark.

## Fixed-pilot automatic delivery

Apply migration 0027 and the updated native role grants before starting the
new claimant and delivery workers. To opt in, set
`CAS_DELIVERY_NEW_SINCE_UNIX` in `delivery.env` to a fixed UTC Unix-seconds
boundary. Also set `CAS_FIXED_FREE_OWNER` and `CAS_FIXED_FREE_ALIAS` there to
the approved owner and alias already configured for CAS web. Choose the
boundary before opening new admissions. Stop any unfenced delivery worker
before starting fenced delivery. Leave the boundary unchanged across restarts.

The delivery worker publishes and observes only original ordinary Lightning
admissions at or after the boundary, in its configured domain and for that
owner and alias. The same filter covers refresh and retry. Legacy rows
without the migration's original-admission stamp, reconstructed journal
rows, and earlier admissions stay parked. A later settlement does not move
an older admission across the fence. Manual inbox access continues under
its existing owner policy. Omitting the fence retains the existing
domain-wide delivery behavior, so keep it configured throughout the pilot.
Receipt signing and wallet runtime delivery-signer configuration remain
separate.

## Set up the application boundary on lg1

1. Verify the release SHA and manifest against the approved handoff. Place
   the binary in `/opt/cashu-address/releases/<sha>/` and direct
   `/opt/cashu-address/current` to that exact directory. Keep both the current
   and previous verified artifacts.
2. Review the service accounts in `deploy/native/sysusers.conf` and create the
   lg1 roles with `systemd-sysusers /path/to/sysusers.conf`. Grant the effective
   Nginx worker the `cas-edge` group for its socket. The web unit's
   `SupplementaryGroups` lists the claimant, inbox, membership, Organization,
   Organization automation and profile service socket groups. Review effective
   group memberships and the enabled upstreams before startup.
3. Prepare a dedicated PostgreSQL database on lg1. With the local database
   administrator, review and apply `deploy/native/create-db.sql` in the
   maintenance database. Add the dedicated peer-authentication clauses from
   `deploy/native/pg_hba.conf.example` before the general rules. Validate the
   merged host file before any reload. Application units use role-specific
   database logins over the PostgreSQL Unix socket.
4. Place per-role env files and systemd credentials under
   `/etc/cashu-address` according to the templates. Provision independently
   scoped mint and journal client identities. Use the same route key on the web
   and claimant units. Share the delivery handoff key among claimant, inbox and
   delivery. Give the receipt signer its own signing key and scoped handoff key.
   Add the claimant's receipt credential drop-in only when zaps are staged.
   Ensure the claimant can traverse the parent of `CAS_ADMISSION_PAUSE_FILE`.
   Keep environment and credential files readable only by their intended
   owners. Keep the mint and reserve database on HOME.
5. Copy the reviewed systemd unit files and `cas.slice` into the staging
   service manager. Validate them and reload the unit definitions. With
   `/etc/cashu-address/migrate.env` in place, run `cas-migrate.service`
   explicitly, then apply `deploy/native/roles.sql` as `cas_migrate` to the
   CAS database. Record the applied versions and checksums before starting
   any application unit. The operator can redirect the reviewed SQL into
   `psql -f -` so the database role needs no read access to the operator's
   staging directory.
6. Start the selected application units explicitly. Use an owned parent
   directory with traversal for the intended proxy group and no group writes.
   The process binds a mode 0660 Unix socket. systemd cleans the runtime
   directory on service stop. Verify access using the real proxy identity and
   denial using an unrelated identity. Test restart and reboot behavior, then
   check owner, group and mode again. The templates use
   `CAS_EDGE_ENDPOINT=/run/cas-edge/http.sock`. Configure the staged proxy
   to use that exact path.

## Set PostgreSQL connection budgets

Set `CAS_DB_MAX_CONNECTIONS` per service in its environment file. Each native
process shares one pool across its database-backed features, including web
enrollment and public pages. Values from 1 to 8 are supported. When the setting
is absent the limit is 8. An invalid setting prevents database startup.

Before staging on lg1, sum the ceilings of the enabled service instances and
allow for migrations, reports, and recovery commands they may run alongside.
Keep capacity for PostgreSQL administration and any other databases on the
host. Rehearse the selected ceilings with concurrent discovery, callbacks,
settlement, issuance and inbox access. Inspect `pg_stat_activity` grouped by
CAS login and check claimant readiness and queue drain under that workload.

If several processes share a login, a per-process ceiling applies to each
instance. The database owner can enforce an additional aggregate limit for
that login using PostgreSQL's role connection limit. Coordinate any role limit
with the processes that need to use the login concurrently, including recovery.

## Stage the independent recovery service

The recovery owner uses `cas-recovery.service` on an independent protected
host. Place the encrypted records in its systemd state directory with mode 0700.
Give its private TLS frontend the `cas-recovery-http` group. Verify the
separate mTLS and bearer boundary and perform an off-host restore drill before
enabling invoice admission.

## Drain zap receipts during signer rotation

New zap invoices freeze the advertised signer in the encrypted recovery
journal and store a separate encrypted receipt handoff before returning the
invoice. The claimant can recognize payment and issue the original proofs
with receipt admission disabled. The signer publishes only after settlement.

Set `CAS_ZAP_ADMISSION_ENABLED=no` to pause new zaps while retaining the
claimant's receipt configuration and handoff key for reconciliation. Keep
the same receipt handoff encryption key while old obligations drain. For a
signer rotation, provision the trusted former signing key as the
`receipt-previous-signing-key` credential on the signer unit and set
`CAS_RECEIPT_PREVIOUS_SIGNER_ENABLED=yes` there. The signer selects the key
frozen for each invoice. Keep the request's allowed receipt relays reachable.
Before removing the former credential, pause new zap admission and allow
in-flight callbacks and recovery imports to finish. Run the aggregate
retirement check on every CAS domain that used the former key, using the
claimant's existing environment and journal and receipt handoff credentials. The
following command applies to the default native claimant configuration.

```sh
sudo systemd-run --wait --pipe --collect \
  -p User=cas_claimant -p Group=cas_claimant \
  -p EnvironmentFile=/etc/cashu-address/claimant.env \
  -p LoadCredential=route-key:/etc/cashu-address/credentials/claimant/route-key \
  -p LoadCredential=payment-key:/etc/cashu-address/credentials/claimant/payment-key \
  -p LoadCredential=delivery-handoff-key:/etc/cashu-address/credentials/claimant/delivery-handoff-key \
  -p LoadCredential=receipt-handoff-key:/etc/cashu-address/credentials/claimant/receipt-handoff-key \
  /opt/cashu-address/current/cashu-address-server receipt-key-status "$FORMER_RECEIPT_PUBLIC_KEY"
```

Use the former signer's verified public hex key. Require `safe_to_retire: true`
in every domain. The check counts pending quotes, unpaid current and expired
invoices, unfinished paid receipts, and obligations whose original signer
cannot be determined. It checks a persisted receipt handoff against its
journal evidence. An unreadable or conflicting handoff blocks retirement.
Keep the affected credentials available while reconciling the handoff.
An expired invoice can still settle. An empty paid
receipt queue alone does not clear the key. Repeat the check immediately
before removing the credential. Preserve a recoverable copy of the former
key through the accepted journal and backup retention period.

The signer supports one previous key at a time. Keep the current rotation
open while obligations require the previous key. Before planning successive
rotations, agree on authoritative mint evidence for terminal unpaid invoices,
their retention policy, and additional historical signer slots if required.

In isolated staging, admit a zap under the former key and let its BOLT11
expire. Rotate the active signer while retaining the former key, verify the
retirement check still lists the expired invoice, then simulate its late
settlement. Verify the resulting receipt under the former key and repeat the
retirement check after the receipt relay acknowledges publication.

The claimant periodically reconciles paid receipt jobs without a handoff.
For legacy records that lack a frozen signer and a signed signer tag,
`CAS_LEGACY_RECEIPT_PUBLIC_KEY` can identify the original signer once it is
independently verified. Apply this setting only if the remaining legacy
obligations all used that signer. Check `paid_zaps_missing_handoff` and stalled
receipt jobs after restore or rotation. A missing signer or handoff leaves the
receipt obligation pending while ecash issuance continues.

## Expired challenge cleanup

Apply migration 0020 and the grants, and add the `cas_cleanup` peer-authenticated
identity from the native templates. Place its reviewed configuration in
`/etc/cashu-address/cleanup.env`. In staging, start `cas-cleanup.service`
once and inspect its exit status and aggregate removal counts. Confirm the
role can execute the cleanup function and cannot read or directly delete
challenge rows.

The command deletes at most 1,000 expired signing challenges and 1,000
expired pending DNS claims per run. It uses a three-second statement timeout
and skips rows locked by another transaction. Rows are eligible 24 hours
after expiry. A full batch signals possible backlog. Check subsequent
counts and database health before increasing maintenance frequency.

The opt-in `cas-cleanup.timer` runs about one minute after the previous
run completes. Enable it only on the intended active database host after
the staging check. Stop the timer for rollback to a binary that predates
the command. Cleanup affects the active database. Review copies in backup
storage under the [privacy and retention policy](privacy-retention.md).

## Preserve existing ingress

Build a reviewed manifest with the canonical domain, all legacy Lightning names
including aliases and cached callback names, and a snapshot of the public
legacy NIP-05 directory. Compare it against the running lg1 routes and the
current public responses. The bundled synthetic `tools/ingress/manifest.json`
shows the input format. Supply the reviewed host-specific manifest to the
renderer for actual staging.

```sh
python3 deploy/ingress/render.py reviewed-manifest.json /path/to/stage/rendered
psql -d cashu_address -f /path/to/stage/rendered/reserve-legacy.sql
```

Run the SQL as `cas_migrate`. The transaction reserves every allocatable legacy
name and aborts if CAS already assigned one. Set `CAS_LEGACY_NIP05_FILE` to
the rendered JSON, and set `CAS_PUBLIC_PAGES_ENABLED=yes` on the staged web
unit to enable the merged directory. Record `manifest.sha256` in the handoff.

Use the `http.conf` and generated `legacy-map.conf` at Nginx HTTP scope.
Declare `cas_edge_origin` with the CAS edge Unix socket and
`cas_legacy_origin` with the existing legacy transport. In the staging
HTTPS vhost reconcile overlapping LNURL and NIP-05 locations with
`server.conf`. Preserve any effective legacy headers and policy while
moving its original targets to the named legacy locations. Leave unrelated
site routes and mint proxies untouched. Inspect the patch against the actual
site and run `nginx -t` before an explicitly approved reload.

CAS discovery and callback routes allow noncredentialed browser GETs from
other origins. Preserve any inherited security headers on those locations
when integrating the template, since a location-level `add_header` can
replace inherited headers. Verify cross-origin reads on both public paths,
including rejected requests. Legacy LNURL, account, and inbox routes follow
their own existing header policy.

Load `http.conf` once at HTTP scope for the primary and Organization vhosts.
The invoice callback limits are 8 requests per minute per source with a burst
allowance of 4, and 24 requests per minute per destination with a burst
allowance of 8. Excess requests receive HTTP 429 without delay. The
destination key combines the configured vhost's canonical name and the
normalized callback path, so query changes share the same allowance.
These starting limits apply per Nginx instance. Measure them against the
approved pilot workload and confirm the real-client IP configuration before
use behind an upstream proxy. [Nginx request rate limits](https://nginx.org/en/docs/http/ngx_http_limit_req_module.html)

Legacy callbacks are dispatched before the CAS rate limits. CAS discovery
and recovery use separate limits. The invoice limits govern callback
requests, while admitted invoices continue through the claimant's settlement
and recovery workers. Verify that another destination and the inbox remain
available after exercising the invoice limit in staging.

The claimant pauses new invoice creation for ten seconds after three failed
dependency calls. After the pause, one new invoice can test recovery. A
successful attempt restores regular admission. Another dependency failure
starts a new pause. Exact retries of a verified zap can return its previously
recorded, unexpired invoice during the pause. Settlement, issuance, delivery,
and inbox recovery continue on their existing paths.

Exercise every legacy name and cached callback with its raw query, plus unknown
names, oversized and valid zap requests, CAS callback HEAD, and NIP-05 with
and without `name`. Keep CAS and legacy upstreams failure-isolated. Verify that
the authorized edge route reaches CAS over the expected Unix socket. Exercise
both a stopped CAS process and a stopped private mint path. Only the merged
NIP-05 directory falls back during a CAS outage. Unknown payment names never
fall through to the herd.

## Private pilot monitoring

LG1 collects a read-only pilot aggregate every 60 seconds and evaluates it
every 30 seconds. The metrics login reads the scoped aggregate and existing
reports. The collector excludes parked historical jobs from actionable
delivery counts. Two successive evaluations of the same observation count
as one sample. The evaluator records transitions in the local journal.
[Monitor installation and verification](https://github.com/lightning-goats/cashu-address-server/issues/1#issuecomment-7632592438)

Check both timers, their last exit status and the local incident journal.

```sh
systemctl list-timers --all cas-pilot-producer.timer cas-pilot-monitor.timer
systemctl show cas-pilot-producer.service cas-pilot-monitor.service -p Id -p Result -p ExecMainStatus
journalctl -u cas-pilot-monitor.service --since '15 minutes ago' --no-pager
```

If the feed is stale or disagrees with the manual report, check the producer
first. Compare published and parked deliveries with the same eligible cohort.
LG1 retains a protected rollback for the monitor units and scoped grants.
Keep the existing v4 reports available during rollback. Legacy-route parity
and paired checkpoint ages show unknown until their independent inputs are
available. Continue manual route checks and off-host receipt verification.
External alert delivery still requires a separate release decision.

LG1 owns availability, capacity and route-parity checks. HOME owns mint,
reserve and journal readiness. Use the operator’s latest verified off-host
receipt to assess paired recovery age. Use an unknown value when the receipt
is missing. An alert calls for investigation and the established approval
process. It does not automatically change admission or restart services.

On lg1, apply `deploy/native/sysusers.conf` and `deploy/native/tmpfiles.conf` before enabling `CAS_CLAIMANT_OPS_ENDPOINT=/run/cas-claimant-ops/http.sock` for the claimant. The setgid runtime directory gives the operations socket to `cas-claimant-ops`. The `cas_metrics` account can read it. Keep the socket out of Nginx and keep the `cas_web` account outside the operations group. During staging, verify the socket mode is `0660` and verify access using both identities.

```sh
curl -sS --unix-socket /run/cas-claimant-ops/http.sock -o /dev/null -w '%{http_code}\n' http://localhost/live
curl -sS --unix-socket /run/cas-claimant-ops/http.sock -w '\n%{http_code}\n' http://localhost/ready
```

`/live` checks the claimant operations listener. `/ready` is `200` when the last fresh sample sees admission open, PostgreSQL available, an authenticated private mint keyset response, and an authenticated recovery-directory response. Otherwise it returns `503`. The claimant samples every 30 seconds and stops treating a sample as current after 75 seconds. A request to the operations socket reads the cached result. A readiness failure leaves existing claim and delivery workers available for reconciliation. An intentional pause reports `checks.admissions_paused=true`. The automatic invoice cooldown or an in-flight recovery probe reports `checks.invoice_admission_blocked=true`. The breaker state is local to the claimant process.

The recovery ingress owner must allow the exact `GET /private/cas/v1/recovery/ready` route under the same mTLS and claimant application credential controls used for recovery appends. This read-only probe checks that the configured directory exists with mode `0700`. Confirm free space and successful fsync separately during the journal drill. The mint probe verifies the configured private keyset contract and identity. Lightning settlement and reserve liquidity require separate evidence.

Run `cashu-address-server report` as `cas_metrics` against the local database socket. The report includes oldest paid-but-unissued age, invoice poll lag, one-hour issuance delay, due and retried jobs, expired leases, proof observation lag, recent relay ACKs, and merchant checkout reconciliation backlog. Version 3 adds `pending_issuance_by_keyset`. Version 4 adds `invoice_poll_oldest_due_seconds` for current and expired invoices and `paid_zaps_missing_handoff`. Current and expired polls use independent capacity. After expiry, repeat checks back off from one minute up to one hour. The claimant logs poll failures by queue. `/ready` includes process-lifetime invoice callback counters. Compare deltas and reset the monitoring baseline after a claimant restart. A returned invoice may be an idempotent retry. The unavailable count can include deliberate admission pauses or exhausted concurrency. Rejected requests include malformed terms, unknown addresses, and conflicts.

The one-hour cap limits retry scheduling for an individual expired invoice.
Queue position and mint latency add to the actual detection delay. The
published rehearsal binary detected a simulated late settlement after
62.82 seconds and issued it after 64.70 seconds with 80 due expired invoices
ahead of it on disposable PostgreSQL 18.6. The expired worker checks four
invoices serially per three-second cycle. A pass through 10,000 simultaneously
due invoices therefore requires about 125 minutes even before mint latency.
During staging, alert when `invoice_poll_oldest_due_seconds.expired` exceeds
300 seconds in two consecutive one-minute samples. Measure the actual
late-settlement tail on lg1 and approve a delay budget before live activation.

Initial staging thresholds assume a small pilot. Evaluate queue alarms over two consecutive one-minute summaries, and adjust thresholds after measuring the staged load and recovery drills.

| Signal | Initial threshold and action |
| --- | --- |
| Liveness or readiness | Page after two failed liveness checks 30 seconds apart. If readiness is `503` for two checks, inspect the failed dependency or the operator's pause. |
| Invoice success | Flag three new unavailable responses within five minutes outside an intentional pause. Review private dependency status and admission load. |
| Paid work | Investigate oldest paid-unissued age above 120 seconds with a nonzero paid balance. Page above 300 seconds. Use the one-hour issuance delay to check whether new work has recovered. |
| Poll and issuance leases | Investigate invoice poll lag over 60 seconds, job due lag over 120 seconds, or expired leases persisting across both checks. |
| Private delivery and zaps | Investigate pending `private_delivery` or `zap_receipt` work older than 300 seconds. Check retry counts and relay ACKs together. Review proof observation lag over 600 seconds. |
| Merchant renewal | Investigate merchant due lag above 300 seconds or expired checkouts with a growing backlog. Correlate with the isolated merchant's settlement data before changing entitlements. |
| PostgreSQL, journal storage and clock | Measure free space where PostgreSQL, WAL and the journal live. Alert before crossing the host's approved restore-space floor. Flag absolute clock drift over two seconds with the host time monitor. |
| Backups | Monitor the backup tool's latest confirmed off-host recovery point and restore-test age. Alert when either exceeds the pilot's accepted recovery objectives. Record an unknown value until the backup integration produces that evidence. |

## Pause and roll back

Set `CAS_ADMISSION_PAUSE_FILE=/etc/cashu-address/pause-admission` on the
claimant before startup. Create the file to stop new invoice admissions.
The claimant can still return a previously stored, unexpired invoice for an
exact zap retry. An already admitted request can finish. Workers continue
polling for late settlement, issuing locked proofs and publishing. Keep the
inbox and delivery available while pausing.
The disposable native mint test exercises the pause through callback retry,
settlement, issuance, delivery and partial-spend recovery.
[Protocol test evidence](protocol-tests.md#native-cas-payments-against-disposable-nutshell)

For a staged ingress rollback, restore the saved legacy site include and test
it before an approved reload. Keep the claimant and recovery lanes alive for
existing invoices. Keep an approved CAS callback route reachable while
already issued invoices drain. Confirm unpaid, paid, queued and issued counts
against authoritative state. A binary rollback requires schema compatibility and
a verified handoff of in-flight work. Restore drills use separate databases and
credentials. Production recovery must preserve every committed financial
operation and original proof set.

## Evidence and remaining gates

- `tools/ingress/test.sh` checks generated Nginx routes against two disposable
  socket origins. It verifies raw query preservation, no CAS invoice on HEAD,
  and continued legacy resolution during a CAS outage.
- `tools/postgres/test.sh` checks migrations, legacy reservations, role
  restrictions and application behavior using disposable PostgreSQL.
- `tools/ingress/test-units.sh` validates service, timer, and slice syntax
  with an existing executable.
- The hosted `Native systemd staging` workflow installs the tracked core
  units on a disposable Ubuntu VM. It applies migrations and grants over
  PostgreSQL peer authentication, tests claimant readiness with separate
  mint and journal mTLS identities, and exercises web access to the claimant
  and inbox sockets. It checks that an unrelated user cannot reach the web
  socket and that the web identity cannot reach the claimant operations socket.
  Web restart and stop cover runtime socket recreation and cleanup.
- The same workflow stages membership after verifying that its public catalog
  starts disabled. It tests signed Cashu checkout through the web socket and
  merchant mTLS, verifies the ingress identity lacks direct access to the
  membership socket, and checks that CAS activates the alias only after the
  disposable merchant reports redemption.
- `tools/ingress/test-socket-acl.sh` starts the native edge twice using
  disposable numeric identities. It checks that the proxy's supplementary
  group connects to the mode-0660 socket without write access to the socket
  directory, an unrelated identity is denied, and the server refuses a
  group-writable directory. The fixture requires noninteractive sudo for
  temporary directory ownership and to drop privileges with `setpriv`.
  Effective ingress, host identities, boot ordering, and egress policy still
  require staging on the intended hosts.
- The PostgreSQL roles and Nginx includes are templates for the operators'
  effective configuration. Stage and verify actual role grants, lease
  processing and proxy access using fixture credentials before enabling payment
  features.
