# Seleção da biblioteca ao trocar de acervo

Em 13/12/2026, marcar 53 edições e abrir outro acervo com os IDs 1 e 4 deixou duas obras diferentes marcadas, prontas para exportar, citar ou fichar. A seleção pertence à sessão de um acervo. Reabrir o mesmo arquivo inicia outra sessão. A identidade do arquivo e o número da edição, isoladamente, não identificam essa sessão.

## Critérios de aceite

1. **S1.** Na mesma sessão, mudar filtro, buscar, ordenar ou atualizar a lista preserva as marcações ainda existentes e sua ordem de citação. Sair da seleção limpa as marcas como antes. O botão de trocar de acervo bloqueado por importação ou organização conserva a sessão.
2. **S2.** Encerrar a sessão para escolher, abrir, criar ou restaurar outro acervo limpa a seleção, a ordem e o modo de seleção. Vale também para a troca direta pelo aplicativo, falha ao abrir, reabertura e retorno ao acervo original. A nova biblioteca abre sem marcas, mesmo com IDs coincidentes. Até uma nova marcação, nenhuma ação de seleção pode usar os IDs anteriores.
3. **S3.** Ao sair, limpar o resumo da importação concluída, a pesquisa e os dados transitórios de exibição da biblioteca e da ficha. Respostas atrasadas da lista principal, da busca global, da ficha ou da identificação individual da sessão anterior não podem repovoar esses dados. Descartar eventos atrasados dos controles de seleção e do seletor de destino BibTeX da sessão encerrada. Nenhum controle pode manter o banco bloqueado apenas por aguardar uma interação. Preservar erros da tentativa atual de abertura.
4. **S4.** A mudança se limita ao estado e às respostas da interface. Manter o bloqueio de troca durante a importação pelo desktop, as confirmações, as preferências e a proteção de rascunhos. Não alterar conteúdo persistido, permissões, API, MCP ou serviço de exportação. Uma operação já entregue ao serviço continua ligada à biblioteca de origem.

## Verificação

Usar a janela GTK com acervos descartáveis e IDs coincidentes. Conferir filtro, contagem e ações na mesma sessão, saída pelo seletor, troca direta, evento tardio de um controle retido, reabertura e seleção nova. Conferir o desaparecimento do resumo de importação e repetir a proteção de rascunhos. Conferir na fonte a invalidação de respostas e as travas. O modelo finito em TLA+ e a prova sobre o modelo de sessões em Lean verificam a separação entre seleção, respostas atrasadas e mudanças de sessão. Verificar que retirar a limpeza ou aceitar uma resposta obsoleta viola a propriedade. O modelo abstrai a entrega de eventos na thread GTK, o número de itens e a persistência. Não modela o escalonamento do sistema, o SQLite nem todos os diálogos independentes.
