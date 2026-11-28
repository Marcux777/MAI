from __future__ import annotations

from PySide6.QtCore import QAbstractTableModel, QModelIndex, Qt

from .services import BookRow

HEADERS = ["Título", "Autores", "Ano", "Págs.", "Idioma", "Tags", "Formato", "Arquivo"]

# Roles para os delegates (grade/tabela) lerem sem acoplar à posição da coluna.
EditionIdRole = int(Qt.ItemDataRole.UserRole) + 10
BookRole = int(Qt.ItemDataRole.UserRole) + 11


class LibraryTableModel(QAbstractTableModel):
    def __init__(self, rows: list[BookRow] | None = None) -> None:
        super().__init__()
        self._rows = rows or []
        self._sort_column: int | None = None
        self._sort_order = Qt.SortOrder.AscendingOrder

    def set_rows(self, rows: list[BookRow]) -> None:
        self.beginResetModel()
        self._rows = rows
        if self._sort_column is not None:
            self._sort_rows(self._sort_column, self._sort_order)
        self.endResetModel()

    def clear_sort(self) -> None:
        self._sort_column = None

    def rows(self) -> list[BookRow]:
        return self._rows

    def rowCount(self, parent: QModelIndex | None = None) -> int:  # type: ignore[override]
        if parent is not None and parent.isValid():
            return 0
        return len(self._rows)

    def columnCount(self, parent: QModelIndex | None = None) -> int:  # type: ignore[override]
        if parent is not None and parent.isValid():
            return 0
        return len(HEADERS)

    def data(self, index: QModelIndex, role: int = Qt.DisplayRole):  # type: ignore[override]
        if not index.isValid():
            return None
        book = self._rows[index.row()]
        if role == EditionIdRole:
            return int(book.edition_id)
        if role == BookRole:
            return book
        if role == Qt.ItemDataRole.TextAlignmentRole and index.column() in (2, 3):
            return int(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        if role not in (Qt.DisplayRole, Qt.ToolTipRole):
            return None
        col = index.column()
        mapping = {
            0: book.title,
            1: book.authors,
            2: book.year or "",
            3: book.pages or "",
            4: (book.language or "").upper(),
            5: book.tags,
            6: (book.fmt or "").upper(),
            7: book.file_path or "",
        }
        return mapping.get(col, "")

    def headerData(self, section: int, orientation: Qt.Orientation, role: int = Qt.DisplayRole):  # type: ignore[override]
        if role != Qt.DisplayRole:
            return None
        if orientation == Qt.Horizontal:
            return HEADERS[section]
        return section + 1

    def book_at(self, row: int) -> BookRow | None:
        if 0 <= row < len(self._rows):
            return self._rows[row]
        return None

    def row_of(self, edition_id: int) -> int:
        for i, book in enumerate(self._rows):
            if int(book.edition_id) == int(edition_id):
                return i
        return -1

    def _sort_rows(self, column: int, order: Qt.SortOrder) -> None:
        reverse = order == Qt.SortOrder.DescendingOrder

        def key(row: BookRow):
            if column == 2:
                value = row.year if row.year is not None else 0
                return (row.year is None, -value if reverse else value)
            if column == 3:
                value = row.pages if row.pages is not None else 0
                return (row.pages is None, -value if reverse else value)
            if column == 0:
                return (row.title or "").casefold()
            if column == 1:
                return (row.authors or "").casefold()
            if column == 4:
                return (row.language or "").casefold()
            if column == 5:
                return (row.tags or "").casefold()
            if column == 6:
                return (row.fmt or "").casefold()
            if column == 7:
                return (row.file_path or "").casefold()
            return ""

        if column in {2, 3}:
            self._rows.sort(key=key)
        else:
            self._rows.sort(key=key, reverse=reverse)

    def sort(self, column: int, order: Qt.SortOrder = Qt.AscendingOrder) -> None:  # type: ignore[override]
        self._sort_column = column
        self._sort_order = order
        if not self._rows:
            return
        self.layoutAboutToBeChanged.emit()
        persistent = self.persistentIndexList()
        old_books = [self._rows[idx.row()] for idx in persistent]
        self._sort_rows(column, order)
        new_pos = {id(book): i for i, book in enumerate(self._rows)}
        self.changePersistentIndexList(
            persistent,
            [self.index(new_pos[id(b)], idx.column()) for b, idx in zip(old_books, persistent)],
        )
        self.layoutChanged.emit()
