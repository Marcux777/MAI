# RF-PRG-01 — Progresso de leitura

Status: implementação para revisão. Escopo definido no pedido de 07/12/2026; as sessões do RF-PRG-02 são descritas separadamente em [reading-sessions.md](reading-sessions.md). O temporizador e o leitor de e-books permanecem fora deste escopo.

## Contrato e regras

O progresso pertence à leitura identificada por `(edition_id, number)`, a chave já usada pelo domínio. Leituras e releituras mantêm valores independentes. Não se cria uma leitura ao gravar progresso: uma chave ausente retorna `NotFound`.

`Reading.current_page` e `Reading.progress_percentage` são `Option<i32>`. Ambos podem estar ausentes; zero é um valor informado. Só um pode estar preenchido. Página deve estar entre zero e `i32::MAX`; percentual entre zero e 100. Total de páginas ausente, zero ou negativo significa desconhecido. Quando positivo, limita a página na operação de gravação.

`mai-core::progress::validate_progress` concentra essas regras e devolve `ProgressError`. As conversões usam multiplicação em `i64` e divisão inteira (piso): 2/3 resulta em 66%; uma leitura incompleta nunca vira 100% por arredondamento. A conversão inversa é aproximada. Valores derivados não são persistidos. Sem total positivo não se estima uma página/porcentagem derivada.

`stopped_at_page` continua independente, com a semântica anterior de pausa/abandono. Gravar ou remover progresso não modifica status, datas de leitura ou essa página. Não há transição automática ao chegar a 100%. RN-01, RN-02 e RN-04 continuam no módulo `reading`; nenhum comportamento anterior de pausa/abandono (RN-03 no pedido) foi substituído.

## Fluxo e arquitetura

GTK4 → `Library::readings` / `reading` / `set_reading_progress` → pool → `mai-db::reading` → validação pura de `mai-core`.

A aplicação segue o padrão existente dos serviços de status: métodos de `Library` e funções do adaptador, sem introduzir um repositório paralelo. `PortError::Progress` transporta o erro tipado até `AppError::Progress`; os conversores existentes de API/runtime tratam a nova variante, sem novos endpoints.

A escrita usa `BEGIN IMMEDIATE` (ou a transação de escrita já aberta pelo pool). Consulta o total atual e valida dentro da mesma transação. Um único `UPDATE` substitui os dois campos e atualiza `updated_at`; `(None, None)` remove o progresso. Não há janela com os dois formatos preenchidos. Uma falha deixa os valores anteriores intactos.

Consultas usam a mesma projeção: índices 0–5 preservados, página no 6 e porcentagem no 7. A busca por leitura utiliza o índice único de edição/número. Custo: consulta do total e um UPDATE por gravação, sem rede e sem N+1 na listagem de leituras da edição. Na interface, consultas e escritas rodam em `gio::spawn_blocking`.

## Banco e compatibilidade

Novas colunas são INTEGER anuláveis. `CHECK typeof(...) = 'integer'` impede armazenamento fracionário, texto não numérico e blobs; SQLite pode normalizar `50.0` ou texto numérico inteiro para INTEGER. O limite superior da página acompanha `i32`.

Bancos sem colunas recebem migração aditiva. Uma tabela preliminar com REAL ou restrições antigas é reconstruída a partir do esquema canônico, preservando IDs, todos os campos conhecidos e índices/triggers explícitos. A migração aceita REAL apenas se o valor for exatamente inteiro e estiver no intervalo. Frações, campos simultâneos, valores fora dos limites e colunas adicionais desconhecidas fazem a migração falhar; não se arredonda nem descarta informação. A reconstrução tem savepoint e é idempotente.

Essa migração integra `apply_structure`: o mecanismo existente detecta a mudança por comparação de `sqlite_master` em uma cópia de inspeção. Abertura comum recusa mudanças; a autorização específica, backup verificado e exclusividade continuam sob `mai-runtime::catalog`. Nenhum banco pessoal foi usado na implementação ou nos testes.

JSON antigo sem os campos desserializa com `None`; a exportação passa a incluir ambos, com inteiro ou null. Frações e inteiros fora de `i32` são rejeitados pelo Serde. Se metadados reduzirem o total abaixo de uma página já registrada, o dado histórico não é apagado: a interface não deriva percentual inválido e a próxima edição valida contra o novo total.

## Interface

A aba Leitura abre diretamente quando a leitura mais recente está em "Lendo" e reúne barra e edição em um único painel de progresso. Nesta branch, também mostra o formulário e o histórico de sessões do RF-PRG-02. Ao mudar para outro status, a aba some e a ficha seleciona a área correspondente. Ao retornar para "Lendo", os controles reaparecem. A mudança de status não apaga o progresso das leituras anteriores.

Cada formulário identifica o número e status da leitura e mostra o total de páginas do livro quando conhecido, mesmo sem progresso registrado. Permite página, percentual inteiro, alternância de formato, salvar e remover. Alternar limpa a entrada, sem conversão ou gravação implícita. A barra mostra o percentual informado ou calculável; sem percentual calculável, permanece vazia e indica que não há progresso mensurável. A tela recarrega após salvar; erros preservam a entrada. Textos novos e mensagens de validação têm versões PT/EN.

## Verificação e evidências

Testes unitários novos estão dentro de `src`, fora dos testes congelados:

- Domínio: ausência, zero, limites, exclusão mútua, total desconhecido, arredondamento e overflow.
- Serde: JSON anterior e rejeição de frações/overflow.
- Banco: troca de formato, remoção, rollback, preservação de status/datas/pausa, releituras independentes, reabertura, CHECKs, bancos anteriores, REAL válido/inválido e idempotência.
- Aplicação: total atualizado, erros tipados, reabertura e migração REAL pelo fluxo de autorização/backup.
- `mai-desktop-shots`: formulário GTK real em PT/EN, página, rejeição de fração, gravação percentual, remoção, painel único e alternância de visibilidade ao mudar o status, com capturas.

Comandos e resultados finais são registrados na PR. Evidências locais ficam em `.vsdd/evidence/`. A revisão de Marcus e eventuais bloqueios do verificador são necessários antes de declarar a entrega aprovada; não há merge automático.

Capturas do catálogo sintético: [progresso em português](../screenshots/rf-prg-01/progress-pt-page.png), ["Quero ler" sem controles de progresso](../screenshots/rf-prg-01/progress-pt-want-to-read.png), ["Lendo" com painel único](../screenshots/rf-prg-01/progress-pt-reading.png), [entrada inválida em português](../screenshots/rf-prg-01/progress-pt-invalid.png) e [porcentagem em inglês](../screenshots/rf-prg-01/progress-en-percentage.png).
