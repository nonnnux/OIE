#!/usr/bin/env python3
"""Run the frozen graph benchmark without deleting retained DBs/namespaces."""
import argparse
import json
import os
import pathlib
import subprocess
import threading
import time


def output(*args):
    return subprocess.check_output(args, text=True, timeout=15).strip()


def container_stats(engine, container):
    cpu = output(engine, "exec", container, "cat", "/sys/fs/cgroup/cpu.stat")
    memory = output(engine, "exec", container, "cat", "/sys/fs/cgroup/memory.current")
    return {"cpu": dict((key, int(value)) for key, value in
                        (line.split() for line in cpu.splitlines())),
            "memory_current_bytes": int(memory)}


def disk(engine, container):
    text = output(engine, "exec", container, "du", "-sb",
                  "/data/databases/neo4j", "/data/transactions/neo4j")
    return {path: int(size) for size, path in (line.split() for line in text.splitlines())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--size", choices=(500, 5000), type=int, required=True)
    parser.add_argument("--engine", default="podman", choices=("podman", "docker"))
    parser.add_argument("--postgres", default="oie_postgres_1")
    parser.add_argument("--neo4j", default="oie_neo4j_1")
    args = parser.parse_args()
    if not os.environ.get("TEST_DATABASE_URL") or not os.environ.get("NEO4J_PASSWORD"):
        parser.error("set dedicated TEST_DATABASE_URL and local NEO4J_PASSWORD")
    args.output.mkdir(parents=True, exist_ok=True)
    prefix = args.output / f"benchmark-{args.size}"
    containers = [args.postgres, args.neo4j]
    before = {name: container_stats(args.engine, name) for name in containers}
    disk_before = disk(args.engine, args.neo4j)
    stop = threading.Event()
    samples, sample_errors = [], []

    def sample():
        while not stop.is_set():
            try:
                samples.append({"monotonic": time.monotonic(), "containers": {
                    name: container_stats(args.engine, name) for name in containers}})
            except (OSError, subprocess.SubprocessError, ValueError):
                sample_errors.append("container sample unavailable")
            stop.wait(2)

    sampler = threading.Thread(target=sample, daemon=True)
    start = time.monotonic()
    with open(f"{prefix}.json", "x") as result, open(f"{prefix}.stderr", "x") as log:
        sampler.start()
        run = subprocess.run(["/usr/bin/time", "-v", "-o", f"{prefix}.time.txt",
                              "target/release/examples/graph_benchmark", str(args.size)],
                             stdout=result, stderr=log, check=False)
        stop.set()
        sampler.join(timeout=40)
    elapsed = time.monotonic() - start
    after = {name: container_stats(args.engine, name) for name in containers}
    disk_after = disk(args.engine, args.neo4j)
    summary = {"exit_code": run.returncode, "wall_seconds": elapsed, "before": before,
               "after": after, "server_cpu_seconds": {
                   name: (after[name]["cpu"]["usage_usec"] -
                          before[name]["cpu"]["usage_usec"]) / 1_000_000
                   for name in containers},
               "sampled_memory_max_bytes": {
                   name: max([before[name]["memory_current_bytes"], after[name]["memory_current_bytes"]] +
                             [s["containers"][name]["memory_current_bytes"] for s in samples])
                   for name in containers},
               "neo4j_disk_before": disk_before, "neo4j_disk_after": disk_after,
               "neo4j_disk_delta_bytes": {key: disk_after[key] - value for key, value in disk_before.items()},
               "sample_errors": sample_errors, "samples": samples,
               "limits": "Client peak RSS/CPU is in time.txt. Server CPU is cgroup delta including background/sample overhead. Server memory is sampled, not a measured run peak. Neo4j disk is whole database including retained namespaces and transaction logs, not exclusive per-record allocation."}
    with open(f"{prefix}.resources.json", "x") as report:
        json.dump(summary, report, indent=2)
    print(json.dumps({"size": args.size, "exit_code": run.returncode, "wall_seconds": elapsed}))
    raise SystemExit(run.returncode)


if __name__ == "__main__":
    main()
