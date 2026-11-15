# M3.0-B Integration Verification Gate

2026-11-15 (Asia/Seoul), PostgreSQL·Neo4j 통합 결과 반영.

**사용자가 실제 실행한 통합 테스트는 38/38 PASS로 보고됐다.** 이전 BLOCKED/PARTIAL 판정은
테스트 실행 결과 기준으로 해소됐다. 다만 38개의 원시 stdout은 파일로 저장되지 않았고 사용자가
별도 전달할 예정이므로, 현 상태는 **PASS_REPORTED_38 / RAW_STDOUT_PENDING**으로 구분한다.
이번 Codex 세션이 38개를 직접 재실행하거나 stdout 전체를 검토했다고 표시하지 않는다.
semantic backup/restore는 보존된 원시 JSON과 archive/manifest를 직접 확인했다.

| 상태 | 현재 판정·증거 수준 |
|---|---|
| engineering_status | PASS_REEXECUTED: 일반 Rust 103개·Python 3개, fmt·Clippy·locked build 재실행 통과 |
| integration_status | PASS_REPORTED_38: 사용자 실제 실행 요약 기준 38/38 PASS; raw stdout 후속 보강 대기 |
| research_status | INCONCLUSIVE: 독립 실제 정답·의미 성능 검증 없음 |
| human_evidence_status | ABSENT: 실제 독립 사람 annotation/adjudication을 생성하지 않음 |

자동 source activation·identity promotion·fact verification은 계속 비활성이다.
M3.0-C/M3.1은 진행하지 않았다.

## 통합 테스트 실행 결과와 출처

| Suite | 실제 실행 보고 | 출처 |
|---|---:|---|
| Replay PostgreSQL (`replay_postgres`) | 7/7 PASS | 사용자 terminal 결과 |
| Discovery | 4/4 PASS | 사용자 terminal 결과 |
| Evaluation | 1/1 PASS | 사용자 terminal 결과 |
| Pipeline | 3/3 PASS | 사용자 terminal 결과 |
| Reliability | 9/9 PASS | 사용자 terminal 결과 |
| Resilience | 5/5 PASS | 사용자 terminal 재실행 결과 |
| Semantics | 5/5 PASS | 사용자 terminal 결과 + 아래 원시 semantic restore 증거 |
| Temporal Graph | 4/4 PASS | 사용자 terminal 결과 |
| **총계** | **38/38 PASS** | 원시 stdout 별도 전달 예정 |

[사용자 실행 결과 기록](integration-confirmation/reported-integration-results.json)에 suite별 수,
실행 주체, raw stdout의 미보관·후속 전달 상태를 명시했다. 이 요약을 원시 stdout인 것처럼
재구성하지 않았다. 실제 명령 이력·binary/source fingerprint도 제공되지 않아 추정하지 않았다.
이전 [분류](integration/test-classification.json)는 PG-only 24개, PG+Neo4j 4개,
PG+backup/CREATEDB 2개, PG+role 권한 1개였고 새 replay 7개를 합하면 38개다.

**실패 이력도 보존한다.** resilience 최초 실행은 `pg_dump` 부재로 4개 통과·1개 실패였다.
사용자가 PostgreSQL 17 클라이언트를 설치한 뒤 동일 테스트를 재실행하여 5/5 PASS했다고
확인했다. 이는 환경 의존성 해결 후 재검증이며 최초부터 전부 통과했다고 소급 기록하지 않는다.
초기 실패·재실행 stdout도 현재는 별도 파일이 없다.

이전 Codex 표면의 DB 부재 조사는 당시의 관찰이다. 별도 호스트에 도구/서비스가 없다는
증명이 아니었고, 이번 사용자 실행 결과와 충돌하지 않는다. 당시 보고서 전체는
[변경 전 사본](integration-confirmation/INTEGRATION_REPORT.before.md)으로 남겼다.

## Semantic backup/restore 원시 증거

원시 복원 보고서:
`/tmp/oie-semantic-backup-f584b1c6-a509-4e1e-bb64-6d4b56486ed0/restore-ce1438ea-0f11-430e-8b3a-ac47e307e332-report.json`.
source 파일 SHA-256과 허용된 측정 필드를
[semantic-restore-evidence.json](integration-confirmation/semantic-restore-evidence.json)에 기록했다.
원문·archive payload·인증정보는 저장소로 복사하지 않았다.

| 항목 | 실제 원시 결과 |
|---|---|
| PostgreSQL major | 17 |
| snapshot_at | 2026-11-15T05:58:48.925793Z |
| verified_at | 2026-11-15T05:58:49.840254004Z |
| exact_restore_match | true |
| historical_evidence_after_migration_unchanged | true |
| application_read_ok | true |
| integrity.ok / integrity_ok / schema_current | 모두 true |
| integrity checks | **41개 모두 0**, migration_errors·evaluation_v2_integrity_errors도 0 |
| RTO | **0.7308초** (원시값 0.730848498초) |
| production_rpo_guarantee | **null — 운영 환경 RPO 보장 없음** |

추가로 원본 `manifest.json`과 실제 `database.dump`의 크기·SHA-256을 읽기 전용으로 대조했고
일치했다. restore 보고서와 backup manifest의 **57개 테이블 fingerprint 전체가 같았다**.
[source/backup 비교](integration-confirmation/semantic-backup-verification.json)에 결과가 있다.
역사적 evidence 8개 테이블의 fingerprint와 semantic_runs 1개, semantic_publications 4개,
semantic_resolutions 2개도 기록했다. 과거 증거가 migration 후에도 보존됐다는 원시 flag와
현재 source의 fingerprint 비교 절차를 함께 확인했다.

이 archive의 evaluation v2 7개 테이블은 존재하지만 row 수는 모두 0이다. 따라서 이 복원
결과를 **비어 있지 않은 v2 dataset/replay 이력의 backup/restore 증명으로 확대하지 않는다**.
그 범위는 추가 증거가 필요하다. semantic·기존 evidence 복원 exact match와는 구별한다.

RTO는 원시 정의대로 격리 DB 생성부터 archive restore, fingerprint 비교, migration,
integrity 및 application read까지의 해당 테스트 측정이다. 운영 장애 전체 복구 시간이나
SLO가 아니다. 복구 지점은 **exported consistent snapshot**이며 이후 커밋은 포함하지 않는다.
**운영 환경의 RPO·무손실·지속 WAL/PITR 보장은 제공하지 않는다.**

## 이번 세션의 일반 회귀 재실행

요청대로 통합 결과 확인 뒤 일반 검사만 재실행했다. DB URL·credentials를 추정하거나
운영 DB에 추가 migration을 적용하지 않았다. 일반 Rust 테스트의 ignored 38개는 기본 실행의
선택적 테스트 표시이며, 위 사용자 실행 38/38 결과와 별개의 실행 기록이다. 이번 세션이
ignored 항목을 PASS로 바꾸어 세지 않았다.

| 실제 실행 명령 | 실제 결과 | 이번 세션 로그 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS, exit 0 | [fmt](integration-confirmation/fmt.txt) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, exit 0 | [Clippy](integration-confirmation/clippy.txt) |
| `cargo test --workspace --locked` | **103 PASS / 0 FAIL / 38 ignored**, exit 0 | [Rust](integration-confirmation/rust-tests.txt) |
| `cargo build --workspace --locked` | PASS, exit 0 | [locked build](integration-confirmation/build.txt) |
| `python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'` | **3 PASS**, exit 0 | [Python](integration-confirmation/python-tests.txt) |

위 최초 재실행 stdout/stderr는 합쳐 파일로 직접 보존했다. 이후 사용자 요청에 따라 추가
검증 출력은 `set -o pipefail` + `tee`를 사용한다. 원시 실행 로그와 실제 exit code를 함께
보존하며 인증정보·쿠키·원문을 출력하지 않는다. 검증 명령을 단순히 `tee`의 exit 0만으로
통과 처리하지 않는다. 이번 전체 결과는
[verification.json](integration-confirmation/verification.json)에 정리했다.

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

## 기존 변경·frozen artifacts·Git diff 검토

시작 HEAD `9446990f05bf430ca5b30a155748ae2700818139`, branch `phase3/m30b-replay`와 기존
tracked/untracked 변경을 보호했다. 이번 작업은 이 통합 보고서와 새 검증 근거만 수정·추가하며
Rust/Python source, migration 0001–0009, Cargo.lock·의존성, 과거 실행 로그·동결 자료를
변경하지 않았다. semantic archive/manifest도 읽기 전용으로 확인했다.

[preflight](integration-confirmation/preflight.json), [보존 비교](integration-confirmation/preservation.json),
[보고서 변경 diff](integration-confirmation/INTEGRATION_REPORT.diff), Git diff 점검으로 확인했다.
기존 tracked diff는 이번 작업 전부터 있던 README/evaluation.rs/resilience.rs 변경이다.
새 보고서의 untracked diff도 변경 전 사본과 비교했다. reset/clean/stash/commit/push는 없다.

## 남은 증거 범위와 후속 기록

- 38개 통합 테스트의 raw stdout·정확한 실행 명령·실행 환경/binary fingerprint는 후속 전달·
  보강 대상이다. 사용자 실행 보고와 직접 확인한 원시 JSON을 구별해 기록했다.
- resilience의 최초 환경 실패와 클라이언트 설치 후 재실행 성공을 함께 유지한다.
- 이번 semantic archive는 v2 테이블이 비어 있다. nonempty v2 backup/restore, 운영 RPO,
  운영 성능·장애 전체 복구, 독립 의미 정확도·사람 검증은 이 결과로 주장하지 않는다.
- PreparedReplay는 CPU 경로에서만 비교했고 DB runner/publish 연결은 여전히 보류다.
  DB의 가변 authority·lease·권한·commit 상태를 캐시하지 않는다.
- 이후 검증은 stdout/stderr를 `tee`로 저장하고 실제 명령 exit code·환경·source hash를
  함께 보존한다. 복원/테스트 자료를 자동 삭제하지 않는다.

통합 테스트 실행 결과는 사용자 보고 기준 38/38 PASS로 반영했으며, 과거의 환경 BLOCKED를
현재 테스트 실패로 유지하지 않는다. 원시 stdout이 추가되면 증거 상태를 보강할 수 있다.
연구/사람 검증은 계속 INCONCLUSIVE/ABSENT다.
