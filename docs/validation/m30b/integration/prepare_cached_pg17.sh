#!/usr/bin/env bash
# Optional HOST-side setup. Not executed by the integration investigation.
# Requires an existing Docker daemon and cached postgres:17. Never pulls images.
set -euo pipefail
umask 077
command -v docker >/dev/null
command -v python3 >/dev/null
docker image inspect postgres:17 >/dev/null
OIE_GATE_PORT="${OIE_GATE_PORT:-55432}"
[[ "$OIE_GATE_PORT" =~ ^[0-9]+$ ]] && (( OIE_GATE_PORT >= 1024 && OIE_GATE_PORT <= 65535 ))
OIE_GATE_DIR="$(mktemp -d /tmp/oie-m30b-gate.XXXXXXXX)"
export OIE_GATE_DIR OIE_GATE_PORT
python3 - <<'PY'
import os,pathlib,secrets,shlex,uuid
from urllib.parse import quote
root=pathlib.Path(os.environ['OIE_GATE_DIR']);port=int(os.environ['OIE_GATE_PORT'])
name='oie-m30b-gate-'+uuid.uuid4().hex[:12]
password=secrets.token_urlsafe(32)
(root/'postgres.env').write_text('POSTGRES_USER=oie_gate\nPOSTGRES_DB=oie_m30b_test\nPOSTGRES_PASSWORD='+password+'\n')
values={'TEST_DATABASE_URL':f'postgresql://oie_gate:{quote(password,safe="")}@127.0.0.1:{port}/oie_m30b_test','BACKUP_TEST_CONTAINER':name,'BACKUP_CONTAINER_ENGINE':'docker','OIE_GATE_CONTAINER':name}
(root/'test.env').write_text(''.join('export '+key+'='+shlex.quote(value)+'\n' for key,value in values.items()))
for file in root.iterdir():file.chmod(0o600)
PY
# This file is privately created by the Python block above, never printed.
source "$OIE_GATE_DIR/test.env"
docker run --pull=never --detach --name "$OIE_GATE_CONTAINER" \
  --publish "127.0.0.1:$OIE_GATE_PORT:5432" \
  --env-file "$OIE_GATE_DIR/postgres.env" \
  --volume "$OIE_GATE_CONTAINER-data:/var/lib/postgresql/data" \
  postgres:17 >/dev/null
for OIE_GATE_TRY in $(seq 1 60); do
  if docker exec "$OIE_GATE_CONTAINER" pg_isready -U oie_gate -d oie_m30b_test >/dev/null 2>&1; then
    OIE_GATE_VERSION="$(docker exec "$OIE_GATE_CONTAINER" psql -U oie_gate -d oie_m30b_test -Atqc "SHOW server_version_num")"
    if [[ ! "$OIE_GATE_VERSION" =~ ^[0-9]+$ ]] || (( OIE_GATE_VERSION < 170000 || OIE_GATE_VERSION >= 180000 )); then
      printf 'Expected PostgreSQL 17; new test container retained for inspection.\n' >&2
      exit 1
    fi
    docker exec "$OIE_GATE_CONTAINER" psql -U oie_gate -d oie_m30b_test -Atqc \
      "SELECT current_setting('server_version'), current_database();"
    printf 'Private test connection: source %q\n' "$OIE_GATE_DIR/test.env"
    printf 'Preserved container and volume: %s\n' "$OIE_GATE_CONTAINER"
    exit 0
  fi
  sleep 1
done
printf 'Test PostgreSQL did not become ready; new container and private files retained.\n' >&2
exit 1
