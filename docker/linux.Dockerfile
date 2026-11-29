# Ambiente Linux da MAI: o mesmo da CI (Ubuntu 24.04, GTK4, Poppler, bash como sh).
# Uso: scripts/docker-dev (não copia o repositório; ele entra montado em /work, só para leitura).
FROM ubuntu:24.04@sha256:008173c23f95b170204355c12626cb5a965d779a7e1283b09e9cffbb1bf33ca3

ARG RUST_TOOLCHAIN=1.98.1
ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_INIT_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
# /usr/bin vem antes de /cargo/bin (volume gravável): nada gravado no cache substitui ferramenta do sistema.
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rustup \
    CARGO_HOME=/cargo \
    CARGO_TARGET_DIR=/target \
    PATH=/opt/cargo-bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/cargo/bin

# O dpkg-query deixa no log da construção a versão de cada pacote instalado.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git jq gcc libc6-dev pkg-config \
      libgtk-4-dev libgtk-4-bin poppler-utils \
 && dpkg-query -W \
 && rm -rf /var/lib/apt/lists/* \
 # Os testes criam auxiliares em "#!/bin/sh" e contam descritores; o dash guarda um a mais (ver ci.yml).
 && ln -sf bash /bin/sh

# Toolchain fixa do rust-toolchain.toml, instalada fora do CARGO_HOME (que é volume).
RUN curl --proto '=https' --tlsv1.2 -sSf -o /tmp/rustup-init \
      "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init" \
 && echo "${RUSTUP_INIT_SHA256}  /tmp/rustup-init" | sha256sum -c - \
 && chmod 0755 /tmp/rustup-init \
 && CARGO_HOME=/opt/cargo-home /tmp/rustup-init -y --no-modify-path --profile minimal \
      --default-toolchain "$RUST_TOOLCHAIN" --component clippy,rustfmt \
 && mkdir -p /opt/cargo-bin && cp -a /opt/cargo-home/bin/. /opt/cargo-bin/ && rm -rf /opt/cargo-home /tmp/rustup-init \
 # Volumes nomeados herdam estas permissões: o usuário do host (MAI_UID) consegue gravar.
 && mkdir -p /cargo /target && chmod 0777 /cargo /target \
 && chmod -R a+rX /opt/rustup

COPY --chmod=0755 linux-entrypoint.sh /usr/local/bin/mai-entrypoint
ENTRYPOINT ["/usr/local/bin/mai-entrypoint"]
WORKDIR /work
