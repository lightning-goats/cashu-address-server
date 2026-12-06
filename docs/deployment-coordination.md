# Deployment coordination

The [lg1 deployment issue](https://github.com/lightning-goats/cashu-address-server/issues/1)
is the durable handoff record. Acknowledgment and the lg1 GitHub identity are
pending. The repository is public with Issues enabled. The branch rules
endpoint on main reported no rules. Changes use pull
requests for review.

CAS stages on lg1 with native systemd, a restricted Nginx Unix socket and local
PostgreSQL. The HOME mint and reserve stay on HOME. The claimant uses the
existing private transport with verified mTLS and scoped credentials. The lg1
owner supplies the OS and architecture, resource baseline, ingress compatibility
and reserved-name digest before release targeting. Production activation needs
explicit operator authorization.
