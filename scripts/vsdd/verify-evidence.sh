#!/usr/bin/env bash
# Consolida as etapas de scripts/verify-project em evidência por etapa e decide o código de saída.
#
# Uso:
#   verify-evidence.sh run <scratch> <evidence> <floors.json> <exclusions.json>
#   verify-evidence.sh blocked <evidence> <motivo>
#
# Contrato de saída: 0=PASS, 1=FAIL, 3=BLOCKED. Etapa ausente do scratch (sem .exit nem .blocked) e etapa sem
# piso em verify-floors.json são FAIL. Código de saída do cargo diferente de 0 é FAIL mesmo com linhas boas, e
# crate com piso que não rodou também. Exclusões Rust são conferidas por etapa e nome qualificado
# crate::caminho::teste: item sem crate, name ou stages, ignore não declarado e exclusão declarada que não
# aparece são FAIL. Precedência: qualquer FAIL -> 1; senão qualquer BLOCKED -> 3; senão pisos conferidos -> 0.
# Só bash e jq. Qualquer erro interno sai 1: nunca falso PASS nem falso BLOCKED.
set -euo pipefail

final=""
trap 'if [[ -z $final ]]; then echo "VERIFY FAIL exit=1 (erro interno do sumarizador)" >&2; exit 1; fi' EXIT
finish() { final=1; exit "$1"; }

ORDER=(rust-deps rust-build-tests cargo-test cargo-test-failpoints rust-build-bins ui-smoke)
CARGO_STAGES=(cargo-test cargo-test-failpoints ui-smoke)
# Etapa de cargo test -> JSON de artefatos (executável -> crate) que ela usa.
declare -A ARTIFACTS=([cargo-test]=cargo-artifacts.json [cargo-test-failpoints]=cargo-test-failpoints-artifacts.json
  [ui-smoke]=ui-smoke-artifacts.json)
# Etapas cuja falha de execução significa ambiente indisponível (dependência fora do cache).
declare -A ENVIRONMENT=([rust-deps]=1)

result_json() {  # result_json <evidence> <asserções>
  jq -n --argjson n "$2" '{schema: "vsdd-verify-result/1", assertions_executed: $n,
    flows: ["rust:cargo-test", "rust:cargo-test-failpoints", "rust:ui-smoke"]}' >"$1/result.json"
}

blocked() {  # blocked <evidence> <motivo>
  local evidence=$1 reason=$2 name
  mkdir -p "$evidence/stages"
  for name in "${ORDER[@]}"; do
    jq -n --arg n "$name" --arg r "bloqueado em prerequisites: $reason" \
      '{name: $n, status: "BLOCKED", exit: 3, reason: $r}' >"$evidence/stages/$name.json"
  done
  jq -n --arg r "$reason" '{name: "prerequisites", status: "BLOCKED", exit: 3, reason: $r}' \
    >"$evidence/stages/prerequisites.json"
  jq -n --arg r "$reason" '{status: "BLOCKED", exit: 3, reason: $r, stages_run: []}' >"$evidence/summary.json"
  result_json "$evidence" 0
  echo "STAGE prerequisites BLOCKED exit=3 :: $reason"
  echo "VERIFY BLOCKED exit=3"
  finish 3
}

CARGO_JQ='
def base: sub(".*/"; "");
def zero: {passed: 0, failed: 0, ignored: 0, filtered_out: 0};
def declared($key; $stage):
  reduce (($excl[0][$key] // [])[]) as $i ({items: [], problems: []};
    if ((($i.stages // []) | length) == 0) or (($i.crate // "") == "") or (($i.name // "") == "") then
      .problems += ["\($key): item sem crate, name ou stages: \($i.name | tojson)"]
    elif ($i.stages | index($stage)) != null then .items += [$i]
    else . end);
# executável de teste -> crate (nome do diretório = nome do pacote neste workspace)
([$art | split("\n")[] | fromjson? | select(type == "object" and .reason == "compiler-artifact"
   and ((.executable // "") != "")) | {key: (.executable | base), value: (.manifest_path | split("/") | .[-2])}]
 | from_entries) as $crates_of
| (reduce ($log | split("\n")[] | rtrimstr("\r")) as $line
    ({current: "desconhecido", crates: {}, failed: [], ignored: [], totals: zero};
     if ($line | test("^\\s+Running .+? \\(\\S+\\)\\s*$")) then
       ($line | capture("^\\s+Running .+? \\((?<p>\\S+)\\)\\s*$").p | base) as $exe
       | .current = ($crates_of[$exe] // "desconhecido")
     elif ($line | test("^\\s+Doc-tests \\S+\\s*$")) then
       .current = ($line | capture("^\\s+Doc-tests (?<n>\\S+)\\s*$").n | gsub("_"; "-"))
     elif ($line | test("^test \\S+ \\.\\.\\. (ok|FAILED|ignored)\\b")) then
       ($line | capture("^test (?<n>\\S+) \\.\\.\\. (?<o>ok|FAILED|ignored)\\b")) as $t
       | .current as $c
       | if $t.o == "FAILED" then .failed += ["\($c)::\($t.n)"]
         elif $t.o == "ignored" then .ignored += ["\($c)::\($t.n)"]
         else . end
     elif ($line | test("test result: (ok|FAILED)\\. [0-9]+ passed; [0-9]+ failed; [0-9]+ ignored; [0-9]+ measured; [0-9]+ filtered out")) then
       ($line | capture("test result: (ok|FAILED)\\. (?<p>[0-9]+) passed; (?<f>[0-9]+) failed; (?<i>[0-9]+) ignored; [0-9]+ measured; (?<o>[0-9]+) filtered out")) as $r
       | .current as $c
       | {passed: ($r.p | tonumber), failed: ($r.f | tonumber), ignored: ($r.i | tonumber), filtered_out: ($r.o | tonumber)} as $v
       | .crates[$c] = ((.crates[$c] // zero) | with_entries(.value += $v[.key]))
       | .totals |= with_entries(.value += $v[.key])
     else . end)) as $s
| declared("rust_ignored"; $stage) as $ig
| declared("rust_skip"; $stage) as $sk
| ([$ig.items[] | "\(.crate)::\(.name)"] | unique) as $declared_ignored
| (($s.ignored | unique) - $declared_ignored) as $undeclared
| ($declared_ignored - ($s.ignored | unique)) as $missing
| (reduce $sk.items[] as $i ({}; .[$i.crate] += 1)) as $expected
| ($s.crates | with_entries(select(.value.filtered_out > 0) | .value = .value.filtered_out)) as $observed
| ($ig.problems + $sk.problems
   + (if ($undeclared | length) > 0 then ["#[ignore] não declarado em test-exclusions.json: \($undeclared | tojson)"] else [] end)
   + (if ($missing | length) > 0 then ["#[ignore] declarado em test-exclusions.json não apareceu como ignored: \($missing | tojson)"] else [] end)
   + (if $observed != $expected then ["filtered_out por crate \($observed | tojson) difere das exclusões declaradas \($expected | tojson)"] else [] end)
   + (if ($s.crates | has("desconhecido")) then ["binário de teste sem pacote identificado"] else [] end)) as $problems
| (($code != 0) or ($s.totals.failed > 0) or (($s.failed | length) > 0) or (($problems | length) > 0)) as $bad
| {name: $stage, command_exit: $code, totals: $s.totals, crates: $s.crates, failed_tests: $s.failed,
   ignored_tests: $s.ignored, skipped_by_declaration: [$sk.items[] | "\(.crate)::\(.name)"], problems: $problems,
   status: (if $bad then "FAIL" else "PASS" end), exit: (if $bad then 1 else 0 end)}
'

stage_record() {  # stage_record <scratch> <nome> <exclusions> <saida>
  local scratch=$1 name=$2 exclusions=$3 out=$4 code art
  if [[ -f $scratch/$name.blocked ]]; then
    jq -n --arg n "$name" --rawfile r "$scratch/$name.blocked" \
      '{name: $n, status: "BLOCKED", exit: 3, reason: ($r | sub("\\s+$"; ""))}' >"$out"
    return
  fi
  if [[ ! -f $scratch/$name.exit ]]; then
    # verify-project grava .exit ou .blocked para toda etapa; ausência = etapa removida do script.
    jq -n --arg n "$name" '{name: $n, status: "FAIL", exit: 1,
      reason: "etapa obrigatória não executada pelo verify-project"}' >"$out"
    return
  fi
  code=$(tr -d '[:space:]' <"$scratch/$name.exit")
  [[ $code =~ ^[0-9]+$ ]]
  if [[ -n ${ARTIFACTS[$name]:-} ]]; then
    art="$scratch/${ARTIFACTS[$name]}"
    [[ -f $art ]] || art=/dev/null   # sem o mapa, todo binário fica "desconhecido" e a etapa falha
    jq -n --arg stage "$name" --argjson code "$code" --rawfile log "$scratch/$name.log" --rawfile art "$art" \
      --slurpfile excl "$exclusions" "$CARGO_JQ" >"$out"
  elif ((code != 0)); then
    local status=FAIL ex=1 tail_log=""
    if [[ -n ${ENVIRONMENT[$name]:-} ]]; then status=BLOCKED ex=3; fi
    [[ -f $scratch/$name.log ]] && tail_log=$(tail -n 6 "$scratch/$name.log")
    jq -n --arg n "$name" --argjson c "$code" --arg s "$status" --argjson e "$ex" --arg r "$tail_log" \
      '{name: $n, command_exit: $c, status: $s, reason: $r, exit: $e}' >"$out"
  else
    jq -n --arg n "$name" '{name: $n, command_exit: 0, status: "PASS", exit: 0}' >"$out"
  fi
}

SUMMARY_JQ='
($stages | map({key: .name, value: .}) | from_entries) as $by
| ($floors[0].stages) as $spec
| if ($spec | type) != "object" then error("verify-floors.json sem stages") else . end
| ([$cargo[] as $n
    | if ($spec[$n] | type) != "object" or ($spec[$n].min_passed | type) != "number" then
        "\($n): piso ausente em verify-floors.json"
      elif $by[$n].status != "PASS" then empty
      else
        ($by[$n]) as $r
        | (if $r.totals.passed < $spec[$n].min_passed then
             "\($n): \($r.totals.passed) < piso \($spec[$n].min_passed)" else empty end),
          (($spec[$n].crates // {}) | to_entries[]
           | . as $c
           | if ($c.value | type) != "number" then "\($n): crate \($c.key) com piso inválido"
             elif $r.crates[$c.key] == null then "\($n): crate \($c.key) não executado"
             elif $r.crates[$c.key].passed < $c.value then "\($n): crate \($c.key) \($r.crates[$c.key].passed) < piso \($c.value)"
             else empty end)
      end]) as $floor_problems
| [$stages[].status] as $st
| (if ($st | any(. == "FAIL")) or (($floor_problems | length) > 0) then "FAIL"
   elif ($st | any(. == "BLOCKED")) then "BLOCKED"
   else "PASS" end) as $status
# Cada execução de teste conta: os testes de mai-runtime sem gate de feature rodam nas duas etapas cargo.
| (if $status == "PASS" then ([$cargo[] as $n | $by[$n].totals.passed] | add) else 0 end) as $assertions
| {status: $status, exit: ({PASS: 0, FAIL: 1, BLOCKED: 3}[$status]),
   stages: [$stages[] | {name, status, exit, totals, reason}],
   floor_problems: $floor_problems, tests_counted_as_assertions: $assertions}
'

PRINT_JQ='
($stages[] as $r
 | ("STAGE \($r.name) \($r.status) exit=\($r.exit)"
    + (if $r.totals then " " + ($r.totals | tojson) else "" end)
    + (if $r.status == "BLOCKED" and (($r.reason // "") != "") then " :: " + ($r.reason | gsub("\n"; " | ") | .[0:400]) else "" end)),
   (($r.failed_tests // [])[] | "  FAILED [\($r.name)] \(.)"),
   (($r.problems // [])[] | "  PROBLEM [\($r.name)] \(.)")),
($summary[0].floor_problems[] | "  FLOOR \(.)"),
"VERIFY \($summary[0].status) exit=\($summary[0].exit)"
'

run() {  # run <scratch> <evidence> <floors> <exclusions>
  local scratch=$1 evidence=$2 floors=$3 exclusions=$4 name records=() assertions code
  jq -e 'type == "object"' "$floors" >/dev/null
  jq -e 'type == "object"' "$exclusions" >/dev/null
  mkdir -p "$evidence/stages" "$evidence/logs"
  for name in "${ORDER[@]}"; do
    stage_record "$scratch" "$name" "$exclusions" "$evidence/stages/$name.json"
    records+=("$evidence/stages/$name.json")
    if [[ -f $scratch/$name.log ]]; then cp -- "$scratch/$name.log" "$evidence/logs/$name.log"; fi
  done
  local cargo
  cargo=$(printf '%s\n' "${CARGO_STAGES[@]}" | jq -R . | jq -sc .)
  jq -s . "${records[@]}" >"$evidence/.stages.json"
  jq -n --slurpfile s "$evidence/.stages.json" --slurpfile floors "$floors" --argjson cargo "$cargo" \
    "\$s[0] as \$stages | $SUMMARY_JQ" >"$evidence/summary.json"
  assertions=$(jq -er '.tests_counted_as_assertions' "$evidence/summary.json")
  result_json "$evidence" "$assertions"
  jq -rn --slurpfile s "$evidence/.stages.json" --slurpfile summary "$evidence/summary.json" \
    "\$s[0] as \$stages | $PRINT_JQ"
  rm -f -- "$evidence/.stages.json"
  code=$(jq -er '.exit' "$evidence/summary.json")
  [[ $code == 0 || $code == 1 || $code == 3 ]]
  finish "$code"
}

if [[ $# -eq 3 && $1 == blocked ]]; then blocked "$2" "$3"; fi
if [[ $# -eq 5 && $1 == run ]]; then run "$2" "$3" "$4" "$5"; fi
sed -n '2,15p' "$0" >&2
finish 3
