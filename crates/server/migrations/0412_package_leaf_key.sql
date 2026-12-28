-- no-transaction
-- Finds a last-resort key package by the hash of its second key (delivery.rs,
-- `PACKAGES_WITH_KEYS`). One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS key_packages_leaf_key ON key_packages (space, sha256(substring(package from 1229 for 1216))) WHERE last_resort;
