#!/usr/bin/env python3
"""Descriptive fixed-corpus metrics. No training, network, or human-gold claim."""
import argparse
from collections import Counter, defaultdict
from datetime import date, timedelta
import hashlib
import json
import math
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def ratio(n, d):
    return {"numerator": n, "denominator": d, "value": n / d if d else None}


def prf(tp, fp, fn):
    return {"tp": tp, "fp": fp, "fn": fn, "precision": ratio(tp, tp + fp),
            "recall": ratio(tp, tp + fn), "f1": ratio(2 * tp, 2 * tp + fp + fn)}


def wilson_lower(n, d):
    if not d:
        return None
    z = 1.959963984540054
    p = n/d
    return (p+z*z/(2*d)-z*math.sqrt(p*(1-p)/d+z*z/(4*d*d)))/(1+z*z/d)


def span(m):
    return m["start"], m["end"]


def predicted_claim(c, result):
    mentions = {m["local_id"]: m for m in result["mentions"]}
    def term(key):
        return span(mentions[key]["span"]) if key else None
    return dict(subject=term(c["subject"]), predicate=c["predicate"],
                object=term(c["object"]) if c["object"] else c["literal"],
                polarity=c["polarity"], modality_stack=c["modality_stack"],
                attribution=term(c["attribution"]),
                scope={k: c["scope"][k] for k in ["event_time", "valid_from", "valid_to", "prospective"]},
                evidence=(c["span"]["start"], c["span"]["end"]))


def gold_claim(c, case):
    obj = c["object"]
    if obj.startswith("m"):
        obj = span(case["mentions"][int(obj[1:])])
    else:
        _, value, unit, canonical_value, canonical_unit, context = obj.split(":")
        obj = dict(value=value, unit=unit, canonical_value=None if canonical_value == "-" else canonical_value,
                   canonical_unit=None if canonical_unit == "-" else canonical_unit, context=context)
    scope = dict(event_time=None, valid_from=None, valid_to=None,
                 prospective=c["modality_stack"][-1] in ["intention", "possibility"])
    if c["scope"] != "-":
        label = c["scope"]
        start = date.fromisoformat(label[1:] if label[0] == "D" else label[1:] + "-01-01")
        end = start + timedelta(days=1) if label[0] == "D" else date(start.year + 1, 1, 1)
        scope["valid_from"], scope["valid_to"] = (str(d) + "T00:00:00Z" for d in (start, end))
        if label[0] == "D":
            scope["event_time"] = scope["valid_from"]
    return dict(subject=span(case["mentions"][c["subject"]]), predicate=c["predicate"], object=obj,
                polarity=c["polarity"], modality_stack=c["modality_stack"],
                attribution=span(case["mentions"][c["attribution"]]) if c["attribution"] is not None else None,
                scope=scope, evidence=(0, len(case["text"].encode())))


def evaluate(cases, outputs, strategy):
    counts = Counter()
    categories = defaultdict(Counter)
    components = Counter()
    errors, links = [], []
    for case, output in zip(cases, outputs, strict=True):
        assert case["id"] == output["id"]
        result = output[strategy]
        gs = {span(m) for m in case["mentions"]}
        ps = {span(m["span"]) for m in result["mentions"]}
        counts.update(span_tp=len(gs & ps), span_fp=len(ps - gs), span_fn=len(gs - ps))
        gt = {(span(m), m["category"]) for m in case["mentions"]}
        pt = {(span(m["span"]), c) for m in result["mentions"] for c in m["categories"]}
        for key in gt | pt:
            categories[key[1]]["tp" if key in gt and key in pt else "fp" if key in pt else "fn"] += 1
        guesses = {}
        for m in result["mentions"]:
            choices = [c for c in result["candidates"] if c["mention_id"] == m["local_id"] and c["state"] == "candidate"]
            if len(choices) == 1:
                identity = choices[0]["identifier"]
                if identity:
                    guesses[span(m["span"])] = identity["value"]
        counts["link_attempts"] += len(guesses)
        counts["mentions"] += len(gs)
        counts["gold_links"] += sum(m["entity"] is not None for m in case["mentions"])
        counts["link_fp"] += len(set(guesses) - gs)
        for m in case["mentions"]:
            guess = guesses.get(span(m))
            correct = guess is not None and guess == m["entity"]
            counts["link_tp"] += correct
            counts["link_fp"] += guess is not None and not correct
            counts["abstentions"] += guess is None
            if case["critical"]:
                counts["critical_mentions"] += 1
                counts["critical_attempts"] += guess is not None
                counts["critical_wrong_proposals"] += guess is not None and not correct
            if guess:
                links.append((m["entity"], guess))
            if guess is not None and not correct and len(errors) < 30:
                errors.append(dict(id=case["id"], subsystem="link", expected=m["entity"], predicted=guess))
        gold = [gold_claim(c, case) for c in case["claims"]]
        pred = [predicted_claim(c, result) for c in result["claims"]]
        counts["gold_claims"] += len(gold)
        remaining = pred.copy()
        matched = 0
        for g in gold:
            if g in remaining:
                counts["claim_tp"] += 1
                matched += 1
                remaining.remove(g)
        counts["claim_fp"] += len(pred) - matched
        counts["claim_fn"] += len(gold) - matched
        unaligned = pred.copy()
        for g in gold:
            # Alignment uses an equal subject first, then order; missing outputs score zero.
            p = next((p for p in unaligned if p["subject"] == g["subject"]), unaligned[0] if unaligned else None)
            if p is not None:
                unaligned.remove(p)
            for field in g:
                components[field] += p is not None and p[field] == g[field]
            if (p is None or p != g) and len(errors) < 30:
                errors.append(dict(id=case["id"], subsystem="claim", mismatches=[k for k in g if p is None or p[k] != g[k]]))
        for c in result["claims"]:
            s = c["span"]
            valid = case["text"].encode()[s["start"]:s["end"]].decode() == s["text"]
            counts["grounded"] += valid
            counts["pred_claims"] += 1
        if gs != ps and len(errors) < 30:
            errors.append(dict(id=case["id"], subsystem="span", missing=sorted(gs-ps), extra=sorted(ps-gs)))
        if case.get("comparison") is not None:
            predicted = output.get(strategy + "_relation")
            counts["relation_cases"] += 1
            counts["relation_exact"] += predicted == case["relation"]
            positive, truth = predicted == "contradiction_candidate", case["relation"] == "contradiction_candidate"
            counts["contra_tp" if positive and truth else "contra_fp" if positive else "contra_fn" if truth else "contra_tn"] += 1
            if predicted != case["relation"] and len(errors) < 30:
                errors.append(dict(id=case["id"], subsystem="correlation", expected=case["relation"], predicted=predicted))
    merge_bad = merge_den = split_bad = split_den = 0
    for i, (gold_a, pred_a) in enumerate(links):
        for gold_b, pred_b in links[i+1:]:
            if gold_a is None or gold_b is None:
                continue  # Unknown identities cannot adjudicate a pairwise merge.
            if pred_a == pred_b:
                merge_den += 1
                merge_bad += gold_a != gold_b
            if gold_a == gold_b:
                split_den += 1
                split_bad += pred_a != pred_b
    return dict(cases=len(cases), span=prf(counts["span_tp"], counts["span_fp"], counts["span_fn"]),
                category={k: prf(v["tp"], v["fp"], v["fn"]) for k,v in sorted(categories.items())},
                links=prf(counts["link_tp"], counts["link_fp"], counts["gold_links"]-counts["link_tp"]),
                link_attempts=counts["link_attempts"], abstention=ratio(counts["abstentions"], counts["mentions"]),
                conditional_link_accuracy=ratio(counts["link_tp"],counts["link_attempts"]),
                numerical_wilson95_lower_bound_if_iid=wilson_lower(counts["link_tp"],counts["link_attempts"]),
                wrong_link_rate=ratio(counts["link_fp"],counts["link_attempts"]),
                pairwise_false_merge=ratio(merge_bad,merge_den), pairwise_false_split_among_attempts=ratio(split_bad,split_den),
                unlinked_gold_identities=ratio(counts["gold_links"]-counts["link_tp"],counts["gold_links"]),
                full_claim=prf(counts["claim_tp"], counts["claim_fp"], counts["claim_fn"]),
                claim_components={k:ratio(v,counts["gold_claims"]) for k,v in sorted(components.items())},
                evidence_grounding=ratio(counts["grounded"], counts["pred_claims"]),
                contradiction=prf(counts["contra_tp"],counts["contra_fp"],counts["contra_fn"]),
                false_contradiction_rate=ratio(counts["contra_fp"],counts["contra_fp"]+counts["contra_tn"]),
                missed_contradiction_rate=ratio(counts["contra_fn"],counts["contra_tp"]+counts["contra_fn"]),
                relation_exact=ratio(counts["relation_exact"],counts["relation_cases"]),
                critical=dict(cases=sum(c["critical"] for c in cases), mentions=counts["critical_mentions"],
                              proposed_links=counts["critical_attempts"], wrong_proposals=counts["critical_wrong_proposals"],
                              actual_automatic_promotions=0, actual_physical_merges=0), errors=errors)


def run(cases, binary, config):
    process = subprocess.run([str(binary), str(config)], input="".join(json.dumps(c,ensure_ascii=False)+"\n" for c in cases),
                             text=True, capture_output=True, check=True)
    raw = [json.loads(line) for line in process.stdout.splitlines()]
    return raw


def main():
    p = argparse.ArgumentParser()
    p.add_argument("dataset", type=Path)
    p.add_argument("--binary", type=Path, default=ROOT / "target/debug/examples/semantic_probe")
    p.add_argument("--config", type=Path, default=ROOT / "config/semantics.example.json")
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    cases = [json.loads(line) for line in args.dataset.read_text().splitlines()]
    outputs = run(cases,args.binary,args.config)
    result = dict(dataset_sha256=hashlib.sha256(args.dataset.read_bytes()).hexdigest(),
                  config_sha256=hashlib.sha256(args.config.read_bytes()).hexdigest(),
                  extractor={"method":outputs[0].get("method","oie.deterministic_semantics"),"version":outputs[0].get("version","1.0.0")},
                  annotation_status="assistant_authored_not_independently_human_verified",
                  statistical_scope="descriptive fixed corpus; dependent cases; no population confidence interval",
                  automatic_promotion_gate="INCONCLUSIVE: no independent human-verified gold; disabled",
                  strategies={s:evaluate(cases,outputs,s) for s in ["conservative","alias_first"]})
    args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
    args.output.with_suffix(".predictions.jsonl").write_text("".join(json.dumps(o,ensure_ascii=False)+"\n" for o in outputs))
    print(json.dumps({s:{k:v for k,v in m.items() if k in ["cases","span","links","full_claim","contradiction","abstention"]}
                      for s,m in result["strategies"].items()}, indent=2))


if __name__ == "__main__":
    main()
