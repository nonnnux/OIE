#!/usr/bin/env python3
"""Isolated semantic workload; preserves schemas and both graph namespaces."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import threading
import time
from graph_benchmark import container_stats


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--size", type=int, choices=[200,2000], required=True)
    p.add_argument("--output", type=Path, required=True)
    a = p.parse_args()
    assert os.environ.get("TEST_DATABASE_URL") and os.environ.get("NEO4J_PASSWORD")
    a.output.mkdir(parents=True, exist_ok=True)
    prefix = a.output / f"semantic-benchmark-{a.size}"
    containers = ["oie_postgres_1", "oie_neo4j_1"]
    before = {c:container_stats("podman",c) for c in containers}
    samples, failures = [], []
    stop = threading.Event()
    def sample():
        while not stop.is_set():
            try:
                samples.append({c:container_stats("podman",c) for c in containers})
            except (OSError,ValueError,subprocess.SubprocessError):
                failures.append("container sample unavailable")
            stop.wait(2)
    thread = threading.Thread(target=sample,daemon=True)
    start = time.monotonic()
    with Path(str(prefix)+".json").open("x") as result, Path(str(prefix)+".stderr").open("x") as log:
        thread.start()
        run = subprocess.run(["/usr/bin/time","-v","-o",str(prefix)+".time.txt",
                              "target/release/examples/semantic_benchmark",str(a.size)],stdout=result,stderr=log,check=False)
        stop.set()
        thread.join(timeout=35)
    after = {c:container_stats("podman",c) for c in containers}
    duration = time.monotonic()-start
    summary = dict(exit_code=run.returncode,wall_seconds=duration,sample_errors=failures,samples=len(samples),
                   server_cpu_seconds={c:(after[c]["cpu"]["usage_usec"]-before[c]["cpu"]["usage_usec"])/1e6 for c in containers},
                   server_average_cpu_percent_one_core={c:100*(after[c]["cpu"]["usage_usec"]-before[c]["cpu"]["usage_usec"])/1e6/duration for c in containers},
                   server_sampled_memory_max_bytes={c:max([before[c]["memory_current_bytes"],after[c]["memory_current_bytes"]]+[s[c]["memory_current_bytes"] for s in samples]) for c in containers},
                   memory_scope="whole retained containers, including pre-existing graphs, allocator/cache and earlier workloads; not per-workload memory",
                   before=before,after=after)
    Path(str(prefix)+".resources.json").write_text(json.dumps(summary,indent=2)+"\n")
    print(json.dumps({"size":a.size,"exit_code":run.returncode,"wall_seconds":duration}))
    raise SystemExit(run.returncode)


if __name__ == "__main__":
    main()
