# Changelog

Todas as mudanças relevantes serão documentadas neste arquivo.

O formato segue [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
e este projeto adota [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Interface gráfica em GTK4 (etapa 1): escolha do acervo, Início, Biblioteca, Ficha do livro, Descobrir, Desafios,
  Estatísticas e Dados, em claro e escuro; busca, nota, lido/não lido, importação por cópia e abrir arquivo.
- Atualização ao abrir: a MAI busca uma versão nova no GitHub e mostra um cartão no canto inferior esquerdo, com as
  novidades, "Baixar e instalar", "Agora não" e "Pular esta versão". O manifesto é assinado (Ed25519) e a troca do
  executável é atômica, com prova de carga e a versão anterior guardada ao lado. Dados > "Buscar atualizações ao abrir"
  desliga a busca. Só as versões publicadas buscam e instalam; o GitHub vê o endereço IP.
- Publicação em três jobs (build, sign, publish) com o manifesto assinado em um ambiente protegido.

### Removed
- Todo o código Python: backend antigo, interface Qt, testes Python, empacotamento, Docker e Makefile. O projeto fica
  sem interface gráfica até a interface em Rust.

## [0.1.0] - 2025-12-13

### Added
- Release inicial (MVP).
