# crates/tessel-ai/src/observability.rs

- imports: 0 exact, 0 lazy (4 specifiers unresolved)
- `LogDecision` (enum, line 9)
- `BucketState` (struct, line 17)
- `LogRateLimiter` (struct, line 25)
- `LogRateLimiter.new` (method, line 32) calls 0 linked, 3 skipped (local-receiver 1, external-callee 2)
- `LogRateLimiter.check_at` (method, line 41) calls 0 linked, 13 skipped (local-receiver 13)
- `LogRateLimiter.check` (method, line 75) calls 1 linked, 1 skipped (external-callee 1)
- `sanitize_log_label` (function, line 82) calls 0 linked, 10 skipped (local-receiver 10)
- `redact_header_value` (function, line 99) calls 1 linked, 3 skipped (local-receiver 3)
- `redact_sensitive_text` (function, line 117) calls 12 linked, 0 skipped
- `redact_json_string_field` (function, line 133) calls 0 linked, 23 skipped (local-receiver 23)
- `redact_header_inline` (function, line 183) calls 0 linked, 16 skipped (local-receiver 16)
- `redact_query_param` (function, line 212) calls 0 linked, 17 skipped (local-receiver 17)
- `is_token_char` (function, line 246) calls 0 linked, 1 skipped (local-receiver 1)
- `redact_prefixed_tokens` (function, line 250) calls 1 linked, 18 skipped (local-receiver 18)
- `redacts_headers_tokens_and_query_keys` (function, line 299) calls 1 linked, 0 skipped
- `rate_limiter_suppresses_storms_and_reports_count_on_next_window` (function, line 329) calls 1 linked, 3 skipped (external-callee 3)
