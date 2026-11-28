#!/usr/bin/env bash
# Testes do sumarizador scripts/vsdd/verify-evidence.sh. Cada caso monta um scratch sintético no formato que
# scripts/verify-project grava e confere o código de saída, a linha esperada e as asserções contadas.
# Uso: scripts/vsdd/verify-evidence-check.sh   (0 = todos os casos passam)
set -u
here=$(cd -- "$(dirname -- "$0")" && pwd)
tool=$here/verify-evidence.sh
work=$(mktemp -d) || exit 1
trap 'rm -rf -- "$work"' EXIT
fails=0 total=0

art() { printf '{"reason":"compiler-artifact","executable":"/t/debug/deps/%s","manifest_path":"/r/rust/crates/%s/Cargo.toml"}\n' "$1" "$2"; }
good_log() {
  cat <<'LOG'
   Compiling x v0.1.0
     Running unittests src/lib.rs (/t/debug/deps/a-111)

running 3 tests
test m::one ... ok
test m::two ... ok
test m::slow ... ignored, benchmark
test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests/b.rs (/t/debug/deps/b-222)
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s
LOG
}
setup() {  # scratch bom: PASS com 10 asserções
  d=$work/c$total; s=$d/scratch; ev=$d/evidence; mkdir -p "$s"
  for n in rust-deps rust-build-tests cargo-test cargo-test-failpoints rust-build-bins ui-smoke; do
    echo 0 >"$s/$n.exit"; echo "log de $n" >"$s/$n.log"; done
  for n in cargo-test cargo-test-failpoints; do good_log >"$s/$n.log"; done
  { art a-111 alpha; echo 'não é json'; art b-222 beta; } >"$s/cargo-artifacts.json"
  cp "$s/cargo-artifacts.json" "$s/cargo-test-failpoints-artifacts.json"
  art u-333 gui >"$s/ui-smoke-artifacts.json"
  printf '     Running tests/ui_smoke.rs (/t/debug/deps/u-333)\ntest tela ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1s\n' >"$s/ui-smoke.log"
  cat >"$d/floors.json" <<'JSON'
{"stages":{"cargo-test":{"min_passed":5,"crates":{"alpha":2,"beta":3}},
           "cargo-test-failpoints":{"min_passed":5,"crates":{"alpha":2}},
           "ui-smoke":{"min_passed":1,"crates":{"gui":1}}}}
JSON
  cat >"$d/excl.json" <<'JSON'
{"rust_ignored":[{"name":"m::slow","crate":"alpha","stages":["cargo-test","cargo-test-failpoints"]}],
 "rust_skip":[{"name":"s","crate":"beta","stages":["cargo-test","cargo-test-failpoints"]}]}
JSON
}
edit_json() { jq "$2" "$1" >"$1.new" && mv "$1.new" "$1"; }
check() {  # check <nome> <exit> <trecho da saída> <asserções|->
  local name=$1 want=$2 needle=$3 count=$4 out rc got
  out=$("$tool" run "$s" "$ev" "$d/floors.json" "$d/excl.json" 2>&1); rc=$?
  got=$(jq -r .assertions_executed "$ev/result.json" 2>/dev/null || echo -)
  total=$((total + 1))
  if [[ $rc == "$want" && $out == *"$needle"* && ($count == - || $got == "$count") ]]; then echo "ok   $name"
  else echo "FAIL $name: exit=$rc (esperado $want) asserções=$got (esperado $count)"; printf '%s\n' "$out" | sed 's/^/     /'; fails=$((fails + 1)); fi
}

setup; check "caso bom passa" 0 "VERIFY PASS exit=0" 11
setup; sed -i 's/^test m::two ... ok/test m::two ... FAILED/' "$s/cargo-test.log"; check "teste que falha" 1 "FAILED [cargo-test] alpha::m::two" 0
setup; sed -i 's/ok. 3 passed; 0 failed/FAILED. 2 passed; 1 failed/' "$s/cargo-test.log"; check "contagem de falha no resultado" 1 "STAGE cargo-test FAIL" 0
setup; echo 101 >"$s/cargo-test.exit"; check "O1: cargo sai diferente de 0 com linhas boas" 1 "STAGE cargo-test FAIL" 0
setup; edit_json "$d/floors.json" '.stages["cargo-test-failpoints"].crates.gamma = 1'; check "O1: crate com piso que não rodou" 1 "crate gamma não executado" 0
setup; edit_json "$d/excl.json" '.rust_ignored += [{"name":"x","crate":"alpha"}]'; check "O1: exclusão sem stages" 1 "item sem crate, name ou stages" 0
setup; edit_json "$d/excl.json" '.rust_ignored += [{"name":"x","stages":["cargo-test"]}]'; check "O1: exclusão sem crate" 1 "item sem crate, name ou stages" 0
setup; edit_json "$d/excl.json" '.rust_skip += [{"crate":"beta","stages":["cargo-test"]}]'; check "O1: exclusão sem name" 1 "item sem crate, name ou stages" 0
setup; rm "$s/rust-build-bins.exit"; check "etapa ausente (assertions 0)" 1 "STAGE rust-build-bins FAIL" 0
setup; edit_json "$d/floors.json" 'del(.stages["cargo-test"])'; check "etapa cargo sem piso" 1 "cargo-test: piso ausente" 0
setup; edit_json "$d/floors.json" 'del(.stages["cargo-test"].min_passed)'; check "piso sem min_passed" 1 "cargo-test: piso ausente" 0
setup; edit_json "$d/floors.json" '.stages["cargo-test"].min_passed = 6'; check "total abaixo do piso" 1 "cargo-test: 5 < piso 6" 0
setup; edit_json "$d/floors.json" '.stages["cargo-test"].crates.beta = 4'; check "crate abaixo do piso" 1 "crate beta 3 < piso 4" 0
setup; edit_json "$d/excl.json" '.rust_ignored = []'; check "ignore não declarado" 1 "não declarado" 0
setup; edit_json "$d/excl.json" '.rust_ignored += [{"name":"m::gone","crate":"alpha","stages":["cargo-test"]}]'; check "ignore declarado ausente" 1 "não apareceu como ignored" 0
setup; edit_json "$d/excl.json" '.rust_skip = []'; check "filtrado não declarado" 1 "filtered_out por crate" 0
setup; sed -i '/b-222/d' "$s/cargo-artifacts.json"; check "binário sem crate" 1 "sem pacote identificado" 0
setup; rm "$s/cargo-artifacts.json"; check "sem mapa de artefatos" 1 "sem pacote identificado" 0
setup; rm "$s/cargo-test.log"; check "log de teste ausente" 1 "erro interno" -
setup; echo abc >"$s/cargo-test.exit"; check "arquivo de saída inválido" 1 "erro interno" -
setup; echo '{' >"$d/floors.json"; check "pisos ilegíveis" 1 "erro interno" -
setup; echo 101 >"$s/rust-deps.exit"; check "dependência fora do cache é BLOCKED" 3 "STAGE rust-deps BLOCKED" 0
setup; rm "$s/cargo-test.exit"; echo "motivo x" >"$s/cargo-test.blocked"; check "etapa bloqueada" 3 "STAGE cargo-test BLOCKED exit=3 :: motivo x" 0
setup; echo "motivo y" >"$s/cargo-test.blocked"; echo 1 >"$s/rust-build-bins.exit"; check "FAIL prevalece sobre BLOCKED" 1 "VERIFY FAIL" 0
setup; echo 1 >"$s/rust-build-tests.exit"; check "falha de compilação" 1 "STAGE rust-build-tests FAIL" 0
setup
printf '   Doc-tests alpha_doc\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0s\n' >>"$s/cargo-test.log"
edit_json "$d/floors.json" '.stages["cargo-test"].crates["alpha-doc"] = 4'; check "Doc-tests atribuído ao crate" 0 "VERIFY PASS" 15
setup; rm "$s/ui-smoke.exit"; echo "BLOCKED: gtk4-broadwayd ausente" >"$s/ui-smoke.blocked"; check "teste de tela sem servidor é BLOCKED" 3 "STAGE ui-smoke BLOCKED" 0
setup; rm "$s/ui-smoke.exit"; check "teste de tela não executado" 1 "STAGE ui-smoke FAIL" 0
setup; echo 101 >"$s/ui-smoke.exit"; sed -i 's/ok. 1 passed; 0 failed/FAILED. 0 passed; 1 failed/; s/^test tela ... ok/test tela ... FAILED/' "$s/ui-smoke.log"; check "teste de tela que falha" 1 "FAILED [ui-smoke] gui::tela" 0
setup; sed -i 's/1 passed/0 passed/; /^test tela/d' "$s/ui-smoke.log"; check "teste de tela abaixo do piso" 1 "ui-smoke: 0 < piso 1" 0
setup; sed -i 's/0 ignored/1 ignored/; s/^test tela ... ok/test tela ... ignored/' "$s/ui-smoke.log"; check "teste de tela ignorado sem declaração" 1 "não declarado" 0
setup; edit_json "$d/floors.json" 'del(.stages["ui-smoke"])'; check "teste de tela sem piso" 1 "ui-smoke: piso ausente" 0
setup
total=$((total + 1)); out=$("$tool" blocked "$ev" "sem pré-requisito" 2>&1); rc=$?
if [[ $rc == 3 && $(jq -r .assertions_executed "$ev/result.json") == 0 && $out == *"VERIFY BLOCKED exit=3"* ]]; then echo "ok   modo blocked"; else echo "FAIL modo blocked: $rc $out"; fails=$((fails + 1)); fi

echo "casos: $total, falhas: $fails"
exit $((fails > 0))
