# crates/tessel-app/src/main.rs

- imports: 9 exact, 0 lazy (8 specifiers unresolved)
- `main` (function, line 20) calls 10 linked, 15 skipped (local-receiver 13, external-callee 2)
- `McpCliArgs` (struct, line 77)
- `parse_mcp_args` (function, line 83) calls 3 linked, 36 skipped (local-receiver 31, external-callee 5)
- `BatchCliArgs` (struct, line 141)
- `parse_batch_args` (function, line 152) calls 1 linked, 32 skipped (local-receiver 15, external-callee 17)
- `run_batch_cli` (function, line 212) calls 3 linked, 23 skipped (external-callee 4, local-receiver 19)
- `init_logging` (function, line 274) calls 0 linked, 30 skipped (local-receiver 25, external-callee 5)
- `install_panic_hook` (function, line 315) calls 0 linked, 22 skipped (local-receiver 20, external-callee 2)
- `parse_batch_args_parses_all_flags_and_rejects_unknown` (function, line 352) calls 2 linked, 6 skipped (local-receiver 6)
- `parse_mcp_args_parses_modes_and_export_dir_and_rejects_unknown` (function, line 392) calls 1 linked, 4 skipped (local-receiver 4)
