# Base container for MAI local-first library manager
FROM python:3.11-slim AS base

ENV APP_HOME=/app \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    PIP_NO_CACHE_DIR=1

WORKDIR ${APP_HOME}

# System deps for Pillow/PyMuPDF/watchdog and Qt (PySide6)
RUN apt-get update && \
    apt-get install -y --no-install-recommends \
        build-essential \
        git \
        libjpeg62-turbo-dev \
        zlib1g-dev \
	        libopenjp2-7 \
	        libtiff6 \
	        libfreetype6 \
	        liblcms2-2 \
        libwebp-dev \
        libharfbuzz0b \
        libfribidi0 \
        poppler-utils \
        tesseract-ocr \
        tesseract-ocr-eng \
        tesseract-ocr-por \
        libdbus-1-3 \
        libegl1 \
        libgl1 \
        libice6 \
        libsm6 \
        libx11-6 \
        libxext6 \
        libxfixes3 \
        libxi6 \
        libxinerama1 \
        libxkbcommon0 \
        libxkbcommon-x11-0 \
        libxrandr2 \
        libxrender1 \
        libxcb1 \
        libxcb-cursor0 \
        libxcb-icccm4 \
        libxcb-image0 \
        libxcb-keysyms1 \
        libxcb-randr0 \
	        libxcb-render-util0 \
	        libxcb-shape0 \
	        libxcb-xfixes0 \
	        libxcb-xinerama0 \
	    && apt-get clean && rm -rf /var/lib/apt/lists/*

# Usuário não-root (UID/GID configuráveis para casar com o dono de ./var no host
# e evitar arquivos root-owned em var/data).
ARG UID=1000
ARG GID=1000
RUN groupadd --gid ${GID} mai && \
    useradd --uid ${UID} --gid ${GID} --create-home --shell /usr/sbin/nologin mai && \
    mkdir -p ${APP_HOME}/var/data ${APP_HOME}/var/uploads && \
    chown -R mai:mai ${APP_HOME}

COPY --chown=mai:mai . ${APP_HOME}

# Instalação editável: permite montar ./src por cima (docker-compose.dev.yml) sem rebuild.
RUN pip install --upgrade pip && \
    pip install -e .

USER mai

ENV MAI_DB_PATH=/app/var/data/mai.db \
    MAI_API_HOST=0.0.0.0 \
    MAI_API_PORT=8000


# ---- Alvo de testes: `make test` (docker build --target test .) ----
FROM base AS test
USER root
RUN pip install -e ".[dev]"
USER mai
CMD ["pytest", "-q"]


# ---- Alvo final (padrão do `docker build .`): API / Qt ----
FROM base AS runtime
EXPOSE 8000
HEALTHCHECK --interval=15s --timeout=5s --start-period=20s --retries=3 \
    CMD python -c "import urllib.request,sys; sys.exit(0 if urllib.request.urlopen('http://127.0.0.1:8000/health', timeout=3).status == 200 else 1)"
CMD ["mai-api"]
