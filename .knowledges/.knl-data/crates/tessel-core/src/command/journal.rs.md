# crates/tessel-core/src/command/journal.rs

- imports: 2 exact, 0 lazy (3 specifiers unresolved)
- `DeltaJournal` (struct, line 12)
- `DeltaJournal.new` (method, line 18) calls 0 linked, 1 skipped (local-receiver 1)
- `DeltaJournal.with_capacity` (method, line 22) calls 0 linked, 1 skipped (local-receiver 1)
- `DeltaJournal.apply` (method, line 30) calls 2 linked, 1 skipped (external-callee 1)
- `DeltaJournal.record_delta` (method, line 37) calls 1 linked, 2 skipped (local-receiver 2)
- `DeltaJournal.len` (method, line 44) calls 0 linked, 1 skipped (local-receiver 1)
- `DeltaJournal.is_empty` (method, line 48) calls 0 linked, 1 skipped (local-receiver 1)
- `DeltaJournal.estimated_bytes` (method, line 52)
- `DeltaJournal.rollback` (method, line 57) calls 0 linked, 5 skipped (local-receiver 4, external-callee 1)
- `DeltaJournal.into_deltas` (method, line 66)
- `DeltaJournal.into_transaction_delta` (method, line 71) calls 0 linked, 4 skipped (local-receiver 2, external-callee 2)
