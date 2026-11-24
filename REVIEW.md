# Lições em Estrutura (MAI)

Todo `REJECT` recorrente ou PR barrado pelo usuário entra aqui. Uma entrada só fecha quando vira trava executável em `scripts/check-architecture`, `scripts/verify-project` ou CI.

| Data | Agente | Sintoma | Causa raiz | Trava mecânica (arquivo/commit) | Status |
|---|---|---|---|---|---|
| 2026-11-24 | Project Bootstrapper | 10 testes Python falham na base `8e9f7c8` (`'delete' may not be used with a contentless_delete=1 table`; 3 deles como HTTP 500 no upload) | `db/schema.sql` passou a `contentless_delete=1` (fatia 1) e o indexador Python legado ainda usa o comando FTS `delete` | Quarentena estrita em `scripts/vsdd/test-exclusions.json` (`pytest_known_failures`): se um desses testes passar, o verify-project falha até a entrada sair | Aberta: fecha ao integrar o slice 4 |
| 2026-11-24 | Project Bootstrapper | Teste Rust `beta_pack_matches_python_baseline_exactly` depende de `beta_pack/*` gitignored e não reproduzível | Fixture não versionada; gerador não determinístico | `rust_skip` declarado em `scripts/vsdd/test-exclusions.json`; o verify-project falha se a contagem de filtrados divergir | Aberta: versionar a fixture ou tornar o gerador determinístico |
