# RF-PRG-02 — sessões de leitura

Status: implementação em revisão. Fonte: ERS v0.6, seção 3.2.3. Decisão da usuária em 11/12/2026: salvar uma sessão também atualiza o progresso para a página final.

## Comportamento

- Cada sessão pertence a uma leitura específica da edição (`edition_id` e número da leitura), inclusive em releituras.
- O registro exige data local no formato `AAAA-MM-DD`, página inicial, página final e duração positiva. A interface recebe a duração em minutos inteiros; o banco guarda segundos para admitir o futuro cronômetro do RF-PRG-03 sem perda de precisão.
- As páginas são inteiras e não negativas. A página final não pode preceder a inicial nem ultrapassar o total conhecido e positivo da edição. Total desconhecido não impede a gravação.
- Quando há data de início ou término na leitura, a data da sessão deve ficar dentro desse intervalo. O aplicativo recusa datas posteriores ao dia local antes da escrita.
- A sessão é salva na mesma transação que o progresso. Se já houver uma sessão de data posterior nessa leitura, só o histórico muda. Caso contrário, a página final substitui a página atual apenas quando esta estiver ausente ou for menor. Nessa atualização, o percentual é limpo. Uma falha não deixa registro ou progresso parcial.
- A sessão não altera status, datas de início/término nem `stopped_at_page`. Alterar o status depois preserva o histórico. Uma sessão não é criada automaticamente ao mudar status ou editar o progresso.
- Em **Lendo**, a aba Leitura oferece o formulário e o histórico de cada leitura em andamento. Em **Lido**, a área de conclusão mostra o histórico das leituras concluídas. O registro de sessões em leituras pausadas ou abandonadas ainda não tem formulário nesta etapa.

## Persistência e compatibilidade

`reading_session` tem chave própria, chave estrangeira para `reading.id` com exclusão em cascata e índice por leitura/data. Um banco anterior não é modificado ao abrir: a inspeção detecta a tabela ausente, exige autorização, faz e confere uma cópia de segurança e só então aplica a migração estrutural. O progresso e as leituras existentes permanecem.

## Verificação

Testes de domínio cobrem limites; testes do banco cobrem atomicidade, recusa sem alteração e preservação do histórico após mudança de status; teste de serviço cobre migração autorizada com backup, persistência após reabertura e atualização do progresso. A interface GTK deve ser verificada por captura e pelo `ui-smoke` do VSDD. `./scripts/verify-project` é o verificador integral.

Capturas do acervo sintético: [sessão em "Lendo" (PT)](../screenshots/rf-prg-02/sessions-pt.png), [sessão em "Reading" (EN)](../screenshots/rf-prg-02/sessions-en.png), [histórico após marcar "Lido" (PT)](../screenshots/rf-prg-02/progress-pt-read.png) e [histórico após marcar "Read" (EN)](../screenshots/rf-prg-02/progress-en-read.png).

## RF-PRG-03 — cronômetro de sessão

Na ficha em **Lendo**, **Iniciar cronômetro** abre uma janela modal e começa a medir o tempo. A data local de início e a página do progresso vêm preenchidas e podem ser corrigidas. Quando não há página registrada, a inicial sugerida é zero. A página atual é obrigatória.

O estado em `mai-desktop-core::timer` usa instantes monotônicos. Pausar acumula apenas intervalos ativos, preservando frações até o salvamento. A interface exibe horas, minutos e segundos. Salvar pausa e envia os segundos inteiros ao serviço do RF-PRG-02. Com menos de um segundo ou entrada inválida, a janela mantém o tempo pausado para correção ou retomada. Durante a gravação o formulário fica desabilitado para evitar duplicação.

O tempo em andamento fica na memória. Descartar ou encerrar o processo antes de salvar perde a contagem. Não há migração adicional. O cálculo de ritmo e o leitor interno pertencem ao RF-PRG-04 e ao RF-PRG-05.
