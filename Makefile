.DEFAULT_GOAL := help

COMPOSE ?= docker compose
export MAI_UID ?= $(shell id -u)
export MAI_GID ?= $(shell id -g)

HOST_HOME ?= $(shell sh -c 'if [ -n "$$SUDO_USER" ]; then eval echo "~$$SUDO_USER"; else echo "$$HOME"; fi')
COMPOSE_ENV = HOME="$(HOST_HOME)"

.PHONY: help up up-d down logs ps build qt qt-d test shell local setup package install-local

help:
	@printf "%s\n" "MAI (Docker) - comandos rapidos:"
	@printf "%s\n" ""
	@printf "%s\n" "  make up            - sobe a API (foreground)"
	@printf "%s\n" "  make up-d          - sobe a API (background)"
	@printf "%s\n" "  make local         - app desktop Qt nativo (sobe a API local sozinho)"
	@printf "%s\n" "  make package       - gera executavel desktop em dist/mai-qt/mai-qt (PyInstaller)"
	@printf "%s\n" "  make install-local - instala o executavel em ~/.local/opt/mai e atalho desktop"
	@printf "%s\n" "  make test          - roda pytest em container"
	@printf "%s\n" "  make shell         - shell no container da API"
	@printf "%s\n" "  make qt            - sobe API + app Qt (Linux/X11)"
	@printf "%s\n" "  make qt-d          - idem (background)"
	@printf "%s\n" "  make logs          - logs do compose"
	@printf "%s\n" "  make ps            - status dos containers"
	@printf "%s\n" "  make down          - para e remove containers"
	@printf "%s\n" ""
	@printf "%s\n" "Dica: sobrescreva COMPOSE se preciso (ex.: COMPOSE=docker-compose)."

up:
	@mkdir -p var/data var/uploads
	$(COMPOSE_ENV) $(COMPOSE) up --build

up-d:
	@mkdir -p var/data var/uploads
	$(COMPOSE_ENV) $(COMPOSE) up --build -d

qt:
	@mkdir -p var/data var/uploads
	@if command -v xhost >/dev/null 2>&1; then xhost +local: >/dev/null 2>&1 || true; fi
	$(COMPOSE_ENV) $(COMPOSE) --profile qt up --build

qt-d:
	@mkdir -p var/data var/uploads
	@if command -v xhost >/dev/null 2>&1; then xhost +local: >/dev/null 2>&1 || true; fi
	$(COMPOSE_ENV) $(COMPOSE) --profile qt up --build -d

build:
	$(COMPOSE_ENV) $(COMPOSE) build

logs:
	$(COMPOSE_ENV) $(COMPOSE) logs -f --tail=200

ps:
	$(COMPOSE_ENV) $(COMPOSE) ps -a

down:
	$(COMPOSE_ENV) $(COMPOSE) down

test:
	@mkdir -p var/data var/uploads
	$(COMPOSE_ENV) $(COMPOSE) --profile test run --rm --build test

shell:
	$(COMPOSE_ENV) $(COMPOSE) run --rm --no-deps api bash

# Ambiente nativo (sem Docker): cria .venv se preciso e abre o app Qt.
# O app inicia a API local por conta própria e usa var/data/mai.db.
setup: .venv/.installed

.venv/.installed: pyproject.toml
	@test -d .venv || python3 -m venv .venv
	@.venv/bin/pip install -q -e ".[dev]"
	@touch .venv/.installed

local: setup
	@mkdir -p var/data var/uploads
	.venv/bin/mai-qt

package:
	./scripts/build_executable.sh

install-local: package
	@mkdir -p "$(HOME)/.local/opt/mai" "$(HOME)/.local/bin" "$(HOME)/.local/share/applications"
	@rm -rf "$(HOME)/.local/opt/mai/_internal" "$(HOME)/.local/opt/mai/mai-qt"
	@cp -a dist/mai-qt/. "$(HOME)/.local/opt/mai/"
	@cp -f packaging/mai.svg "$(HOME)/.local/opt/mai/mai.svg"
	@ln -sf "$(HOME)/.local/opt/mai/mai-qt" "$(HOME)/.local/bin/mai-qt"
	@if [ ! -e "$(HOME)/.local/bin/mai" ] && ! command -v mai >/dev/null 2>&1; then \
		ln -s "$(HOME)/.local/opt/mai/mai-qt" "$(HOME)/.local/bin/mai"; \
	fi
	@printf '%s\n' \
		'[Desktop Entry]' \
		'Version=1.0' \
		'Type=Application' \
		'Name=MAI' \
		'GenericName=Gerenciador de Livros' \
		'Comment=Catálogo local-first de livros (EPUB/PDF/MOBI)' \
		"Exec=$(HOME)/.local/bin/mai-qt" \
		"Icon=$(HOME)/.local/opt/mai/mai.svg" \
		'Terminal=false' \
		'Categories=Office;' \
		'StartupWMClass=mai-qt' \
		> "$(HOME)/.local/share/applications/mai.desktop"
	@if command -v desktop-file-validate >/dev/null 2>&1; then \
		desktop-file-validate "$(HOME)/.local/share/applications/mai.desktop"; \
	fi
