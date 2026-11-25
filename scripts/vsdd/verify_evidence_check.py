"""Testes do sumarizador scripts/vsdd/verify_evidence.py (só biblioteca padrão).

Roda com o python3 do sistema: python3 -I scripts/vsdd/verify_evidence_check.py
O nome não segue test_*.py de propósito: o pytest da MAI coleta a árvore inteira, e estes testes não
devem entrar na contagem da etapa pytest do verify-project.

Cada teste monta um scratch sintético no formato que scripts/verify-project grava (<etapa>.exit,
<etapa>.log, artefatos JSON do cargo e pytest.xml) e confere o código de saída e os problemas.
"""

from __future__ import annotations

import contextlib
import copy
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("verify_evidence", HERE / "verify_evidence.py")
verify_evidence = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(verify_evidence)

PLAIN_STAGES = ("python-env", "rust-deps", "rust-build-failpoints", "rust-build-tests", "rust-build-bins")

BASE_FLOORS = {
    "schema": "mai-verify-floors/1",
    "stages": {
        "cargo-test": {"min_passed": 4, "crates": {"mai-core": 2, "mai-runtime": 2}},
        "cargo-test-failpoints": {"min_passed": 3, "crates": {"mai-runtime": 3}},
        "pytest": {"min_passed": 2},
    },
}
BASE_EXCLUSIONS = {
    "schema": "mai-test-exclusions/1",
    "rust_skip": [
        {"name": "skipped_by_fixture", "crate": "mai-core", "stages": ["cargo-test"], "justification": "x"},
    ],
    "rust_ignored": [
        {"name": "bench_heavy", "crate": "mai-runtime", "stages": ["cargo-test", "cargo-test-failpoints"],
         "justification": "x"},
        {"name": "organizer_failpoint_tests::child_entry", "crate": "mai-runtime",
         "stages": ["cargo-test-failpoints"], "justification": "x"},
    ],
    "pytest_skips": [],
    "pytest_known_failures": [],
}


def _binary(crate: str, name: str, tests: list[tuple[str, str]], filtered: int = 0) -> dict:
    return {"crate": crate, "exe": f"{name}-0123456789abcdef", "tests": tests, "filtered": filtered}


def _base_cargo() -> list[dict]:
    return [
        _binary("mai-core", "core_tests", [("a", "ok"), ("b", "ok")], filtered=1),
        _binary("mai-runtime", "runtime_tests", [("c", "ok"), ("d", "ok"), ("bench_heavy", "ignored")]),
    ]


def _base_failpoints() -> list[dict]:
    return [
        _binary("mai-runtime", "runtime_tests", [
            ("c", "ok"), ("d", "ok"), ("organizer_failpoint_tests::crash_mid_move", "ok"),
            ("bench_heavy", "ignored"), ("organizer_failpoint_tests::child_entry", "ignored"),
        ]),
    ]


def _write_cargo(scratch: Path, stage: str, artifacts: str, binaries: list[dict]) -> None:
    lines, messages = [], []
    for binary in binaries:
        lines.append(f"     Running tests/{binary['exe'].split('-')[0]}.rs (target/debug/deps/{binary['exe']})")
        lines.append("")
        lines.append(f"running {len(binary['tests'])} tests")
        counts = {"ok": 0, "FAILED": 0, "ignored": 0}
        for test, outcome in binary["tests"]:
            lines.append(f"test {test} ... {outcome}")
            counts[outcome] += 1
        verdict = "FAILED" if counts["FAILED"] else "ok"
        lines.append(f"test result: {verdict}. {counts['ok']} passed; {counts['FAILED']} failed; "
                     f"{counts['ignored']} ignored; 0 measured; {binary['filtered']} filtered out; finished in 0.01s")
        messages.append(json.dumps({
            "reason": "compiler-artifact",
            "executable": f"/work/target/debug/deps/{binary['exe']}",
            "manifest_path": f"/work/rust/crates/{binary['crate']}/Cargo.toml",
        }))
    (scratch / f"{stage}.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    (scratch / artifacts).write_text("\n".join(messages) + "\n", encoding="utf-8")
    (scratch / f"{stage}.exit").write_text("0\n")


def _write_pytest(scratch: Path, passed: int) -> None:
    cases = "".join(f'<testcase classname="tests.test_x" name="t{i}"/>' for i in range(passed))
    (scratch / "pytest.xml").write_text(f'<testsuites><testsuite>{cases}</testsuite></testsuites>', encoding="utf-8")
    (scratch / "pytest.log").write_text("ok\n", encoding="utf-8")
    (scratch / "pytest.exit").write_text("0\n")


class Scenario:
    def __init__(self, root: Path):
        self.root = root
        self.scratch = root / "scratch"
        self.evidence = root / "evidence"
        self.cargo = _base_cargo()
        self.failpoints: list[dict] | None = _base_failpoints()
        self.floors = copy.deepcopy(BASE_FLOORS)
        self.exclusions = copy.deepcopy(BASE_EXCLUSIONS)
        self.pytest_passed = 2

    def run(self) -> tuple[int, str, dict]:
        self.scratch.mkdir()
        for stage in PLAIN_STAGES:
            (self.scratch / f"{stage}.exit").write_text("0\n")
        _write_cargo(self.scratch, "cargo-test", "cargo-artifacts.json", self.cargo)
        if self.failpoints is not None:
            _write_cargo(self.scratch, "cargo-test-failpoints", "cargo-test-failpoints-artifacts.json", self.failpoints)
        _write_pytest(self.scratch, self.pytest_passed)
        floors = self.root / "floors.json"
        exclusions = self.root / "exclusions.json"
        floors.write_text(json.dumps(self.floors), encoding="utf-8")
        exclusions.write_text(json.dumps(self.exclusions), encoding="utf-8")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = verify_evidence.run(self.scratch, self.evidence, floors, exclusions)
        result = json.loads((self.evidence / "result.json").read_text(encoding="utf-8"))
        return code, out.getvalue(), result


class VerifyEvidenceTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="mai-verify-evidence-")
        self.scenario = Scenario(Path(self._tmp.name))

    def tearDown(self):
        self._tmp.cleanup()

    # --- base -------------------------------------------------------------------------------------
    def test_complete_base_passes_and_counts_every_stage(self):
        code, out, result = self.scenario.run()
        self.assertEqual(code, 0, out)
        self.assertIn("STAGE cargo-test-failpoints PASS", out)
        # 4 (cargo-test) + 3 (cargo-test-failpoints) + 2 (pytest)
        self.assertEqual(result["assertions_executed"], 9, out)
        self.assertIn("rust:cargo-test-failpoints", result["flows"])

    # --- M1: etapa de failpoints obrigatória e com piso próprio -----------------------------------
    def test_m1_missing_failpoints_stage_fails(self):
        self.scenario.failpoints = None
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("cargo-test-failpoints", out)

    def test_m1_failpoints_floor_not_reached_fails(self):
        self.scenario.floors["stages"]["cargo-test-failpoints"] = {"min_passed": 4, "crates": {"mai-runtime": 4}}
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("FLOOR cargo-test-failpoints", out)

    def test_m1_floors_without_failpoints_entry_fails(self):
        del self.scenario.floors["stages"]["cargo-test-failpoints"]
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("cargo-test-failpoints", out)

    def test_m1_failing_failpoint_test_fails(self):
        self.scenario.failpoints[0]["tests"][2] = ("organizer_failpoint_tests::crash_mid_move", "FAILED")
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("mai-runtime::organizer_failpoint_tests::crash_mid_move", out)

    # --- M2: exclusões declaradas conferidas por crate e nome qualificado --------------------------
    def test_m2_declared_ignore_that_disappears_fails(self):
        # caso child_entry: declarado, mas ausente da etapa onde deveria aparecer
        self.scenario.failpoints[0]["tests"] = [
            t for t in self.scenario.failpoints[0]["tests"] if t[0] != "organizer_failpoint_tests::child_entry"]
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("mai-runtime::organizer_failpoint_tests::child_entry", out)

    def test_m2_homonym_ignore_in_another_crate_does_not_count(self):
        for stage in (self.scenario.cargo, self.scenario.failpoints):
            runtime = next(b for b in stage if b["crate"] == "mai-runtime")
            runtime["tests"] = [t for t in runtime["tests"] if t[0] != "bench_heavy"]
        self.scenario.cargo.append(_binary("mai-db", "db_tests", [("e", "ok"), ("bench_heavy", "ignored")]))
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("mai-runtime::bench_heavy", out)
        self.assertIn("mai-db::bench_heavy", out)

    def test_m2_undeclared_ignore_still_fails(self):
        self.scenario.cargo[0]["tests"].append(("new_ignored", "ignored"))
        code, out, _ = self.scenario.run()
        self.assertEqual(code, 1, out)
        self.assertIn("mai-core::new_ignored", out)


if __name__ == "__main__":
    unittest.main(verbosity=2)
