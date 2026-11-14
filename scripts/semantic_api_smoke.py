#!/usr/bin/env python3
"""Real loopback HTTP, preserved synthetic schema, ephemeral in-memory role tokens."""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--dataset-report",type=Path,required=True)
    p.add_argument("--output",type=Path,required=True)
    a = p.parse_args()
    data = json.loads(a.dataset_report.read_text())
    assert re.fullmatch(r"oie_test_[a-f0-9]{32}",data["schema"])
    url = urllib.parse.urlsplit(os.environ["TEST_DATABASE_URL"])
    options = urllib.parse.parse_qsl(url.query)+[("options",f"-csearch_path={data['schema']}")]
    environment = dict(os.environ,DATABASE_URL=urllib.parse.urlunsplit(url._replace(query=urllib.parse.urlencode(options))),
                       OIE_READER_TOKEN=secrets.token_urlsafe(32),OIE_ADMIN_TOKEN=secrets.token_urlsafe(32),OIE_GRAPH_NAMESPACE=data["namespace_a"])
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1",0))
        port = reserve.getsockname()[1]
    endpoint = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    checks = []
    def request(path,role=None,method="GET"):
        headers = {"Authorization":f"Bearer {environment['OIE_'+role.upper()+'_TOKEN']}"} if role else {}
        req = urllib.request.Request(endpoint+path,headers=headers,method=method)
        try:
            response = opener.open(req,timeout=10)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            raw = response.read(4*1024*1024)
            try: value = json.loads(raw)
            except ValueError: value = None
            return response.code,value
    def check(path,expected,role=None,method="GET"):
        status,value = request(path,role,method)
        checks.append(dict(route=path.split("?")[0],role=role or "public",method=method,expected=expected,status=status))
        assert status==expected,checks[-1]
        return value
    a.output.mkdir(parents=True,exist_ok=True)
    with (a.output/"http-semantic.stderr").open("x") as log:
        process = subprocess.Popen(["target/debug/oie","serve","--listen",f"127.0.0.1:{port}"],env=environment,stdout=subprocess.DEVNULL,stderr=log)
        try:
            at = time.monotonic()
            while True:
                try:
                    if request("/healthz")[0]==200: break
                except (OSError,urllib.error.URLError): pass
                assert process.poll() is None and time.monotonic()-at<15,"server startup failed"
                time.sleep(.1)
            resources=["runs","mentions","candidates","entities","claims","correlations","resolutions","identity-history","lineage","versions","verifications"]
            for resource in resources:
                check("/semantic/"+resource,401)
                value=check("/semantic/"+resource+"?limit=2",200,"reader")
                assert value["automatic_identity_promotion_enabled"] is False
            runs=check("/semantic/runs?limit=2",200,"reader")["runs"]
            run=runs[0]["id"]
            check("/semantic/runs/"+run,200,"reader")
            mentions=check("/semantic/mentions?limit=1",200,"reader")["mentions"]
            mention=mentions[0]
            assert mention["evidence_id"] and mention["source_id"] and mention["payload"]["span"]["text"]
            check("/semantic/mentions/"+mention["id"],200,"reader")
            claims=check("/semantic/claims?limit=1",200,"reader")["claims"]
            assert claims[0]["payload"]["verification"]=="unverified"
            check("/semantic/claims/"+claims[0]["id"],200,"reader")
            evidence=check("/graph/evidence/"+claims[0]["evidence_id"],200,"reader")
            assert evidence["raw_download_available"] is False
            check("/semantic/runs?as_of=2001-01-01T00:00:00Z",200,"reader")
            assert check("/semantic/claims?as_of=2001-01-01T00:00:00Z",200,"reader")["claims"]==[]
            assert check("/semantic/claims?q=%27%20OR%201%3D1%20--",200,"reader")["claims"]==[]
            for path in ["/semantic/claims?limit=101","/semantic/mentions?offset=10001","/semantic/claims?cypher=MATCH",
                         "/semantic/mentions?event_from=2024-01-01T00:00:00Z","/semantic/revisions"]:
                check(path,400,"reader")
            check("/semantic/revisions?run_id="+run+"&compare_with="+run,400,"reader")
            check("/semantic/revisions?run_id="+run+"&compare_with="+runs[1]["id"],200,"reader")
            assert check("/semantic/revisions?run_id=unknown-a&compare_with=unknown-b",200,"reader")["difference"] is None
            check("/semantic/claims",405,"reader","POST")
            check("/projection/health",403,"reader")
            check("/projection/health",200,"admin")
            check("/raw",404,"admin")
            check("/documents?limit=1",200,"reader")
            check("/graph/claims?limit=1",200,"reader")
        finally:
            process.terminate()
            process.wait(timeout=15)
    (a.output/"http-semantic.json").write_text(json.dumps(dict(checks=checks,passed=len(checks),schema=data["schema"],namespace=data["namespace_a"],tokens_persisted=False),indent=2)+"\n")
    print(json.dumps(dict(passed=len(checks))))


if __name__=="__main__":
    main()
