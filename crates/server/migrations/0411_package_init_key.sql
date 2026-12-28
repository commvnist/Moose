-- no-transaction
-- Finds a last-resort key package by the hash of its first key (delivery.rs,
-- `PACKAGES_WITH_KEYS`). One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS key_packages_init_key ON key_packages (space, sha256(substring(package from 11 for 1216))) WHERE last_resort;
