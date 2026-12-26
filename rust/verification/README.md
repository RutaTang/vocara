# Vocara's formal verification (Lean 4)

Lean 4 models of Vocara's core algorithms, with machine-checked proofs of the
properties the app relies on, and a generator of test vectors that the Rust
tests replay against the Rust code. The vectors are what tie a proof to the
code that ships: each model is computed by the same definitions its theorems
are about, and a Rust test fails the moment the Rust code disagrees with it.

| Module | Models | Proved | Replayed by |
|---|---|---|---|
| `Digits` | fixed-width base-*b* digit strings | they sort lexicographically exactly as their numbers (`lexCmp_digits`); `lexCmp` is a lawful total order | (used by the others) |
| `Ulid` | `vocara_model::util::id` | the encoding is order-preserving and injective, 26 characters, first one `0`–`7`; the minter strictly increases whatever the clock does, across the 80-bit spill | `vocara_model/tests/lean_vectors.rs` |
| `Hlc` | `vocara_store::sync::hlc` | `tick` and merge are strictly after the last stamp (and the remote one); the counter keeps six digits; the packed TEXT form orders exactly as the clock | `vocara_store/tests/lean_vectors.rs` |
| `Lww` | the sync applier's entity-level last-writer-wins | replicas that saw the same writes, in any order and with any re-delivery, hold the same row (`convergence`) | `vocara_store/tests/lean_vectors_lww.rs` (through `SyncApplier::apply`) |
| `Version` | `UpdateCheckService.isNewer` | a strict order (irreflexive, asymmetric, transitive): the update banner cannot flip-flop; a GA beats its own prerelease; a prerelease candidate is never offered | `vocara_services/tests/update_check_pins.rs` |
| `Canonical` | `vocara_store::sync::sync_writer` (`content_hash_of`) | canonicalization keeps exactly the entries, sorts keys strictly (by UTF-16 code unit, as Dart's `compareTo`), and gives the same result for two maps with the same entries whatever their key order, so devices agree on a row's hash | `vocara_store/tests/lean_vectors.rs` |
| `Reconcile` | `vocara_store::sync::reconcile` (`reconcile_collection`, `reconcile_op_for`) | the seven three-way rules collapse to one: after a save a row holds the editor's version if the editor changed it since load, else the persisted one; a write is emitted exactly when that changes the row; so an untouched row is never reverted, a no-base save is a plain overwrite, and a row the editor never held is never deleted | `vocara_store/tests/lean_vectors_reconcile.rs` |
| `Lru` | `vocara_model::util::lru_bytes_cache` (the budget's trim) | afterwards the total fits the budget or only the inserted key is left; the inserted key is never evicted (an oversized result is still served whole); the trim only removes, keeping order; eviction takes the least recently used first (the unkept survivors are a suffix of the unkept entries); nothing goes while the total fits | `vocara_model/tests/lean_vectors_lru.rs` (one cache, and three caches sharing a budget) |
| `Oplog` | `vocara_store::sync::oplog_drain` (`read_pending`'s collapse, `ack`'s carry), `vocara_services::persistence` (`compact_oplog`) | after an ack, a read of any window resolves every surviving row's asset dependency exactly as the same entries did before it; the same for the boot compaction; without tombstones the carry is the Dart one, and with one the Dart carry breaks the gate (a revive held on its deleted predecessor's asset), which the Rust carry fixes by stopping at the row's latest tombstone | `vocara_services/tests/lean_vectors_oplog.rs` (journal, read, ack and compact through SQLite) |
| `Ring` | `vocara_engine::ring` (SPSC) | a bounded FIFO: pushes succeed exactly below capacity, pops return the oldest item; the wrapping word counters and the mask index give the same slots and occupancy | `vocara_services/tests/lean_vectors_ring.rs` |
| `Lrc` | `vocara_model::util::lyrics_format` (`to_lrc`, `parse_lrc`) | the tag `to_lrc` writes for a time below 1000 minutes reads back as one tag, of the time rounded down to the centisecond (`scan_fmtTag`; from 1000 minutes on, as none); for lines with no line break, no time tag in the trimmed text, no negative time and, untimed, no `[offset:]` line, parsing the document never hits the size limit and gives exactly the timed lines below 1000 minutes, trimmed, rounded down and sorted stably by time (`parseLrc_toLrc`); lines already in that form come back unchanged, so a second save writes the same document | `vocara_model/tests/lean_vectors_lyrics.rs` (round trips, every tag syntax, offsets, the size limit) |
| `Align` | `vocara_model::util::lyrics_format` (`align_lines`) | whatever the cell limit, the matched pairs are strictly increasing in both texts and match only equal lines; within it as many lines match as the longest common subsequence of the whole texts (`lcsLen_spec`: no common subsequence is longer, one is that long; no sound matching has more pairs); past it exactly the shared start and end match, losing exactly the middles' LCS | `vocara_model/tests/lean_vectors_lyrics.rs` (edited texts, the cell limit and its edge) |
| `Lanes` | `vocara_model::models::audio_track` (`lane_visible_spans`, `lane_pieces`), and the order in which `merge_voice_metrics` / `merge_spectrograms` lay a lane's analyses down | at every millisecond a lane plays the topmost of the clips that cover it, from the millisecond of its file that lies there, and no other (`plays_topmost`, `heard_once`); no two pieces overlap; none plays past an end of its clip; a piece fades exactly where its clip goes on under another; a clip of unknown length is played whole and hides nothing; the merged analysis shows the topmost clip's frame, which is the clip heard at that moment and the part of it heard, wherever the moment is no nearer to a clip's end than half a window, a hop and a millisecond (`shown_is_heard`, `shown_part`) | `vocara_model/tests/lean_vectors_lanes.rs` (both functions, both merges), `vocara_services/tests/lean_vectors_lanes.rs` (the frame count) |
| `Mixer` | `vocara_app`'s `mixer_controller` (`compute_audible`, `reachable_buses`, `resolve_solo`, `bus_route_would_cycle` and the bus routing edits that ask it) | the walks through the buses end, on looped routings too, and find exactly the buses reached by any chain of outputs and sends (`walk_ends`, `mem_reachable`, `guard_ends`); with nothing soloed everything is heard; with something soloed a track is heard exactly if it is soloed or feeds a soloed bus, and a bus exactly if it carries on what a heard track plays, or is soloed or reached from a soloed one; whatever a solo leaves goes through buses it leaves too, on to the master (`track_to_master`, `bus_to_master`); the guard refuses exactly the routes that close a loop, so no routing made in the app has one (`guard_iff`, `made_acyclic`) | `vocara_app`'s `mixer_controller/tests.rs`, `verified` (solos and the guard on made mixes, looped ones too; sessions of edits through the real controller) |

## Building

The toolchain is pinned in `lean-toolchain` (Lean 4.21.0, core library only,
no Mathlib). With `lean` and `lake` on `PATH`:

```sh
lake build                 # checks every proof
lake exe vectors vectors   # regenerates vectors/*.json
```

`lake build` must report no errors and no `sorry` (`grep -rn sorry
VocaraVerify/` finds none). After changing a model, regenerate the vectors and
commit them with the change, so the Rust replays test the new behavior.
