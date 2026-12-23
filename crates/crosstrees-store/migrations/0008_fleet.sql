-- Fleet persistence (ARCHITECTURE §5.3/§6, ADR 0016/0020): the v1 tables
-- anticipated nodes and leases; this adds the identity anchor (the pairing
-- allowlist lives in `nodes.node_id` — membership is revocation) and the
-- lease lifecycle needed for reclaim and re-dispatch.
--
-- `nodes.node_id` is the hex Ed25519 public key of a peer/cloud node; local
-- executors keep NULL (they are not paired over the wire). SQLite cannot add
-- UNIQUE columns, so uniqueness rides on unique indexes — and a unique index
-- happily allows many NULLs, which is exactly the local-executor case.
ALTER TABLE nodes ADD COLUMN node_id TEXT; -- NULL: local executor
ALTER TABLE nodes ADD COLUMN capabilities TEXT NOT NULL DEFAULT '{}'; -- JSON NodeCapabilities
CREATE UNIQUE INDEX nodes_node_id ON nodes (node_id);

-- Lease lifecycle: an assignment carries a lease TTL; an unresponsive node's
-- lease lapses, the run is reclaimed, and the work re-dispatches.
-- status: active | expired | reclaimed | released.
ALTER TABLE leases ADD COLUMN lease_id TEXT;
ALTER TABLE leases ADD COLUMN assignment_id TEXT;
ALTER TABLE leases ADD COLUMN status TEXT NOT NULL DEFAULT 'active';
ALTER TABLE leases ADD COLUMN renewed_at TEXT;
CREATE UNIQUE INDEX leases_lease_id ON leases (lease_id);
CREATE UNIQUE INDEX leases_assignment_id ON leases (assignment_id);

CREATE INDEX leases_status ON leases (status);