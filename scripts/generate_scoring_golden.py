#!/usr/bin/env python3
"""Gera tests/fixtures/scoring_golden.json a partir do rapidfuzz 3.14.6 e pipeline Python."""

from __future__ import annotations

import json
from pathlib import Path

from rapidfuzz import fuzz

from mai.ingest.pipeline import normalize, score_candidate
from mai.ingest.types import Candidate, LocalMetadata

REPO_ROOT = Path(__file__).resolve().parents[1]
OUTPUT_PATH = REPO_ROOT / "tests" / "fixtures" / "scoring_golden.json"


def _fuzz_pairs() -> list[tuple[str, str]]:
    base_pairs = [
        ("", ""),
        ("", "Dune"),
        ("Dune", ""),
        ("Dune", "Dune"),
        ("Dune", "dune"),
        ("Machado de Assis", "machado de assis"),
        ("José Saramago", "Jose Saramago"),
        ("Dom Casmurro", "Dom Casmurro (Edição Especial)"),
        ("The Pragmatic Programmer", "Pragmatic Programmer, The"),
        ("Designing Data-Intensive Applications", "Designing Data Intensive Applications"),
        ("Compilers: Principles, Techniques, and Tools", "Compilers Principles Techniques and Tools"),
        ("Alfred V. Aho", "Aho, Alfred V."),
        ("Jeffrey D. Ullman, Alfred V. Aho", "Alfred V. Aho Jeffrey D. Ullman"),
        ("Clean Code", "Clean Coder"),
        ("Clean Code", "The Clean Code Handbook"),
        ("Introduction to Algorithms", "Algorithms Introduction"),
        ("Python", "Rust"),
        ("a", "a"),
        ("a", "b"),
        ("ab", "ba"),
        ("abc", "cab"),
        ("ab acb", "abc ba ba"),
        ("ba ba abc", "ab acb"),
        ("foo bar bar", "bar foo baz"),
        ("alpha beta gamma", "gamma beta alpha"),
        ("1984", "Nineteen Eighty-Four"),
        ("C++ Primer", "C++ Primer Plus"),
        ("O Senhor dos Anéis", "O Senhor dos Aneis: A Sociedade do Anel"),
        ("A Guerra dos Tronos", "Guerra dos Tronos"),
        ("Harry Potter e a Pedra Filosofal", "Harry Potter and the Philosopher's Stone"),
        ("Foundation", "Foundation and Empire"),
        ("Neuromancer", "Count Zero"),
        ("Pattern Recognition and Machine Learning", "Machine Learning and Pattern Recognition"),
        ("Deep Learning", "Deep Learning with Python"),
        ("Effective Rust", "Effective Modern C++"),
        ("Programming Rust", "The Rust Programming Language"),
        ("Structure and Interpretation of Computer Programs", "SICP"),
        ("Gödel, Escher, Bach", "Godel Escher Bach: an Eternal Golden Braid"),
        ("Café com Deus Pai", "Cafe com Deus Pai"),
        ("Dracula", "Drácula"),
    ]

    # Equal-length pairs and repeated-token cases (covering partial_ratio symmetry)
    equal_len_pairs = [
        ("abcdef", "defabc"),
        ("abcdef", "fbcdea"),
        ("xyzwvu", "wvuzyx"),
        ("book a", "a book"),
        ("rust v", "v rust"),
        ("123456", "456123"),
        ("aaabbb", "bbbaaa"),
        ("ab cd ef", "ef cd ab"),
        ("uno dos tres", "tres dos uno"),
        ("alpha omega!", "omega alpha?"),
        ("Dune Messiah", "Messiah Dune"),
        ("Código Limpo", "Limpo Código"),
        ("Monte Cristo", "Cristo Monte"),
        ("foo foo bar", "bar foo baz"),
        ("ab c d e fg", "gf e d c ba"),
    ]

    # Additional varied pairs so total >= 115
    extra_pairs = []
    titles = [
        "Distributed Systems",
        "Operating Systems",
        "Database Internals",
        "Computer Networks",
        "Artificial Intelligence",
        "Software Engineering",
        "Domain Driven Design",
        "Refactoring",
        "Test Driven Development",
        "Site Reliability Engineering",
    ]
    for i, t in enumerate(titles):
        extra_pairs.append((t, t.lower()))
        extra_pairs.append((t, f"{t} 2nd Edition"))
        extra_pairs.append((t, titles[(i + 1) % len(titles)]))
        extra_pairs.append((f"Author {i}", f"Author {i} Jr."))
        extra_pairs.append((f"Vol {i}: {t}", f"{t} Vol {i}"))

    # Deduplicate preserving order
    seen: set[tuple[str, str]] = set()
    out: list[tuple[str, str]] = []
    for pair in [*base_pairs, *equal_len_pairs, *extra_pairs]:
        if pair not in seen:
            seen.add(pair)
            out.append(pair)
    return out


def _candidate_cases() -> list[dict]:
    specs = [
        (
            "exact_isbn_match",
            LocalMetadata(title="Other", authors=["Unknown"], identifiers=["0441569595"], year=1980, language="pt"),
            Candidate(source="ol", title="Neuromancer", authors=["William Gibson"], year=1984, publisher="Ace", language="en", ids={"ISBN13": "9780441569595"}, cover_url=None, payload={}),
        ),
        (
            "case_sensitive_author_near_0_85",
            LocalMetadata(title="Dom Casmurro", authors=["Machado de Assis"], identifiers=[], year=1899, language="pt"),
            Candidate(source="ol", title="Dom Casmurro", authors=["machado de assis"], year=1900, publisher="Garnier", language="PT", ids={}, cover_url=None, payload={}),
        ),
        (
            "borderline_review_queue",
            LocalMetadata(title="Dune Messiah", authors=["Frank Herbert"], identifiers=[], year=1969, language="en"),
            Candidate(source="gb", title="Dune", authors=["Frank Herbert"], year=1965, publisher=None, language="en", ids={}, cover_url=None, payload={}),
        ),
        (
            "repeated_tokens_normalized_wratio",
            LocalMetadata(title="ab acb", authors=["Alice Smith"], identifiers=[], year=2020, language="en"),
            Candidate(source="bb", title="abc ba ba", authors=["Alice Smith"], year=2020, publisher="Pub", language="en", ids={}, cover_url=None, payload={}),
        ),
    ]
    out = []
    for name, local, cand in specs:
        res = score_candidate(local, cand)
        out.append(
            {
                "name": name,
                "local": {
                    "title": local.title,
                    "authors": local.authors,
                    "identifiers": local.identifiers,
                    "year": local.year,
                    "language": local.language,
                },
                "candidate": {
                    "source": cand.source,
                    "title": cand.title,
                    "authors": cand.authors,
                    "ids": cand.ids,
                    "year": cand.year,
                    "language": cand.language,
                    "publisher": cand.publisher,
                },
                "expected": {
                    "score": res["score"],
                    "title_sim": res["title_sim"],
                    "author_sim": res["author_sim"],
                },
            }
        )
    return out


def main() -> None:
    fuzz_cases = []
    for a, b in _fuzz_pairs():
        na, nb = normalize(a), normalize(b)
        fuzz_cases.append(
            {
                "a": a,
                "b": b,
                "norm_a": na,
                "norm_b": nb,
                "ratio": fuzz.ratio(a, b) / 100.0,
                "partial_ratio": fuzz.partial_ratio(a, b) / 100.0,
                "token_sort_ratio": fuzz.token_sort_ratio(a, b) / 100.0,
                "wratio": fuzz.WRatio(a, b) / 100.0,
                "norm_wratio": fuzz.WRatio(na, nb) / 100.0,
            }
        )

    payload = {
        "fuzz_cases": fuzz_cases,
        "candidate_cases": _candidate_cases(),
    }
    OUTPUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT_PATH.write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Generated {len(fuzz_cases)} fuzz cases and {len(payload['candidate_cases'])} candidate cases -> {OUTPUT_PATH}")


if __name__ == "__main__":
    main()
