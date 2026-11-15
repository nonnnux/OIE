# M3.0-B Integration Verification Gate

2026-11-15 (Asia/Seoul). **통합 게이트는 BLOCKED이며 M3.0-B는 여전히 PARTIAL이다.**
사용자가 이번 조사에서 전용 테스트 DB가 없음을 확인했다. PostgreSQL에서 migration·장애 복구·
보존을 검증하지 못했으므로 통합 완료로 표시하지 않는다. CPU 성능 조사와 실행 가능한 회귀는 마쳤다.
M3.0-C/M3.1은 진행하지 않았다.

| 상태 | 판정 |
|---|---|
| engineering_status | PASS_AVAILABLE_CHECKS: Rust 103개·Python 3개 및 필수 정적/빌드 검사 통과 |
| integration_status | BLOCKED_NO_DEDICATED_TEST_DATABASE: 새 DB 7개와 기존 31개 미실행 |
| research_status | INCONCLUSIVE: 독립 실제 정답 없음 |
| human_evidence_status | ABSENT: 실제 사람 검증을 생성하지 않음 |

## 저장소와 환경 조사

시작/종료 HEAD는 `9446990f05bf430ca5b30a155748ae2700818139`, branch는
`phase3/m30b-replay`다. 시작 시 README/evaluation.rs/resilience.rs의 tracked 수정과 M3.0-B
구현·기록의 untracked 변경이 있었다. 전체 490개 파일의 SHA-256을 먼저 기록하고 성능 조사
전 source 사본을 보존했다. reset/clean/stash/commit/push는 하지 않았다.
[preflight](integration/preflight.json), [baseline source](integration/baseline/),
[보존 결과](integration/preservation.json)에 근거가 있다.

README·ARCHITECTURE와 요청된 REPORT/EVALUATION_REPLAY/0009/replay_store/replay_postgres를
읽었다. 일반 실행과 승인된 비샌드박스 실행에서 도구·환경변수의 **존재만** 확인했다.
접근 가능한 실행 표면에는 postgres/psql/pg_dump/pg_restore/docker/podman, PostgreSQL·컨테이너
소켓, TEST_DATABASE_URL/DATABASE_URL이 없었다. 관련 실행 bridge와 기존 로컬 경로에서도
사용 가능한 바이너리를 찾지 못했다. 이것을 **별도 Kubuntu 호스트의 설치 부재를 증명하는
결과로 해석하지 않았다.** 사용자에게 기존 전용 서비스 연결을 요청했고 “현재 전용 DB가
없습니다”라는 답변을 받았다. 인증정보는 출력하거나 추정하지 않았다.

[환경 기록](integration/environment.json). 패키지 설치·이미지 다운로드·운영 DB 연결은 하지
않았다. 새 schema를 어떤 DB에도 적용하지 않았고 Neo4j에 연결하거나 namespace를 쓰지 않았다.

## 통합 테스트 분류와 미실행 범위

| 기존 ignored 분류 | 개수 | 실제 결과 |
|---|---:|---|
| PostgreSQL만 필요 | 24 | SKIP |
| PostgreSQL + Neo4j | 4 | SKIP |
| PostgreSQL + matching backup 도구/CREATEDB | 2 | SKIP |
| PostgreSQL + role 생성 권한 | 1 | SKIP |
| 별도 M3.0-B replay_postgres | 7 | SKIP |

[31개 개별 테스트 분류](integration/test-classification.json)와
[38개 실행 명령 목록](integration/integration-commands.txt)을 작성했다. PG-only 24개는
pipeline 3, reliability 9, discovery 4, evaluation 1, semantics 3, resilience 3,
temporal_graph 1이다. Neo4j 4개는 semantic projection 1개와 temporal graph 3개다.
backup 2개는 resilience/semantics의 격리 복원, 권한 1개는 reader role 검사다.

다음 항목에는 **실제 PG PASS 증거가 없다**.

- 0009 SQL/PG17 수용성, FK/UNIQUE/불변 trigger, migration 재적용 정책 및 v1 동적 호환성.
- 빈 봉인·snapshot isolation·동일 입력 봉인·모든 attribution·잘못된 evidence·rollback 시 원자성.
- worker 중단/재시작·실제 동시 worker·미커밋 노출·lease/fencing·멱등·충돌·정확한 pending 복구.
- 새 기록의 runtime integrity/retention/backup fingerprint 및 실제 v2 자료의 backup/restore.
- 기존 증거/그래프의 DB·Neo4j runtime fingerprint 비교.

기존 7개 DB fixture의 컴파일 및 ignore 상태는 확인했으나 이는 위 항목의 통과가 아니다.
일부 fixture는 순차 claim/인위적 lease 만료를 사용하므로, 실제 환경이 준비되면 동시 실행·
process 중단·snapshot/미커밋 visibility의 개별 증거도 확인해야 한다. 현재 검증되지 않은 SQL의
결함을 추정해 migration을 수정하지 않았다.

## 성능 비용의 위치와 수정

기존 호출은 `execute_item → ReplayDefinition::validate → validate_recorded → manifest.verify →
seal`을 **문서마다** 반복한다. verify는 모집단을 복제·정렬·직렬화하고 SHA-256을 계산한다.
selected item 검색도 선형이다. 각 workload에서 manifest.verify와 definition.validate를 각각
5회 따로 측정했다. 후자는 전자를 포함하므로 두 시간을 합산하지 않는다.

[replay.rs](../../../crates/oie/src/evaluation/replay.rs)에 `PreparedReplay<'a>`를 추가했다.
실행마다 전체 manifest/정의/runtime fingerprint를 한 번 검증하고, Rust의 불변 borrow로
참조된 입력과 selected ID index를 유지한다. 문서별 출력 해시·evidence/ID·span·candidate·
adapter·effective config 검증은 계속 수행한다. 새 실행의 손상된 manifest/정의를 거부하는
회귀와 기존 경로/준비 경로의 **전체 결과 JSON bytes 일치** 회귀를 추가했다.

**이 컨텍스트를 DB runner/publish에 연결하지 않았다.** DB의 권위 자료·권한·lease·commit 상태를
캐시하지 않고 기존 replay_store와 저장 검증 경로를 byte 단위로 유지했다. PG gate 없이
권위 참조/hash 재검증을 약화시킬 위험을 만들지 않기 위한 경계다. 따라서 아래 속도 개선은
CPU 추출 경로에만 해당하며 **DB end-to-end O(N²) 개선 완료를 뜻하지 않는다.** DB 경로에
연결하려면 저장 직전 권위 증거 참조/hash와 lease를 다시 확인하는 통합 실험이 먼저 필요하다.

측정 example의 기존 `build_profile="debug"` 하드코딩도 실제 결함이었다. release로 빌드한
최초 before JSON에도 debug라고 기록되는 것을 확인했다. 현재는 컴파일 설정에 따라
정확히 debug/release를 기록한다. 과거 결과는 수정하지 않았고
[최초 binary/실제 빌드 기록](integration/baseline-binary.json)에 차이를 남겼다.

## 24/120/1000 문서 변경 전후 측정

실제 Ryzen 7 7435HS의 CPU, concurrency=1, **release build**에서 합성 자료를 사용했다.
변경 전 release 바이너리의 원시 측정은 `integration/before-{24,120,1000}.json`에 보존했다.
바이너리를 바꾸면 실행 ID도 달라지므로 이전/이후 바이너리의 결과 해시를 같은 실행인 것처럼
비교하지 않았다. 엄격한 비교는 **같은 최종 바이너리·manifest·ReplayDefinition**에서 전체
검증 경로와 PreparedReplay 경로를 나란히 실행했다. 총 **2,288개 문서 결과 쌍의 해시가 동일**했다.

아래 시간은 문서별 execute 시간 합계다. prepared의 전체 비용/배율에는 1회 컨텍스트 준비를
포함했다. percentile은 item 시간이며 준비 비용을 포함하지 않는다. 메모리는 VmHWM 샘플
최대값이고 같은 프로세스에서 앞선 단계와 보존한 출력 메모리를 포함한다. 증분/독립 메모리
사용량이나 메모리 개선을 주장하지 않는다.

| 문서 | 추출기 | verify 1회 평균 ms | 전체 검증 경로 ms | prepared items + 준비 ms | 배율 | prepared p50/p95 ms | RSS ref/prepared MiB |
|---:|---|---:|---:|---|---:|---|---|
| 24 | baseline 1.0.1 | 0.791 | 23.967 | 2.436 + 0.948 | 7.08× | 0.079/0.138 | 4.33/4.33 |
| 24 | general 0.1.0 | 0.797 | 27.065 | 5.999 + 0.965 | 3.89× | 0.200/0.334 | 4.41/4.34 |
| 120 | baseline 1.0.1 | 2.611 | 341.568 | 12.289 + 2.810 | 22.62× | 0.127/0.141 | 5.02/5.11 |
| 120 | general 0.1.0 | 2.572 | 298.450 | 19.384 + 1.875 | 14.04× | 0.189/0.222 | 5.54/5.89 |
| 1000 | baseline 1.0.1 | 14.116 | 14108.680 | 66.474 + 13.899 | 175.54× | 0.083/0.092 | 12.57/13.17 |
| 1000 | general 0.1.0 | 13.817 | 14387.685 | 157.967 + 14.066 | 83.63× | 0.189/0.207 | 16.88/20.73 |

1000문서의 기존 per-item 약 14ms와 manifest.verify 1회 약 14ms가 대응하여 주 비용 위치를
확인했다. 컨텍스트 준비를 포함한 CPU 처리량은 baseline 약 12,442 docs/s, general 약
5,813 docs/s였다. 준비 경로의 이 수치는 DB·수집·commit을 포함하지 않으며 단일 합성 측정이다.
품질/일반화/독립 정확도 개선을 뜻하지 않는다. 추출기 규칙과 method version은 그대로다.

[24 원시 비교](integration/paired-24.json), [120](integration/paired-120.json),
[1000](integration/paired-1000.json), [요약](integration/performance-summary.json)에 모든
fingerprint와 5회 validation profile, latency, RSS가 있다. `paired-*.time.txt`는 reference와
prepared·profile·요약 전체를 포함한 프로세스 CPU/wall/max RSS다. 준비 경로는 reference
이후 실행되어 cache/order 효과도 있으며 운영 속도·통계적 확신 구간으로 일반화하지 않는다.

## 실제 실행 명령과 결과

| 명령 | 결과 | 로그 |
|---|---|---|
| cargo fmt --all -- --check | PASS | [fmt](integration/fmt.txt) |
| cargo clippy --workspace --all-targets --locked -- -D warnings | PASS | [Clippy](integration/clippy.txt) |
| cargo test --workspace --locked | **103 PASS / 0 FAIL / 38 ignored** | [Rust](integration/rust-tests.txt) |
| cargo build --workspace --locked | PASS | [build](integration/build.txt) |
| python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py' | 3 PASS | [Python](integration/python-tests.txt) |
| cargo test --locked --test replay_v2 | 30 PASS (기존 28 + 신규 2) | [prepared green](integration/prepared-green.txt) |
| cargo build --release --locked --example evaluation_replay | PASS | [release build](integration/release-comparison-build.txt) |
| /usr/bin/time -v target/release/examples/evaluation_replay 24/120/1000 | 각 PASS, 해시 불일치 0 | 위 원시 측정 |
| replay_postgres --ignored 7개 | SKIP / BLOCKED | DB 없음 |
| 분류한 기존 ignored 31개 | SKIP | 요구 환경 없음 |
| graphify update . | SKIP | 접근 표면의 실행 파일/module 없음 |
| prepare_cached_pg17.sh의 bash -n 및 내장 Python AST | PASS, **실제 setup 미실행** | 준비 스크립트 |

필수 103개는 이전 101개+신규 2개다. DB 테스트 38개를 PASS 수에 넣지 않았다. 최초 Prepared
테스트는 API 추가 전 compile failure였고 [red 로그](integration/prepared-red.txt)를 보존했다.
기존 결과를 덮어쓰거나 실패를 지워 통과 수를 만들지 않았다. 새 PG runtime 결함의 실증·수정은
없다. 이 실행의 기계 판정은 [verification.json](integration/verification.json)에 있다.

## 보존 근거

시작 시 490개 tracked/untracked 파일 중 **487개가 동일**하고 삭제/누락은 없다. 의도적으로
수정한 파일은 replay.rs, replay_v2.rs, evaluation_replay.rs 세 개뿐이다. Git HEAD/branch와
이전의 미커밋 작업을 유지했다. migration **0001–0009 전부**, replay_store.rs, v1 및 M3.0-A,
extractor source·동결 자료·기존 M3.0-B 보고서/측정·의존성 잠금은 변경하지 않았다.
[보존 JSON](integration/preservation.json)과 baseline 대비 diff에 근거가 있다.
DB/Neo4j에 쓰지 않았으며 실제 데이터 fingerprint·백업 복원 비교는 미실행이다.

## 차단 해소를 위한 최소 설정·명령

필요한 것은 **운영 DB와 분리된 PostgreSQL 17**, schema 생성 권한을 가진 테스트 역할,
Codex 실행 표면에서 접근 가능한 TEST_DATABASE_URL이다. backup/role tests에는 matching
pg_dump/restore와 CREATEDB/역할 생성 권한이 추가로 필요하다. 호스트와 Codex가 분리되어
있으면 호스트 shell의 export만으로 이미 실행 중인 Codex에 전달되지 않을 수 있으므로
실제로 접근 가능한 연결을 확인해야 한다. 인증정보를 채팅이나 명령 출력에 붙이지 않는다.

기존 Docker 및 **이미 캐시된** postgres:17이 있는 호스트라면 다음 준비물을 제공했다.
설치/다운로드 명령이 아니며 이번에는 실행하지 않았다.

```sh
# 호스트에서: 기존 Docker + cached image가 있어야 하며 없으면 즉시 실패한다.
bash docs/validation/m30b/integration/prepare_cached_pg17.sh
# 출력된 private test.env 경로를, 연결이 실제로 가능한 실행 shell에서 source한다.
# source /tmp/oie-m30b-gate.XXXXXXXX/test.env
cargo test --workspace --locked --test replay_postgres -- --ignored --nocapture
```

[준비 스크립트](integration/prepare_cached_pg17.sh)는 --pull=never, loopback 전용 port 55432,
새 고유 container/volume, 새 private 테스트 비밀번호·0600 env 파일을 사용한다. PG major 17을
검사하고 BACKUP_TEST_CONTAINER/BACKUP_CONTAINER_ENGINE도 제공한다. 기존 인증정보/DB/
container를 바꾸지 않고 자동 삭제도 하지 않는다. image가 없으면 별도 다운로드 승인이 필요하다.
Docker 없이 기존 PG17 전용 서비스가 있다면 그 역할·DB의 연결만 안전하게 설정해도 된다.
운영 DATABASE_URL을 TEST_DATABASE_URL로 복사해서는 안 된다.

전용 연결 후에는 다음 순서로 실행한다. 원문/인증정보 logging을 켜지 않는다.

1. replay_postgres 7개를 실행해 0009 및 새 영속 경로의 실제 실패부터 확인한다.
2. [개별 명령 목록](integration/integration-commands.txt)의 PG-only 24개를 실행한다.
3. 권한이 있는 전용 DB에서 reader-role 1개, matching backup 도구로 격리 복원 2개를 실행한다.
   실제 v2 기록을 포함한 backup/restore·hash 비교 증거도 확인해야 한다.
4. 기존 허용 Neo4j와 설정이 있을 때만 나머지 graph 4개를 새 namespace에서 실행한다.
5. SQL/runtime 결함을 재현한 경우에만 수정하고 전체 회귀·보존 비교를 반복한다. 이미 적용된
   migration checksum을 고치지 않고 후속 migration으로 처리한다.

이 조건이 충족되기 전에는 M3.0-B 통합 완료·DB 성능 개선·장애 복구 안전성 통과를 선언할 수
없다. CPU 컨텍스트를 DB runner에 연결하는 변경도 보류 상태다. 연구/사람 검증은 이 통합
게이트와 별개로 계속 INCONCLUSIVE/ABSENT다.
