# ADR-0001: Progresso inteiro e migração sem perda

## Status

Proposed — implementado para revisão de Marcus no RF-PRG-01.

## Contexto

O progresso opcional foi iniciado com porcentagem REAL no SQLite, mas o contrato exige inteiros. Apenas trocar o DDL não modifica colunas já existentes, e afinidade INTEGER sozinha aceita frações.

## Decisão

Usar `Option<i32>` e INTEGER com CHECK de classe de armazenamento, intervalo e exclusão mútua. Converter valores derivados por piso usando intermediário i64. Validar o total atual na mesma transação da gravação.

Reconstruir somente a tabela preliminar quando necessário, dentro do mecanismo vigente de inspeção, autorização, backup e acesso exclusivo. Preservar IDs/campos/índices/triggers conhecidos; recusar frações e estruturas com colunas extras. Não adivinhar como reparar dados inválidos.

## Consequências

- Novos bancos e bancos migrados têm as mesmas restrições de progresso.
- Bancos com dados preliminares inválidos exigem decisão explícita de reparação; não são migrados silenciosamente.
- A reconstrução custa O(n) leituras uma única vez, com espaço temporário e backup; atualizações comuns usam índice e uma transação curta.
- Não se altera o status ao atingir 100%, nem a página de pausa/abandono.

## Alternativas consideradas

- Manter REAL: viola o contrato de armazenamento e o mapeamento Option<i32>.
- Arredondar dados antigos: perde informação sem autorização.
- Apenas triggers: não corrige o tipo declarado e deixa esquemas diferentes.

Contrato detalhado: [RF-PRG-01](../specs/reading-progress.md).
