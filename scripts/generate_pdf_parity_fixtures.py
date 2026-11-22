from __future__ import annotations

import dataclasses
import hashlib
import json
from pathlib import Path
from typing import Any

import fitz

from mai.ingest.extractors import extract_metadata


def _compute_sha256(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def _serialize(value: Any) -> Any:
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {k: _serialize(v) for k, v in dataclasses.asdict(value).items()}
    if isinstance(value, Path):
        return value.as_posix()
    if isinstance(value, list):
        return [_serialize(v) for v in value]
    if isinstance(value, dict):
        return {str(k): _serialize(v) for k, v in value.items()}
    return value


def _create_pdf(path: Path, text: str, metadata: dict[str, str] | None = None) -> None:
    doc = fitz.open()
    page = doc.new_page()
    page.insert_text((72, 72), text)
    if metadata is not None:
        doc.set_metadata(metadata)
    doc.save(path, garbage=0, deflate=True)
    doc.close()


def main() -> None:
    repo_root = Path(__file__).resolve().parents[1]
    out_dir = repo_root / "tests" / "fixtures" / "pdf_parity"
    out_dir.mkdir(parents=True, exist_ok=True)
    baseline_path = repo_root / "tests" / "fixtures" / "pdf_parity_baseline.json"

    specs = [
        (
            "Ullman, Jeffrey D.pdf",
            (
                "Compiladores\n"
                "2a edição\n"
                "Princípios, técnicas e ferramentas\n"
                "Alfred V. Aho      Monica S. Lam      Ravi Sethi     Jeffrey D. Ullman\n"
            ),
            {"title": "Iniciais_AHO.qxd", "author": "erj"},
        ),
        (
            "acentos.pdf",
            (
                "Introdução à Programação\n"
                "Conceitos básicos e avançados\n"
                "Maria da Silva      João Pereira\n"
            ),
            {},
        ),
        (
            "isbn.pdf",
            (
                "Livro de Teste ISBN13\n"
                "Subtítulo de Exemplo\n"
                "ISBN: 9780306406157\n"
            ),
            {},
        ),
        (
            "isbn10.pdf",
            (
                "Livro de Teste ISBN10\n"
                "ISBN-10: 0441569595\n"
            ),
            {},
        ),
    ]

    entries = []
    for filename, text, metadata in specs:
        pdf_path = out_dir / filename
        _create_pdf(pdf_path, text, metadata=metadata)
        meta = extract_metadata(pdf_path)
        entries.append(
            {
                "path": pdf_path.relative_to(repo_root).as_posix(),
                "sha256": _compute_sha256(pdf_path),
                "metadata": _serialize(meta),
            }
        )

    payload = {
        "schema_version": 1,
        "count": len(entries),
        "entries": entries,
    }
    baseline_path.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote {len(entries)} PDF parity entries to {baseline_path}")


if __name__ == "__main__":
    main()
