# Especificação VSDD: plugins da MAI (SPEC-PLG-1)

- **Estado:** rev. 3, 08/12/2026. A rev. 2 corrigiu os achados da revisão independente da rev. 1 (VSDD
  O1–O9, segurança A1–A6 e B1–B6; tabela na §9); os revisores fecharam todos na rev. 2, salvo O9, que
  depende do usuário. A rev. 3 corrige os achados novos da conferência (§9). **Aprovada pelo usuário em 08/12/2026**, inclusive U2 (terceiros só com a SPEC-PLG-2; fecha O9).
- **Nível de rigor:** 2. A spec define uma interface compartilhada entre o núcleo e as extensões, e trata de
  rede e de confiança em código de terceiros. Profundidade F0: o registro é um cálculo puro sobre listas
  pequenas, sem concorrência nem máquina de estados, então F1 fica dispensado.
- **Base:** `main` em `e0a7069` (v0.5.1).

## 1. Objetivo

Poder acrescentar plugins à MAI, inclusive de alta eficiência, mantendo uma base enxuta. A base é
atualizada com o tempo sem quebrar os plugins.

## 2. Decisões do usuário (08/12/2026)

| # | Decisão |
|---|---|
| U1 | Mecanismo: **nativo agora, WASM depois**. Há um único descritor e um único registro. Os plugins nativos vêm primeiro; os plugins em WASM entram numa spec futura (SPEC-PLG-2) que estende o mesmo descritor. |
| U2 | Autoria: **o projeto e terceiros**. Consequência (PLG-6): o nível nativo roda sem isolamento e só aceita código revisado no repositório da MAI. **Plugins de terceiros só passam a existir com a SPEC-PLG-2**; esta spec não habilita nenhum. |
| U3 | "Alta eficiência" tem três sentidos: velocidade nativa no caminho quente, base enxuta (só o que está ligado) e trabalho pesado local em segundo plano. |
| U4 | Primeira fatia: o OpenAlex migra para o contrato novo **dentro de `mai-providers`**, sem crate novo. |

## 3. Diagnóstico (estado em `e0a7069`)

- Os contratos de extensão já existem como portas em `mai-core/src/ports.rs`: `MetadataProvider` e
  `FileExtractor`.
- A política de cada provedor está fixada **pelo nome** em `mai-runtime/src/lookup.rs`:
  - `by_identifier` (linhas 97–104) decide quem recebe identificadores.
  - `by_title` (linhas 136–140) decide quem recebe o título.
  - O filtro final (linhas 160–165) impede o OpenAlex de gravar sozinho.
- O cliente restrito usa uma só lista fechada de hosts para todos os provedores:
  `STRICT_HOSTS`, em `mai-providers/src/http.rs:22`, aplicada por `allows()` na URL inicial e em cada
  redirecionamento.
- O conjunto de provedores é montado em vários lugares: `mai-cli/src/lib.rs:41`,
  `mai-app/src/import.rs:50` e, com tipos concretos, `mai-app/src/catalog_entry.rs` e
  `mai-app/src/enrich.rs`.
- Todo provedor devolve candidatos com `source == name()`. Isso foi conferido nos seis provedores.

Consequência: acrescentar um provedor hoje exige editar o runtime, a lista de hosts e as raízes de
composição. Um plugin precisa **declarar** o que hoje está espalhado pelo código, e a base precisa aplicar
essa declaração.

## 4. Modelo

### 4.1 O que é um plugin

Um plugin é uma unidade com um **descritor** (dados puros) e uma ou mais **extensões**. Cada extensão é de
um **tipo** com contrato próprio. O descritor é a única fonte do que o plugin pode fazer: a base aplica o
descritor, e o plugin não o reinterpreta.

| Tipo | Contrato | Situação |
|---|---|---|
| `metadata` | `MetadataProvider` + `MetadataPolicy` | normativo; fatia 1 |
| `extractor` | `FileExtractor` por formato | futuro, com spec própria |
| `cover` | fonte de capas | futuro |
| `importer` / `exporter` | importação (Goodreads) e exportação (CSL, BibTeX) | futuro |
| `task` | trabalho pesado local na fila de tarefas (OCR, indexação, modelo local), com cancelamento e limites | futuro |

Os tipos futuros só reservam o vocabulário. Nenhum código os representa nesta fatia.

### 4.2 Descritor (`mai-core::plugin`, sem I/O)

| Campo | Regra |
|---|---|
| `id` | Segue `[a-z0-9_]{1,32}` e é único no registro. É também o `name()` do provedor e o `source` dos candidatos. |
| `name` | Nome para a interface; não pode ser vazio. |
| `version` | Versão do próprio plugin (`mai_core::version::Version`). |
| `api` | Versão maior do contrato que o plugin segue (`PLUGIN_API`, hoje `1`). |
| `network_hosts` | Nomes de host exatos que o plugin pode contatar, só por HTTPS na porta 443 (formato em PLG-1). Lista vazia = sem rede. |
| `default_enabled` | Se o plugin vem ligado sem escolha da pessoa (PLG-7). |
| `metadata` | `Option<MetadataPolicy>`; presente se o plugin tem a extensão `metadata`. |

O nível de execução (nativo ou WASM) não é campo nesta versão. A SPEC-PLG-2 o acrescenta e incrementa
`PLUGIN_API`.

`MetadataPolicy`:

| Campo | Significado |
|---|---|
| `identifiers` | Tipos de identificador que o plugin recebe na fase por identificador (`Isbn`, `Doi`, `Arxiv`). A base só lhe entrega os identificadores desses tipos. Lista vazia = o plugin não participa dessa fase. |
| `by_title` | `Never`, `Always` ou `PdfWithoutIdentifiers`: quando o plugin participa da fase por título. Nessa fase recebe só o título e o primeiro autor, como hoje. |
| `auto_apply` | Com `false`, um candidato escolhido deste plugin vai para a revisão e nunca é gravado sozinho. |

### 4.3 Requisitos

- **PLG-1 (registro):** `Registry::new(descritores)` valida todos os descritores. Um erro nomeia o `id` e a
  regra violada. Nenhum descritor inválido é aceito em silêncio. As regras são:
  - `id` fora do formato ou repetido;
  - `name` vazio;
  - `api != PLUGIN_API`;
  - host fora deste formato: nome DNS ASCII em minúsculas, com pelo menos dois rótulos, cada rótulo em
    `[a-z0-9-]{1,63}` sem hífen nas pontas, até 253 caracteres no total, e o último rótulo começa com letra
    (como todo domínio de topo, inclusive `xn--`). IDN só é aceito na forma `xn--`.
  - São recusados como host: esquema, porta, caminho, credenciais, ponto final, IP literal, `localhost` e
    curinga. A regra do último rótulo recusa as formas numéricas que o analisador de URL lê como IPv4
    (`1.2.3.4`, `127.1`, `1.2.3`, `0x7f.1`, `0x7f.0x1`); o teste confere cada uma e `[::1]`.
- **PLG-2 (ativação):** `Registry::enabled(overrides)` devolve os plugins ligados, na ordem do registro.
  - O padrão de cada plugin é `default_enabled`.
  - `overrides` liga ou desliga um plugin pelo `id`.
  - Um `id` de `overrides` que não existe no registro volta como aviso que nomeia o `id`. Não é erro,
    porque um plugin pode ter saído numa versão nova.
  - Na fatia 1 ninguém passa `overrides`: só os padrões valem até a fatia 2.
- **PLG-3 (rede pela base):** o plugin não monta cliente HTTP. Ele recebe da base um cliente construído
  só em modo restrito, e essa é a única forma de construí-lo. Esse cliente garante:
  - (a) Só aceita os hosts do descritor, na URL inicial e em cada redirecionamento (no máximo 5); só
    HTTPS, porta 443 e sem credenciais na URL. O pedido a outro destino falha antes de sair.
  - (b) A chave do modo online é obrigatória na construção, e não opcional, e é conferida antes de cada
    pedido.
  - (c) O ritmo de um pedido por segundo é por processo e por host, compartilhado entre todos os
    clientes, e nunca por instância de plugin.
  - (d) Valem o tempo máximo (`STRICT_TIMEOUT`), o tamanho máximo de resposta (`MAX_RESPONSE_BYTES`) e
    erros sem URL, como hoje.
  - Durante a coexistência, os provedores não migrados continuam com `STRICT_HOSTS`. Um plugin migrado
    usa só os próprios hosts, e o host da URL base que a configuração lhe dá precisa estar entre os
    hosts que o descritor declara.
- **PLG-4 (política pela declaração):** para um provedor com `policy()`, o runtime decide pela política
  declarada, e nunca pelo nome:
  - a participação em cada fase;
  - os identificadores entregues;
  - a gravação automática.
  Nota (SPEC-DB DB-4, `docs/specs/doi-e-bibtex.md`): fora da importação, "Artigo por DOI" manda o DOI
  ao OpenAlex para achar o PDF aberto, só por ação da pessoa e só com o plugin ligado. A importação de
  arquivos continua com `identifiers = []`.
  Um candidato escolhido cuja `source` não corresponde a nenhum provedor da rodada vai para a revisão
  (falha fechada). Os provedores sem `policy()`, que ainda não migraram, seguem as regras por nome de
  hoje. Isso inclui "DataCite só se o Crossref não tiver o DOI", que continua por nome. O encerramento
  da fase por identificador quando um candidato atinge 1,0 vale para todos.
- **PLG-5 (versão do contrato):** uma mudança incompatível em `mai-core::plugin` ou num contrato de
  extensão incrementa `PLUGIN_API`. Um plugin nativo com `api` diferente falha num teste do crate que o
  contém, e nunca na máquina do usuário.
- **PLG-6 (confiança):** o nível nativo roda sem isolamento no processo da MAI. Por isso só aceita código
  revisado no repositório da MAI. Plugin de terceiros instalado à parte só pela SPEC-PLG-2. Nenhuma fatia
  desta spec carrega código de fora do binário.
- **PLG-7 (destinatário novo):** só os seis catálogos que a v0.5.1 já consulta vêm com
  `default_enabled = true`: Open Library, Google Books, BookBrainz, Crossref, DataCite e OpenAlex. Um
  plugin acrescentado depois, ou um plugin que acrescente um host novo (mesmo que a pessoa já o tivesse
  ligado: a escolha antiga não cobre o host novo), entra desligado até que a pessoa
  o ligue. O mesmo vale para uma atualização da base que traga esse plugin.
- **PLG-8 (dados enviados):** o plugin recebe só o que a política dele determina (4.2). Nunca recebe
  caminho de arquivo, conteúdo do livro, nome de arquivo nem texto livre da pessoa.

### 4.4 Atualização da base sem quebrar plugins

- **Nativos:** vão dentro do binário assinado, e o atualizador (SPEC-UPD) troca base e plugins juntos. Por
  isso não existe, em tempo de execução, a combinação de base nova com plugin velho. A quebra de contrato
  aparece no repositório (PLG-5).
- **WASM:** são requisitos de entrada da SPEC-PLG-2, não normativos aqui, mas que ela precisa cumprir:
  - B1. Há duas raízes de confiança separadas e nunca a mesma: a chave de release do projeto, que só
    assina a MAI, e as chaves de editor de plugin que a pessoa aceita, com rotação e revogação.
  - B2. A assinatura cobre os bytes exatos do descritor (`id`, `version`, `api`, hosts, política) e o
    hash do `.wasm`. Há proteção contra voltar a uma versão assinada mais antiga.
  - B3. A pessoa confirma os hosts e os dados enviados na instalação e de novo a cada versão que os
    amplie. A atualização automática não pula essa confirmação. O host aparece em ASCII (`xn--`).
  - B4. O sandbox tem limite de tempo (combustível) e de memória, nenhum sistema de arquivos, e a rede só
    pela ponte da base (PLG-3), nunca por socket. Relógio e aleatoriedade só se necessários (são canais).
    O runtime WASM escolhido não pode trazer `unsafe` fora dos arquivos auditados do D4 sem revisão própria. Recusa IP de loopback, de rede privada e link-local
    depois da resolução de DNS.
  - B5. Plugin de terceiros nunca vem ligado por padrão.
  - B6. A tela de consentimento diz que os dados enviados saem da máquina.
  - A base aceita `PLUGIN_API` N e N-1. Um plugin fora disso fica desligado, com o motivo visível.

### 4.5 Base enxuta

O objetivo é que cada plugin nativo possa sair do binário por uma feature Cargo. Fazer isso direito exige:

- encaminhar a feature de `mai-providers` por `mai-app`, `mai-api` e `mai-cli` até os binários, porque as
  features do Cargo se unificam e os dependentes religam o padrão;
- pôr `cfg` em cada uso;
- verificar com `cargo check --workspace --no-default-features`.

Isso mexe nos `Cargo.toml`, que estão no `scope.forbidden` das missões N2 (calibração, K6). Por isso fica
fora da fatia 1 e entra numa fatia própria. Na fatia 1, o registro já permite desligar um plugin em tempo
de execução (PLG-2), o que tira a superfície de rede, mas não o código.

### 4.6 Ativação pela pessoa (fatia 2)

As escolhas ficam em arquivo próprio, `$XDG_CONFIG_HOME/MAI/plugins.toml`, fora de `privacy.toml`.

- O arquivo só liga ou desliga plugins por `id`; nenhuma chave amplia hosts ou dados.
- Campo desconhecido é ignorado, para que uma versão anterior leia o arquivo de uma versão nova. Mesmo
  assim, nenhuma chave desconhecida liga rede.
- Cada escolha guarda os hosts que a pessoa aceitou; se o plugin passa a declarar outro, a escolha deixa
  de valer (PLG-7).
- Se o arquivo existe mas está ilegível, tem mais de 4 KiB (como `privacy.toml`), é link simbólico ou não é TOML válido, todos os
  plugins com rede ficam desligados e a interface mostra o motivo.
- A gravação segue o padrão de `privacy.toml`: arquivo `0600`, sem seguir link simbólico.
- O modo online continua acima de tudo (PLG-3b).

## 5. Arquitetura da fatia 1

- **`mai-core::plugin`:** contém o descritor, `MetadataPolicy`, `IdKind`, `TitleUse`, `PLUGIN_API` e
  `Registry`. É puro (D3).
- **`MetadataProvider`:** ganha o método com padrão `fn policy(&self) -> Option<&MetadataPolicy> { None }`.
  As implementações existentes não mudam.
- **`mai-providers::http`:**
  - `HttpRetryConfig` passa a ter `hosts: Option<&'static [&'static str]>`. Com `None`, vale
    `STRICT_HOSTS`, como hoje.
  - Um construtor de plugin, `PluginHttp::new(hosts, online: Arc<AtomicBool>)`, monta a configuração
    restrita. É o único caminho de construção que o plugin vê.
  - O ritmo continua no `static` por host.
- **`mai-providers::plugins`:** `native_plugins()` lista os descritores e as fábricas. Cada fábrica
  recebe a configuração e o cliente restrito e devolve o `MetadataProvider`.
- **`mai-app::import::online_providers`:** pede o OpenAlex ao registro e monta os outros como hoje. A
  ordem final é a mesma.
- **D1–D5:** não mudam. Não há crate novo, `unsafe`, dependência nova nem edição de `Cargo.toml`.
- **Futuro, que exige recalibração pelo Development Lead:**
  - um crate por plugin (`mai-plugin-*`);
  - a regra D6 em `scripts/check-architecture`: um crate de plugin depende só de `mai-core` e de crates
    sem I/O, e não tem `reqwest`, `std::fs`, `std::net`, `std::process` nem `unsafe`.
- **Até o D6:** um teste inline em `mai-providers` confere que `plugins/` não usa `reqwest`, `std::fs`,
  `std::net`, `std::process`, `HttpRetryConfig` nem `get_json_with_retry`: a rede do plugin só passa por
  `PluginHttp`.
- **Construção do OpenAlex:** fora de teste, só pelo registro, com `PluginHttp` e a chave do modo online.
  `ProviderConfig::openalex()` sai. O teste `t3` de `mai-providers/src/lib.rs` passa a montar o OpenAlex
  por um construtor `cfg(test)` com `test_origin`, mantendo as mesmas asserções. `mai-cli` não usa o
  OpenAlex hoje e não muda.
- **Coexistência:** `hosts: None` = `STRICT_HOSTS` é um padrão permissivo aceito só enquanto houver
  provedor não migrado; os outros cinco ainda têm `online: Option`. A garantia de PLG-3(b) vale só para
  os plugins migrados até o fim da migração.

## 6. Fatias

**Fatia 1 (esta entrega): contrato e OpenAlex.**

1. Teste de caracterização em `lookup.rs`, escrito **antes** do refactor. Ele precisa passar em
   `e0a7069` e continuar passando sem mudança depois. Usa provedores falsos chamados `openalex` e
   `crossref` e cobre três pontos:
   - o OpenAlex não é consultado por identificador;
   - por título, só com PDF sem identificadores;
   - o escolhido dele vai para a revisão.
2. `mai-core::plugin` com PLG-1, PLG-2 e PLG-5.
3. Cliente restrito por lista de hosts (PLG-3).
4. Descritor do OpenAlex, sem mudar nada do que ele faz hoje:
   - `identifiers = []`;
   - `by_title = PdfWithoutIdentifiers`;
   - `auto_apply = false`;
   - `network_hosts = ["api.openalex.org"]`;
   - `default_enabled = true`.
5. `lookup.rs` usa `policy()` quando existe (PLG-4, PLG-8) e perde os ramos `"openalex"` por nome.
6. `online_providers` pega o OpenAlex do registro.

O comportamento visível fica igual ao da v0.5.1.

**Fatia 2 (ativação):** `plugins.toml` (4.6), a tela de plugins no `mai-desktop` e a lista de fontes da
tela de privacidade tirada do registro.

**Fatias seguintes:**

- feature por plugin (4.5);
- migração dos outros provedores; a regra Crossref→DataCite entra no `MetadataPolicy` quando eles
  migrarem;
- tipos `extractor` e `task`;
- crates próprios e D6;
- SPEC-PLG-2 (WASM).

## 7. Checagens da fatia 1

Todo teste novo é inline, em `#[cfg(test)]` dentro de `src/`. Nenhum arquivo de `rust/crates/*/tests/**`
é criado ou editado.

| Requisito | Checagem |
|---|---|
| Igualdade de comportamento | Teste de caracterização (§6 item 1), verde antes e depois do refactor. Teste de nomes e ordem de `online_providers`, com e sem chave do Google. |
| PLG-1 | Testes em `mai-core::plugin` com descritores sintéticos: um caso por regra, e o erro nomeia o `id`. Um teste em `mai-providers` confere que `native_plugins()` forma um registro válido (gatilho de PLG-5). |
| PLG-2 | Teste em `mai-core::plugin`: padrão, ligar, desligar, `id` desconhecido como aviso, ordem preservada. |
| PLG-3 | Testes em `mai-providers`, sem `test_origin`, que exercitam `allows()` de verdade: o cliente do OpenAlex recusa `https://api.crossref.org/…`, `http://api.openalex.org/…` e porta diferente de 443, sem pedido sair. O cliente com o modo online desligado não faz pedido. O host de `openalex_base_url` padrão está em `network_hosts`. A recusa de redirecionamento para fora da lista reusa o teste existente, que passa por `allows()` com `test_origin`. |
| PLG-4 / PLG-8 | Testes em `lookup.rs` com provedores falsos que têm política: `identifiers = []` não é consultado por identificador; `identifiers = [Doi]` recebe só o DOI; `auto_apply = false` vai para a revisão; um candidato escolhido com `source` desconhecida vai para a revisão. |
| PLG-7 | Teste em `mai-providers`: os hosts dos plugins com `default_enabled = true` estão todos entre os seis hosts da v0.5.1. |
| §5, até o D6 | Teste em `mai-providers` que procura I/O direto no código de `plugins/`. |
| Base | `./scripts/check-architecture` e `cargo test --workspace --offline --locked` passam, e os pisos de `verify-floors.json` não caem. |

Os pisos não sobem nesta fatia, porque `verify-floors.json` é `verifier_path`. A atualização dos pisos
para proteger os testes novos fica pendente com o Development Lead.

## 8. Hipóteses e limites

- `Candidate.source == name() == id`: foi conferido nos seis provedores em `e0a7069`. PLG-4 falha fechado
  se um provedor quebrar essa igualdade.
- O tipo `hosts: Option<&'static [&'static str]>` é provisório: plugins WASM trazem hosts em tempo de
  execução, e a SPEC-PLG-2 troca o tipo (com `PLUGIN_API` novo).
- Na fatia 1, a proibição de I/O no código de plugin é verificada por um teste de texto, não pela
  arquitetura (5).
- Os textos da interface que citam "OpenAlex" (`mai-desktop-core/src/enrich.rs`) ficam como estão até a
  fatia 2.
- As referências à LGPD (transparência e finalidade, art. 6º) são orientação de desenho. O texto legal não
  foi conferido.

## 9. Achados da revisão da rev. 1 e destino

| Achado | Destino na rev. 2 |
|---|---|
| VSDD O1: os testes podem cair em arquivos congelados, e os pisos são `verifier_path` | §7: testes inline; pisos não sobem, pendência com o Development Lead |
| O2: os testes de `lookup` não fixam o comportamento do OpenAlex | §6 item 1: caracterização antes do refactor |
| O3: o teste dos descritores nativos estava no crate errado | §7 PLG-1: vai para `mai-providers` |
| O4, O5: a feature não tira o plugin do binário e mexe em `Cargo.toml` | §4.5: feature sai da fatia 1 |
| O6: lista de hosts ambígua durante a coexistência e no teste | PLG-3 e §5 (`hosts`, `PluginHttp`); §7 PLG-3 sem `test_origin` |
| O7: consulta da política pelo `source` | PLG-4: falha fechada para `source` desconhecida; interação com Crossref/DataCite e 1,0 |
| O8: `identifiers`, `Wasm` e formato de host sem critério | 4.2 (entrega filtrada; sem campo de nível) e PLG-1 (formato de host) |
| O9: terceiros só no papel | U2 explícito; confirmação pedida ao usuário |
| Segurança A1: modo online opcional | PLG-3(b) e `PluginHttp` |
| A2: formato de host | PLG-1 |
| A3: ritmo e limites | PLG-3(c) e (d) |
| A4: destinatário novo por atualização | PLG-7 |
| A5: o que é enviado | PLG-8 e a entrega filtrada em 4.2 |
| A6: falha de `plugins.toml` | 4.6 |
| B1–B6: lacunas do WASM | 4.4, como requisitos de entrada da SPEC-PLG-2 |

Achados da conferência da rev. 2, corrigidos na rev. 3:

| Achado | Destino na rev. 3 |
|---|---|
| VSDD N1: `ProviderConfig::openalex()` e o teste `t3` fora do modo restrito | §5, "Construção do OpenAlex" |
| VSDD N2: garantia de PLG-3(b) parcial durante a migração | §5, "Coexistência" |
| VSDD N3: formas numéricas de IP | PLG-1: último rótulo começa com letra; casos nomeados |
| Segurança N1: o teste de texto não pegava `HttpRetryConfig` nem `get_json_with_retry` | §5, "Até o D6" |
| Segurança N2: tipo de `hosts` não serve ao WASM | §8 |
| Segurança A4 (fatia 2): escolha antiga com host novo | PLG-7 e 4.6 |
| Opcionais: limite de 4 KiB; relógio, aleatoriedade e D4 em B4 | 4.6 e 4.4 B4 |

## 10. Implementação da fatia 1 (revisão do código, 08/12/2026)

Decisões tomadas na implementação, depois da revisão independente do código (reviewer e
security-reviewer, sem achado obrigatório):

- **Teste de caracterização (§6 item 1):** o corpo do teste ficou igual. O provedor falso dele passou a
  levar a política do descritor real quando tem o nome de um plugin nativo, porque `policy()` não existia
  em `e0a7069`. Assim o teste falha se o descritor do OpenAlex mudar de comportamento.
- **`source` carimbada pela base:** `lookup` troca a `source` de todo candidato pelo `name()` de quem o
  devolveu. Um plugin com `auto_apply = false` não se passa por um provedor da rodada que grava sozinho.
  Um teste em `mai-providers` recusa `id` de plugin igual ao nome de um provedor não migrado.
- **Construção restrita:** `PluginHttp::new` e `native_plugins()` só existem dentro de `mai-providers`.
  Fora dele, os plugins só saem de `registry()`, que os valida. Só `plugins/mod.rs` monta o cliente.
- **Modo online:** conferido antes de esperar a vez no ritmo, de novo depois da espera e em cada
  redirecionamento. O ritmo de um pedido por segundo vale por chamada, e não por salto; o limite de 5
  saltos e o tempo máximo de 10 s continuam.
- **Teste de texto (até o D6):** lê o código sem espaços, recusa uma lista maior de caminhos de I/O e só
  aceita `crate::`/`super::` numa lista de permitidos. Continua sendo rede de segurança para código
  revisado, e não barreira contra código hostil; a barreira para terceiros é a SPEC-PLG-2.
- **Hosts internos (B7, antecipado):** `valid_host` recusa os domínios de topo de uso especial ou de
  rede interna (`localhost`, `local`, `internal`, `arpa`, `test`, `invalid`, `example`, `localdomain`,
  `lan`, `home`, `corp`). Continua sem resolver o nome: um domínio público que aponte para endereço
  interno fica com a recusa por endereço resolvido de B4, na SPEC-PLG-2.
- **Revisão do PR (08/12/2026):**
  - Os caminhos antigos que mandam a ficha inteira (ingestão sem `SearchGate` e a rota
    `/providers/fetch` do `mai-api`) deixam de fora todo provedor com política
    (`lookup::takes_full_metadata`). Um plugin só entra por `search_catalogs`, que aplica PLG-4 e PLG-8.
  - `STRICT_HOSTS` perde `api.openalex.org`: só o `PluginHttp` do OpenAlex chega lá.
    `HttpRetryConfig.hosts` fica `pub(crate)`, e `PluginHttp::new` recusa host inválido também em
    release (`assert!`).
  - `registry()` valida uma vez por processo (`LazyLock`) e devolve `&'static`.
  - A parada antecipada da fase por identificador só é conferida depois de um pedido.
  - O teste de caracterização usa a política do OpenAlex como literal; `mai-providers` fixa o mesmo
    valor no descritor (`openalex_policy_is_pinned`).
  - O teste de texto percorre as subpastas de `plugins/`, só aceita `.rs` e recusa também `#[path`,
    `macro_rules!` e apelidos de `std`/`crate`. Não vê o que macros de outros crates geram nem o código
    de dependências; isso fecha com o D6.
- **Pisos:** os testes novos não sobem `verify-floors.json` (§7); pendência com o Development Lead.
