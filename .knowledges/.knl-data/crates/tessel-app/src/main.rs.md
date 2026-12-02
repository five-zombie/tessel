# crates/tessel-app/src/main.rs

- imports: 7 exact, 0 lazy (8 specifiers unresolved)
- `main` (function, line 18) calls 7 linked, 13 skipped (local-receiver 11, external-callee 2)
- `McpCliArgs` (struct, line 67)
- `parse_mcp_args` (function, line 73) calls 0 linked, 39 skipped (local-receiver 31, external-callee 8)
- `BatchCliArgs` (struct, line 131)
- `parse_batch_args` (function, line 141) calls 0 linked, 27 skipped (local-receiver 10, external-callee 17)
- `run_batch_cli` (function, line 189) calls 1 linked, 25 skipped (external-callee 6, local-receiver 19)
- `init_logging` (function, line 249) calls 0 linked, 30 skipped (local-receiver 25, external-callee 5)
- `install_panic_hook` (function, line 290) calls 0 linked, 22 skipped (local-receiver 20, external-callee 2)
- `parse_batch_args_parses_all_flags_and_rejects_unknown` (function, line 327) calls 1 linked, 4 skipped (local-receiver 4)
- `parse_mcp_args_parses_modes_and_export_dir_and_rejects_unknown` (function, line 359) calls 1 linked, 4 skipped (local-receiver 4)
