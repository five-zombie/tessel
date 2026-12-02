# crates/tessel-app/src/mcp_debounce.rs

- imports: 0 exact, 0 lazy (2 specifiers unresolved)
- `McpRedrawDebouncer` (struct, line 10)
- `McpRedrawDebouncer.default` (method, line 20) calls 0 linked, 1 skipped (local-receiver 1)
- `McpRedrawDebouncer.new` (method, line 26)
- `McpRedrawDebouncer.set_enabled` (method, line 37) calls 1 linked, 0 skipped
- `McpRedrawDebouncer.record_mutation` (method, line 49) calls 0 linked, 3 skipped (local-receiver 1, external-callee 2)
- `McpRedrawDebouncer.flush` (method, line 65) calls 0 linked, 1 skipped (local-receiver 1)
- `McpRedrawDebouncer.is_pending` (method, line 72)
- `McpRedrawDebouncer.next_flush_at` (method, line 77) calls 0 linked, 6 skipped (local-receiver 3, external-callee 3)
- `McpRedrawDebouncer.is_due` (method, line 91) calls 1 linked, 1 skipped (local-receiver 1)
- `debounces_burst_until_quiet_window_expires` (function, line 101) calls 1 linked, 4 skipped (external-callee 4)
- `max_wait_forces_flush_under_continuous_mutations` (function, line 125) calls 1 linked, 3 skipped (external-callee 3)
- `disabled_debouncer_requests_immediate_redraw_and_flushes_on_toggle` (function, line 142) calls 1 linked, 1 skipped (external-callee 1)
