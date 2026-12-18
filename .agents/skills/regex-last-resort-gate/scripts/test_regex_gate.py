#!/usr/bin/env python3
"""Unit tests for regex-last-resort-gate scripts/regex_gate.py."""

from __future__ import annotations

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import regex_gate as rg  # noqa: E402


def _default_alts(**overrides: object) -> dict[str, object]:
    data: dict[str, object] = {
        "exact_string": {
            "viable": False,
            "rejected_reason": "Variable prefix length 2 to 4 and numeric segment 3 to 5 digits require positional range validation",
        },
        "stdlib_parser": {
            "viable": False,
            "rejected_reason": "No Python stdlib parser covers custom internal ticket code grammar PREFIX-NUMBER",
        },
        "ast_or_grammar": {
            "viable": False,
            "rejected_reason": "Flat non-nested token without recursion or balanced delimiters makes grammar parsers unnecessary",
        },
        "lexer_or_state_machine": {
            "viable": False,
            "rejected_reason": "Single anchored ASCII token matched once without comments, quotes, or nested context",
        },
    }
    data.update(overrides)
    return data


def _ticket_tests() -> list[dict[str, object]]:
    return [
        {"id": "TP1", "category": "true_positive", "input": "AB-123", "expected_match": True},
        {"id": "TP2", "category": "true_positive", "input": "TASK-12345", "expected_match": True},
        {"id": "TP3", "category": "true_positive", "input": "XYZ-007", "expected_match": True},
        {"id": "TN1", "category": "true_negative", "input": "A-123", "expected_match": False},
        {"id": "TN2", "category": "true_negative", "input": "ABCDE-123", "expected_match": False},
        {"id": "TN3", "category": "true_negative", "input": "AB-12", "expected_match": False},
        {
            "id": "FC1",
            "category": "false_confirmation_trap",
            "input": "prefix AB-123 suffix",
            "expected_match": False,
        },
        {
            "id": "FC2",
            "category": "false_confirmation_trap",
            "input": "AB-123\n",
            "expected_match": False,
        },
        {
            "id": "FC3",
            "category": "false_confirmation_trap",
            "input": "AB-١٢٣",
            "expected_match": False,
        },
        {"id": "ED1", "category": "edge_case", "input": "", "expected_match": False},
    ]


def _base_manifest(**overrides: object) -> dict[str, object]:
    data: dict[str, object] = {
        "name": "ticket-code",
        "purpose": "validation",
        "target_engine": "python",
        "pattern": r"\A[A-Z]{2,4}-[0-9]{3,5}\Z",
        "flags": ["ASCII"],
        "mode": "fullmatch",
        "ascii_only": True,
        "alternatives_evaluated": _default_alts(),
        "tests": _ticket_tests(),
        "redos_probes": [],
    }
    data.update(overrides)
    return data


class RegexGateTests(unittest.TestCase):
    def test_pass_regex_clean_last_resort(self) -> None:
        res = rg.evaluate_regex_gate(_base_manifest())
        self.assertEqual(res["decision"], "PASS_REGEX")
        self.assertEqual(res["exit_code"], 0)
        self.assertEqual(res["tests"]["accuracy_pct"], 100.0)
        self.assertEqual(res["tests"]["trap_false_confirmations"], [])

    def test_use_alternative_when_viable_or_vague_or_missing(self) -> None:
        m_viable = _base_manifest(
            alternatives_evaluated=_default_alts(
                stdlib_parser={"viable": True, "rejected_reason": ""}
            )
        )
        r1 = rg.evaluate_regex_gate(m_viable)
        self.assertEqual(r1["decision"], "USE_ALTERNATIVE")
        self.assertEqual(r1["exit_code"], 10)

        m_vague = _base_manifest(
            alternatives_evaluated=_default_alts(
                exact_string={"viable": False, "rejected_reason": "regex is just easier"}
            )
        )
        r2 = rg.evaluate_regex_gate(m_vague)
        self.assertEqual(r2["decision"], "USE_ALTERNATIVE")
        self.assertTrue(r2["alternatives"]["vague_rejections"])

        alts_missing = _default_alts()
        alts_missing.pop("ast_or_grammar")
        r3 = rg.evaluate_regex_gate(_base_manifest(alternatives_evaluated=alts_missing))
        self.assertEqual(r3["decision"], "USE_ALTERNATIVE")
        self.assertEqual(r3["alternatives"]["missing_alternatives"], ["ast_or_grammar"])

    def test_block_tests_when_single_test_or_missing_trap_category(self) -> None:
        one_test = [{"id": "TP1", "category": "true_positive", "input": "AB-123", "expected_match": True}]
        res = rg.evaluate_regex_gate(_base_manifest(tests=one_test))
        self.assertEqual(res["decision"], "BLOCK_TESTS")
        self.assertEqual(res["exit_code"], 20)

        no_traps = [t for t in _ticket_tests() if t["category"] != "false_confirmation_trap"]
        res2 = rg.evaluate_regex_gate(_base_manifest(tests=no_traps))
        self.assertEqual(res2["decision"], "BLOCK_TESTS")
        self.assertTrue(any("false_confirmation_trap" in x for x in res2["tests"]["missing_categories"]))

    def test_block_false_confirm_on_unanchored_and_trailing_newline_and_capture_truncation(self) -> None:
        # 1) Unanchored search triggers substring false confirmation trap
        res_sub = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"[A-Z]{2,4}-[0-9]{3,5}", mode="search", purpose="extraction")
        )
        self.assertEqual(res_sub["decision"], "BLOCK_FALSE_CONFIRM")
        self.assertEqual(res_sub["exit_code"], 21)
        self.assertTrue(res_sub["tests"]["trap_false_confirmations"])

        # 2) $ matches before trailing \n in match mode
        res_nl = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"^[A-Z]{2,4}-[0-9]{3,5}$", mode="match", purpose="validation")
        )
        self.assertEqual(res_nl["decision"], "BLOCK_FALSE_CONFIRM")
        self.assertTrue(
            any(x["id"] == "FC2" for x in res_nl["tests"]["trap_false_confirmations"])
        )

        # 3) Truncated capture group caught (like `r#match` -> `r`)
        tests_cap = _ticket_tests()
        tests_cap[0] = {
            "id": "TP1",
            "category": "true_positive",
            "input": "AB-123",
            "expected_match": True,
            "expected_groups": {"prefix": "AB"},
        }
        res_cap = rg.evaluate_regex_gate(
            _base_manifest(
                pattern=r"\A(?P<prefix>[A-Z])+[A-Z]-[0-9]{3,5}\Z",
                tests=tests_cap,
            )
        )
        self.assertEqual(res_cap["decision"], "BLOCK_FALSE_CONFIRM")
        self.assertTrue(res_cap["tests"]["capture_mismatches"])

    def test_block_accuracy_below_90_percent(self) -> None:
        # Pattern rejects 4-letter prefixes and 2-digit? Make 2 of 10 TP/TN fail (80% accuracy), zero trap FP.
        tests = [
            {"id": "TP1", "category": "true_positive", "input": "AB-123", "expected_match": True},
            {"id": "TP2", "category": "true_positive", "input": "TASK-1234", "expected_match": True},
            {"id": "TP3", "category": "true_positive", "input": "ABCD-999", "expected_match": True},
            {"id": "TN1", "category": "true_negative", "input": "A-123", "expected_match": False},
            {"id": "TN2", "category": "true_negative", "input": "ABCDE-123", "expected_match": False},
            {"id": "TN3", "category": "true_negative", "input": "AB-12", "expected_match": False},
            {"id": "FC1", "category": "false_confirmation_trap", "input": "x AB-123 x", "expected_match": False},
            {"id": "FC2", "category": "false_confirmation_trap", "input": "AB-123\n", "expected_match": False},
            {"id": "FC3", "category": "false_confirmation_trap", "input": "AB-١٢٣", "expected_match": False},
            {"id": "ED1", "category": "edge_case", "input": "", "expected_match": False},
        ]
        # Only allows 2-3 letters -> TP2 and TP3 fail -> 8/10 = 80% < 90%.
        res = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"\A[A-Z]{2,3}-[0-9]{3,5}\Z", tests=tests)
        )
        self.assertEqual(res["decision"], "BLOCK_ACCURACY")
        self.assertEqual(res["exit_code"], 22)
        self.assertEqual(res["tests"]["accuracy_pct"], 80.0)

    def test_redos_nested_quantifier_and_overlapping_branch_and_empirical_timeout(self) -> None:
        res_nested = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"\A(a+)+\Z", redos_timeout_s=0.4)
        )
        self.assertEqual(res_nested["decision"], "BLOCK_HAZARD_REDOS")
        self.assertEqual(res_nested["exit_code"], 23)
        self.assertIn("REDOS_NESTED_QUANTIFIER", res_nested["lint"]["issue_codes"])
        self.assertFalse(res_nested["redos_probe"]["ok"])

        res_overlap = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"\A(a|aa)+\Z", redos_timeout_s=0.4)
        )
        self.assertEqual(res_overlap["decision"], "BLOCK_HAZARD_REDOS")
        self.assertIn("REDOS_OVERLAPPING_BRANCH", res_overlap["lint"]["issue_codes"])

    def test_portability_unicode_dot_branch_shadow_warnings(self) -> None:
        res_rust = rg.evaluate_regex_gate(
            _base_manifest(pattern=r"\A(?=AB)[A-Z]{2,4}-[0-9]{3,5}\Z", target_engine="rust")
        )
        self.assertEqual(res_rust["decision"], "BLOCK_HAZARD_REDOS")
        self.assertIn("NON_PORTABLE_LOOKAROUND", res_rust["lint"]["issue_codes"])

        res_warn = rg.evaluate_regex_gate(
            _base_manifest(
                pattern=r"\A(foo|foobar)-v1.2-\d+\Z",
                flags=[],
                ascii_only=True,
                mode="fullmatch",
                tests=[
                    {"id": "TP1", "category": "true_positive", "input": "foo-v1.2-10", "expected_match": True},
                    {"id": "TP2", "category": "true_positive", "input": "foobar-v1.2-20", "expected_match": True},
                    {"id": "TP3", "category": "true_positive", "input": "foo-v1.2-0", "expected_match": True},
                    {"id": "TN1", "category": "true_negative", "input": "baz-v1.2-10", "expected_match": False},
                    {"id": "TN2", "category": "true_negative", "input": "foo-v2.0-10", "expected_match": False},
                    {"id": "TN3", "category": "true_negative", "input": "foo-v1.2-ab", "expected_match": False},
                    {"id": "FC1", "category": "false_confirmation_trap", "input": "foo-v1X2-10", "expected_match": False},
                    {"id": "FC2", "category": "false_confirmation_trap", "input": "foo-v1.2-١٢", "expected_match": False},
                    {"id": "FC3", "category": "false_confirmation_trap", "input": "x foo-v1.2-10", "expected_match": False},
                    {"id": "ED1", "category": "edge_case", "input": "", "expected_match": False},
                ],
            )
        )
        # Unescaped dot and Unicode digits cause FC1/FC2 traps to falsely match!
        self.assertEqual(res_warn["decision"], "BLOCK_FALSE_CONFIRM")
        codes = res_warn["lint"]["issue_codes"]
        self.assertIn("UNESCAPED_DOT", codes)
        self.assertIn("UNICODE_CLASS_TRAP", codes)
        self.assertIn("BRANCH_PREFIX_SHADOW", codes)

    def test_suggest_traps_and_invalid_manifest_cli(self) -> None:
        traps = rg.suggest_false_confirmation_traps(r"v\d+.\d+", ["v1.2"])
        inputs = {t["input"] for t in traps}
        self.assertIn("v1.2\n", inputs)
        self.assertIn("v1X2", inputs)
        self.assertIn("v١.٢", inputs)
        self.assertIn("/* v1.2 */", inputs)

        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "bad.json"
            bad.write_text(json.dumps({"pattern": "[unclosed"}), encoding="utf-8")
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = rg.main(["--manifest", str(bad), "--json"])
            self.assertEqual(rc, 1)
            self.assertEqual(json.loads(buf.getvalue())["decision"], "ERROR")


if __name__ == "__main__":
    unittest.main()
