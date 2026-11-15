# M3.0-B 구현·검증 보고서

2026-11-15, Asia/Seoul. 범위: 불변 dataset 봉인, 누수 통제, 기존 추출기 replay와 PostgreSQL
영속 계약. **전체 판정은 PARTIAL(부분 완료)**이다. 독립 테스트 PostgreSQL에서의 검증은
완료 조건인데 현재 환경에 해당 DB가 없어 충족하지 못했다. 컴파일을 DB 호환성 PASS로
해석하지 않았다. 시스템 설치·운영 DB 변경으로 이를 우회하지 않았다.

| 상태 | 실제 판정 |
|---|---|
| engineering_status | PASS_AVAILABLE_CHECKS: 순수 로직 및 실행 가능한 회귀·빌드 통과 |
| integration_status | BLOCKED_NO_DEDICATED_POSTGRESQL: 새 DB 7개 및 기존 31개 미실행 |
| research_status | INCONCLUSIVE: 독립 실제 정답과 일반화 검증 없음 |
| human_evidence_status | ABSENT: 합성 assistant fixture뿐이며 사람 검증을 만들지 않음 |

자동 source activation·identity promotion·fact verification은 모두 false다.

## 1. 시작·종료 Git 및 preflight

시작 위치는 `/home/skldghk/projects/oie-restore/OIE`, branch는 이미
`phase3/m30b-replay`, HEAD는 `23145c6c18e89360d055632a0327cb1036cf2e62`였다.
working tree는 깨끗했으나 이 branch에는 M3.0-A 파일이 없었다. 조사 결과 M3.0-A는
`phase3/m30a-evaluation`의 **9446990f05bf430ca5b30a155748ae2700818139**에 커밋돼 있었다.
그 보고서·코드·artifact hash를 읽고 확인한 뒤 기존 branch를 보존하는 fast-forward로
M3.0-B에 이어받았다. reset/clean/stash/파일 삭제를 사용하지 않았다.

선행 작업의 보고서·코드·실행 근거 hash는 모두 일치했다. M3.0-A 보고서의 “미커밋”은
당시 기록이며 이번 시작 시에는 실제 커밋이 있었다. 보고서를 소급 수정하지 않았다.
README·ARCHITECTURE·evaluation/semantic_general·migration·backup/integrity/retention·관련
테스트를 읽었다. 마지막 기존 migration은 실제로 **0008**이었다.

Phase 2.75 manifest의 15개 source/config 중 14개는 일치했고 evaluation.rs의 차이는
기존 M3.0-A module export 때문이었다. kernel freeze/동결 artifacts는 그대로였다.
이번 종료 HEAD도 **9446990…**, branch도 **phase3/m30b-replay**다. 변경은 미커밋 상태이며
외부 push는 하지 않았다. 종료 파일 상태는 [preservation.json](preservation.json)에 있다.

## 2. DatasetManifestV2 명세

[dataset.rs](../../../crates/oie/src/evaluation/dataset.rs)는 schema_version=2의 private
봉인 payload를 제공한다. dataset ID, content-addressed revision, population snapshot,
원본 document/evidence/source revision, raw response hash, 저장된 title/body와 content hash,
모든 확인된 attribution, source category, source family 검토 참조, duplicate group,
algorithm/version/seed, selection·exclusion counts/reasons, 4개 partition, prior uses,
누수의 Confirmed/Suspected/Unchecked 상태, manifest hash를 보존한다.

manifest는 선택/제외 문서를 모두 남긴다. 빈 모집단도 유효하다. 후속 문서 추가는
과거 seal에 영향을 주지 않으며 새 snapshot/population/policy는 새 revision을 만든다.
동일 snapshot 입력의 배열 순서를 바꿔 재생성해도 같은 hash다. private 필드·검증과 DB
불변 trigger로 기존 seal의 갱신을 제공하지 않는다. 역직렬화한 값도 verify()를 거쳐야 한다.

원문 hash는 보존된 **HTTP entity response**의 hash다. OIE가 별도로 저장하지 않은
정규화 이전 개별 문서 문자열 hash를 추정하지 않았다. evidence UUID와 item locator는
기존 권위 저장소의 raw response를 추적한다. 저장 텍스트의 `[1,title,body]` hash와
정규화 body hash를 따로 기록한다.

## 3. 누수·분할·봉인 알고리즘

source별 development/calibration/heldout/excluded 규칙을 명시한다. 한 문서의 모든
알려진 귀속이 일치해야 하며 알려지지 않은 출처·충돌은 제외한다. holdout은 검토된
family mapping과 prior inventory 검토 참조가 필요하다. 같은 normalized body/다른 title/
재게시는 확인 가능한 duplicate group이고 partition 충돌은 모두 제외한다. 같은 partition의
중복은 seed+ID hash 순서로 대표 하나만 고르며 나머지는 사유를 남긴다. 알려진 family가
여러 partition에 걸치거나 과거 다른 partition에 사용됐어도 제외한다.

DB capture는 scoped 문서의 전체 귀속과 기존 v1 evaluation_samples의 document/body 및
전체 귀속 source를 snapshot 안에서 읽는다. 기존 development/heldout/public JSONL 3개도
hash 참조 inventory로 추가한다. 모르는 외부 history/family를 자동으로 확인했다고 하지 않는다.

근접 복제 후보는 **Suspected**이며 양쪽을 검토 대기로 제외한다. 일반 near-clone 판별은
구현하지 않아 비어 있지 않은 모든 seal에 Unchecked와 review_pending=true를 명시한다.
후보 0개가 탐지 통과를 뜻하지 않는다. family 충돌은 제공된 검토 mapping 내의 충돌이지
실제 출처 의존성·동일 사건을 추론한 결과가 아니다.

선택은 남은 body group의 seed+group+document SHA-256 순서다. 모집단은 개수 1–10000,
본문 합계 64 MiB·문서별 1 MiB 등의 예산을 넘으면 오류로 중단한다. 한도 때문에 모집단을
잘라 완전한 snapshot처럼 봉인하지 않는다. 명시적 selection_limit 제외는 별도로 남긴다.

## 4. 두 추출기의 replay 계약

실제 비교 대상은 문서와 같은 **oie.deterministic_semantics 1.0.1**과
**oie.semantic_general 0.1.0 / Full**이었다. 규칙과 버전을 수정하지 않았다.
[replay.rs](../../../crates/oie/src/evaluation/replay.rs)는 manifest hash, binary/source/config
fingerprint, 정확한 representation, seed/concurrency, extractor 및 adapter version으로
논리 ID를 만든다. 실제 실행 binary를 streaming hash하고 base/effective config를 구별한다.
concurrency는 1만 지원하며 그 외 값은 거부한다. 기존 추출기는 RNG를 사용하지 않는다.

input은 **봉인한 저장 title/body 그대로**다. primary source/evidence는 전체 귀속의 정렬로
고정하고 나머지도 보존한다. 다른 source 문맥을 합성하거나 현재 DB 텍스트로 바꾸지 않는다.
결과·오류·effective config hash·output hash를 남긴다. duration/attempt UUID는 deterministic
output fingerprint에 넣지 않는다. invalid span/reference/candidate 상태는 거부한다.

v1 candidate를 확정 Known/NIL로 승격하지 않는다. 단일 category mention만 Undetermined로
옮길 수 있다. v1 claim의 조건 부재를 알 수 없어 full v2 claim 변환은
**ConditionsNotRepresented 보류**다. 원래 v1 결과는 보존한다. 실제 정답이 없는 측정의
quality는 null이다. 명시적 합성 gold의 micro 테스트만 TP=2, FP=0, FN=1, recall=2/3,
F1=0.8을 확인했으며 문서 recall 평균 0.75를 사용하지 않았다.

## 5. PostgreSQL schema와 불변식

추가 migration: [0009_evaluation_replay_v2.sql](../../../crates/oie/migrations/0009_evaluation_replay_v2.sql).
0001–0008은 수정하지 않았고 어느 DB에도 migration을 적용하지 않았다.

| 새 테이블 | 역할 |
|---|---|
| evaluation_datasets_v2 | 봉인 manifest·canonical bytes·revision |
| evaluation_dataset_items_v2 | 전체 선택/제외 문서·정확한 snapshot·partition/leakage |
| evaluation_attributions_v2 | 문서의 모든 evidence/source/revision 참조 |
| evaluation_replays_v2 | 불변 논리 정의와 조정 가능한 lease/state |
| evaluation_replay_attempts_v2 | 별도 attempt UUID·증가 fence·DB/schema owner·시작/lease |
| evaluation_replay_events_v2 | 시작/갱신/만료/완료/재시도 오류/동일/충돌 이력 |
| evaluation_replay_results_v2 | 불변 최종 prediction 또는 terminal error·fingerprint·시간 |

[replay_store.rs](../../../crates/oie/src/evaluation/replay_store.rs)에 snapshot capture, 봉인 저장,
등록·claim·renew·publish·finish·committed pending 기반 runner를 구현했다. 결과의 source/
evidence 및 선택 상태를 FK/trigger로 연결한다. dataset/result/attempt/event의
UPDATE/DELETE/TRUNCATE와 실행 정의/완료의 변경을 거부한다. lease는 잠근 현재 행과
DB clock·attempt·fence로 검사하며 result insert trigger도 재검사한다. 기존
`oie_graph_owner()`의 DB/schema owner hash를 읽기 전용으로 재사용한다.

동일 출력은 멱등, 다른 출력은 기존 값을 보존하고 conflict payload를 커밋한 뒤 오류다.
재시도 가능 WorkerInterrupted는 RetryableRecorded 이벤트이며 terminal result/완료 수를
늘리지 않는다. 기록되지 않거나 commit 결과가 불확실한 출력을 성공이라고 보고하지 않는다.
새 attempt는 커밋된 terminal 결과의 부재로만 복구 위치를 정한다.

새 기록은 기존 consistent backup fingerprint 목록에 포함한다. integrity는 seal/canonical
bytes/definition/output/reference/완료 누락·충돌 이력을 확인한다. retention은 preserve-all
counts/hold와 dry-run만 제공한다. 새 material HTTP route나 권한 자동 확장은 없다.
**위 SQL·fencing·backup 연결은 실제 PG에서 실행되지 않았으므로 동적 통합 검증 전이다.**

## 6. 수정 파일·테스트

기존 파일은 README, evaluation.rs(exports), resilience.rs(진단·fingerprint 연결)만 바꿨다.
새 구현은 dataset.rs/replay.rs/replay_store.rs, migration 0009, integrity/retention SQL,
CPU 측정 example, [API·정책 명세](../../EVALUATION_REPLAY.md)다.

[replay_v2.rs](../../../crates/oie/tests/replay_v2.rs)의 28개 테스트는 빈 seal, 추가 문서 불변,
hash/revision, 다른 제목의 본문 중복, 전체 attribution, partition/family/prior 충돌,
잘린 모집단 거부, 반복 output, conflict/멱등성, commit 기반 pending, 잘못된 evidence/output,
보류 변환, v1/버전 보존, 자동 승격 없음, snapshot tampering, retryable 구분, micro 집계 등을
다룬다. fixture/기대값은 추출기나 scorer로 생성하지 않고 직접 작성했다.

[replay_postgres.rs](../../../crates/oie/tests/replay_postgres.rs)의 7개는 전용 DB에서 새 schema를
보존하는 opt-in 테스트다. 양 추출기 runner, 동일 완료 실행, 불변 seal/v1, rollback/재개/
중복 게시, stale lease/갱신/conflict, snapshot cap/잘못된 evidence, integrity/retention/backup
inventory, 빈 실행 완료를 다룬다. 컴파일만 확인했고 통과했다고 세지 않았다.

## 7. 실제 검증 결과

| 명령 | 실제 결과 | 근거 |
|---|---|---|
| cargo fmt --all -- --check | PASS | [fmt](fmt.txt) |
| cargo clippy --workspace --all-targets --locked -- -D warnings | PASS | [Clippy](clippy.txt) |
| cargo test --workspace --locked | **101 PASS / 0 FAIL / 38 ignored** | [Rust](rust-tests.txt) |
| cargo build --workspace --locked | PASS | [build](build.txt) |
| cargo test --locked --test replay_v2 | 新28 PASS | [unit-final](unit-final.txt) |
| python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py' | 기존 3 PASS | [Python](python-tests.txt) |
| cargo build --locked --example evaluation_replay | PASS | [example build](probe-build.txt) |
| CPU replay example 24/120 | PASS, 양 추출기 반복 hash 충돌 0 | 아래 측정 |
| 전용 DB의 새 replay_postgres 7개 | SKIP / integration BLOCKED | 환경 부재 |
| 기존 ignored 31개(PG/Neo4j/backup) | SKIP | 환경 부재 |
| graphify update . | SKIP | 실행 파일·Python module 없음 |

101은 **기존 73(M3.0-A 36 포함) + 신규 28**이다. ignored 38은 기존 31+새 DB 7이며 통과
수에 넣지 않았다. 필수 통합 명령은 환경이 준비된 후 `TEST_DATABASE_URL=... cargo test
--workspace --locked --test replay_postgres -- --ignored --nocapture`와 기존 ignored suite다.
모든 일반 테스트는 로컬 fixture만 사용했다. GPU·유료 API·모델/패키지 설치·공개 수집·운영
DB 변경을 하지 않았다. [verification.json](verification.json)에 명령·종료값·suite별 수가 있다.

## 8. 중단·재시작·충돌 실험

순수 fixture에서 커밋된 결과 1개를 가진 2문서 실행은 pending 1개, 중복 terminal 결과는
오류, WorkerInterrupted는 pending 2개를 유지했다. 같은 실행/문서/출력은 Identical이고
다른 출력은 conflict로 거부했다. 원본 result 객체를 덮어쓰지 않았다. 같은 입력을 반복한
두 추출기는 output hash가 같았고 input 배열/귀속 정렬·manifest 재직렬화도 안정적이었다.

이는 **순수 상태·CPU 실험**이다. 실제 process kill·PG commit/rollback·동시 worker·lease
만료·복원 소유자 fencing 실험은 DB 테스트로 정의했지만 실행하지 못했다. DB 복구 위치가
안전하다는 동적 증명을 위 순수 결과로 대체하지 않았다.

## 9. 실제 처리량·메모리

실행 하드웨어는 실제 `/proc` 기준 Ryzen 7 7435HS, 논리 CPU 16, RAM 약 19.2 GiB였다.
Rust 1.100.0 debug build, CPU concurrency=1이다. 고정 합성 문서 24/120개를 동일한 seal에서
각 추출기로 2회 실행했다. 표의 latency/throughput은 첫 회의 **추출+봉인/출력 검증**이며
DB·수집·commit 비용과 최초 binary hash 비용은 포함하지 않는다. 각 결과는 두 번째 회의
output hash와 비교했다. 독립 반복 표본/품질 검증이 아니다.

| 문서 | 추출기 | mention / claim / candidate | 보류 mention / unsupported / adapter 보류 | p50 / p95 ms | docs/s | process peak MiB |
|---:|---|---|---|---|---:|---:|
| 24 | baseline 1.0.1 | 24 / 12 / 36 | 24 / 60 / 12 | 17.736 / 18.038 | 56.56 | 6.31 |
| 24 | general 0.1.0 | 48 / 24 / 60 | 48 / 48 / 24 | 18.351 / 19.181 | 53.43 | 6.46 |
| 120 | baseline 1.0.1 | 120 / 60 / 180 | 120 / 300 / 60 | 49.532 / 50.333 | 20.19 | 7.18 |
| 120 | general 0.1.0 | 240 / 120 / 300 | 240 / 240 / 120 | 51.003 / 51.638 | 19.69 | 7.57 |

모든 workload는 선택 문서 수가 24/120, 오류 0, Known link proposal 0, output conflict 0,
reproducibility=true였다. quality는 모두 null이다. 더 많은 mention/claim이 나왔다는 사실로
의미 정확도 개선을 주장하지 않는다. 보류 mention은 출력된 mention 중 유일한 identifier
candidate가 없는 수이며 gold recall의 분모가 아니다. 근접 복제 미확인은 모두 남아 있다.

VmHWM는 Linux 프로세스의 **누적 최고 RSS**로 추출기별 증분 메모리가 아니다. 원시
[/usr/bin/time 24](performance-24.time.txt), [120](performance-120.time.txt)에는 전체 프로세스
CPU/wall/RSS(양 추출기·재실행 포함)가 있다. [24 JSON](performance-24.json),
[120 JSON](performance-120.json), [측정 요약](measurements.json)에 manifest/binary/source/
config fingerprint와 item별 output hash가 있다. source fingerprint는 기존 동결 kernel의
`d1edc086…`과 같다. 이후 보강 전 측정도 `performance-*-initial.json`으로 보존했다.

항목마다 전체 manifest seal을 재검증하여 모집단이 커질수록 per-item 비용이 증가한다.
현재 고수준 loop는 이 비용 때문에 전체적으로 O(N²) 성향이다. 표는 순수 추출 kernel의
속도나 운영 PG 처리량을 뜻하지 않는다. 검증을 한 번 수행한 불변 실행 컨텍스트 등으로
비용을 낮추는 작업은 후속 검토 대상이며 이번에 임의로 최적화/규칙 변경하지 않았다.

## 10. 기존 기록·데이터 보존

시작 시 추적된 448개 파일 중 **445개가 동일**하고, 변경된 기존 파일은 README,
evaluation.rs, resilience.rs뿐이다. missing/deleted 파일은 0개다. M3.0-A 계약/scorer/test,
기존 extractor 4개 kernel 파일, migration 0001–0008, Cargo.lock/의존성, 모든 과거 validation
artifact는 그대로다. evaluation.rs는 module export를 제외하면 기존 구현 bytes가 같다.
새 DB/graph write는 한 번도 수행하지 않았다. 권위 DB·raw evidence·Neo4j namespace를
수정하거나 파괴적으로 재구축하지 않았다.

근거는 [preflight](preflight.json), [환경](environment.json), [보존 비교](preservation.json)다.
파일 hash 보존과 실제 DB fingerprint 비교는 별개이며 후자는 미실행이다. 새 보고서로
과거 평가 결과·동결 manifest·과거 실패 로그를 재작성하지 않았다.

## 11. 실패한 실험·한계

- 20개 필수 반례를 구현보다 먼저 작성했고, 첫 실행은 모듈 부재 compile failure였다:
  [TDD red](tdd-red.txt). 초기 match 문법/타입 오류와 수정 로그도 남겼다:
  [초기](unit-initial.txt), [2차](unit-second.txt), [20개 green](unit-third.txt).
- Clippy의 large_enum_variant는 Interpretation을 Box로 보존해 수정했다:
  [실패](clippy-initial.txt). 경고를 suppress하지 않았다.
- 추가 복구 반례는 **25 PASS / 2 FAIL**을 실제 재현했다: [recovery-red](recovery-red.txt).
  손상된 결과가 pending을 줄이던 문제는 fingerprint/reference 검증으로, retryable 오류를
  terminal Insert로 반환하던 문제는 RetryableRecorded 분리로 고쳤다:
  [27개 green](recovery-green.txt). 이후 과거 family-only 충돌까지 포함해 최종 28개다.
- 정적 검토에서 snapshot transaction의 isolation 설정 순서와 과거 v1의 모든 귀속 family
  inventory 연결도 보강했다. PG 실행으로 재현했다고 주장하지 않는다.
- PG 설치/전용 URL/Unix socket, docker/podman, Neo4j 설정, pg_dump/restore, graphify가 없다.
  테스트용 DB를 추정하거나 시스템 변경·다운로드로 준비하지 않았다. migration의 실제
  PostgreSQL 수용성, 동시성, crash/restore, backup round trip과 권한 동작은 아직 미확인이다.
- 단일 concurrency, bounded population, 명시적으로 알려진 family/prior inventory,
  near-clone Unchecked, v1 claim adapter 보류, per-item seal 검증 비용이 현재 한계다.
  snapshot/권리/family/annotation 참조는 외부 진위를 스스로 인증하지 않는다.

## 12. M3.0-C 선행 조건

M3.0-C를 진행하지 않았다. 먼저 M3.0-B의 전용 PostgreSQL 검증 gate를 해결해야 한다.
독립 테스트 DB에서 migration 0009와 새 7개 통합 테스트, 기존 PG 회귀를 실행하고,
Neo4j·backup 도구가 준비되면 나머지 기존 gate와 실제 backup/restore fingerprint까지
확인해야 한다. 운영 DB에는 이를 직접 적용하지 않는다.

그 뒤 immutable manifest/replay ID에 독립 Gold revision/provenance를 연결하고 실제
주석자·독립성·조정 판정·접근/이용 검토 증거를 설계해야 한다. source family의 미확인
범위, 근접 복제 검토, v1 claim의 conditions를 임의 추정하지 않는 adapter 계약도 정해야
한다. 재사용 인터페이스는 DatasetManifestV2, ReplayDefinition/ReplayResult, replay_store
runner와 M3.0-A Gold/Prediction/scorer 및 raw-count micro aggregation이다. 현재 engineering
통과를 연구·사람 검증 통과나 M3.0-B 전체 완료로 바꾸지 않는다.
