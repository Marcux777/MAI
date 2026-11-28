"""Consolida as etapas de scripts/verify-project em evidência por etapa e decide o código de saída.

Uso:
  verify_evidence.py run <scratch> <evidence> <floors.json> <exclusions.json>
  verify_evidence.py blocked <evidence> <motivo>

Contrato de saída: 0=PASS, 1=FAIL, 3=BLOCKED. Etapa ausente do scratch (sem .exit nem .blocked) e etapa sem
piso em verify-floors.json são FAIL. Exclusões Rust são conferidas por etapa e nome qualificado
crate::caminho::teste: ignore não declarado e exclusão declarada que não aparece são FAIL. Só a biblioteca padrão (roda com o python3 do sistema,
sem o ambiente do projeto). Precedência: qualquer FAIL -> 1; senão qualquer BLOCKED -> 3; senão
pisos e exclusões conferidos -> 0.
"""

from __future__ import annotations

import json
import re
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ORDER = (
    "python-env", "rust-deps", "rust-build-failpoints", "rust-build-tests",
    "cargo-test", "cargo-test-failpoints", "rust-build-bins", "pytest",
)
# Etapas de cargo test e o JSON de artefatos (executável -> crate) que cada uma grava no scratch.
CARGO_STAGES = {
    "cargo-test": "cargo-artifacts.json",
    "cargo-test-failpoints": "cargo-test-failpoints-artifacts.json",
}
# Etapas cuja falha de execução significa ambiente indisponível (dependência fora do cache).
ENVIRONMENT_STAGES = {"python-env", "rust-deps"}
EXIT = {"PASS": 0, "FAIL": 1, "BLOCKED": 3}
RESULT_RE = re.compile(
    r"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out")
TEST_RE = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)\b")
RUNNING_RE = re.compile(r"^\s+Running (.+?) \((\S+)\)\s*$")
DOCTEST_RE = re.compile(r"^\s+Doc-tests (\S+)\s*$")


def _write(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def _tail(path: Path, lines: int = 15) -> str:
    if not path.is_file():
        return ""
    return "\n".join(path.read_text(encoding="utf-8", errors="replace").splitlines()[-lines:])


def _artifact_crates(path: Path) -> dict[str, str]:
    """Executável de teste -> pacote, a partir do --message-format=json do cargo."""
    mapping = {}
    if not path.is_file():
        return mapping
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            # Nome do diretório do crate (= nome do pacote neste workspace).
            mapping[Path(message["executable"]).name] = Path(message["manifest_path"]).parent.name
    return mapping


def _declared(exclusions: dict, key: str, stage: str) -> tuple[list[dict], list[str]]:
    """Itens de exclusão Rust que valem para a etapa; item sem 'stages' é erro de declaração."""
    items, problems = [], []
    for item in exclusions.get(key, []):
        stages = item.get("stages")
        if not stages or not item.get("crate") or not item.get("name"):
            problems.append(f"{key}: item sem crate, name ou stages: {item.get('name')!r}")
        elif stage in stages:
            items.append(item)
    return items, problems


def _cargo(scratch: Path, stage: str, exclusions: dict) -> dict:
    log = (scratch / f"{stage}.log").read_text(encoding="utf-8", errors="replace")
    crates_of = _artifact_crates(scratch / CARGO_STAGES[stage])
    crates: dict[str, dict] = {}
    current = "desconhecido"
    failed, ignored = [], []
    totals = dict.fromkeys(("passed", "failed", "ignored", "filtered_out"), 0)
    for line in log.splitlines():
        if match := RUNNING_RE.match(line):
            # cargo imprime o caminho relativo ao cwd; o nome do executável (com hash) é único.
            current = crates_of.get(Path(match.group(2)).name, "desconhecido")
            continue
        if match := DOCTEST_RE.match(line):
            current = match.group(1).replace("_", "-")
            continue
        if match := TEST_RE.match(line):
            name, outcome = match.groups()
            if outcome == "FAILED":
                failed.append(f"{current}::{name}")
            elif outcome == "ignored":
                ignored.append(f"{current}::{name}")
            continue
        if match := RESULT_RE.search(line):
            passed, fail, ign, _measured, filtered = map(int, match.groups())
            entry = crates.setdefault(current, dict.fromkeys(("passed", "failed", "ignored", "filtered_out"), 0))
            for key, value in zip(("passed", "failed", "ignored", "filtered_out"), (passed, fail, ign, filtered)):
                entry[key] += value
                totals[key] += value
    ignored_items, problems = _declared(exclusions, "rust_ignored", stage)
    skip_items, skip_problems = _declared(exclusions, "rust_skip", stage)
    problems += skip_problems
    # Exclusões conferidas por nome qualificado crate::caminho::teste, nos dois sentidos.
    declared_ignored = {f"{item['crate']}::{item['name']}" for item in ignored_items}
    undeclared = sorted(set(ignored) - declared_ignored)
    if undeclared:
        problems.append(f"#[ignore] não declarado em test-exclusions.json: {undeclared}")
    missing = sorted(declared_ignored - set(ignored))
    if missing:
        problems.append(f"#[ignore] declarado em test-exclusions.json não apareceu como ignored: {missing}")
    declared_skips = [f"{item['crate']}::{item['name']}" for item in skip_items]
    expected_filtered: dict[str, int] = {}
    for item in skip_items:
        expected_filtered[item["crate"]] = expected_filtered.get(item["crate"], 0) + 1
    observed_filtered = {crate: entry["filtered_out"] for crate, entry in crates.items() if entry["filtered_out"]}
    if observed_filtered != expected_filtered:
        problems.append(
            f"filtered_out por crate {observed_filtered} difere das exclusões declaradas {expected_filtered}")
    if "desconhecido" in crates:
        problems.append("binário de teste sem pacote identificado")
    return {"totals": totals, "crates": crates, "failed_tests": failed, "ignored_tests": ignored,
            "skipped_by_declaration": declared_skips, "problems": problems}


def _pytest(scratch: Path, exclusions: dict) -> dict:
    xml = scratch / "pytest.xml"
    if not xml.is_file():
        return {"problems": ["pytest.xml ausente"], "totals": {}, "failed_tests": []}
    known = {item["id"]: item for item in exclusions.get("pytest_known_failures", [])}
    declared_skips = {item["id"] for item in exclusions.get("pytest_skips", [])}
    passed, failed, skipped, known_failed, stale = [], [], [], [], []
    seen = set()
    for case in ET.parse(xml).getroot().iter("testcase"):
        test_id = f"{case.get('classname')}::{case.get('name')}"
        seen.add(test_id)
        failure = case.find("failure")
        if failure is None:
            failure = case.find("error")
        if failure is not None:
            (known_failed if test_id in known else failed).append(test_id)
        elif case.find("skipped") is not None:
            skipped.append(test_id)
        elif test_id in known:
            stale.append(test_id)
        else:
            passed.append(test_id)
    problems = []
    undeclared = sorted(set(skipped) - declared_skips)
    if undeclared:
        problems.append(f"skip não declarado em test-exclusions.json: {undeclared}")
    if stale:
        problems.append(f"falha conhecida declarada passou (remova da quarentena): {sorted(stale)}")
    missing = sorted(set(known) - seen)
    if missing:
        problems.append(f"falha conhecida declarada não foi coletada: {missing}")
    totals = {"passed": len(passed), "failed": len(failed), "known_failures": len(known_failed),
              "skipped": len(skipped)}
    return {"totals": totals, "failed_tests": failed, "known_failures": known_failed,
            "skipped_tests": skipped, "problems": problems}


def _stage(scratch: Path, name: str, exclusions: dict) -> dict:
    blocked = scratch / f"{name}.blocked"
    exit_file = scratch / f"{name}.exit"
    record = {"name": name}
    if blocked.is_file():
        record.update(status="BLOCKED", exit=3, reason=blocked.read_text(encoding="utf-8").strip())
        return record
    if not exit_file.is_file():
        # verify-project grava .exit ou .blocked para toda etapa; ausência = etapa removida do script.
        record.update(status="FAIL", exit=1, reason="etapa obrigatória não executada pelo verify-project")
        return record
    code = int(exit_file.read_text().strip())
    record["command_exit"] = code
    if name in CARGO_STAGES:
        details = _cargo(scratch, name, exclusions)
        record.update(details)
        bad = code != 0 or details["totals"]["failed"] or details["failed_tests"] or details["problems"]
        record["status"] = "FAIL" if bad else "PASS"
    elif name == "pytest":
        details = _pytest(scratch, exclusions)
        record.update(details)
        bad = code not in (0, 1) or details["failed_tests"] or details["problems"]
        record["status"] = "FAIL" if bad else "PASS"
    elif code != 0:
        record["status"] = "BLOCKED" if name in ENVIRONMENT_STAGES else "FAIL"
        record["reason"] = _tail(scratch / f"{name}.log", 6)
    else:
        record["status"] = "PASS"
    record["exit"] = EXIT[record["status"]]
    return record


def _floors(stages: dict, floors: dict) -> list[str]:
    problems = []
    spec = floors["stages"]
    for name in (*CARGO_STAGES, "pytest"):
        if name not in spec:
            problems.append(f"{name}: piso ausente em verify-floors.json")
    for name in CARGO_STAGES:
        record = stages[name]
        if name not in spec or record["status"] != "PASS":
            continue
        if record["totals"]["passed"] < spec[name]["min_passed"]:
            problems.append(f"{name}: {record['totals']['passed']} < piso {spec[name]['min_passed']}")
        for crate, minimum in spec[name].get("crates", {}).items():
            observed = record["crates"].get(crate, {}).get("passed")
            if observed is None:
                problems.append(f"{name}: crate {crate} não executado")
            elif observed < minimum:
                problems.append(f"{name}: crate {crate} {observed} < piso {minimum}")
    pytest = stages["pytest"]
    if "pytest" in spec and pytest["status"] == "PASS" and pytest["totals"]["passed"] < spec["pytest"]["min_passed"]:
        problems.append(f"pytest: {pytest['totals']['passed']} < piso {spec['pytest']['min_passed']}")
    return problems


def _result(evidence: Path, assertions: int) -> None:
    _write(evidence / "result.json", {"schema": "vsdd-verify-result/1", "assertions_executed": assertions,
                                      "flows": ["python:pytest", *(f"rust:{name}" for name in CARGO_STAGES)]})


def blocked(evidence: Path, reason: str) -> int:
    for name in ORDER:
        _write(evidence / "stages" / f"{name}.json",
               {"name": name, "status": "BLOCKED", "exit": 3, "reason": f"bloqueado em prerequisites: {reason}"})
    _write(evidence / "stages" / "prerequisites.json",
           {"name": "prerequisites", "status": "BLOCKED", "exit": 3, "reason": reason})
    _write(evidence / "summary.json", {"status": "BLOCKED", "exit": 3, "reason": reason, "stages_run": []})
    _result(evidence, 0)
    print(f"STAGE prerequisites BLOCKED exit=3 :: {reason}")
    print("VERIFY BLOCKED exit=3")
    return 3


def run(scratch: Path, evidence: Path, floors_path: Path, exclusions_path: Path) -> int:
    floors = json.loads(floors_path.read_text(encoding="utf-8"))
    exclusions = json.loads(exclusions_path.read_text(encoding="utf-8"))
    stages = {name: _stage(scratch, name, exclusions) for name in ORDER}
    for name, record in stages.items():
        _write(evidence / "stages" / f"{name}.json", record)
        log = scratch / f"{name}.log"
        if log.is_file():
            (evidence / "logs").mkdir(parents=True, exist_ok=True)
            shutil.copyfile(log, evidence / "logs" / f"{name}.log")
    floor_problems = _floors(stages, floors)
    statuses = [record["status"] for record in stages.values()]
    if "FAIL" in statuses or floor_problems:
        status = "FAIL"
    elif "BLOCKED" in statuses:
        status = "BLOCKED"
    else:
        status = "PASS"
    # Cada execução de teste conta: os testes de mai-runtime sem gate de feature rodam nas duas etapas cargo.
    rust_passed = sum(stages[name].get("totals", {}).get("passed", 0)
                      for name in CARGO_STAGES if stages[name]["status"] == "PASS")
    py_passed = stages["pytest"].get("totals", {}).get("passed", 0) if stages["pytest"]["status"] == "PASS" else 0
    assertions = rust_passed + py_passed if status == "PASS" else 0
    summary = {
        "status": status, "exit": EXIT[status],
        "stages": [{k: stages[n].get(k) for k in ("name", "status", "exit", "totals", "reason")} for n in ORDER],
        "floor_problems": floor_problems,
        "tests_counted_as_assertions": assertions,
    }
    _write(evidence / "summary.json", summary)
    _result(evidence, assertions)
    for name in ORDER:
        record = stages[name]
        line = f"STAGE {name} {record['status']} exit={record['exit']}"
        if record.get("totals"):
            line += " " + json.dumps(record["totals"], ensure_ascii=False)
        if record["status"] == "BLOCKED" and record.get("reason"):
            line += " :: " + record["reason"].replace("\n", " | ")[:400]
        print(line)
        for test in record.get("failed_tests", []):
            print(f"  FAILED [{name}] {test}")
        for problem in record.get("problems", []):
            print(f"  PROBLEM [{name}] {problem}")
    for problem in floor_problems:
        print(f"  FLOOR {problem}")
    print(f"VERIFY {status} exit={EXIT[status]}")
    return EXIT[status]


def main(argv: list[str]) -> int:
    if len(argv) == 4 and argv[1] == "blocked":
        return blocked(Path(argv[2]), argv[3])
    if len(argv) == 6 and argv[1] == "run":
        return run(*(Path(arg) for arg in argv[2:]))
    print(__doc__, file=sys.stderr)
    return 3


if __name__ == "__main__":
    sys.exit(main(sys.argv))
