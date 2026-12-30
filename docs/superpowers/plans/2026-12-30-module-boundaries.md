# Moose Module Boundaries Implementation Plan

**Goal** — Use the calls and shared-group names extractions to decide whether Moose should adopt a common `Module` trait, then make the server’s transaction and crate boundaries enforceable.

**Architecture** — Engine owns transport, request ordering, and restore coordination. Calls owns its live state, and shared-group naming owns its checkpoint and recovery state. The server stays in one process and gives each append one transaction owner.

**Stack** — Rust, Cargo, protobuf snapshots and frames, PostgreSQL through SQLx, and the existing WASM build and benchmark.

**Scope** — The architecture review in this conversation defines the trial. Existing call behavior is described in [Call keys](../../design/0014-call-keys.md). The decision after both client trials governs any work on a common trait. The server work can ship independently of that decision.

## Release constraints

- Preserve protocol frames, snapshot compatibility, database schema, deployment topology, and public Engine methods and events.
- Keep the `moosed` binary as the production deployment unit. Release the calls trial, names trial, append extraction, and crate split independently. Each release must pass `sh scripts/check.sh` in the project’s release environment.
- Measure restore time and WASM download size on main, after calls, and after names. Use the same inputs, toolchain, machine, and build settings. Agree on limits before evaluating either trial.

## Failure cases to verify

- A queued key request drains after leave and rejoin, and its reply has no effect on the new call (Task 2).
- Reconnect discards the old transport state while the calls that should continue recover through a fresh sign-in (Task 2).
- An older snapshot needs readers from before its saved names checkpoint and recovers using names for the earlier sequence (Task 3).
- A lost commit response leaves the submitter uncertain while readers still learn the committed entry in sequence (Task 5).
- A production facade can pull in private client code transitively even when all server imports use public helpers (Task 6).

## Task 1 — Capture the main baseline

**Files** — `scripts/wasm.sh`, `crates/wasm/src/lib.rs`, `web/package.json`, `web/scripts/compress.sh`.

- [x] Record the main SHA and Rust, wasm-bindgen, Node, and build settings. Use the existing WASM profile. Build the Node binding with `WASM_TARGET=nodejs WASM_OUT=target/module-bench sh scripts/wasm.sh`. From the repo root run:

  ```sh
  node -e 'const wasm = require("./target/module-bench/moose_wasm.js"); for (let i = 0; i < 5; i++) console.log(wasm.benchmark_engine(1000, 4000))'
  ```

- [x] Record every sample and the median of `joined_ms` and `restored_ms`. The export already takes the fastest of three internally. Use the same sampling rule for all revisions.
- [x] Run the standard production build with `npm --prefix web run build`. Record byte counts for the emitted WASM in `web/dist/assets` and its `.br` and `.gz` files. Use the compressed WASM bytes for the download-size decision.
- [ ] Record the agreed maximum deltas for both timing metrics and both compressed sizes alongside the baseline. Keep the raw samples available for repeat measurements near a limit.

### Main baseline measured on 2026-12-30

- Source archive of `main` at `e44667780ef6c92e69927af7a2a03031ed284891f2497f047f3fb3efd6d7a697`.
- Intel Core i9-13900K, x86-64 Ubuntu 24.04 under WSL2, kernel 6.18.58.1, 28 logical CPUs visible to WSL.
- Rust and Cargo 1.97.0, wasm-bindgen 0.2.130, Node 24.24.0, npm 11.21.3, and GNU gzip 1.12. Dependencies came from the repository lockfiles. Both bindings used the repository's `wasm` profile for `wasm32-unknown-unknown` and its standard path remapping and name stripping. The production build ran after `npm --prefix web ci`.
- The benchmark took five consecutive samples in one Node process after the builds finished. Input was 1,000 members and 4,000 entries. The export reported 4,002 entries in each sample.

| Sample | `joined_ms` | `restored_ms` |
| --- | ---: | ---: |
| 1 | 734 | 720 |
| 2 | 721 | 722 |
| 3 | 717 | 712 |
| 4 | 718 | 715 |
| 5 | 719 | 715 |
| **Median** | **719** | **715** |

Production asset `moose_wasm_bg-B0tcuIWy.wasm` and the verified compressed copies from the build.

| Variant | Bytes |
| --- | ---: |
| Raw | 7,203,079 |
| Brotli | 1,441,986 |
| gzip | 2,129,653 |

Performance limits are pending agreement.

## Task 2 — Extract calls behind a typed Engine boundary

**Files** — `crates/client/src/call.rs` owns call state and transitions. `crates/client/src/lib.rs` owns scheduling, frame decoding, and Engine assembly. Extend the calls tests in `call.rs` using the public Engine interface and reuse the existing fixtures.

**Interface** — Engine holds a `call::Calls` containing a private `BTreeMap<Id, Call>`. `Pending::Call(call::PendingCall)` describes the token, presence, keys, and gone cases. Engine routes an associated response as `call::CallReply` after decoding and matching the request. The reply type covers the current token, ticket, acknowledgement, and error paths. Use Engine’s existing request, event, and clock facilities through a small call-specific interface. Keep the current malformed-reply handling in the routing path.

- [x] Add characterization tests before moving state. Drive `Engine::join_call`, `call_room`, `leave_call`, `disconnected`, `tick`, `take`, and `receive` as applicable. Correlate responses by IDs from outgoing frames. Assert against emitted frames and events.
  - `late_key_reply_does_not_affect_a_rejoined_call`: exercise an already-sent key request and one held in the rate queue. Leave and rejoin the same channel, release the queued work, and deliver old success and refusal replies. They must emit no new call effect or alter the new call’s retries. The fresh request’s reply must still take effect. Exercise a second channel to prove invalidation is channel scoped.
  - `call_recovers_after_transport_reconnect`: disconnect with pending call work, sign in again, and verify a fresh request and normal response for the continuing call. Check that the prior connection’s queued frames do not leak into the new one.
  - `removed_member_gets_no_later_call_keys`: pass a removal through the log event received by Engine. Verify the removed device receives no new keys. Also cover this device losing its own eligibility and observe the existing leave behavior.
  - `restored_engine_starts_with_no_calls`: snapshot with a live call, restore, and sign in. Verify call work resumes only after an explicit join.
- [x] Run the characterization tests on the original boundary and fix the fixture until it demonstrates each case. For the late-reply tests, temporarily disable invalidation and verify that the assertions detect the regression.
- [x] Move call lifecycle, per-call state, and key retry decisions into `Calls`. Keep request IDs, scheduling and rate accounting, byte encoding, and the ordered event output in Engine. Adapt existing call unit tests that directly seed the map so they use call-local fixtures or the public interface.
- [x] Preserve invalidation order. On the existing leave and rejoin paths, mark matching key requests gone in both the queue and the in-flight table before processing new call work. A queued request keeps its position, ready time, and wire payload. An already-emitted frame stays associated with its request ID. A gone response is consumed as a no-op after transport bookkeeping, for both success and error. Disconnect uses the existing queue and in-flight cleanup.
- [x] Run `cargo test -p moose-client call`, the characterization tests, and `cargo test -p moose-server --test call_keys` with the repository test setup. Repeat Task 1 measurements and record results against main.
- [ ] Run the full release checks in the release environment.

### Task 2 implementation notes

- `crates/client/src/call.rs` now owns the private live call map and the per-call state transitions. `Engine` matches responses to requests and translates them into call-specific replies. `crates/client/src/call/host.rs` supplies log, clock, and authorization inputs and queues effects synchronously. The host never pumps or handles frames while a call transition is running. This preserves the order of effects including a log fetch followed by a key send.
- Leave and rejoin invalidate only key requests for the affected channel. The scheduler keeps queue positions, ready times, request IDs already allocated, and payloads. A gone request never reaches the new call's reply handler. Transport-level rate handling still runs before call reply routing. Join-token and presence handling retain their existing rules. Call state remains absent from snapshots.
- `crates/client/src/call/tests.rs` drives the public Engine API and correlates replies with emitted wire requests. The fixture can hold a request in the rate queue to make leave and rejoin deterministic. The original implementation passed the four characterization tests, and disabling key-request invalidation made the late-reply test fail. The final test also checks both stale successes and refusals for queued and already-sent requests, keeps a second channel active to prove invalidation is scoped, and checks that a stale acknowledgement cannot postpone the new call's retry. Membership coverage includes removal of a peer and loss of this device's own eligibility.
- The call-filtered client suite passed 46 tests. After the final fixture and host changes, all 10 call-boundary tests, all five server call-key integration tests, and four real-client server integration tests passed. The latter covered leave/rejoin, eligibility removal, a server restart, and keeping live call keys out of snapshots. Workspace formatting, workspace Clippy, and WASM Clippy passed in the release script.
- Full release validation remains open. The WSL2 Docker port proxy exhausted local TCP ports during the workspace Rust suite. Disposable host-network PostgreSQL and Valkey cleared those connection resets. The resulting Rust sweep was stopped after reproducing a blocking failure on clean main in the same WSL2 environment.

#### Calls trial measurements

Same WSL2 environment, tools, and inputs as the main baseline. The production web build passed. Each sample reported 4,002 entries.

| Sample | `joined_ms` | `restored_ms` |
| --- | ---: | ---: |
| 1 | 724 | 724 |
| 2 | 719 | 714 |
| 3 | 721 | 719 |
| 4 | 719 | 718 |
| 5 | 726 | 730 |
| **Median** | **721** | **719** |
| Change from main | +2 | +4 |

Production asset `moose_wasm_bg-DV8xJb5p.wasm` and the compressed copies verified by the build.

| Variant | Bytes | Change from main |
| --- | ---: | ---: |
| Raw | 7,205,443 | +2,364 |
| Brotli | 1,443,766 | +1,780 |
| gzip | 2,131,632 | +1,979 |

## Task 3 — Extract shared-group naming and coordinate restore

**Files** — Add `crates/client/src/restore.rs` for preparation and `crates/client/src/group_names.rs` for shared-group naming. Keep the assembly test with `Engine::restore` in `crates/client/src/lib.rs`. Shared-group names identify assigned groups at a log sequence. The existing `names_keys` module concerns the separate user-visible names mechanism.

**Interface** — `RestorePlan::prepare(state: &pb::ClientState) -> RestorePlan` yields the effective reader replay start and a shared-group naming action. The action distinguishes per-channel mode, shared mode with a zero replay limit and an optional first-read checkpoint, a saved map at the effective nonzero sequence, and a fetch at the sequence where the tracker starts. `GroupNames` owns the saved map until replay reaches its checkpoint, the pending sequence, and naming retry bookkeeping. Engine still owns the tracker, assignment, log replay, request handling, and the resume-fetch action.

- [x] Extend `a_restore_uses_shared_group_names_from_where_reader_history_begins`. Keep the current and older-snapshot cases. In the older-snapshot path, check the emitted `GetGroups` sequence through Engine on sign-in, feed the matching reply, and verify the restored group, early reader history, and successful continuation of log replay. Add a case with a mismatched returned map that leaves the checkpoint unresolved and does not advance replay.
- [x] Add preparation tests for per-channel mode, a zero replay start, a usable saved checkpoint, a missing checkpoint, and a saved checkpoint later than the effective start. Use the same validity checks for saved channel-key history as `replay_stays_from` and cover a malformed saved history record that should not move the start.
- [x] Compute the replay start once from `replay_from` and `channel_stays`. Use a saved map only at the computed checkpoint and retain the runtime check that it names exactly the reconstructed groups. If the saved map is missing, stale, or fails validation, request names for the effective checkpoint when signed in. Preserve zero-start replay and the current reject and retry behavior.
- [x] Wire restore in dependency order. Prepare from the decoded snapshot. Initialize the tracker, assignment mode and naming checkpoint. Load prerequisites currently required before replay, including keys waiting to be learned and device store data. Replay the governance log through Engine, applying or requesting names at the reader checkpoint. Restore the existing post-replay state and load saved groups and key history with their current checks. Keep the same protobuf fields and write the saved names checkpoint at the reader-history start.
- [x] Run `cargo test -p moose-client` and repeat the Task 1 measurements. Record both the change from main and the change from calls.
- [ ] Run the full release checks in the release environment.

### Task 3 implementation notes

- `crates/client/src/restore.rs` computes the earliest sequence required by valid saved channel-key history and selects the naming input before Engine replays the log. A zero replay limit can still have a saved names map at the first entry listing the device. The tracker reports that actual sequence during replay, and the map is accepted only if it matches there.
- `crates/client/src/group_names.rs` owns the saved map, pending checkpoint, retry state, and snapshot encoding for shared-group assignments. Engine owns the tracker and assignment, sends `GetGroups`, and resumes fetching entries after the module accepts a reply. A mismatched map leaves the checkpoint pending and reports the existing error.
- The older-snapshot assembly test passed on the original boundary before extraction. It now signs in with real Engine frames, checks the requested sequence, verifies replay stays paused with a mismatched reply, and confirms a matching reply resumes replay with the saved group and earlier reader history. A separate assembly test covers zero-limit snapshots with a saved nonzero naming checkpoint.
- The full client suite passed 615 tests with 3 ignored. Five server integration tests for group naming and restore passed. Workspace formatting, workspace Clippy, WASM Clippy, and the production web build passed. Full release validation still needs a release environment because of the WSL2 blocker recorded during Task 2.

#### Names trial measurements

Same WSL2 machine, tools, and inputs as Task 1. Each sample reported 4,002 entries.

| Sample | `joined_ms` | `restored_ms` |
| --- | ---: | ---: |
| 1 | 760 | 769 |
| 2 | 760 | 761 |
| 3 | 767 | 759 |
| 4 | 751 | 742 |
| 5 | 739 | 778 |
| **Median** | **760** | **761** |
| Change from main | +41 | +46 |
| Change from calls | +39 | +42 |

A same-session control rebuilt the calls revision and then repeated the names benchmark. Calls also ran slower than its earlier baseline in this session.

| Sample | Calls joined (ms) | Calls restored (ms) | Names joined (ms) | Names restored (ms) |
| --- | ---: | ---: | ---: | ---: |
| 1 | 758 | 744 | 759 | 764 |
| 2 | 748 | 727 | 772 | 747 |
| 3 | 721 | 747 | 761 | 740 |
| 4 | 729 | 739 | 734 | 751 |
| 5 | 747 | 739 | 736 | 743 |
| **Median** | **747** | **739** | **759** | **747** |
| Names change from same-session calls control | | | +12 | +8 |

Production asset `moose_wasm_bg-BMop6E3L.wasm` and compressed copies verified by the build.

| Variant | Bytes | Change from main | Change from calls |
| --- | ---: | ---: | ---: |
| Raw | 7,205,840 | +2,761 | +397 |
| Brotli | 1,443,840 | +1,854 | +74 |
| gzip | 2,131,735 | +2,082 | +103 |

## Task 4 — Decide whether to adopt the common trait

- [x] Review state ownership, lifecycle, and how effects and errors reach Engine. Review the ordering and recovery tests for each boundary.
- [x] Record the benchmark comparison, including the same-session repeat, and decide whether to adopt the trait.
- [ ] Compare the measured deltas with agreed limits and complete full release verification for the trials.

### Decision

Keep the concrete `Calls` and `GroupNames` interfaces. Both hide their mutable state behind Rust visibility, and Engine coordinates the order of requests, replies, and replay. Their lifecycle hooks have different contracts:

- Calls starts empty on restore. It handles typed replies and queues effects through the call host. Leaving or rejoining changes how Engine interprets replies to existing key requests, while request ordering stays with Engine.
- Group naming takes prepared snapshot input and waits for the reader tracker to reach the naming checkpoint. It validates the reply against the assignment and returns whether Engine can resume fetching entries. A mismatched map keeps replay paused.

Both expose timing information to Engine. Calls wakes for live retry and presence work, while naming wakes for a specific `GetGroups` retry. Engine already schedules both. A common lifecycle trait would still leave the ordered effects and their preconditions in separate Engine paths. Revisit the decision when another extraction demonstrates a shared contract that would let Engine safely reuse orchestration. Rust visibility is sufficient for the field-ownership rule demonstrated by these trials.

The trial tests passed for stale call replies, reconnect and member removal, and for older snapshots, naming refusal, and replay continuation. In the same-session comparison, naming added 12 ms and 8 ms to the restore medians and 74 Brotli bytes over calls. Calls added 2 ms and 4 ms to the original main restore medians and 1,780 Brotli bytes. The timing runs varied between sessions. Performance acceptance still needs agreed limits, and full release verification remains open. The trait decision follows from the interface review.

## Task 5 — Preserve append atomicity before moving SQL

**Files** — `crates/server/src/community.rs` for the append inputs and the caller’s locked publish path, `crates/server/src/community/append.rs` for commit and reconciliation, and `crates/server/tests/entry_append.rs` using `crates/server/tests/common/unanswered.rs`. Delayed reconciliation uses `Stamp` from `crates/server/src/told.rs`.

**Contract** — The append use case owns the per-space lock and one SQL transaction. The log row and the entry’s applicable durable effects commit together. The current set includes ban prefixes, attestations, presence and status changes, pacing and sender records on identity rotation, replica index updates, deletion effects, and removal or insertion of key packages. Compute the tentative next community before persistence. Replace visible in-memory state and publish in log order only after commit is known or durable rows are reconciled. Preserve the existing membership and device-rejoin notifications.

- [x] Add `append_reconciles_lost_commit_acknowledgement` through the real server and PostgreSQL. Use the existing commit fault harness. Choose an append with an observable transactional side effect, such as removing a member whose status is stored. Verify no publication while the transaction is unresolved. After the commit lands, verify one durable log row and the matching side effect, ordered observation by another client, and stable results when the submitter repeats the request.
- [x] Add `append_commit_rollback_leaves_no_visible_effects`. Extend the test harness to roll back without forwarding the selected COMMIT. Assert that the row, side effect, and event are absent, then retry and verify that successful application happens once. Add `append_reports_conflict_after_reconciling_a_competing_hash` with a different durable entry at the same sequence. Expect the current wrong-predecessor behavior and publication of only the durable entry.
- [x] Run `cargo test -p moose-server --test entry_append` against the repository’s PostgreSQL and Valkey test environment before changing production SQL boundaries. Keep this regression coverage independently releasable.
- [x] Introduce a private pending append carrying the signed entry, applied sequence and hash, before/after state, and existing author, device, and package inputs. Move storage operations into transaction-scoped helpers that borrow the same transaction. Leave commit ownership with the append use case.
- [x] Preserve ambiguous-commit recovery. Use the existing transaction stamp and authoritative log read by space, sequence, and hash. A matching row is the prior success. A competing row is reconciled before returning a conflict. While the outcome is unresolved, retain the prior visible state and surface the existing failure. A fresh append attempt must re-read authoritative state before applying the candidate again. Publish during the locked catch-up or confirmed-success path so repeat submissions and delayed reconciliation cannot duplicate an event.
- [x] Re-run the append integration tests and check that the extracted storage operations still run under the same transaction and the published events retain their order.
- [ ] Run the full release checks in the release environment.

### Task 5 implementation notes

- `PendingAppend` carries the validated entry, its applied effect and sequence/hash, the before and tentative after state, and the submitted metadata. `commit_append` holds the existing conversation SQL lock, inserts the log row, and calls helpers for durable effects and membership bookkeeping within one transaction. The caller retains the state write lock and publishes the confirmed transition in log order.
- A missing commit acknowledgement still schedules delayed reconciliation using the transaction stamp. Before another append after an uncertain commit, the server re-reads the log even in a single-process deployment. Immediate reconciliation catches up before classifying the hash and catches up again if the row became visible between replay and the hash read. A matching hash returns success, and a different durable hash returns the existing stale-head response.
- The PostgreSQL fault harness lets tests hold an intercepted commit or roll it back before closing the server connection. The tests observe the log row and member status in one SQL read and watch a second gateway client for publications. The conflict test lets a second server process commit a different entry at the same sequence before the first process receives its connection error. All three tests passed before the extraction.
- After the extraction, all three new tests and six existing integration tests passed using disposable PostgreSQL 18 and Valkey 9 on WSL2. The existing tests covered lost responses for entries, messages, and inbox items, key packages on join, message deletion, and status removal. Full release verification remains open because of the previously reproduced WSL2 release-suite blocker.

## Task 6 — Enforce the server’s production crate boundary

**Files** — Workspace `Cargo.toml`, `crates/core/Cargo.toml`, `crates/server/Cargo.toml`, client consumers, and `scripts/check.sh`. Proposed private client implementation crate: `crates/e2ee` (`moose-e2ee`).

- [x] Capture the server’s default production tree with `cargo tree --locked -p moose-server -e normal,build` and inspect the test tree with `cargo tree --locked -p moose-server -e normal,build,dev`. Inventory server imports in `community.rs`, `delivery.rs`, and other server modules.
- [x] Move client-only MLS state and operations to `moose-e2ee`. Keep shared types and public helpers in `moose-core` and retain the dev-dependencies that drive the real client.
- [x] Add a check to the Rust release checks that examines the resolved transitive production graph. Verify that it rejects a deliberate facade-to-client dependency and inspect the separate dev graph.
- [x] Verify the real-client server integration tests.
- [x] Build the production binary with `cargo build --locked -p moose-server --bin moosed --release`.
- [x] Record the repeated client WASM measurements.
- [ ] Run the full release checks in the release environment.

### Task 6 implementation notes

- Before the split, the server’s production graph contained `moose-core`, which also held client device and group code. The server’s production code uses reader tracking, group assignment, public key-package checks, commit framing, and welcome trimming. These helpers remain in `moose-core`. The client device, group, keyring, and envelope implementation and its tests moved to `moose-e2ee`. Server integration tests use the client crate and the e2ee crate as dev-dependencies.
- `node scripts/server-dependencies.mjs` checks Cargo's resolved normal and build dependency edges across all targets and server features. The production tree passed, and the separate test tree includes both client crates. A temporary workspace showed that a dev-only client dependency passes and that a renamed, target-specific production dependency through a facade fails with the full path `moose-server -> moose-core -> moose-e2ee`.
- The Linux release build produced one `moosed` binary. Workspace formatting, workspace and WASM Clippy, and a locked build check of the fuzz binaries passed. The core, e2ee, and client test suites passed 1,082 tests with 12 ignored. Eight server integration tests passed, covering join and package delivery, shared-group restore, call reconnect, and append recovery.
- The bot-process timeout previously reproduced on clean main still occurs on this branch under WSL2. Full release verification remains open.

#### Crate split WASM measurements

Same WSL2 machine, toolchain, and benchmark inputs as Task 1. The production web build passed. Each timing sample reported 4,002 entries.

| Sample | `joined_ms` | `restored_ms` |
| --- | ---: | ---: |
| 1 | 737 | 720 |
| 2 | 717 | 718 |
| 3 | 720 | 719 |
| 4 | 723 | 717 |
| 5 | 721 | 719 |
| **Median** | **721** | **719** |
| Change from the original main baseline | +2 | +4 |

Timing runs across sessions varied in the names trial. The table records the comparison with the original baseline.

| Variant | Bytes | Change from names |
| --- | ---: | ---: |
| Raw | 7,261,955 | +56,115 |
| Brotli | 1,447,269 | +3,429 |
| gzip | 2,139,267 | +7,532 |
