#!/usr/bin/env python3
"""Exercise actual loopback HTTP against a preserved synthetic graph benchmark."""
import argparse
import json
import os
import pathlib
import re
import secrets
import socket
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dataset-report", type=pathlib.Path, required=True)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    args = parser.parse_args()
    data = json.loads(args.dataset_report.read_text())
    assert re.fullmatch(r"oie_test_[a-f0-9]{32}", data["schema"])
    namespace = str(uuid.UUID(data["namespace_a"]))
    base = urllib.parse.urlsplit(os.environ["TEST_DATABASE_URL"])
    options = urllib.parse.parse_qsl(base.query) + [("options", f"-csearch_path={data['schema']}")]
    environment = dict(os.environ, DATABASE_URL=urllib.parse.urlunsplit(base._replace(query=urllib.parse.urlencode(options))),
                       OIE_READER_TOKEN=secrets.token_urlsafe(32), OIE_ADMIN_TOKEN=secrets.token_urlsafe(32),
                       OIE_GRAPH_NAMESPACE=namespace)
    with socket.socket() as reserved:
        reserved.bind(("127.0.0.1", 0))
        port = reserved.getsockname()[1]
    endpoint = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    checks = []

    def request(path, role=None, method="GET"):
        headers = {"Authorization": f"Bearer {environment['OIE_' + role.upper() + '_TOKEN']}"} if role else {}
        req = urllib.request.Request(endpoint + path, headers=headers, method=method)
        try:
            response = opener.open(req, timeout=8)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            body = response.read(4 * 1024 * 1024)
            try:
                value = json.loads(body)
            except ValueError:
                value = None
            return response.code, value

    def check(path, expected, role=None, method="GET"):
        status, value = request(path, role, method)
        checks.append({"route": path.split("?")[0], "role": role or "public", "method": method,
                       "expected_status": expected, "actual_status": status})
        assert status == expected, checks[-1]
        return value

    args.output.mkdir(parents=True, exist_ok=True)
    with (args.output / "http-smoke.stderr").open("x") as log:
        process = subprocess.Popen(["target/debug/oie", "serve", "--listen", f"127.0.0.1:{port}"],
                                   env=environment, stdout=subprocess.DEVNULL, stderr=log)
        try:
            start = time.monotonic()
            while True:
                try:
                    if request("/healthz")[0] == 200:
                        break
                except (OSError, urllib.error.URLError):
                    pass
                assert process.poll() is None and time.monotonic() - start < 15, "API failed to start"
                time.sleep(0.1)
            public = check("/sources", 200)
            assert all("url" not in source and "policy" not in source for source in public["sources"])
            check("/graph/claims", 401)
            check("/projection/health", 403, "reader")
            health = check("/projection/health", 200, "admin")
            assert health["pending_events"] == 0 and health["neo4j"]["counts_match_checkpoint"]
            claims = check("/graph/claims?limit=2", 200, "reader")["claims"]
            assert len(claims) == 2 and claims[0]["support"][0]["source_snapshot"]
            check("/graph/claims/" + claims[0]["id"], 200, "reader")
            evidence = check("/graph/evidence/" + claims[0]["support"][0]["evidence_id"], 200, "reader")
            assert evidence["raw_download_available"] is False and "body" not in evidence["evidence"]
            check("/graph/observations/" + evidence["evidence"]["fetch_id"], 200, "reader")
            entity = check("/graph/entities?limit=1", 200, "reader")["entities"][0]
            view = check("/graph/neighborhood/" + entity["id"] + "?depth=3&limit=40", 200, "reader")["graph"]
            assert 1 <= len(view["nodes"]) <= 40 and len(view["edges"]) <= 200
            assert all(edge["provenance"] for edge in view["edges"])
            check("/graph/neighborhood/x?depth=4", 400, "reader")
            check("/graph/claims?cypher=MATCH", 400, "reader")
            assert check("/graph/claims?q=%27%20OR%201%3D1%20--", 200, "reader")["claims"] == []
            check("/graph/claims", 405, "reader", "POST")
            check("/raw", 404, "admin")
            check("/documents?limit=1", 200, "reader")
            check("/integrity", 200, "admin")
        finally:
            process.terminate()
            process.wait(timeout=10)
    with (args.output / "http-smoke.json").open("x") as report:
        json.dump({"ok": True, "loopback_port": port, "schema": data["schema"], "namespace": namespace,
                   "checks": checks, "process_exit_code": process.returncode,
                   "tokens": "random in-memory only, not recorded"}, report, indent=2)
    print(json.dumps({"ok": True, "checks": len(checks), "process_exit_code": process.returncode}))


if __name__ == "__main__":
    main()
