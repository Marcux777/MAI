# Registro histórico da migração do MAI para Rust (não normativo)

Este arquivo guarda texto que deixou de ser normativo. Nada aqui é critério nem requisito: os critérios estão em `docs/specs/rust-migration-closure.md`, e os requisitos, em `rust-backend-migration.md` e `rust-desktop-ui.md` (revisões vigentes). Os trechos foram movidos sem alteração em 2026-11-25, a pedido da VSDD (seq. 1660, B7). Referências de linha dentro deles valem para a revisão de origem.

## A. Spec de base, rev. 14 (SHA-256 `27d678c24d214f67f5d5d5349a80c49eae563e3a5e0084a49b3a091246e452a7`)

### A.1 Cabeçalho e mudanças das revisões 9 a 14 (linhas 3–48)

- **Componente/mudança:** Migração integral do backend `src/mai/` para Workspace Cargo em Rust (`mai-core`, `mai-db`, `mai-extract`, `mai-providers`, `mai-runtime`, `mai-api`, `mai-cli`) e desacoplamento completo da UI `src/mai_qt/` para consumo exclusivo via HTTP/WebSocket.
- **Responsável pela especificação:** VSDD Architect (revisão 14 — interface em Rust; lado Rust da Fatia 4 alinhado ao código revisado).
- **Estado da especificação:** `em_revisao`. Fatias 1, 2 e 3 commitadas e publicadas (Fatia 3: commit `8e9f7c8` em `origin/main`; gates no §3.1). O desenho da Fatia 4 na rev. 13 foi aprovado com condições pela Segurança (seq. 1514, C1–C14); a revisão da VSDD sobre a rev. 13 não foi feita. O código Rust da Fatia 4 (`fix14`) teve REJECT da VSDD (seq. 1589, F1) e aprovação com condições da Segurança (seq. 1596). Esta revisão **não teve revisão independente**. A migração **não** está completa (§7.1).
- **Mudanças da revisão 14 (sobre a revisão 13, SHA-256 `5f96026a…ef7f9`):**
  - *Decisão do usuário (2026-11-25, canal MAI, resposta à pergunta da seq. 1611): "Tudo em Rust".* A interface deixa de ser Qt em Python e passa a ter spec própria: `docs/specs/rust-desktop-ui.md` (rev. 1). O que da rev. 13 fica substituído está na §0 daquela spec; em divergência sobre a interface, vale ela. Aqui continuam REQ1–REQ15 e, do REQ16, N16.1, N16.2, N16.4 (sem a parte gerenciada, se a decisão D7 daquela spec for aceita), N16.5, R16.12 e R16.13. Os demais itens do REQ16 ficam como registro e não são mais alvo.
  - *N16.3, N16.4 e N16.5 alinhados ao código revisado do `fix14`* (VSDD seq. 1589, O3 e O4): mecanismo real do `pre_exec`, `SO_DOMAIN`/`SO_PROTOCOL`, códigos de saída e a correção de C4 ainda exigida (Segurança seq. 1596, item 1).
  - *§4.1:* novas L21 (temporários do OCR após SIGKILL; Segurança seq. 1596, item 3), L22 (só o auxiliar direto é encerrado no timeout) e L23 (malware do mesmo usuário; C14 da seq. 1514).
  - Sem mudança em `docs/specs/tla/*`, REQ1–REQ15, §4.2, §4.3 e §6.
- **Mudanças da revisão 13 (sobre a revisão 12, SHA-256 `e1527e79…52c6`; fatos conferidos em HEAD `8e9f7c8` e, para o N16.1, no working tree):**
  - *Decisão do usuário (2026-11-23, Rust only):* o backend Python é **apagado** ao fim da Fatia 4, em commit próprio, depois das aprovações (R16.11, M3). A lista exata é gerada por comando (73 arquivos em HEAD); `tests/conftest.py` é reescrito; as dependências do backend saem do `pyproject.toml` (VSDD NB8); há prova de que `import mai` falha e de que os gates passam sem o Python. O antigo NB3 vira fato registrado; `init.py`/`indexer.py` não entram em commit. A opção B (congelar) sai.
  - *Posse do filho (Segurança 1; VSDD B2):* estratégia única de **socket de escuta herdado** (`--listen-fd`, N16.3). O `api_listening` (N16.1) chega pelo pipe privado e serve como prontidão; há revalidação por geração a cada conexão e invalidação ao sair; nunca se adota servidor existente; o teste do substituto exige zero Bearers. O MB5 da rev. 12 (`/system/config` como prova de posse) sai.
  - *`ManagedBackend` (VSDD B1, NB6, NB7; Segurança 2):* MB1–MB11. `cwd` fixo sem `.env`; `env=` de lista fechada, com valores explícitos que neutralizam `.env`; `MAI_DB_PATH`/`MAI_UPLOAD_DIR` absolutos e a origem das raízes definida (`QSettings`); stderr drenado sem parar, com log só de eventos sanitizados (`0600`); `Popen` na thread principal, sem `preexec_fn`; o PDEATHSIG fica no filho; o Qt fica não-despejável; credenciais saem do `os.environ` do Qt.
  - *`BackendClient` (Segurança 3):* BC1–BC9. Credencial presa à origem; sem seguir redirecionamento; proxies de ambiente ignorados no modo gerenciado; TLS validado no remoto; HTTP só em bridge privada explícita; um refresh por geração; mutação incerta nunca repetida; erros por tabela local sem eco; download por `file_id` para cache privado com nome gerado, extensão permitida, limite e limpeza.
  - *Lado Rust:* novos N16.3 (`--listen-fd`), N16.4 (não-despejável, `RLIMIT_CORE`, PDEATHSIG), N16.5 (alias `/proc/self/fd/<n>` com fd herdado pelos auxiliares e ambiente limpo, compatível com Poppler/OCR; hoje os auxiliares herdam o ambiente inteiro, `mai-extract/src/ocr.rs:43`) e N16.6 (dublê `mai-fake-api` em `mai-testkit`).
  - *Critérios:* R16.2 com testes nomeados por fluxo e contagens mínimas (VSDD B3); R16.4/R16.5 nomeados; R16.6/R16.8 com árvore de features, sonda comportamental de failpoint inerte, UID não-root e inspeção do PYZ (Segurança 5); R16.7 com `--env-file /dev/null` (VSDD NB4), arquivo fictício e mounts do Qt limitados (Segurança 4); R16.9 com raízes e banco descartáveis; R16.10 repete os gates `fix11` na íntegra, proíbe `SKIPPED` também em `tests/contract` e registra a base de 120 erros de ruff (VSDD B4, NB5); novos R16.13 (proteção do filho com OCR) e R16.14 (`--listen-fd`).
  - *Rastreabilidade e checklist:* REQ14 como "implementado (API); contrato Qt pendente em R16.2" (VSDD NB1); REQ1–REQ8 entram no M8 (VSDD NB2); M10 exige a mensagem que registra cada decisão (VSDD NB9); M1, M3, M6 e M7 atualizados.
  - *Lacunas:* L19 com a limitação pedida pela Segurança (condição 6); nova L20 (perfil TLS fora do compose da Fatia 4).
  - §3.1, §5, §4 (histórico) e o fluxo de clientes do REQ14 alinhados. Sem mudança em `docs/specs/tla/*`, §4.2 e §4.3.
- **Mudanças da revisão 12 (sobre a revisão 11, SHA-256 `f7ebbe6b…d2d3e`; fatos conferidos no código em HEAD `8e9f7c8` e na auditoria `tmp/rust-migration/slice4-audit.md`):**
  - *Estado:* cabeçalho, §3.1 (Fatia 3 commitada, gates conferidos nos logs `fix11-*`), §5 (Fatia 3 `[x]`) e §7 (estado dos itens 1–5). Saiu a condição "não fecha antes do OK do usuário".
  - *Rastreabilidade (§3.3):* REQ12–REQ14 marcados `implementado (c13, commit 8e9f7c8)`, com a evidência apontada. REQ9, REQ10, REQ11 e REQ15 mantidos, com nota do que falta. Linha do REQ16 apontando para R16.x.
  - *REQ16 reescrito:* ponto de partida (auditoria: nenhum critério cumprido); critérios R16.1–R16.12, cada um com comando e saída esperada; contrato do `ManagedBackend` (MB1–MB8: binário sem `PATH`, token de 256 bits só por env, `--port 0` com porta informada pelo filho, posse provada por Bearer, desligamento por SIGINT, queda e falha de partida sem fallback para Python); contrato do `BackendClient` (BC1–BC7: timeouts, Bearer, `401` com uma reautenticação, `503 E_STAGING_UNAVAILABLE`, respostas redigidas e `/opds/file/{file_id}`, UI sem travar).
  - *Lado Rust:* N16.1 (o evento `api_listening` precisa levar a porta; hoje não leva) e N16.2 (SIGTERM segue o caminho de crash previsto; decisão registrada); o resto do que o Qt usa já existe, mas a paridade campo a campo dos DTOs de livros ainda não foi conferida.
  - *Backoff por origem:* fora da Fatia 4, como L19 (§4.1), com contrato pronto caso o usuário o inclua.
  - *Esquema e Python legado:* `db/schema.sql` embutido e aplicado pelo Rust é a fonte única; o `mai-init-db` Rust é o comando de inicialização; `init.py`/`indexer.py` do working tree não entram em commit; destino de `src/mai/` em decisão do usuário (A remover, recomendada; B congelar).
  - *REQ14:* fluxo de clientes alinhado ao REQ16 (`--port 0`). *§7.1:* checklist final de migração completa (M1–M12). §4 com o histórico da revisão 12.
- **Mudanças da revisão 11 (sobre a revisão 10, SHA-256 `3d7c0a16…abfed7`; referências `arquivo:linha` conferidas no código do c13):**
  - `REQ13`: S-G no c13 — `multipart_boundary` lê o delimitador com `multer::parse_boundary` sobre o primeiro `Content-Type` (mesma função do Axum 0.8.9; `multer = "3.1.0"` como dependência direta); `CappedMultipart` sempre aplica o scanner (saiu o repasse sem scanner e a lacuna aberta correspondente); `400` antes de ler o corpo para enquadramento não inspecionável; scanner com preâmbulo e contagem de padding/CRLF; testes e mutações; linhas de `imports.rs` do c13.
  - `REQ15`: tabela de erros com a referência do c13, `400 "Multipart inválido"` e `413` do teto de cabeçalhos.
  - §4.1: lacunas L17–L18 **(c13)**; L16 (EX → SH não atômico) e a exclusão física sem fallback `linkat` (`REQ12`, item 9) conferidas e mantidas.
  - §4.3: S-G corrigido no c13 e fechado pela Segurança (seq. 1382); linhas do Boot atualizadas para o c13.
  - §3.1, §3.3, §4 (histórico) e §5 atualizados; §4.2 (C1), `REQ14` e `docs/specs/tla/*` sem mudança.
- **Mudanças da revisão 10 (sobre a revisão 9, SHA-256 `71fd032b…d206de`; referências `arquivo:linha` conferidas no código do c12):**
  - `REQ13`: teto de `1024` bytes por bloco de cabeçalhos multipart aplicado durante a leitura (`MAX_PART_HEADER_BYTES`, `HeaderScanner`, extrator `CappedMultipart`) no upload e no CSV, inclusive após o arquivo; o upload exige o guard da pasta de staging (`503 E_STAGING_UNAVAILABLE` antes de ler o corpo), cria o `.part` pelo descritor travado (`StagingDirLock::create_staged`) e mantém uma cópia do guard no `UploadJob` até o fim; o upload não cria mais a pasta (só o boot).
  - `REQ12`: explicitado onde o fallback `linkat` + `unlinkat` ainda existe (organizador e `publish` do upload) e que a exclusão física nunca o usa.
  - `REQ14`: `path_str` reduz campos estruturados com separadores POSIX **e** Windows (`basename_any`); drive sozinho, `.`, `..` ou vazio ⇒ `<redacted>`.
  - `REQ15`: guard da pasta de staging no `AppState`; protocolo `flock` (EX|NB só para limpar, depois SH pela vida do processo; sem EX pula a limpeza com evento); lock que falha no boot ⇒ uploads recusados até reiniciar; código `E_STAGING_UNAVAILABLE` e evento `uploads_disabled_staging_unavailable` na tabela; NB1 com teste.
  - `REQ11`: criação de diretório por descritor restrita ao boot.
  - §4.1: lacunas L13–L16 (lock do boot sem nova tentativa, pasta recriada em execução, teto de 1024 bytes, EX→SH não atômico).
  - §4.3: S-D e Boot corrigidos no c12 e fechados pela Segurança (seq. 1331); S-G corrigido em parte e **ainda aberto** (repasse sem scanner quando o boundary não é reconhecido).
  - §3.1, §3.3, §4 (histórico) e §5 atualizados; §4.2 (C1) sem mudança; `docs/specs/tla/*` inalterados.
- **Mudanças da revisão 9 (sobre a revisão 8, SHA-256 `69383fe1…ac2e`):**
  - *K1 — spec desatualizada, alinhada ao código do candidato 11 (cada item conferido em `rust/crates`):* `REQ13` (upload em `.mai-upload-<uuid>.part`, publicação por `renameat2(RENAME_NOREPLACE)` ancorado, descarte sob o `OperationLock` com `settle_under_lock`, vaga do semáforo desde a 1ª tarefa bloqueante até a limpeza, limites multipart no envelope inteiro); `REQ12` (exclusão física com SHA pelo fd, quarentena `.mai-delete-<uuid>.del` por rename atômico sem fallback, conferência `dev`/`ino`/tamanho, devolução com `NOREPLACE`, tudo sob o mesmo `OperationLock` do commit; SHA `NULL` preserva o arquivo); novo bloco *Códigos de erro e eventos sanitizados* em `REQ15` (`E_IDENTITY_MISMATCH`, `E_SOURCE_PIN_UNAVAILABLE`, `E_ATOMIC_RENAME_UNAVAILABLE` e eventos sem caminho); `REQ9` (watcher ignora `.part`/`.del`, extração pelo inode validado via `/proc/<pid>/fd`); `REQ10` (prazo de envio do WS); `REQ11` (raiz aberta com `O_NOFOLLOW` por componente, `acl_decision` fechado, staging EXDEV por direção, criação de diretório por descritor, `flock` da pasta de staging no boot); `REQ14` (política de transporte, redação por perfil/autenticação efetivos, projeção de tarefas por allowlist).
  - *K2:* nova §4.1 *Lacunas conhecidas e residuais aceitos*.
  - *C1:* nova §4.2 *Divergências de paridade com o Python*.
  - *Registro:* nova §4.3 com os achados obrigatórios **abertos** da Segurança sobre o candidato 11 (não aceitos); histórico da revisão 9 em §4; `§3.1`, `§3.3` (`REQ12`/`REQ13`) e `§5` atualizados. `docs/specs/tla/*` inalterados.

### A.2 REQ16 substituído: objetivo, Qt, configuração gerenciada, posse do filho, MB e BC (linhas 458–523)

- **REQ16 — Desacoplamento de `src/mai_qt/`, empacotamento e remoção do backend Python (Fatia 4; rev. 13):**
  - **Rev. 14 — substituído em grande parte.** Por decisão do usuário (2026-11-25, "Tudo em Rust"), a interface passa a Rust e o Qt em Python deixa de ser alvo. Valem `docs/specs/rust-desktop-ui.md` §0 (o que é substituído) e §6 (destino de N16, MB, BC, C1–C14 e R16). Daqui continuam N16.1, N16.2, N16.4, N16.5, R16.12 e R16.13. O resto deste item fica como registro.
  - **Objetivo e decisão (usuário, 2026-11-23: migração _Rust only_):** depois da Fatia 4, o único backend é o binário Rust `mai-api`, acessado só por HTTP (e WS, se adotado). O `mai-qt` e as imagens/pacotes não importam nem executam o backend Python. Ao fim da Fatia 4, **num commit próprio** e só depois de `VSDD Reviewer` e `Security & Privacy Reviewer` aprovarem a Fatia 4, o backend Python é **apagado** (R16.11). O Python continua só como linguagem da UI Qt (`src/mai_qt/`) e dos testes (`tests/contract/`, `tests/qt/`). O push segue exigindo autorização do usuário no momento.
  - **Ponto de partida (auditoria somente leitura `tmp/rust-migration/slice4-audit.md`, HEAD `8e9f7c8`):** nenhum critério cumprido. Há 13 imports `mai.*` em 5 arquivos de `src/mai_qt/`; o `ManagedBackend` do working tree sobe `uvicorn mai.main:app`; `LibraryService`/`CollectionService` usam SQLAlchemy; Docker e PyInstaller empacotam o FastAPI; os 40 testes Qt/empacotamento do working tree usam o backend Python. Nada do working tree não commitado conta como evidência de R16.x.
  - **Ambiente-alvo:** Linux (o backend Rust já depende de `openat2`, `renameat2` e `/proc`, REQ11). O modo gerenciado usa `prctl`, `pass_fds` e `/proc`; não há modo gerenciado para outros sistemas.

  - **Mudanças obrigatórias no Qt** (o "o quê"; a verificação está em R16.x):
    - `services.py`: `LibraryService` e `CollectionService` delegam ao `BackendClient`, mantendo os dataclasses da UI. Rotas: `GET /books` (`q`, `collection_id`, `unfiled_only`, `read_status`, `format`, `limit`), `GET/PATCH/DELETE /books/{id}`, `PATCH /books/bulk`, `POST /books/bulk/delete`, `GET /stats`, `/collections*`. Os serviços existentes de revisão, organizador, importação, tarefas e provedores continuam no `BackendClient`.
    - `widgets/settings_page.py`: mostra os valores **efetivos** de `GET /system/config` (somente leitura quando `paths_redacted: true`, com `<redacted>`/basename como vierem). Também edita o **repositório de configuração do Qt** (abaixo); a mudança vale depois de "Aplicar e reiniciar o serviço" (MB9).
    - `backend_runner.py`: `ManagedBackend` conforme MB1–MB10.
    - `app.py`/`theme.py`: sem `apply_schema()` (o `mai-api` aplica o esquema no boot, REQ5), sem `--internal-api`, sem `uvicorn`, sem `mai.core.*`; logger `logging.getLogger("mai_qt")`. O tema vem do repositório de configuração do Qt (chave `ui/theme`); o `.env` não é lido.
    - `widgets/detail_panel.py`: abrir e pré-visualizar seguem BC8.

  - **Configuração do backend gerenciado (VSDD B1):**
    - *Diretório de dados:* `<data_dir>` = `QStandardPaths.writableLocation(AppDataLocation)` com organização `MAI` e aplicação `mai-qt` (no Linux, `~/.local/share/MAI/mai-qt`), criado com modo `0700`. Subdiretórios: `backend/` (`cwd` do filho), `logs/` (`0700`), `data/` e `uploads/`. Cache de arquivos: `<cache_dir>/files/`, com `<cache_dir>` = `QStandardPaths.writableLocation(CacheLocation)` (`0700`).
    - *Repositório de configuração do Qt:* `QSettings("MAI", "mai-qt")`, chaves `backend/db_path`, `backend/upload_dir`, `backend/watch_paths` (lista), `backend/library_dir`, `backend/organizer_roots` (lista), `backend/allowed_source_roots` (lista), `backend/disable_watcher` (bool), `backend/pdf_ocr_enabled` (bool), `backend/pdf_ocr_lang`, `backend/google_books_key` e `ui/theme`. Todo caminho é **absoluto**; valor relativo é recusado na edição.
    - *Valores iniciais (primeira execução, chave ausente):* `backend/db_path` = `<data_dir>/data/mai.db`; `backend/upload_dir` = `<data_dir>/uploads`; listas vazias; `library_dir` ausente; `disable_watcher` = `false`; OCR desligado. Se a variável de ambiente homônima (`MAI_DB_PATH`, `MAI_UPLOAD_DIR`, `MAI_WATCH_PATHS`, `MAI_LIBRARY_DIR`, `MAI_ORGANIZER_ROOTS`, `MAI_ALLOWED_SOURCE_ROOTS`) estiver no ambiente do processo Qt com caminho(s) absoluto(s), ela semeia a chave **uma vez**. Nenhum arquivo `.env` é lido para isso.
    - *Origem das raízes do filho:* `MAI_WATCH_PATHS`, `MAI_LIBRARY_DIR`, `MAI_ORGANIZER_ROOTS` e `MAI_ALLOWED_SOURCE_ROOTS` do filho vêm **só** dessas chaves; lista vazia vira string vazia.
    - *Credenciais do processo Qt:* no início de `main()`, antes de qualquer thread ou subprocesso, o Qt lê `MAI_API_TOKEN`, `MAI_ADMIN_USERNAME`, `MAI_ADMIN_PASSWORD`, `MAI_OPDS_USERNAME`, `MAI_OPDS_PASSWORD` e `MAI_GOOGLE_BOOKS_KEY` para a memória e os **remove** de `os.environ`. Nenhum processo auxiliar aberto pelo Qt (por exemplo, o abridor de arquivos do sistema) os herda.

  - **Estratégia de posse do filho (Segurança, condição 1; resolve a VSDD B2): socket de escuta herdado.**
    - O Qt cria o socket TCP de escuta (`socket(AF_INET, SOCK_STREAM)`, `bind(("127.0.0.1", 0))`, `listen()`, **sem** `SO_REUSEADDR`/`SO_REUSEPORT`) e conhece a porta por `getsockname()`. O filho o recebe por herança (`Popen(pass_fds=(fd,))`) e o adota com `mai-api --listen-fd <fd>` (N16.3).
    - Só processos que têm o socket de escuta podem aceitar conexões naquela porta: o Qt (que nunca chama `accept`) e o filho. Enquanto o Qt mantém o socket aberto, nenhum outro processo consegue fazer `bind` na porta (`EADDRINUSE`). Assim, toda conexão do `BackendClient` com `127.0.0.1:<port>` termina no filho ou fica na fila do Qt sem resposta. O Bearer nunca chega a um terceiro.
    - **Prontidão:** o evento `{"event":"api_listening","port":<p>}` (N16.1) lido do pipe **privado** de stderr do `Popen` atual, com `<p>` igual à porta do socket herdado. Porta diferente ⇒ o filho é morto e a partida falha (`BACKEND_START_FAILED`).
    - **Revalidação a cada conexão nova:** o transporte do `BackendClient` só abre conexão se o `ManagedBackend` estiver em `RUNNING`, a geração do cliente for a geração atual e `Popen.poll()` for `None`.
    - **Saída do filho:** detectada pela thread que espera o `Popen`. A ordem é: (1) a geração é invalidada e as requisições pendentes são canceladas e recusadas com `BACKEND_EXITED`; (2) o socket de escuta é fechado; (3) o token e a porta são descartados.
    - **Nunca adotar** servidor já existente. Não há sonda de `/health` em porta arbitrária: o `api_is_up` antigo é removido.
    - **Por que não `/proc/net/tcp` × `/proc/<pid>/fd`:** com a proteção contra dumps no filho (N16.4), `/proc/<pid>/fd` do filho fica inacessível ao Qt; além disso, a checagem por inode teria janela entre a verificação e o envio. O socket herdado não tem essa janela.
    - O antigo `GET /system/config` com Bearer como "prova de posse" (rev. 12, MB5) **sai**. `200` não prova posse.

  - **Contrato do `ManagedBackend` (MB):**
    - **MB1 — Binário:** congelado, `Path(sys._MEIPASS) / "bin" / "mai-api"`; em desenvolvimento, `MAI_API_BIN` (absoluto; aceito **só** fora do pacote congelado) ou `<repo>/rust/target/{release,debug}/mai-api`. Nunca `PATH`, `sys.executable`, `uvicorn` ou `--internal-api`. Exige arquivo regular, executável e iniciado por `\x7fELF`; senão, `BACKEND_BINARY_MISSING`.
    - **MB2 — Token:** `secrets.token_hex(32)` (256 bits) **a cada partida**. Vive só na memória do Qt (`ManagedBackend` → `BackendClient`). Vai ao filho só por `MAI_API_TOKEN` no `env=` exclusivo do `Popen` e nunca entra no `os.environ` do Qt. Proibido em argv, log, arquivo, área de transferência, URL e mensagem de erro. Com N16.4, `/proc/<filho>/environ` fica ilegível para outros processos do mesmo UID. Se o filho recusar o token no boot, gera outro e tenta **uma** vez.
    - **MB3 — Partida (VSDD B1):**
      - argv exatamente `[<bin>, "--listen-fd", "<fd>"]`;
      - `cwd = <data_dir>/backend`; se existir `<data_dir>/backend/.env`, a partida é recusada com `BACKEND_ENV_FILE_PRESENT`;
      - `env=` montado do zero com lista fechada: `PATH`, `HOME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `TMPDIR`, `TESSDATA_PREFIX` (os presentes no Qt). Depois, valores **explícitos**: `MAI_API_TOKEN`; `MAI_REQUIRE_AUTH_LOOPBACK=1`; `MAI_MANAGED_PARENT_PID=<pid do Qt>`; `MAI_BEHIND_TLS_PROXY=0`, `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=0`, `MAI_EXPOSE_FULL_PATHS=0`, `MAI_ALLOW_UNRESTRICTED_DELETE_DISK=0`; `MAI_ADMIN_PASSWORD=""`, `MAI_OPDS_USERNAME=""`, `MAI_OPDS_PASSWORD=""`, `MAI_CORS_ORIGINS=""`, `MAI_ALLOWED_HOSTS=""`; `MAI_DB_PATH` e `MAI_UPLOAD_DIR` **absolutos**; `MAI_WATCH_PATHS`, `MAI_LIBRARY_DIR`, `MAI_ORGANIZER_ROOTS`, `MAI_ALLOWED_SOURCE_ROOTS`, `MAI_DISABLE_WATCHER`, `MAI_PDF_OCR_ENABLED`, `MAI_PDF_OCR_LANG` e `MAI_GOOGLE_BOOKS_KEY` (este só se configurado) a partir do repositório de configuração.
      - Como o `dotenvy` só preenche variáveis **ausentes** (`mai-cli/src/lib.rs:179-186`), os valores explícitos (inclusive os vazios) neutralizam um `.env` hostil. O `cwd` fixo garante que o filho não leia o `.env` do diretório em que o Qt foi aberto.
      - O engenheiro confirma por teste que `parse_path_list("")` dá lista vazia e que `MAI_ADMIN_PASSWORD=""` deixa o login desabilitado.
      - O `Popen` roda na **thread principal** do Qt, com `close_fds=True`, `pass_fds=(fd,)`, `stdin=DEVNULL`, `stdout=DEVNULL`, `stderr=PIPE` e **sem `preexec_fn`**.
    - **MB4 — Stderr privado e dreno contínuo (VSDD NB7; Segurança, condição 2):** uma thread dedicada lê o pipe de stderr até EOF, sem parar, em blocos de até 4 KiB por linha. Cada linha é JSON com chaves dentro de `{level, event, port, code}` e `event` casando `^[a-z_]{1,64}$`; essas são gravadas em `<data_dir>/logs/backend.log` (modo `0600`, até 1 MiB, uma rotação). Qualquer outra linha vira `{"event":"unstructured_stderr","bytes":N}`, sem o conteúdo. O evento `api_listening` é consumido só desse pipe.
    - **MB5 — Prontidão e health:** espera o `api_listening` com a porta certa por até `15 s`; depois, `GET /health` sem Bearer deve dar `200` com `{status, db}` (timeout `1 s`, repetido a cada `200 ms` dentro dos `15 s`). Só então o estado passa a `RUNNING` e o `BackendClient` recebe o token.
    - **MB6 — Desligamento:** ao sair (`aboutToQuit` + `atexit`): invalida a geração, envia `SIGINT` ao filho, espera até `5 s` e, se preciso, manda `SIGKILL`. Depois fecha o socket de escuta e descarta o token. O SIGTERM leva o `mai-api` ao caminho de crash previsto (N16.2).
    - **MB7 — Morte do pai:** o filho termina se o Qt morrer. O próprio filho chama `prctl(PR_SET_PDEATHSIG, SIGKILL)` e confere `getppid() == MAI_MANAGED_PARENT_PID` (N16.4). Como o `Popen` roda na thread principal do Qt (MB3), o PDEATHSIG fica atrelado à thread de vida longa, não a um worker curto.
    - **MB8 — Queda em execução:** se o filho sair com o app aberto, a UI mostra "O serviço local do MAI parou" e reinicia **uma** vez, com novo socket, nova porta e novo token. Uma segunda queda em `60 s` exige o botão "Reiniciar".
    - **MB9 — Reinício por configuração:** "Aplicar e reiniciar o serviço" executa MB6 e depois MB3 com os novos valores.
    - **MB10 — Falha de partida, sem fallback para Python:** a UI fica em "sem backend": as páginas da API ficam desabilitadas, sem travar nem fechar. A mensagem é local e sanitizada, por categoria: `BACKEND_BINARY_MISSING`, `BACKEND_ENV_FILE_PRESENT`, `BACKEND_START_TIMEOUT`, `BACKEND_START_FAILED`, `BACKEND_EXITED` (com o código de saída), `BACKEND_DB_LOCKED` (evento `worker_lock_held`) e `BACKEND_HEALTH_FAILED`. Não leva caminho, token nem stderr; oferece "Abrir log".
    - **MB11 — Proteção contra dumps no Qt (Segurança, condição 2):** no início de `main()`, na thread principal e antes de criar threads, o Qt chama `prctl(PR_SET_DUMPABLE, 0)` e `setrlimit(RLIMIT_CORE, (0, 0))`. O filho se protege sozinho (N16.4), porque o `execve` desfaz o `PR_SET_DUMPABLE` herdado.

  - **Contrato do `BackendClient` (BC):**
    - **BC1 — Origem e transporte:** um `httpx.Client` por geração, com `base_url` fixo, `follow_redirects=False` (resposta `3xx` vira o erro `UNEXPECTED_REDIRECT`, sem segui-la) e cabeçalhos de autenticação aplicados **só** a requisições cujo esquema, host e porta são iguais aos de `base_url`.
      - *Modo gerenciado:* `base_url = http://127.0.0.1:<port>`, `trust_env=False` (ignora `HTTP(S)_PROXY`, `ALL_PROXY`, `NO_PROXY` e `.netrc`).
      - *Modo remoto/Docker:* ativado por `MAI_API_URL`. Com `https://`, valida TLS (`verify=True`, sem opção de desligar). Com `http://`, só se `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1` estiver no ambiente do Qt **e** todos os endereços resolvidos do host forem loopback, privados (RFC 1918/ULA) ou link-local (a mesma regra de `is_private_or_unspecified` do Rust); senão, `INSECURE_TRANSPORT`, sem enviar nada.
    - **BC2 — Timeouts:** conexão `2 s`; leitura `10 s` nas rotas comuns e `130 s` em `POST /import/upload` e `POST /social/goodreads/import`; downloads de BC8, `30 s` por bloco lido. Timeout ou erro de rede vira "Backend indisponível", com ação de tentar de novo; sem laço automático.
    - **BC3 — Autenticação:** `Authorization: Bearer <token>` em toda requisição à origem e, se o WS for adotado, no handshake. Nunca em query string. Cabeçalhos `Authorization` são redigidos de qualquer log.
    - **BC4 — `401` (um refresh por ciclo):**
      - *Gerenciado:* não há login. Um `401` só é repetido se o `ManagedBackend` tiver aberto uma geração nova (MB8) depois do envio; senão, `AUTH_FAILED`.
      - *Remoto:* com `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` na memória, no máximo **um** `POST /auth/login` por geração de token. `401` simultâneos aguardam esse único login e reaproveitam o resultado. Um `401` com o token novo vira `AUTH_FAILED`, sem novo login até ação do usuário.
      - *Repetição:* `GET`/`HEAD` podem ser repetidos uma vez após o refresh. Mutações (`POST`/`PATCH`/`DELETE`) só são repetidas uma vez quando a resposta foi um `401` **recebido** (a autenticação roda antes do handler, então nada foi executado). Timeout, conexão interrompida depois do envio, `5xx` ou resposta ausente tornam o resultado **incerto**: a mutação **nunca** é repetida e a UI recarrega o estado antes de oferecer nova ação.
    - **BC5 — `503 E_STAGING_UNAVAILABLE`:** "Envio indisponível neste momento; reinicie o MAI" (L13), sem repetição; as outras páginas seguem.
    - **BC6 — Erros sem eco (Segurança, condição 3):** a mensagem mostrada vem de tabela **local** por status e código conhecido (`E_[A-Z0-9_]{1,64}` lido do corpo, apenas quando casa o padrão). Exemplos: `413` "Arquivo ou cabeçalho acima do limite"; `400`/`422` "Dados inválidos"; `404` "Não encontrado"; `409` "Conflito"; `5xx` "Falha no serviço (código `E_…`)". Os demais casos recebem mensagem genérica com o status HTTP. Nunca exibe ou registra URL, cabeçalhos, corpo, `detail` ou a exceção bruta (BC4 não presume `detail` seguro).
    - **BC7 — Respostas redigidas:** caminho recebido nunca é tratado como local, salvo em BC8; `<redacted>` aparece como veio.
    - **BC8 — Abrir ou pré-visualizar arquivo (Segurança, condição 3):**
      - *Caminho local:* só se (a) o modo é gerenciado, (b) a resposta veio do filho autenticado da geração atual, (c) o caminho é absoluto, não é `<redacted>` e existe como arquivo regular.
      - *Senão, download:* `GET /opds/file/{file_id}` com Bearer, em worker, para `<cache_dir>/files/<uuid4hex>.<ext>`. `<ext>` precisa estar em `{epub, pdf, mobi, azw, azw3}` e vem do campo `ext` da API, nunca do nome. Grava em `.part` e renomeia ao fim. Limite de `512 MiB` (excedeu, aborta e apaga). Falha, cancelamento ou interrupção apagam o `.part`. No início do app, apaga do cache os arquivos com mais de `24 h`. O nome do cache nunca vem de dado do servidor.
    - **BC9 — UI sem travar (regra do canal):** nenhuma chamada HTTP/WS, download ou espera de processo roda na thread da GUI; workers (`QThreadPool`/`QThread`) devolvem o resultado por sinal. A GUI segue processando eventos com uma requisição pendente. Fechar a página cancela ou descarta o resultado.

### A.3 REQ16: esquema e remoção do Python, testes nomeados, R16.1–R16.14 (linhas 569–638)

  - **Esquema e remoção do Python (decisão tomada pelo usuário em 2026-11-23):**
    - *Dono do esquema:* `db/schema.sql`, embutido no Rust (`mai-db/src/schema.rs:10`) e aplicado por `open_and_init` (`schema.rs:265-312`) no boot do `mai-api` e de toda CLI Rust, com backup online verificado (REQ5). O `mai-init-db` Rust é o comando de inicialização. Nenhum código Python cria, migra ou altera o esquema.
    - *Lado Python da Fatia 1 (fato registrado, ex-VSDD NB3):* `src/mai/db/init.py` e `src/mai/db/indexer.py` **nunca receberam** a migração `contentless_delete=1` em commit (`git show HEAD:src/mai/db/init.py | grep -c contentless_delete` ⇒ `0`). Só o working tree a tem. Esses dois arquivos **não entram em commit**; com a remoção, o ponto se encerra.
    - *O que é apagado (R16.11), num commit próprio depois das aprovações de R16.12, com a lista mostrada ao usuário antes:* `src/mai/` inteiro; os testes e scripts que importam `mai.*`; os entrypoints Python; as dependências só do backend. A lista exata é gerada por comando sobre o candidato (abaixo). Em HEAD `8e9f7c8`, ela tem **73** arquivos:
      - 57 em `src/mai/`;
      - `scripts/generate_{extract_baseline,pdf_parity_fixtures,scoring_golden}.py`;
      - `tests/conftest.py` e mais 12 testes: `test_author_identifiers`, `test_books_crud`, `test_goodreads_sync`, `test_import_upload`, `test_matching_auto_accept`, `test_opds`, `test_openlibrary_provider_ids`, `test_pdf_extract_text_title_author`, `test_pdf_ingest_isbn`, `test_pdf_ingest_ocr_isbn`, `test_review_service`, `test_services`.
    - *Exceções:* `tests/conftest.py` é **reescrito** sem `mai.*` (fica só o que `tests/contract` e `tests/qt` usam, como o isolamento de ambiente), não apagado. Os fixtures e goldens já versionados ficam. Os testes Python do working tree que nunca foram commitados (`test_fts_delete`, `test_packaging_runtime`, `test_qt_smoke`, `test_qt_flows`, `test_qt_redesign`) não entram em commit nessa forma; o que for útil é reescrito em `tests/qt/` contra o Rust.
    - *Dependências:* saem do `pyproject.toml` `fastapi`, `uvicorn`, `sqlalchemy`, `alembic`, `python-multipart`, `pydantic`, `pydantic-settings`, `watchdog`, `ebooklib`, `pymupdf`, `rapidfuzz` e `tenacity` (só o backend as importava). Também saem `pillow` e `rich`, salvo se `src/mai_qt` as importar (conferido por grep no R16.11). Ficam `PySide6`, `qt-material`, `httpx` e as de teste. Os entrypoints ficam só `mai-qt`; o wheel empacota só `src/mai_qt`.
    - *Prova sem Python:* depois de apagar e reinstalar (`pip install -e ".[dev]"`), `python -c "import mai"` falha e o R16.10 inteiro passa de novo (R16.11).

  - **Testes obrigatórios nomeados (VSDD B3).** Ficam em `tests/qt/`. O `tests/qt/conftest.py` instala, em `autouse`, um finder em `sys.meta_path` que levanta `ImportError` para `mai` e `mai.*` (não para `mai_qt`). A ausência de `rust/target/debug/mai-api`, `rust/target/failpoints/debug/mai-api` ou `rust/target/debug/mai-fake-api` faz o teste **falhar** (`pytest.fail`), nunca pular. A massa de dados vem só do `mai-api`/CLI Rust num TempDir.
    - `tests/qt/test_flows_rust.py` (binário Rust real, modo gerenciado salvo indicação):
      - `test_flow_list_and_filter_books`: cada filtro (`q`, `collection_id`, `unfiled_only`, `read_status`, `format`) tem a sua asserção;
      - `test_flow_book_detail_patch_delete`;
      - `test_flow_bulk_update_and_bulk_delete`;
      - `test_flow_collections_crud_and_items`;
      - `test_flow_library_stats`;
      - `test_flow_settings_page_full_and_redacted`: gerenciado com `paths_redacted: false`; e servidor Rust em `0.0.0.0` com `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1` e token, cliente em modo remoto por `http://127.0.0.1`, com `paths_redacted: true` e campos somente leitura;
      - `test_flow_upload_ok_and_503_staging_unavailable`: o 503 usa o binário `target/failpoints` com `MAI_TEST_FAILPOINT=staging_lock_open`;
      - `test_flow_open_file_local_and_downloaded`: BC8, os dois ramos;
      - `test_flow_review_import_organizer_tasks_pages`;
      - `test_flow_dtos_match_ui_dataclasses`.
    - `tests/qt/test_managed_backend.py`:
      - `test_mb_binary_never_from_path`, `test_mb_rejects_non_elf_binary`;
      - `test_mb_token_fresh_per_start_and_not_in_argv`, `test_mb_child_environ_unreadable_and_allowlisted`;
      - `test_mb_hostile_dotenv_in_launch_cwd_is_neutralized` (B1: `.env` com `MAI_BEHIND_TLS_PROXY=1`, `MAI_EXPOSE_FULL_PATHS=1`, `MAI_ADMIN_PASSWORD` forte e outro `MAI_DB_PATH` no diretório em que o Qt é aberto ⇒ o `/system/config` efetivo mostra o `db_path` esperado e `POST /auth/login` dá `401`);
      - `test_mb_refuses_dotenv_in_backend_dir`, `test_mb_absolute_db_and_upload_paths`;
      - `test_mb_inherited_listener_readiness_and_port_match`, `test_mb_wrong_port_in_event_kills_child`;
      - `test_mb_child_exit_after_announce_substitute_gets_zero_bearers`: com `announce_then_exit`, enquanto o Qt segura o socket, o `bind` do substituto na mesma porta dá `EADDRINUSE`; depois que o Qt fecha, um `mai-fake-api` em modo `record` assume a porta e, durante `3 s` de ações da UI, registra **zero** requisições com `Authorization`;
      - `test_mb_never_adopts_preexisting_server`;
      - `test_mb_stderr_flood_is_drained_and_log_sanitized` (log `0600`, só eventos sanitizados);
      - `test_mb_shutdown_sigint_then_sigkill`, `test_mb_parent_death_leaves_no_orphan` (processo-pai de teste morto com SIGKILL ⇒ filho some em até `2 s`);
      - `test_mb_restarts_once_then_requires_user`, `test_mb_start_failure_categories_are_sanitized`;
      - `test_mb_popen_main_thread_pass_fds_without_preexec`, `test_mb_qt_process_not_dumpable`;
      - `test_mb_credentials_absent_from_artifacts`: um token-sentinela não aparece em `<data_dir>`, `<cache_dir>`, logs, TempDir, mensagens de erro nem argv depois dos cenários de falha.
    - `tests/qt/test_backend_client.py`:
      - `test_bc_bearer_every_request_never_query_or_log`;
      - `test_bc_no_redirect_follow_with_credentials` (um `302` para outra origem não é seguido e o destino recebe zero requisições);
      - `test_bc_env_proxies_ignored_in_managed_mode` (`HTTP_PROXY`/`ALL_PROXY` apontando para um registrador ⇒ zero requisições nele);
      - `test_bc_remote_requires_tls_or_explicit_private_http`;
      - `test_bc_single_refresh_under_concurrent_401` (5 requisições simultâneas ⇒ 1 login);
      - `test_bc_mutation_not_retried_when_outcome_uncertain`;
      - `test_bc_503_staging_unavailable_no_retry`;
      - `test_bc_error_messages_never_echo_sentinels` (sentinelas na URL, nos cabeçalhos, no corpo e no `detail` não aparecem em mensagem nem log);
      - `test_bc_download_private_cache_ext_size_and_cleanup` (download interrompido, acima do limite e com extensão inválida ⇒ nada sobra);
      - `test_bc_gui_responsive_during_slow_request` (um `QTimer` de `50 ms` dispara pelo menos `20` vezes em `2 s` de espera);
      - `test_bc_timeouts`.
    - `tests/qt/test_no_python_backend.py`: `test_backend_python_not_importable`, `test_no_mai_imports_in_src_mai_qt`, `test_managed_child_is_rust_elf`.
    - **Contagem mínima:** `tests/qt` com pelo menos **43** testes coletados, com todos os nomes acima presentes; `tests/contract` com pelo menos os **80** coletados em HEAD `8e9f7c8`, mais os novos de N16.1, N16.3 e N16.5.
    - **Rust:** `rust/crates/mai-runtime/tests/managed_protection.rs` cobre N16.4/N16.5 com auxiliares falsos no `PATH` (scripts que leem o alias e gravam o próprio ambiente): o conteúdo lido é igual ao do arquivo fixado, não há nenhum `MAI_*` no ambiente do auxiliar e `PR_GET_DUMPABLE` dá `0`. A regressão com `pdftotext`/`tesseract` reais fica nos testes `#[ignore]` do mesmo arquivo, executados no estágio Docker `rust-test` (R16.13) sobre o fixture versionado `tests/fixtures/ocr/scan-isbn.pdf`.

  - **Critérios de aceitação (R16.x).** Rodam na raiz do repositório, sobre o candidato congelado. Nas tabelas, `\|` é só o escape de `|` do Markdown (no shell, use `|`). O grep de R16.1 encontra hoje 13 linhas em HEAD `8e9f7c8` + working tree (as mesmas da auditoria) e não casa `mai_qt`.

| # | Critério | Comando de verificação | Saída esperada |
| --- | --- | --- | --- |
| R16.1 | Zero import do backend Python em `src/mai_qt/` | `grep -rnE '^[[:space:]]*(from\|import)[[:space:]]+mai([.[:space:]]\|$)' src/mai_qt; echo "exit=$?"` e `grep -rnE "(import_module\|__import__)\(['\"]mai([.'\"])" src/mai_qt; echo "exit=$?"` | Nenhuma linha antes de `exit=1`, nos dois |
| R16.2 | Qt testado só contra o Rust, com os fluxos de B3 | Gates R16.10 itens 1–3; depois `QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q -rs -p no:cacheprovider tests/qt`; `.venv/bin/python -m pytest --collect-only -q tests/qt \| tail -1` | Todos `passed`, nenhuma linha `SKIPPED`; pelo menos `43 tests collected`; cada nome de "Testes obrigatórios nomeados" presente (`--collect-only -q` listado) |
| R16.3 | Sem backend Python publicado e sem colisão de nomes | `python3 -I -c "import tomllib;print(sorted(tomllib.load(open('pyproject.toml','rb'))['project']['scripts']))"`; `grep -rnE 'uvicorn\|--internal-api\|mai\.main\|api_is_up' src/mai_qt packaging scripts/build_executable.sh; echo "exit=$?"` | `['mai-qt']`; `exit=1` sem linhas |
| R16.4 | Contrato MB e posse do filho | `QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q -rs tests/qt/test_managed_backend.py` | Todos os testes MB nomeados passam, sem `SKIPPED` (inclui o `.env` hostil de B1 e o substituto com zero Bearers) |
| R16.5 | Contrato BC | `QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q -rs tests/qt/test_backend_client.py` | Todos os testes BC nomeados passam, sem `SKIPPED` |
| R16.6 | Imagem só com o backend Rust de produção | (a) `grep -nE 'test-failpoints\|--features' Dockerfile; echo "exit=$?"`; (b) `cd rust && cargo tree --offline --locked -p mai-cli -e features \| grep -c test-failpoints`; (c) `docker build --target runtime -t mai:r16 .`; (d) `docker run --rm --entrypoint sh mai:r16 -c 'b=$(command -v mai-api); head -c4 "$b" \| od -An -c; command -v pdftotext tesseract; id -u; python3 -c "import mai" 2>/dev/null && echo PY_BACKEND \|\| echo sem-backend-python'`; (e) sonda comportamental: `docker run --rm -e MAI_TEST_FAILPOINT=staging_lock_open -e MAI_TEST_FAILPOINT_ACTION=exit -e MAI_DB_PATH=/tmp/p/mai.db -e MAI_UPLOAD_DIR=/tmp/p/up --entrypoint sh mai:r16 -c 'timeout 5 mai-api --host 127.0.0.1 --port 0 2>/tmp/e; echo "exit=$?"; grep -c api_listening /tmp/e'` e, como controle, o mesmo `sh -c` no host com `rust/target/failpoints/debug/mai-api` e `MAI_DB_PATH`/`MAI_UPLOAD_DIR` em TempDir | (a) `exit=1`; (b) `0`; (c) `exit 0`; (d) `177   E   L   F`, dois caminhos, UID `≠ 0`, `sem-backend-python`; (e) imagem: `exit=124` e `1` (subiu; gancho inerte); controle: `exit=86` e `0`. O estágio Rust usa exatamente `cargo build --release --locked -p mai-cli`. O healthcheck não usa Python |
| R16.7 | Compose seguro, renderizado com credenciais fictícias | (a) `grep -nE ':-mai\}\|MAI_BIND\|/:/host\|\$\{HOME\}' docker-compose.yml; echo "exit=$?"`; (b) `docker compose --env-file /dev/null config >/dev/null; echo "exit=$?"`; (c) `docker compose --env-file tests/compose/ficticio.env --profile qt config --format json \| python3 -I -c "import json,sys;d=json.load(sys.stdin);print(sorted({p.get('host_ip') for s in d['services'].values() for p in s.get('ports',[])}));print(d['services']['api']['environment'].get('MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP'));print(sorted(v.get('source') for v in d['services']['qt'].get('volumes',[]) if v.get('type')=='bind'))"`; (d) com `tests/compose/ficticio.env`: `docker compose up -d api` e `curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8000/books` e `curl -fsS http://127.0.0.1:8000/health` | (a) `exit=1`; (b) `exit≠0` (`${MAI_API_TOKEN:?…}` obrigatório; o `.env` do projeto não é lido); (c) `['127.0.0.1']`, `1`, e os binds do `qt` são só o(s) `MAI_QT_IMPORT_DIR` declarado(s) (somente leitura), sem `$HOME`, `/` ou banco; (d) `401` e JSON só com `status` e `db`. `tests/compose/ficticio.env` é versionado e só tem valores fictícios. O serviço `qt` fica atrás do perfil `qt`, fala com `http://api:8000` pela bridge (modo remoto BC1) e roda com UID não-root. O perfil TLS não é entregue na Fatia 4 (L20) |
| R16.8 | Pacote desktop com o `mai-api` de produção e sem backend Python | (a) `./scripts/build_executable.sh`; (b) `find dist/mai-qt -type f -name mai-api`; (c) `head -c4 <esse arquivo> \| od -An -c`; (d) a sonda de R16.6(e) contra esse binário (com `MAI_DB_PATH`/`MAI_UPLOAD_DIR` em TempDir); (e) `find dist/mai-qt \( -path '*/mai/*' -o -iname 'uvicorn*' -o -iname 'fastapi*' -o -iname 'sqlalchemy*' \) \| wc -l`; (f) `.venv-build/bin/pyi-archive_viewer -l -r -b dist/mai-qt/mai-qt \| grep -E '(^\|[^_a-z])mai\.(api\|db\|main\|core\|ingest\|organizer\|library\|review\|social\|tasks\|schemas\|utils)\b\|uvicorn\|fastapi\|sqlalchemy'; echo "exit=$?"` (PyInstaller ≥ 6; inspeciona também o arquivo interno PYZ) | (a) `exit 0` e `Build concluído: …/dist/mai-qt/mai-qt`; (b) uma linha terminando em `bin/mai-api` (relativa a `sys._MEIPASS`); (c) `177   E   L   F`; (d) `exit=124` e `1`; (e) `0`; (f) `exit=1` sem linhas. O script compila com `cargo build --release --locked -p mai-cli`, sem `--features` e com `--target-dir` distinto do de testes |
| R16.9 | Autoteste do pacote congelado | `QT_QPA_PLATFORM=offscreen timeout 60 dist/mai-qt/mai-qt --self-check; echo "exit=$?"`. A opção cria `<data_dir>`, banco e raízes **descartáveis** (TempDir), sobe o MB, faz `GET /health` e `GET /stats` autenticado, desliga e apaga o TempDir | Uma linha `self-check ok`, sem caminho nem token; `exit=0`; `pgrep -f "$PWD/dist/mai-qt"` vazio; o `QSettings` real do usuário não é alterado |
| R16.10 | Gates (repetem `fix11` na íntegra; VSDD B4) | Em ordem: (1) `cd rust && cargo build --offline -p mai-cli --bins`; (2) `cd rust && cargo build --offline -p mai-cli --features mai-api/test-failpoints --target-dir target/failpoints`; (3) `cd rust && cargo build --offline -p mai-testkit`; (4) `cd rust && cargo test --workspace --offline`; (5) `cd rust && cargo test --offline -p mai-runtime --features test-failpoints`; (6) `cd rust && cargo clippy --workspace --all-targets --offline -- -D warnings && cargo clippy -p mai-runtime -p mai-api --all-targets --features mai-runtime/test-failpoints,mai-api/test-failpoints --offline -- -D warnings`; (7) `ruff check --no-cache tests/contract tests/qt <arquivos Python criados ou reescritos pela Fatia 4>` e `ruff check --no-cache --statistics src/mai_qt tests \| tail -1`; (8) `QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q -rs -p no:cacheprovider --ignore=tmp/rust-migration/snapshot-c7`; (9) `git diff --check`; congelamento antes e `sha256sum -c` depois | Todos `exit 0`. (4) pelo menos 61 passed e (5) pelo menos 68 passed, com os ignorados declarados (o benchmark L11 e os `#[ignore]` de `managed_protection`). (7) primeiro comando limpo; segundo com no máximo **120** erros (base medida pela VSDD em `src/mai_qt tests` no working tree de 2026-11-23, quase todos em arquivos que a Fatia 4 reescreve; a Fatia 4 não amplia a limpeza além dos arquivos que toca). (8) **nenhuma** linha `SKIPPED` em toda a suíte, inclusive `tests/contract` (os `needs_fp` de `test_hardening.py:21-23` rodam porque o build (2) existe) |
| R16.11 | Backend Python apagado e gates sem ele (decisão do usuário) | Antes de apagar: `{ git ls-files -- src/mai; git grep -lE '^[[:space:]]*(from\|import)[[:space:]]+mai([.[:space:]]\|$)' -- 'tests/*.py' 'tests/**/*.py' 'scripts/*.py'; } \| sort -u` (lista mostrada ao usuário, com `tests/conftest.py` marcado como reescrito). Depois, no commit próprio: `test ! -e src/mai && echo removido`; `git grep -lE '^[[:space:]]*(from\|import)[[:space:]]+mai([.[:space:]]\|$)' -- '*.py'; echo "exit=$?"`; `grep -ciE '"(fastapi\|uvicorn\|sqlalchemy\|alembic\|python-multipart\|pydantic\|pydantic-settings\|watchdog\|ebooklib\|pymupdf\|rapidfuzz\|tenacity)[<>=~ ]' pyproject.toml`; `python3 -I -c "import tomllib;d=tomllib.load(open('pyproject.toml','rb'));print(d['tool']['hatch']['build']['targets']['wheel']['packages'])"`; `.venv/bin/pip install -q -e ".[dev]" && .venv/bin/python -c "import mai"; echo "exit=$?"`; depois **R16.10 inteiro** de novo | Lista com o mesmo conteúdo que for apagado (73 em HEAD `8e9f7c8` mais o que surgir); `removido`; `exit=1` sem linhas; `0`; `['src/mai_qt']`; `ModuleNotFoundError` e `exit=1`; R16.10 verde **sem o Python**. `pillow`/`rich` só ficam se `grep -rnE '^\s*(from\|import) (PIL\|rich)' src/mai_qt` achar uso |
| R16.12 | Revisões | `VSDD Reviewer` + `Security & Privacy Reviewer` sobre o candidato da Fatia 4 (antes de R16.11), e checagem do delta da remoção (depois de R16.11) | Pareceres registrados na spec; nenhum declarado nesta revisão |
| R16.13 | Proteção do filho compatível com OCR (Segurança, condição 2) | `cd rust && cargo test --offline -p mai-runtime --test managed_protection`; `docker build --target rust-test .` (estágio com `poppler-utils` e `tesseract-ocr` que roda `cargo test --release --locked -p mai-runtime --test managed_protection -- --ignored`) | Primeiro: passa (alias e fd herdado, ambiente do auxiliar sem `MAI_*`, `PR_GET_DUMPABLE = 0`). Segundo: `exit 0`, com `pdftotext` e OCR reais extraindo o ISBN do fixture com a proteção ligada |
| R16.14 | Listener herdado (N16.3) e prontidão (N16.1) | `.venv/bin/python -m pytest -q -rs tests/contract -k "listen_fd or api_listening"` | Passam: socket válido ⇒ `/health 200` e porta igual; socket sem `listen`, em `0.0.0.0` e fd fechado ⇒ recusa com `listen_fd_invalid`; `--listen-fd` com `--port` ⇒ `listen_fd_conflict` |

### A.4 Fatia 4 no cronograma (linha 652)

- **Fatia 4 (Desacoplamento `mai_qt` + Docker/Packaging + remoção do Python):** `REQ16`, com aceitação por R16.1–R16.14, contratos MB1–MB11/BC1–BC9 e necessidades Rust N16.1, N16.3–N16.6 (§2.2 REQ16). Ordem: (1) Rust N16.1/N16.3–N16.6; (2) Qt e empacotamento; (3) R16.1–R16.10, R16.13 e R16.14 verdes sobre candidato congelado; (4) revisão independente (R16.12) e commit da Fatia 4 autorizado; (5) remoção do backend Python em commit próprio (R16.11), com a lista mostrada ao usuário antes e R16.10 verde sem o Python; (6) checagem do delta da remoção. Push só com autorização do usuário no momento. A conclusão da migração inteira segue o §7.1.

### A.5 Histórico de revisões e resoluções até a rev. 8 (linhas 728–783)

- **Modo:** **Revisão independente obrigatória (Nível 2 de `vsdd.md`)**.
- **Histórico de revisão:**
  - *Revisão 1 (`d087ed0b...59867cdb8`, seq. 350):* `VSDD Reviewer` registrou **16 achados obrigatórios** (nº 1–8 bloqueando Fatia 1) e 9 achados opcionais.
  - *Revisão 2 (`c68a1980...fa87c59d`, seq. 372):* `VSDD Reviewer` apontou bloqueios **A e B** e pendências **P1–P5 / O1–O2**.
  - *Revisão 3 (`350e6d5a...58af384`, seq. 401):* aprovou liberação da Fatia 1 e Fatia 2 (`REQ1..REQ8` `SATISFIED` após correções da Fatia 2).
  - *Revisão 4 (`83e80421...e83822`, seq. 626–627):* `VSDD Reviewer` apontou `R1`/`R2` no modelo `Organizer.tla` e `Security & Privacy Reviewer` apontou 5 bloqueantes de segurança (`S1` credenciais/escopo/transporte, `O2` redação default, raízes autorizadas/TOCTOU, WS/CORS/`Host`/`Origin`) + hardening.
  - *Revisão 5 (`2adfd886...a22f03`, seq. 666–667):* `VSDD Reviewer` aprovou `Organizer.tla` (rev. 2) e `TaskQueue.tla` em `VERIFIED_MODEL_BOUNDED` (fechando `R1`/`R2` com ressalva de entropia); `Security & Privacy Reviewer` encerrou os itens 2, 3 e 5 e apontou 2 bloqueantes remanescentes nos itens 1 e 4.
  - *Revisão 6 (`f164ef48...352b`, seq. 691, 703):* `Security & Privacy Reviewer` encerrou o item 1 (`S1`) e manteve o item 4 aberto por dois subitens (`4a` fronteira efetiva de escritores + flag do `linkat`, `4b` comprovação exata de temporários sem fallback por nome); `VSDD Reviewer` confirmou compatibilidade com `REQ5`/`REQ11` e apontou `G1` (antecipação de fechamento no checklist).
  - *Revisão 7 (`5f9131f0...9640`, seq. 726–727):* `VSDD Reviewer` encerrou `G1` e aprovou o aspecto VSDD condicionado à Segurança; `Security & Privacy Reviewer` encerrou `4a` e manteve apenas `4b` aberto (exigir `staging_tmp_dev`/`staging_tmp_ino` obrigatoriamente não nulos na linha `:215`).
  - *Revisão 14 (atual):* registra a decisão do usuário de 2026-11-25 ("Tudo em Rust") e passa a interface para `docs/specs/rust-desktop-ui.md`; alinha N16.3–N16.5 ao código revisado do `fix14` (VSDD seq. 1589, O3/O4) e registra a correção de C4 ainda exigida (Segurança seq. 1596); acrescenta L21–L23. Sem revisão independente.
  - *Revisão 13 (`5f96026a…ef7f9`):* incorpora as condições da VSDD (seq. 1483: B1–B4, NB1–NB9) e da Segurança (seq. 1478: condições 1–6) sobre o desenho da rev. 12, e a decisão do usuário de 2026-11-23 (Rust only, com remoção do backend Python em commit próprio). Escolhe o socket herdado como estratégia de posse e acrescenta N16.3–N16.6, MB9–MB11, BC1–BC9 reescritos, R16.13–R16.14, testes nomeados e L20. Ainda sem revisão independente.
  - *Revisão 12 (`e1527e79…52c6`):* registra a Fatia 3 commitada e publicada (`8e9f7c8`) e a evidência de gates; marca REQ12–REQ14 como implementados e mantém REQ9–REQ11/REQ15 com o que falta; torna o REQ16 verificável (R16.1–R16.12, contratos MB1–MB8 e BC1–BC7, necessidade Rust N16.1, decisão N16.2 sobre SIGTERM, backoff por origem fora da Fatia 4 como L19, propriedade do esquema e destino do Python legado); acrescenta o checklist final de migração completa (§7.1). Não há revisão independente desta revisão. Sem mudança em `docs/specs/tla/*`, §4.2 nem §4.3.
  - *Revisão 11 (`f7ebbe6b…d2d3e`):* alinha a spec ao código do candidato 13 (S-G: mesma leitura do delimitador no scanner e no parser, sem repasse sem scanner, `400` para enquadramento não inspecionável), com referências `arquivo:linha` do c13; acrescenta L17–L18 e registra em §4.3 o parecer da Segurança sobre o c13 (seq. 1382: aprovado, S-G fechado). Sem mudança em `docs/specs/tla/*`, `REQ14` nem §4.2.
  - *Revisão 10 (`3d7c0a16…abfed7`):* alinha a spec ao código do candidato 12 (S-D, S-G, Boot e teste do NB1), com referências `arquivo:linha` do c12; acrescenta `E_STAGING_UNAVAILABLE`, o teto de cabeçalhos multipart, o guard da pasta de staging no `AppState`, o protocolo `flock` da pasta de staging, a restrição do fallback `linkat` ao organizador e ao `publish`, e as lacunas L13–L16; registra em §4.3 o parecer da Segurança sobre o c12 (seq. 1331: S-D e Boot fechados, S-G aberto). Sem mudança em `docs/specs/tla/*` nem em §4.2.
  - *Revisão 9 (`71fd032b…d206de`):* alinha a spec ao código do candidato 11 da Fatia 3 e fecha as condições de documentação da revisão VSDD do c10 — K1 (REQ9–REQ15, ver lista no cabeçalho), K2 (§4.1) e C1 (§4.2) — e registra em §4.3 os achados obrigatórios abertos da Segurança sobre o c11. Sem mudança em `docs/specs/tla/*`. Cada afirmação nova cita o local no código conferido.
  - *Revisão 8 (`69383fe1…ac2e`):* torna **obrigatórios e não nulos** todos os três campos (`staging_tmp_path`, `staging_tmp_dev`, `staging_tmp_ino`) antes de autorizar `unlinkat` em `4b`, preservando intacto o arquivo em disco e limpando apenas a referência lógica se qualquer campo for `NULL` ou divergir, mantendo `docs/specs/tla/*` intactos e o checkbox conjunto desmarcado (`[ ]`).

| Achado / Bloqueio / Emenda | Resolução Incorporada até a Revisão 8 | Seção / REQ |
| --- | --- | --- |
| **Bloq. 4b rev. 7 (`REQ11` Identidade obrigatória do temporário)** | Removido `"quando persistidos"` em `REQ11`: exige obrigatoriamente `staging_tmp_path IS NOT NULL`, `staging_tmp_dev IS NOT NULL` e `staging_tmp_ino IS NOT NULL` com correspondência exata de caminho, dispositivo, inode e `S_ISREG` via `fstatat(..., AT_SYMLINK_NOFOLLOW)` antes de `unlinkat`; se algum for `NULL` ou divergir, preserva o arquivo intacto e limpa apenas a referência lógica `staging_tmp_* = NULL`. | `REQ11` (`:215`, `:231`) |
| **Bloq. 4a/4b + G1 rev. 6 (`REQ11–13`, Checklist)** | Substituído `0o002` por `verify_trusted_dir` (`st_uid == geteuid()`, `mode & 0o022 == 0`, checagem POSIX ACL via xattr e modelo de ameaça explícito sobre mesmo UID); corrigido `linkat` (`flags=0` ou `/proc/self/fd/<fd>` com `AT_SYMLINK_FOLLOW`, nunca `AT_SYMLINK_NOFOLLOW`); removida exclusão por padrão de nome em `BootReconcileApply` exigindo correspondência exata com `staging_tmp_path` + `(staging_tmp_dev, staging_tmp_ino)` persistidos; checkbox conjunto de Segurança/VSDD desmarcado (`[ ]`, `G1`) até pareceres finais. | `REQ5`, `REQ11–13`, `§3.1`, `§5`, `§7` |
| **Bloq. 1 rev. 5 (`S1` Entropia, Política, Pares e `ManagedBackend`)** | Exigida geração CSPRNG + checagem programática (`>= 32` chars, `distinct_chars >= 10`, Shannon `H >= 3.0` / `>= 3.2` hex, sem padrões fracos) para `MAI_API_TOKEN`; política `is_strong_network_password` (`>= 12` chars, denylist, `distinct_chars >= 5`, sem username/padrões); proibição fail-closed de pares OPDS×Admin coincidentes no boot; `/auth/login` desabilitado (`401` + `no-store`) em `ManagedBackend` sem senha forte explícita. | `REQ14`, `REQ16` |
| **Bloq. 4 rev. 5 (`REQ11–13` Escritores, Inode, Temporários e `is_network_profile`)** | Imposta fronteira de escritores (`mode & 0o002 == 0` nos diretórios autorizados e `OperationLock`/`flock`); verificação de identidade `(st_dev, st_ino)` do descritor `openat2`/`fstat` até `renameat2`/`unlinkat` (abortando com `unexpected_concurrent_inode_change`); limpeza apenas de temporários verificáveis (`.{dst}.mai.tmp.{manifest_id}.{op_id}.{uuid}` / `staging_tmp_path`); proibição de `MAI_ALLOW_UNRESTRICTED_DELETE_DISK` aplicada a todo `is_network_profile` (inclusive `MAI_BEHIND_TLS_PROXY=1`). | `REQ5`, `REQ11`, `REQ12`, `REQ13` |
| **R1/R2 (`Organizer.tla` rev.2)** | `overwritten'` instrumentado via `WillOverwrite` + `DiskTransitionNoOverwrite`; `DisplaceDstToKeepFs` e `CommitDisplacedDb` separados permitindo `Crash` intermediário (`NotCrashBetweenDisplaceFsAndDb` alcançável); plano passo a passo de `model_code_correspondence` e limites explícitos na spec. | `REQ11`, `§3.2`, `§6` |
| **Bloq. 1 (`S1` Credenciais & Matriz)** | Nomes exatos `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` (nunca `MAI_PASSWORD`); credencial dedicada OPDS `MAI_OPDS_USERNAME`/`MAI_OPDS_PASSWORD` restrita a `/opds/*`; rejeição fail-closed de `"mai"`, vazia ou `MAI_API_TOKEN < 32` chars em rede; matriz Rota×Credencial e alinhamento `ManagedBackend`/`BackendClient`. | `REQ12`, `REQ14`, `REQ15`, `REQ16` |
| **Bloq. 2 (`S1` Transporte & Listener)** | Classificação loopback somente quando **todos** os `SocketAddr` ligados são `is_loopback()`; exige HTTPS/WSS via proxy confiável (`MAI_BEHIND_TLS_PROXY=1` aplica perfil não-loopback mesmo com socket em `127.0.0.1`) ou flag explícita de bridge privada (`MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1`). | `REQ14`, `REQ15`, `REQ16` |
| **Bloq. 3 (`O2` Redação Default)** | Redação **ligada por padrão** em rede em **toda** a API (`/books*`, `/review-pending`, `/system/config`, `/organize/*`, `/files/attach`, `/import/*`, `/tasks*` e `disk_errors`), expondo no máximo `file_id`/`basename`; `?redact_paths=true` só reforça; paths completos apenas em loopback ou `MAI_EXPOSE_FULL_PATHS=1`. | `REQ12`, `REQ13`, `REQ14`, `REQ15` |
| **Bloq. 4 (`REQ11–13` Raízes & `openat`)** | Raízes de origem e destino controladas pelo operador (nunca `manifest.root`/`paths` do cliente); revalidação no `apply`/`rollback`/boot; traversal ancorado em `DirFd` sem symlinks (`openat2 RESOLVE_NO_SYMLINKS` / `O_NOFOLLOW`) eliminando TOCTOU; `/files/attach` DB-only preservado. | `REQ11`, `REQ12`, `REQ13` |
| **Bloq. 5 (`REQ10/14` Browser/WS & Hardening)** | Validação auth + `Host` + `Origin` antes do upgrade WS; proibido `?token=`; CORS `deny-all` (`MAI_CORS_ORIGINS`); `Host`/`Origin` estritos em loopback; streaming limits sem `Content-Length` + cleanup RAII; DTO whitelist `/system/config`; redação em logs + códigos em `result_json`; `test-failpoints` fora de release. | `REQ10`, `REQ12`, `REQ13`, `REQ14` |
| **Bloqueio A (FTS5 Python+Rust)** | Opção (a): Fatia 1 atualiza também `db/schema.sql`, `src/mai/db/init.py` e `src/mai/db/indexer.py` para `content='', contentless_delete=1`, triggers `trg_search_{insert,update,delete}` com `DELETE FROM search WHERE rowid=OLD.id`, `DELETE_SQL` corrigido e `.venv/bin/pytest -q` verde. | `REQ5`, `§3.1`, `§5` |
| **Bloqueio B (Backup online)** | Obrigatória API online (`rusqlite::backup::Backup` / `sqlite3.Connection.backup`) + `PRAGMA integrity_check == "ok"`, abortando a migração em qualquer falha antes de tocar no banco original. | `REQ5`, `§3.3` |
| **P1 (REQ3 Namer)** | Chaves desconhecidas e `{{`/`}}` como endurecimento deliberado (`TemplateError`); metadados como `".."` passam por `slugify -> "sem_nome"` sem erro; apenas segmentos literais `.`/`..` ou `/` no template falham. | `REQ3` |
| **P2 (F1 `Organizer.tla`)** | `INV_ORGANIZER_NO_FILE_LOSS` enunciada sem exceção `op_status # "failed"`, sob hipótese explícita de ausência de deleção externa concorrente. | `§3.2` |
| **P3 (REQ11 `.mai.keep`/`.mai.tmp`)** | Colunas `displaced_file_id` e `displaced_keep_path` gravadas antes de mover destino existente; limpeza explícita de `.mai.tmp.*` nos 4 casos de reconciliação de boot. | `REQ11`, `§3.2` |
| **P4 (REQ10/11 workers simultâneos)** | Proibidos workers Python em background simultâneos a workers Rust no mesmo banco durante Fatias 1–3 (convivência restrita a leitura/CRUD ou bancos de teste isolados). | `REQ6`, `REQ10` |
| **P5 (REQ14/16 bind efetivo e Qt)** | Checagem baseada no bind efetivo (`MAI_API_HOST`/socket); `BackendClient` no `docker-compose.yml` (`api:8000`) autentica via `MAI_API_TOKEN` ou `/auth/login` (`MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD`). | `REQ14`, `REQ15` |
| **O1 / O2 (Stats, 404, Env, Leitura)** | Corrigido `LibraryStats` para 27 campos, explicitado JSON de `CountStat`/`YearStat`, `404` em `parent_id` inexistente, `MAI_LIBRARY_DIR` em `REQ15`, e encaminhamento de `O2` (`GET /books` / `GET /opds/catalog` fora de loopback) ao `Security & Privacy Reviewer`. | `REQ14`, `REQ15`, `§7` |
| **1 (FTS5 contentless)** | Adotado `content='', contentless_delete=1`, remoção de `trg_search_update` com `'delete'` NULL, `DELETE FROM search WHERE rowid=?` + `INSERT` transacional, `SELECT DISTINCT`, backup + rebuild automático ao abrir DB legado e teste "renomear -> termo antigo some". | `REQ5`, `REQ6` |
| **2 (ISBN-10 e ASCII)** | Corrigido vetor `"123456789X"` (válido -> `9781234567897`) vs `"1234567890"` e `"12X4567890"` (inválidos); exigido `is_ascii_digit()` e validação estrita de checksum mod 11 registrada como endurecimento de contrato. | `REQ1` |
| **3 (Scoring `rapidfuzz`)** | Especificado port fiel de `WRatio`/`token_sort_ratio` (`rapidfuzz 3.14.6`) sem pré-processamento implícito, calibrado contra corpus golden `>= 100` pares (`<= 1e-4`), sort estável, 1º ISBN válido e fila `[0.65, 0.85)`. | `REQ2` |
| **4 (Namer/Templates)** | Gramática fechada para `{chave}` + rejeição de `:`, `!`, `{0}`, `{{` e chaves abertas; regra única `.`/`..` -> `sem_nome` no `slugify` + rejeição em `render_destination`; `series` vazio; truncamento `<= 255` bytes UTF-8; vetores Python. | `REQ3` |
| **5 (Proteção DB real)** | Proibição de testes tocarem `var/data/mai.db`; backup `<db>.bak.<ts>` antes de WAL/migração em produção; coexistência multi-processo declarada (`busy_timeout=5000` + retry limitado sem perda em 5 s). | `REQ5`, `REQ6` |
| **6 (Numeração e F1 prazo)** | Corrigido para `REQ1..REQ16`; modelos F1 (`Organizer.tla`, `TaskQueue.tla`) marcados para execução com `TLC 2.19` no início da Fatia 3 (antes de `mai-runtime`), desbloqueando Fatia 1. | `§1.2`, `§3.1` |
| **7 (Escopo formal F1)** | Enunciadas propriedades sobre estados reais de tabela, fixadas constantes (`N_ops=3`, `N_tasks=3`, `Workers=2`, `MaxRetries=2`, `MaxCrashes=2`), fairness, vacuidade, mutação negativa isolada e correspondência modelo–código. | `§3.2`, `§6` |
| **8 (Contrato caixa-preta)** | Substituído `pytest` in-process por bateria caixa-preta (`tests/contract/`) via `httpx`/`websockets` com snapshots Python, `MAI_*_BASE_URL` de teste, failpoints e classificação explícita dos testes atuais. | `REQ12` |
| **9 (Crash Organizer)** | Adicionado status `moving` gravado antes de mover e `rolling_back`, commit por op e reconciliação idempotente no boot para os 4 casos (`src`/`dst` ausente/presente). | `REQ11` |
| **10 (Colisão de destino)** | `preview` detecta `dst` duplicado no manifesto (`skipped`); arquivo catalogado movido para `.mai.keep.{id}` tem `file.path` atualizado e restaurado no `rollback`; troca final sem overwrite (`renameat2(RENAME_NOREPLACE)` / `hard_link`+`unlink`). | `REQ11` |
| **11 (Contenção pós-preview)** | Revalidação de contenção em `root` no `apply` e no `rollback` sem seguir symlinks (`O_NOFOLLOW`/travessia segura). | `REQ11` |
| **12 (Concorrência fora lock)** | Lock exclusivo compartilhado entre `organize` e `ingest`/`upload`/`watcher`, além de bloqueio inter-processo via `flock`. | `REQ11`, `REQ9` |
| **13 (Dono TaskQueue e liveness)** | `flock` de instância (`<db_dir>/.mai-worker.lock`), reivindicação atômica `UPDATE ... WHERE status='pending' RETURNING ...`, e coluna aditiva `attempts` com limite `MAI_TASK_MAX_ATTEMPTS`. | `REQ10` |
| **14 (Contratos Qt)** | Tabela completa `método Qt -> rota -> campos -> respostas -> status codes`, incluindo `edition.created_at`, `file.ext`, skip de IDs ausentes em lote e `422` para `rating`/`read_status` inválidos. | `REQ14` |
| **15 (`delete_disk` atômico)** | Commit no DB primeiro e `unlinkat` depois via `DirFd` ancorado dentro das raízes autorizadas (na rev. 5, qualquer flag irrestrita é proibida/ignorada em rede). | `REQ12`, `REQ14` |
| **16 (Superfície não-loopback)** | Auth obrigatória (Basic/Bearer) em `/system/config`, `WS /ws/status` e rotas mutáveis/destrutivas quando bind não for loopback; encaminhamento ao `Security & Privacy Reviewer`. | `REQ14`, `REQ16` |
| **Opcionais pertinentes** | Incorporados: `.strip("._")` + `uuid4_` e regra única de SHA-256 duplicado no upload (`REQ13`), extensões `MAI_*` (`REQ15`), `MAI_PROVIDER_TIMEOUT` (`REQ8`), eventos `notify` (`REQ9`), payload `/ws/status` (`REQ10`), regra de restauração do watcher (`REQ11`), baseline `beta_pack/` (`REQ7`), `theme.py`/`app.py` + `poppler-utils`/`tesseract` (`REQ16`) e decisão implícita da seq. 321–322. | `REQ7..REQ16` |

- **Base das decisões de arquitetura/escopo:** a adoção do corte `mai_qt` via HTTP/WS, PDF via Rust puro + fallback CLI e preservação do working tree atual decorre da aprovação do usuário (`"Ok, agora comece a migracao"`, seq. 322) sobre as três opções recomendadas pelo Development Lead (seq. 321).

### A.6 Achados da Segurança sobre os candidatos 11 a 13, fechados (linhas 830–841)

#### 4.3 Achados obrigatórios da Segurança sobre os candidatos 11 a 13 (não aceitos)

Os três itens vieram do `Security & Privacy Reviewer` sobre o c11 (seq. 1274, **NÃO APROVADO**). O c12 corrigiu os três; a Segurança fechou S-D e Boot e manteve S-G parcial (seq. 1331, **NÃO APROVADO**). O c13 corrigiu o S-G e a Segurança o fechou (seq. 1382: **c13 APROVADO em Segurança e Privacidade para a Fatia 3**, sem novo bloqueante; parecer sobre os bytes de código do c13, por inspeção estática e leitura dos logs, sem reexecução). Nenhum desses itens é lacuna aceita. A Fatia 3 **não** está fechada por esta revisão da spec: faltam a checagem VSDD do delta c12 → c13, a reexecução final dos gates e o OK do usuário para o commit.

| Item | Estado | Correção (código) | Pendência / condição de fechamento |
| --- | --- | --- | --- |
| S-G | **Corrigido no c13 e fechado pela Segurança** (seq. 1382) | c12: teto de `1024` bytes por bloco de cabeçalhos durante a leitura. c13: `multipart_boundary` com `multer::parse_boundary` (`imports.rs:384-401`); `400` antes de ler o corpo para enquadramento não inspecionável (`imports.rs:253-255,403-436`); `CappedMultipart` sem ramo de repasse (`imports.rs:438-464`); scanner espelhando o Multer (preâmbulo, padding e CRLF contados; `imports.rs:257-381`). Testes: `imports.rs:709,741`; `test_hardening.py:458,529`. Mutações M-G1/M-G2 falham | — (restrições não bloqueantes em §4.1, L15, L17, L18) |
| S-D | **Fechado pela Segurança no c12** (seq. 1331) | `path_str` via `basename_any` separa por `/` e `\` em qualquer SO; drive sozinho, `.`, `..` ou vazio ⇒ `<redacted>` (`security.rs:202-210,257-263`), inclusive em `import_scan.payload.paths` (`tasks.rs:114-121`). Testes: `security.rs:489` e `tests/contract/test_hardening.py:419` (lista e detalhe; loopback sem Bearer e proxy com `MAI_EXPOSE_FULL_PATHS`) | — |
| Boot | **Fechado pela Segurança no c12** (seq. 1331) | Guard no `AppState` (`state.rs:28`, `mai-cli/src/lib.rs:105-144`); sem guard, `503 E_STAGING_UNAVAILABLE` antes de ler o corpo (`imports.rs:482-486` no c13); `.part` criado pelo descritor travado (`fs_anchored.rs:770-776`); `UploadJob` mantém o guard até o fim (`imports.rs:469-474,536-553,609-613` no c13). Teste: `test_hardening.py:496` (duas instâncias, mesma pasta) | — |

NB1 (`fs_anchored.rs:804-807`): teste dedicado no c12 (`security_tests.rs:531`). Fechado pela Segurança (seq. 1331).


### A.7 Checklist de execução (linhas 846–851)

- [x] **Fatia 1:** `db/schema.sql`, `src/mai/db/{init,indexer}.py`, `mai-core` e `mai-db` aprovados (`REQ1..REQ6`).
- [x] **Fatia 2:** `mai-extract` e `mai-providers` aprovados (`REQ7..REQ8`, candidato `829e0c4a…0fccfec`).
- [x] **Modelos F1 Fatia 3 (`VSDD Reviewer` seq. 667/703):** `docs/specs/tla/Organizer.{tla,cfg}` (revisão 2, R1/R2) e `TaskQueue.{tla,cfg}` aprovados em `VERIFIED_MODEL_BOUNDED` nos limites declarados.
- [x] **Aprovação Conjunta Pré-Fatia 3 (Revisão 8; superado pela aprovação do c13 e pelo commit `8e9f7c8`, §3.1):** `4a` e `G1` encerrados na rev. 7 (seq. 726–727); fechamento final de `4b` (`staging_tmp_path`/`dev`/`ino` obrigatoriamente não nulos e idênticos antes de `unlinkat`) aguardando parecer final favorável do `Security & Privacy Reviewer` antes de iniciar a implementação da Fatia 3.
- [x] **Fatia 3 (Implementação):** `mai-runtime`, `mai-api`, `mai-cli`, harness `test-failpoints` e bateria caixa-preta `tests/contract/` (`REQ9..REQ15`). *Rev. 12:* commitada e publicada (`8e9f7c8`) com a aprovação da Segurança (seq. 1382) e da VSDD (seq. 1387) e os gates do §3.1. Evidências específicas ainda não registradas na rastreabilidade: §3.3.
- [ ] **Fatia 4 (REQ16):** implementar N16.1 e N16.3–N16.6 no Rust; implementar o Qt e o empacotamento contra MB1–MB11, BC1–BC9 e R16.1–R16.14; restaurar `rust/target/` no `.gitignore` antes de qualquer `git add` (a auditoria confirmou a linha removida no working tree); revisão R16.12; depois, remoção do backend Python (R16.11) em commit próprio. As mudanças não commitadas do working tree (UI, tema, capas, ícones, empacotamento prévio) não contam como evidência e são reavaliadas pelos critérios.

### A.8 Critérios de conclusão e checklist M1–M12 (linhas 893–919)

A migração só pode ser declarada concluída quando **todos** os critérios abaixo forem atendidos:
1. Revisão conjunta de `VSDD Reviewer` + `Security & Privacy Reviewer` aprovando a revisão 8 (`S1` entropia/política/modo gerenciado, `O2`, raízes/fronteira efetiva de escritores `verify_trusted_dir`/inode/temporários comprovados com `staging_tmp_path`/`dev`/`ino` não nulos, WS/browser e modelos F1 `Organizer.tla` rev.2 / `TaskQueue.tla`) antes da implementação da Fatia 3, e inspeção final do candidato encerrada.
2. `cargo test --workspace` verde sem skips nos requisitos `REQ1..REQ15`.
3. Correspondência modelo–código (`model_code_correspondence`) dos modelos F1 (`Organizer.tla`, `TaskQueue.tla`) verificada com harness determinístico de falhas injetadas (`test-failpoints`) na Fatia 3.
4. Bateria caixa-preta `tests/contract/` e suíte `pytest -q` (incluindo testes Qt offscreen contra `mai-api` Rust) passando integralmente, com zero imports residuais `mai.*` em `src/mai_qt/`.
5. Revisão de segurança (`Security & Privacy Reviewer`) concluída para `S1` (classificação real de listener, credenciais fortes fail-closed, matriz rota×credencial, transporte TLS/WSS), `O2` (redação default em rede em toda API), raízes autorizadas + `openat`/`openat2` sem symlinks, fronteira `Host`/`Origin`/CORS/WS, upload streaming e logs/`result_json` sanitizados.

**Estado dos itens 1–5 (rev. 12):** 1 — superado para a Fatia 3 (Segurança seq. 1382 e VSDD seq. 1387 sobre o c13); para a Fatia 4, vale R16.12. 2 — verde com 1 teste `#[ignore]` (benchmark de exclusão, L11), declarado e não contado como skip de requisito. 3 — **pendente** (§6 `model_code_correspondence` e nota de §3.3). 4 — Fatia 3 verde (150 passed); a parte Qt depende de R16.1–R16.2. 5 — concluído para a Fatia 3 (seq. 1382); a superfície da Fatia 4 (MB/BC, imagem, pacote) entra em R16.12.

#### 7.1 Checklist final: migração para Rust COMPLETA (rev. 12)

A migração só é declarada **completa** quando todos os itens abaixo estiverem verdes, com evidência registrada nesta spec, sobre o mesmo commit candidato. Nenhum item está declarado cumprido nesta revisão.

| # | Item | Verificação | Estado (rev. 12) |
| --- | --- | --- | --- |
| M1 | Zero dependência do backend Python em runtime | R16.1, R16.2, R16.3, R16.6(d) (`sem-backend-python`), R16.8(e)(f) (nem o pacote nem o PYZ trazem `mai/`, `uvicorn`, `fastapi` ou `sqlalchemy`) | pendente |
| M2 | Esquema com dono único em Rust | `db/schema.sql` embutido (`mai-db/src/schema.rs:10`) e aplicado por `open_and_init`; `grep -rnE 'apply_schema\|create_all\|CREATE (TABLE\|VIRTUAL TABLE\|TRIGGER)' src/mai_qt; echo "exit=$?"` ⇒ `exit=1` | pendente (depende de R16.1) |
| M3 | Backend Python apagado (decisão do usuário de 2026-11-23: Rust only) | R16.11: lista gerada por comando e mostrada ao usuário antes; `src/mai/` ausente; zero `import mai` em `*.py`; dependências do backend fora do `pyproject.toml`; `import mai` falha; R16.10 verde **sem o Python**; commit próprio depois de R16.12 | pendente |
| M4 | Empacotamento | R16.6, R16.7, R16.8, R16.9 | pendente |
| M5 | Contratos do cliente Qt e posse do filho | R16.4 (MB1–MB11, socket herdado, substituto com zero Bearers), R16.5 (BC1–BC9), R16.2 (fluxos nomeados) | pendente |
| M6 | Lado Rust da Fatia 4 | N16.1, N16.3, N16.4, N16.5 e N16.6 implementados; R16.13 e R16.14 verdes; revisão do delta Rust (inclui `ingest.rs` e `ocr.rs`, áreas da Fatia 3) por VSDD e Segurança | pendente |
| M7 | Gates | R16.10 na íntegra (os dois builds e o `mai-testkit` antes do pytest, os dois clippy, nenhum `SKIPPED`) sobre o candidato congelado, antes **e** depois da remoção do Python; inventário (`sha256sum -c`) conferido | pendente |
| M8 | Evidência da rastreabilidade | REQ1–REQ8 com candidato, comando e aprovação registrados na coluna de evidência (hoje `pendente`, embora §5 marque as Fatias 1–2 como aprovadas); REQ9, REQ10, REQ11 e REQ15 com teste por subitem registrado (nota de §3.3); `model_code_correspondence` de §6 registrado (item 3 acima) | pendente |
| M9 | Revisões | R16.12: `VSDD Reviewer` e `Security & Privacy Reviewer` sobre o candidato da Fatia 4 | pendente |
| M10 | Decisões do usuário registradas | Para **cada** decisão, a referência à mensagem do usuário que a registra (seq. ou id, com data): C1 (P1–P8, §4.2) item a item; lacunas **(c11)**, **(c12)**, **(c13)**, L19 e L20 (§4.1). Já registrada: Rust only com remoção do Python (2026-11-23, registrada pelo Development Lead em seq. 1480). Sem mensagem de referência, o item não conta | pendente |
| M11 | Higiene do repositório | `.gitignore` com `rust/target/` restaurado; `git status --porcelain` sem artefatos (`rust/target`, `dist/`, `build/`, `var/`, `tmp/`) no commit | pendente |
| M12 | Commit e publicação | Commit em Conventional Commits, autorizado pelo usuário, publicado e conferido (local = remoto) | pendente |

### A.9 REQ14: fluxo de clientes do `mai_qt` (rev. 13)

    - **Fluxo de clientes (`mai_qt` na Fatia 4):**
      - *(Rev. 13: o contrato verificável completo está em REQ16, itens MB1–MB11, BC1–BC9 e N16.1–N16.6; em caso de divergência, vale o REQ16.)*
      - *Desktop local (`ManagedBackend` em `src/mai_qt/backend_runner.py`):* gera token CSPRNG de 256 bits por execução (`secrets.token_hex(32)`), injeta `MAI_API_TOKEN` e `MAI_REQUIRE_AUTH_LOOPBACK=1` só no `env=` do subprocesso `mai-api --listen-fd <fd>`. O socket de escuta em `127.0.0.1` é criado pelo Qt e herdado pelo filho (REQ16, estratégia de posse); o token nunca vai em args nem em disco e entrega o token em memória ao `BackendClient`. Sem `MAI_ADMIN_PASSWORD` forte explícita no ambiente, **`POST /auth/login` permanece desabilitado** (`401`) nesse modo e `mai_qt` autentica exclusivamente via `Authorization: Bearer <MAI_API_TOKEN>`.
      - *Docker / remoto (`BackendClient` em `src/mai_qt/services.py`):* usa `MAI_API_TOKEN` CSPRNG se definido ou autentica via `POST /auth/login` com `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` fortes provisionados no ambiente (proibido `"mai"` hardcoded em produção; `docker-compose.yml` atualizado na Fatia 4 para exigir credenciais fortes provisionadas sem fallback `"mai"` em rede); envia `Authorization: Bearer <token>` em HTTP e no handshake WS (nunca em query string), re-autentica uma vez após `401` e suporta respostas redigidas usando `file_id` / `/opds/file/{file_id}` quando caminhos locais não estiverem disponíveis.

## B. Spec da interface, rev. 1 (SHA-256 `4211e391d9008ec2da29367affa64cea6ed696f4acc39be6a854a2c18ed7cf03`)

### B.1 Toolkit: comparação e recomendação (§3 da rev. 1; conhecimento até meados de 2026, sem consulta à rede)


#### 3.1 Comparação

Fonte: conhecimento das ferramentas até meados de 2026. **Não conferido na rede**, porque o canal não permite rede. Versões, licenças e suporte precisam ser confirmados no spike U0 e no `Cargo.lock`. "?" indica dúvida material.

| Critério | GTK4 (`gtk4-rs`) | Slint | egui/eframe | cxx-qt (Qt 6/QML) | Tauri 2 | iced |
| --- | --- | --- | --- | --- | --- | --- |
| Licença | Bindings MIT; GTK LGPL-2.1+ (ligação dinâmica) | GPLv3, royalty-free com atribuição, ou comercial | MIT/Apache-2.0 | MIT/Apache; Qt LGPLv3 ou comercial | MIT/Apache; WebKitGTK LGPL | MIT |
| Maturidade | GTK 4 estável desde 2020; vários apps GNOME em Rust | 1.x desde 2023 | 0.x, com quebras frequentes | pré-1.0 (KDAB) | 2.x | 0.x |
| Wayland/X11 | Nativo nos dois | Via winit (ou backend Qt) | Via winit | Nativo (Qt) | WebKitGTK | Via winit |
| Tabela virtualizada | `GtkColumnView` (recicla linhas) | `ListView`/`StandardTableView` | `TableBuilder`/`show_rows` | `TableView` QML | Biblioteca JS | Sem lista virtual pronta ? |
| Grade de capas | `GtkGridView` virtualizada | Manual (linhas de `ListView`) | Manual | `GridView` QML | JS | Manual |
| Soltar arquivos do gerenciador no Wayland | `GtkDropTarget` + `gdk::FileList` | Depende do winit, que historicamente não tinha DnD no Wayland ? | Mesmo limite do winit ? | `DropArea` | Evento de drop do Tauri | Mesmo limite do winit ? |
| Acessibilidade | AT-SPI nativo | AccessKit, parcial ? | AccessKit, parcial ? | AT-SPI (Qt) | A do navegador | Sem integração ? |
| Teste sem tela | `GDK_BACKEND=broadway` (`gtk4-broadwayd` instalado aqui, não testado); sem harness oficial de widgets | Backend de teste com busca por rótulo acessível (API instável ?) | `egui_kittest` (consultas AccessKit, snapshots) | `QT_QPA_PLATFORM=offscreen`; testes Rust↔QML pouco maduros | WebDriver (`tauri-driver`) | Recente ? |
| Empacotamento | Depende do GTK do sistema (Fedora 44: 4.22.5 instalado); Flatpak natural; AppImage mais difícil | Binário único | Binário único | Qt junto ou do sistema; build exige Qt6 dev (ausente) | Bundler próprio (deb, rpm, AppImage) | Binário único |
| "Tudo em Rust" | Sim (UI em código Rust; `.ui`/Blueprint opcional) | DSL `.slint` compilada para Rust | Sim | **Não**: UI em QML/JS | **Não**: UI web, salvo Rust→WASM | Sim |
| Build offline hoje | Não: faltam crates e `gtk4-devel` | Não: faltam crates | Não | Não: faltam crates e Qt6 dev | Não | Não |

#### 3.2 Recomendação: GTK4 com `gtk4-rs`, sem libadwaita na primeira versão

- Atende de forma nativa os quatro requisitos mais caros da referência: grade de capas e tabela virtualizadas, soltar arquivos do gerenciador no Wayland (a sessão do usuário é Wayland) e acessibilidade.
- O código da interface fica em Rust. O tema editorial vira CSS do GTK com os tokens de `theme.py`. Sem libadwaita, para não impor o estilo Adwaita. Usar libadwaita exige justificativa registrada.
- O teste sem tela é o ponto fraco. Ele é compensado pela arquitetura: a lógica de tela fica em `mai-desktop-core`, sem GTK e testada sem tela (§4.3). Os testes de widget rodam em Broadway.
- **Alternativa:** Slint, se o spike U0 reprovar o GTK4 em teste sem tela ou build. Nesse caso, soltar arquivos no Wayland precisa ser conferido no spike; se faltar, vira decisão do usuário (botão e diálogo do portal, ou forçar X11).
- **Rejeitados:** cxx-qt e Tauri, porque a interface não seria Rust; iced, por não ter lista virtual nem acessibilidade; egui, pelo custo de reproduzir o redesenho em modo imediato e pelo mesmo limite de DnD do winit.

#### 3.3 Não verificado

Nenhuma afirmação da tabela foi conferida em fonte externa nem em build. Também não foram verificados: DnD real do Nautilus no Wayland com GTK4; Broadway rodando testes `gtk4-rs`; o atributo de teste do `gtk4-rs` (`#[gtk::test]`); o desempenho com 10 mil itens; o impacto de `PR_SET_DUMPABLE=0` nos portais e no AT-SPI (§5.3, UI-S6). Os critérios de U0 cobrem isso.


### B.2 Decisões propostas na rev. 1 (§9)


| # | Decisão | Recomendação |
| --- | --- | --- |
| D1 | Toolkit | GTK4 com `gtk4-rs`, sem libadwaita (§3.2). Alternativa: Slint |
| D2 | Arquitetura | A, no próprio processo, com `mai-app` (§4.1) |
| D3 | Modo remoto do desktop (abrir um `mai-api` de outra máquina ou do Docker) | Remover nesta migração. Com isso, BC e C8 deixam de existir. Pode voltar depois como recurso próprio |
| D4 | Docker | Só `mai-api`/OPDS; sai o serviço `qt` (GUI em contêiner exige o socket do X11 ou do Wayland e amplia C12) |
| D5 | O "tudo em Rust" alcança testes e ferramentas? | Sim: portar `tests/contract` (U9) e apagar todo o Python na U10. Alternativa: manter `tests/contract` em Python só para desenvolvimento, mudando o critério da META |
| D6 | Rede e instalação para começar | Autorizar, uma vez, o download das crates do GTK4 (`gtk4`, `glib`, `gio` e dependências; registrar no `Cargo.lock`) e `sudo dnf install gtk4-devel`. Sem isso nada da U0 em diante compila. As regras do canal proíbem rede até essa autorização |
| D7 | Código Rust sem consumidor (N16.3 `--listen-fd`, N16.6 `mai-fake-api`, `MAI_MANAGED_PARENT_PID`), ainda não commitado | Retirar antes do commit da Fatia 4. O código revisado ficou preservado em `~/OpenBot/Shared/specs/mai-rust-goal/fix14/` (apagado em 2026-12-08) |
| D8 | Preview de PDF dentro do app | Renderizar as primeiras páginas com o `pdftoppm` já usado pelo OCR (processo à parte, protegido por N16.5, sem ligação a biblioteca GPL). Alternativas: `pdfium` (biblioteca binária externa) ou só abrir no app do sistema |
| D9 | Critérios de "app funcional" (META, propostos na seq. 1511 e ainda não confirmados) | Confirmar com dois ajustes: "imagem Docker" passa a ser só a API (D4); "gates sem Python" só depois da U9 (D5) |

Continuam pendentes da rev. 13, sem mudança: C1 P1–P8 (§4.2 da spec de base), as lacunas (c11)–(c13), L19 e L20. Apagar o Python, inclusive o redesenho não commitado do usuário em `src/mai_qt`, segue só com autorização explícita na U10.


### B.3 Autodesafio da rev. 1 (§10)


| # | Achado | Resolução |
| --- | --- | --- |
| A1 | O padrão de banco da rev. 13 não acharia o acervo existente (`~/.mai/data/mai.db`) e mostraria a biblioteca vazia | UI-C3 oferece os candidatos conhecidos e nunca cria em silêncio |
| A2 | Na arquitetura A, abrir o banco antigo aplica o esquema e migra o FTS: é uma escrita | UI-C3(2): só depois da confirmação e da cópia verificada |
| A3 | Arquivos soltos poderiam ser lidos no lugar, fora das raízes de origem | UI-F5 e UI-C5: sempre cópia pela publicação de REQ13 |
| A4 | O `umask` de `0o077` muda a permissão dos arquivos copiados para a biblioteca | Registrado em UI-C2 como efeito colateral aceito; mudar é decisão do usuário |
| A5 | Desktop e `mai-api` no mesmo banco ao mesmo tempo | O lock de instância impede; L-UI1 registra a limitação |
| A6 | Extrair handlers para `mai-app` pode mudar comportamento sem ninguém notar | Em U1, U3, U4 e U5, `tests/contract` fica sem alteração e verde; alteração nele exige justificativa e revisão |
| A7 | "10 mil itens sem travar" sem medida | U0(b) fixa medida e limite; o método de medida ainda precisa ser confirmado |
| A8 | DnD no Wayland não é automatizável de ponta a ponta | Teste de widget com lista sintética, mais conferência manual do usuário (custo de intervenção humana registrado) |
| A9 | `PR_SET_DUMPABLE=0` pode quebrar portais e acessibilidade | UI-S6 depende de U0(f) |
| A10 | Goldens gerados por scripts Python deixam de ser regeneráveis | §7 manda registrar em §4.1 da spec de base na U10 |
| A11 | Banco antigo com caminhos relativos em `file.path` pode não abrir arquivos no Rust (Segurança, seq. 1514) | Não verificado. Na U1, contar esses caminhos numa **cópia** autorizada pelo usuário, sem abrir o original |

## C. Spec da interface, rev. 2 (SHA-256 `86b755ef8383d10bf3f72c31e8a1b4dc3dfb42233c25fee2ec7d2370bafaa739`)

### C.1 Achados da rodada 1 e correções (§10 da rev. 2)


| Achado | Correção |
| --- | --- |
| VSDD B1 (dois acervos) | UI-C3(1): candidatos com origem, caminho, tamanho e data; `var/data/mai.db` por "Escolher outro arquivo…"; nenhum pré-selecionado; AC-2 |
| VSDD B2 (gates contraditórios) | Matriz única com G1–G12; R16.x, M1–M12 e a ordem da Fatia 4 viram registro; `tests/qt` fora de gate (G6) |
| VSDD B3 (critérios fracos) | §8: 31 oráculos distribuídos com nome; testes novos nomeados; mutação nas escritas; teste trivial de CSS trocado por VIS-1 |
| VSDD B4 (troca de banco) | UI-F9 e AC-5 |
| VSDD B5 (`--listen-fd` nos testes) | F4-6 |
| VSDD B6 (desempenho) | Método fixado no §8 |
| VSDD B7 (tamanho) | Spec de base sem histórico, sem o REQ16 substituído e sem §5/§7 (movidos para `rust-backend-migration-history.md`); comparação de toolkits e autodesafio da rev. 1 saíram desta spec |
| VSDD A1–A4 (fix16) | F4-2 |
| Segurança A1–A5 (fix16) | F4-2; A4 em F4-5 |
| Segurança 1 (trava) | §4.1 e F4-8 |
| Segurança 2 (C11) | UI-C3(3)–(6); AC-4, AC-5 |
| Segurança 3 (B2) | Matriz; a linha da rev. 14 que dava C4 como pendente foi corrigida |
| Segurança 4 (segredos) | UI-C4, SEC-1 |
| Segurança 5 (importar e excluir) | §4.1 (`mai-app::import`), UI-F4, UI-F5, SEC-2 |
| Segurança 6 (abrir e prévia) | UI-S2, UI-S8, UI-F8, SEC-3 |
| Segurança 7 (temporários) | UI-S3, F4-3, L21 |
| Segurança 8 (capas) | UI-F11, D11, SEC-5 |
| Segurança 9 (proteção e testes) | UI-S4–UI-S6, UI-S9, SEC-6, U0(f) |
| Segurança 10 (dependências e U9) | DEP-1–DEP-4, U9 com Segurança |
| Segurança 11 (D7) | F4-6 |
| Segurança, pendências da Fatia 4 (temporários, `SO_REUSEPORT`, árvore de processos, R16.13) | F4-3, F4-5, F4-4, F4-7 |

**Autodesafio da rev. 2 desta revisão (não vale como revisão independente):**
- (a) A cópia para inspeção lê o original enquanto o app antigo pode escrever: conferir identidade e `mtime` antes e depois e descartar se mudou (UI-C3(2)).
- (b) O backup fica em `$XDG_DATA_HOME/MAI/backups/`, não ao lado do original, para não escrever na pasta de outro app.
- (c) A trava única só protege se toda entrada passar por `catalog_open`. F4-8 cobre as cinco CLIs e o desktop; um binário novo fora disso seria regressão (checagem: `grep -rn 'DbPool::open' rust/crates` só dentro de `mai-app` e de testes).
- (d) Remover o leitor de PDF seria regressão: D8 passou a exigir navegação equivalente.
- (e) "Sem proxy do ambiente" para capas contraria quem precisa de proxy: aceito como limitação de privacidade e citado em D11.

## D. Spec da interface, rev. 3 (SHA-256 `87832c66515653d12713a0de110cd72ffc81da28a397224d24bfa8d8e2ffe52f`)

### D.1 Achados da rodada 2 e correções (§10 da rev. 3)


| Achado | Correção (matriz = `rust-migration-closure.md` rev. 2; base = `rust-backend-migration.md` rev. 16) |
| --- | --- |
| VSDD B-1 (baseline importaria o `src/` vivo) | §7.1: cópia do `.venv` sem o `.pth` editável, `PYTHONPATH` da cópia, prova de origem, `QT_QPA_PLATFORM=offscreen`, rede cortada e provedores por dublê; matriz EQ-1 e EQ-3 |
| VSDD B-2 (EPUB como texto simples) | UI-F8: subconjunto saneado que preserva a renderização de hoje; o que ainda se perder vira D13 |
| VSDD N1 (SEC-8) | Matriz SEC-8 como `C [D3]`; §5.4 normativo se D3 = manter |
| VSDD N2 (G12 e DEP-4 presos à D12) | Matriz G12 (só quando o lock muda; NA registrado senão) e DEP-4 `C [D12]` com alternativa sem instalação e risco L26 |
| VSDD N3 (MP-3 sem evidência) | Matriz MP-1 com grep ampliado e `compile_error!`/porta `Unsupported`; MP-4 condicional ao alvo, hoje em NR-1 |
| VSDD N4 (scripts sem extensão) | Matriz PY-3 com `git grep -lE '^#!.*python'` |
| VSDD N5 (30 × 31) | Matriz EQ-6 e §8: 31 |
| VSDD N6 (`DbPool::open` fora da matriz) | Matriz AC-8 |
| VSDD N7 (grep fraco) | Matriz AR-2: `grep -rn 'mai_db::' rust/crates/mai-api/src/routes` vazio |
| VSDD N8 (comandos de R16.6 no registro) | Matriz PKG-2, PKG-3 e PKG-5 com os comandos completos |
| VSDD N9 (modo de abertura do backup) | Base §A0, item 6 |
| VSDD N10 (proxy das capas, 200 arquivos) | D11 e D14 |
| Segurança 1 (autorização e cópia só no desktop) | Base §A0 (cinco binários, sem caminho implícito); matriz AC-1, AC-7, AC-4; divergência no mapa (AC-10) |
| Segurança 2 (trava sem ordem executável; hardlink) | Fatia A0 primeiro; trava no inode com `nlink == 1` e identidade conferida depois de abrir (base §A0, item 2); matriz AC-8, AC-9 |
| Segurança 3 (inspeção inconsistente) | Base §A0, item 5; matriz AC-3 com escritor ativo nos dois modos, `-journal` quente e banco aberto no processo |
| Segurança 4 (cópia antes do uso; REQ5; app antigo) | REQ5 sem `.bak` ao lado; base §A0, itens 6 e 7; matriz AC-4, AC-11; L25 |
| Segurança 5 (guarda dos testes) | Matriz G0 (bancos reais conferidos antes e depois), E0 e AC-6; comando de widget sob E0 (§8) |
| Segurança 6 (dependências) | Matriz DEP-2 em cinco etapas, DEP-3 só crates.io, DEP-4 com versão fixada; G12 |
| Segurança 7 (`test-failpoints`; C8/BC) | Matriz SEC-6 e SEC-8; §5.4 |
| Segurança 8 (C12) | Matriz PKG-5 |
| Segurança 9 (variáveis; `protect_pdeathsig`) | UI-C4 e matriz SEC-1; matriz F4-6 diz qual asserção substitui |

**Autodesafio desta revisão (não vale como revisão independente):**
- (a) Criar o `.mai-worker.lock` na pasta do usuário já era escrita antes da autorização; por isso a trava passou ao inode do próprio banco (base §A0, item 2).
- (b) Uma cópia de bytes pode parecer íntegra e estar errada (teste da Segurança com WAL reiniciado); por isso a regra compara SHA-256 de banco, `-wal` e `-journal`, não só o banco.
- (c) Fechar qualquer descritor do arquivo do banco solta as travas do SQLite no processo: daí AC-9 e a proibição de inspecionar um banco aberto no mesmo processo.
- (d) A autorização por variável poderia ser reaproveitada sem querer; ela carrega a identidade do arquivo, que muda depois da migração.
- (e) O app Python antigo continua sem trava: nada no Rust o impede de gravar depois da migração (L25).
- (f) O EPUB saneado ainda perde parte do CSS: virou D13, sem presumir aceite.

## E. Spec da interface, rev. 4 (SHA-256 `9e5671204995f69865d824a19800c410a3f56d6723477372aa0fdfe787d046fb`)

### E.1 Achados da rodada 3 e correções (§10 da rev. 4)


Base = `rust-backend-migration.md` rev. 17; matriz = `rust-migration-closure.md` rev. 3.

| Achado | Correção |
| --- | --- |
| VSDD B1 (reexame com hash solta a trava do SQLite) | Base §A0, item 6: depois que o SQLite abre, a conferência é só por `fstat`/`stat` e `data_version`; o hash do banco entra no token, lido por `pread` no descritor travado **antes** de o SQLite abrir (item 4). Matriz AC-4, com mutação "conferência que reabre o arquivo" e escritor com travas POSIX |
| VSDD B2, Seg. 4 (E0 quebra o `cargo`) | Matriz E0 e comando de widget (§8) com `CARGO_HOME` e `RUSTUP_HOME` guardados antes do `env -i` (executado; ver o relato) |
| Seg. 1 (sonda cega; escrita depois da última conferência; hash solta a trava; identidade indefinida) | Base §A0, itens 4 e 6: `locking_mode = EXCLUSIVE` e `BEGIN EXCLUSIVE` desde antes da cópia até o fim da migração; identidade medida antes da abertura (o `-wal` criado pela própria abertura fica fora da comparação posterior); matriz AC-4 |
| Seg. 2 (`--schema` contorna a autorização) | Base §A0, item 9; matriz AC-13 |
| Seg. 3 (AC-1 falsa; token sem as mudanças; "a identidade muda" é falso se cair) | Matriz AC-1 restrita à estrutura, com as gravações normais declaradas; base §A0, item 11, e matriz AC-12 condicionadas à **D15**; token com versão alvo e hash de `needs`; limite em caso de queda escrito no item 4 e testado (`a0_crash_mid_migration_rerun_makes_new_backup`) |
| Seg. 5 (G12 sem base) | Matriz G12: base = manifesto fix16 (conferido; ver o relato) |
| Seg. 6 (NFS/SMB; `HAS_MOVED`) | Base §A0, item 2; matriz AC-8 |
| Seg. 7 (`open_and_init` no grep; `needs` pela cópia; dispensa só para `--create`; backup fora da pasta do banco; volume no Docker) | Base §A0, itens 2, 4 e 6; matriz AC-4, AC-8, PKG-3 |
| VSDD N-2 (diff de `tests/contract` sem limite) | Matriz AC-14 |
| VSDD N-3 (corrida pode não ocorrer) | Matriz §3.1: pontos de injeção obrigatórios nos testes de corrida |
| VSDD N-4 (leitura recusada com a API ativa) | Base §A0, "Efeito", (h); matriz AC-10 |
| VSDD N-5 (binário futuro abrindo por `open_and_init`) | `LockedCatalog` como prova de trava; grep da AC-8 com `open_and_init` |
| VSDD N-6 (NUC-2 na A0) | Matriz NUC-2 |
| VSDD N-7 (custo da cópia a cada partida) | Base §A0, item 4, e "Efeito", (k) |
| Seg. 8 (`cargo update -p` falha) — U0 | Matriz DEP-2, etapa 1: `cargo update --workspace`, só acréscimos no lock |
| Seg. 9 (limites do EPUB) — U6 | UI-F8: 2 MB por documento, 5 MiB por imagem, 20 MB por EPUB, 64 megapixels por documento, `..` aceito dentro do EPUB |
| Seg. 10 (PKG-2(e), PKG-3(d), PKG-5) — U8 | Matriz PKG-2(e) cria a pasta; PKG-3(d) cria o banco antes; PKG-5 busca só no conteúdo do app |
| VSDD N-1 (MP-4 com `mai-app`) — U1 | Matriz MP-4 só com `mai-core`, com o motivo |

**Autodesafio desta revisão (não vale como revisão independente):**
- (a) Medir a identidade antes de abrir e só depois tomar o modo exclusivo deixa uma janela; ela é fechada pela comparação do `fstat` do banco e do `stat` do `-journal` já com o modo exclusivo tomado.
- (b) Com o modo exclusivo, o app Python fica bloqueado durante a migração; depois dela, volta a poder gravar (L25 continua).
- (c) Recusar leitura com a API ativa é mais restritivo que hoje; ficou declarado como divergência.
- (d) A D15 decide se o uso normal grava sem pergunta; até ela, a spec não promete o contrário.
