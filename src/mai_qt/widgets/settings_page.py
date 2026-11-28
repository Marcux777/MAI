from __future__ import annotations

from urllib.parse import urlparse

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QCheckBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from mai.core.config import get_settings

from ..backend_runner import default_api_url


class SettingsPage(QWidget):
    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.cfg = get_settings()
        self._build_ui()

    def _build_ui(self) -> None:
        layout = QHBoxLayout(self)

        self.nav = QListWidget()
        self.nav.setFixedWidth(200)
        self.nav.setSpacing(4)
        layout.addWidget(self.nav)

        self.stack = QStackedWidget()
        layout.addWidget(self.stack, 1)

        sections = [
            ("Geral", self._section_general()),
            ("Biblioteca", self._section_library()),
            ("Metadados", self._section_metadata()),
            ("OCR", self._section_ocr()),
            ("Organizador", self._section_organizer()),
            ("Interface", self._section_ui()),
            ("API/OPDS", self._section_api()),
            ("Backup", self._section_backup()),
        ]

        for title, widget in sections:
            self.nav.addItem(title)
            self.stack.addWidget(widget)

        self.nav.currentRowChanged.connect(self.stack.setCurrentIndex)  # type: ignore[attr-defined]
        if self.nav.count() > 0:
            self.nav.setCurrentRow(0)

    def _section_general(self) -> QWidget:
        return self._build_form_section(
            "Preferências gerais",
            "Ajustes básicos do aplicativo.",
            [
                ("Idioma", self._disabled_input("pt-BR")),
                ("Tema", self._disabled_input(str(self.cfg.qt_theme or "padrão do sistema"))),
                ("Banco de dados", self._disabled_input(str(self.cfg.db_path.resolve()))),
                ("Pasta de uploads", self._disabled_input(str(self.cfg.upload_dir.resolve()))),
            ],
        )

    def _section_library(self) -> QWidget:
        return self._build_form_section(
            "Biblioteca",
            "Pastas monitoradas e comportamento do watcher.",
            [
                ("Pastas", self._disabled_input("; ".join(str(p) for p in self.cfg.watch_paths) or "(nenhuma — defina MAI_WATCH_PATHS)")),
                ("Watcher", self._disabled_checkbox(bool(self.cfg.watch_paths))),
            ],
        )

    def _section_metadata(self) -> QWidget:
        return self._build_form_section(
            "Metadados",
            "Preferências de provedores e enriquecimento.",
            [
                ("Providers", self._disabled_input("Open Library, Google Books" + (" (chave Google configurada)" if self.cfg.google_books_key else ""))),
                ("Timeout (s)", self._disabled_input(str(self.cfg.provider_timeout))),
            ],
        )

    def _section_ocr(self) -> QWidget:
        return self._build_form_section(
            "OCR",
            "Extração de texto para PDFs escaneados.",
            [
                ("Ativo", self._disabled_checkbox(self.cfg.pdf_ocr_enabled)),
                ("Idioma", self._disabled_input(self.cfg.pdf_ocr_lang)),
                ("Máx. páginas", self._disabled_input(str(self.cfg.pdf_ocr_max_pages))),
            ],
        )

    def _section_organizer(self) -> QWidget:
        return self._build_form_section(
            "Organizador",
            "Template e destino para reorganização dos arquivos.",
            [
                ("Template", self._disabled_input(self.cfg.organizer_template)),
            ],
        )

    def _section_ui(self) -> QWidget:
        return self._build_form_section(
            "Interface",
            "Aparência e densidade de informação.",
            [
                ("Tema", self._disabled_input(str(self.cfg.qt_theme or "padrão do sistema"))),
            ],
        )

    def _section_api(self) -> QWidget:
        api_url = default_api_url()
        return self._build_form_section(
            "API/OPDS",
            "Configurações de acesso local e feeds.",
            [
                ("URL da API", self._disabled_input(api_url)),
                ("Porta", self._disabled_input(str(urlparse(api_url).port or self.cfg.api_port))),
                ("OPDS", self._disabled_input("/opds (na API)")),
            ],
        )

    def _section_backup(self) -> QWidget:
        return self._build_form_section(
            "Backup",
            "Exportação e cópias de segurança.",
            [
                ("Banco a copiar", self._disabled_input(str(self.cfg.db_path.resolve()))),
            ],
        )

    def _build_form_section(
        self,
        title: str,
        subtitle: str,
        fields: list[tuple[str, QWidget]],
    ) -> QWidget:
        widget = QWidget()
        layout = QVBoxLayout(widget)

        header = QLabel(f"<h2>{title}</h2><p>{subtitle}</p>")
        header.setTextFormat(Qt.TextFormat.RichText)
        layout.addWidget(header)

        form_box = QGroupBox("Configurações")
        form_layout = QFormLayout(form_box)
        for label, field in fields:
            form_layout.addRow(label, field)
        layout.addWidget(form_box)

        note = QLabel("Valores atuais (somente leitura). Para alterar, edite o arquivo .env ou as variáveis MAI_* e reinicie o app.")
        note.setWordWrap(True)
        layout.addWidget(note)
        layout.addStretch(1)
        return widget

    @staticmethod
    def _disabled_input(text: str) -> QLineEdit:
        field = QLineEdit(text)
        field.setReadOnly(True)
        field.setCursorPosition(0)
        return field

    @staticmethod
    def _disabled_checkbox(checked: bool) -> QCheckBox:
        field = QCheckBox()
        field.setChecked(checked)
        field.setEnabled(False)
        return field
