from __future__ import annotations

import dataclasses
import hashlib
import json
from pathlib import Path
from typing import Any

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


def main() -> None:
    repo_root = Path(__file__).resolve().parents[1]
    beta_pack = repo_root / "beta_pack"
    out_path = repo_root / "tests" / "fixtures" / "beta_pack_extract_baseline.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)

    files = sorted(p for p in beta_pack.rglob("*") if p.is_file())
    entries = []
    for path in files:
        rel = path.relative_to(repo_root).as_posix()
        sha256 = _compute_sha256(path)
        meta = extract_metadata(path)
        entries.append(
            {
                "path": rel,
                "size_bytes": path.stat().st_size,
                "sha256": sha256,
                "metadata": _serialize(meta),
            }
        )

    payload = {
        "schema_version": 1,
        "count": len(entries),
        "entries": entries,
    }
    out_path.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote {len(entries)} entries to {out_path}")


if __name__ == "__main__":
    main()
