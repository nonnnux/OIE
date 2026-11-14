#!/usr/bin/env python3
"""CC0 authored fixture notation; labels do not call or copy the extractor output."""
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "crates/oie/tests/fixtures/semantic"


def annotated(text):
    mentions, parts, previous = [], [], 0
    length = 0
    for match in re.finditer(r"\[\[(.*?)~(.*?)~(.*?)\]\]", text):
        prefix = text[previous:match.start()]
        parts.extend([prefix, match[1]])
        length += len(prefix.encode())
        mentions.append(dict(start=length, end=length + len(match[1].encode()),
                             text=match[1], category=match[2], entity=None if match[3] == "?" else match[3]))
        length += len(match[1].encode())
        previous = match.end()
    parts.append(text[previous:])
    return "".join(parts), mentions


def claim(label):
    subject, predicate, obj, polarity, modality, attribution, scope = label.split("|")
    return dict(subject=int(subject), predicate=predicate, object=obj, polarity=polarity == "+",
                modality_stack=modality.split("/"), attribution=None if attribution == "-" else int(attribution),
                scope=scope)


def write(partition):
    cases = []
    for line in (DATA / f"{partition}.tsv").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        columns = line.split("\t")
        assert len(columns) == 7, (columns[0], len(columns))
        key, family, markup, labels, comparison, relation, critical = columns
        text, mentions = annotated(markup)
        right, right_mentions = annotated(comparison) if comparison != "-" else (None, [])
        cases.append(dict(id=key, partition=partition, family=family, text=text, mentions=mentions,
                          claims=[claim(v) for v in labels.split(";;")] if labels != "-" else [],
                          comparison=right, comparison_mentions=right_mentions,
                          relation=None if relation == "-" else relation, critical=critical == "yes",
                          synthetic=True, annotation_provenance="assistant_authored_not_human_verified"))
    assert len({c["id"] for c in cases}) == len(cases)
    assert len({c["text"] for c in cases}) == len(cases), "no repeated quality cases"
    payload = "".join(json.dumps(c, ensure_ascii=False, separators=(",", ":")) + "\n" for c in cases).encode()
    path = DATA / f"{partition}.jsonl"
    path.write_bytes(payload)
    return dict(file=str(path.relative_to(ROOT)), cases=len(cases), sha256=hashlib.sha256(payload).hexdigest())


if __name__ == "__main__":
    import sys
    print(json.dumps(write(sys.argv[1]), indent=2))
