# M3.0-C1 구현·검증 보고서

C1 typed annotation envelope, allowlist blind packet, 순수 권한 정책과 결정적 workflow를
구현했다. 필수 24개 반례를 포함한 신규 테스트 41개와 기존 일반 Rust 테스트 103개가
통과했다. 실제 인간 주석, HTTP 인증, DB 접근 격리 및 Gold 봉인은 검증하지 않았다.

| 구분 | 결과 |
|---|---|
| engineering_status | **PASS — C1 구현·필수 회귀 완료** |
| integration_status | **PURE_KERNEL_PASS / EXTERNAL_DB_SKIP** — C1 메모리 계약 검증 완료, 기존 DB·Neo4j 38개 이번 실행 SKIP; C2 인증·저장 미구현 |
| research_status | **INCONCLUSIVE** — 독립적인 실제 정답·인간 검증 없음 |
| human_evidence_status | **ABSENT** — 실제 인간 증거 없음; 외부 인증 선언 fixture도 UNVERIFIED_DECLARATION 유지 |

## Git preflight와 작업 위치

- 최초 공유 checkout: `main`, HEAD `23145c6c18e89360d055632a0327cb1036cf2e62`, clean.
- `git fetch origin main`으로 실제 원격을 확인했다. fetched `origin/main`은
  `15c9991b60661bee8530b532a34964d7c2ee702f`였다. 로컬 main은 0 ahead / 4 behind.
- fetched main에는 M3.0-A `9446990`, M3.0-B `f43ab09`가 포함된다.
  PR #1/#2 merge와 두 구현의 모듈·테스트·보고서 존재를 확인했다.
- 다음 명령으로 별도 작업 공간을 만들었다.

```bash
git fetch origin main
git worktree add -b phase3/m30c1-human-kernel \
  /home/skldghk/projects/oie-restore/OIE/.oie/worktrees/m30c1-human-kernel \
  15c9991b60661bee8530b532a34964d7c2ee702f
```

이후 모든 변경과 검증은 이 worktree에서 수행했다. 최종 HEAD도 `15c9991…`로 유지됐다.
원래 공유 main은 `23145c6…`, clean 상태로 보존했다. reset/clean/stash, commit/push/PR/merge를
수행하지 않았다. fetch와 worktree 생성을 위한 Git metadata 변경 이외의 history 변경은 없다.
[preflight.json](preflight.json)에 기존 tracked 파일 556개의 SHA-256과 frozen 대조를 보존했다.

## 기존 코드 감사와 재사용

README, ARCHITECTURE 및 임무의 13개 필수 파일을 구현 전에 읽었다.

| 기존 경계 | 감사 결과와 C1 적용 |
|---|---|
| evaluation.rs | 기존 DB/v1 계약과 `Vec<Value>` label 경로 보존; module export 3줄만 추가 |
| protocol_v2.rs | EvidenceText/Anchor, Span, Gold, Identity, Coverage, Completeness, ClaimAnnotation, ordered Modality와 Gold::validate 재사용 |
| scoring.rs | 의미·집계 그대로 유지; Computed/Inconclusive/Absent 또는 UnverifiedDeclaration 상태 타입 재사용 |
| dataset.rs | 봉인된 DatasetManifestV2::verify/selected/manifest_hash, 전체 Attribution, content-addressed digest 재사용 |
| replay.rs / replay_store.rs | 실행 정의·adapter·DB 게시/lease 경계를 읽고 보존; human 커널에서 호출하거나 변경하지 않음 |
| access.rs | Public/Reader/Admin의 계층을 인간 역할로 재사용하지 않음 |
| evaluation_v2/replay_v2 tests | 기존 fixture·API 회귀 유지; replay_fixture의 synthetic 문서·seal helper만 신규 테스트에서 재사용 |
| 기존 문서·보고서 | v2/Replay 계약과 일치 확인. README/M3B 최초 REPORT의 과거 PARTIAL 설명과 후속 INTEGRATION_REPORT의 PASS_REPORTED_38 / RAW_STDOUT_PENDING을 구별 |

Phase 2.75 kernel-freeze의 15개 항목 중 14개는 시작부터 일치했다. `evaluation.rs`는
fetched main에서 이미 A/B module export가 추가되어 frozen hash와 달랐다. 그 차이를
새 C1 손상으로 세지 않았으며 frozen manifest 자체는 수정하지 않았다.

## 변경 파일과 인터페이스

- `human_protocol.rs`: HumanStudyDefinitionV1, AssignmentDefinitionV1, AuthenticatedActor,
  BlindAnnotationPacketV1, HumanAnnotationEnvelopeV1, ExposureRecord, GoldCandidate,
  AdjudicationDecisionV1, make_blind_packet, validate_annotation, canonical_annotation,
  안전한 decode 함수와 정적 오류 코드.
- `human_policy.rs`: 6개 평면 역할, HumanAction, trusted AccessState, authorize_action.
- `human_workflow.rs`: HumanWorkflow, WorkflowCommandV1, apply_command, SubmissionRef,
  AdjudicationInputSet, append-only revision/lock/exposure/decision 이력.
- `human_evaluation.rs`: 수기 synthetic fixture 기반 신규 테스트 41개.
- [EVALUATION_HUMAN.md](../../EVALUATION_HUMAN.md): wire 계약, 호출 순서와 C2 경계.
- 기존 `evaluation.rs`: 위 세 모듈 export만 추가. 새 의존성과 SQL은 없다.

GoldCandidate의 큰 Gold 값은 Box로 보관해 Clippy large_enum_variant를 해소했다.
JSON 표현과 기존 Gold v2 타입·의미는 바뀌지 않는다.

## Blindness·검증·권한

packet의 최상위 필드는 정확히 `schema_version`, `assignment`, `document`, `attributions`,
`instructions`, `kb_snapshot`, `context`, `binding`이다. 봉인된 정확한 텍스트, 모든 출처,
본인 배정과 동결된 참조만 담는다. 기존 DB row를 받아 필드를 제거하는 구현은 없다.
prediction/extractor/confidence/peer label/과거 판정/sealed gold/recommended span을
입력 인자로 받거나 해당 출력 필드를 갖지 않는다. 사전 target plan의 실제 독립성은
외부 증빙 대상이며 C1이 provenance를 추측하지 않는다.

manifest와 source/evidence, 저장 텍스트·UTF-8 인용, 지침/KB/context/input hashes,
version, study/round/case/task, authenticated actor와 외부 작성자/provenance, 작업별
coverage 및 annotation 완전성을 검증한다. 미시도, 부분 완료, 기권, identity Undetermined,
NotEntity, v2 표현 불가는 각각 별도 상태다. category 미판정은 UnresolvedCategoryMention으로
보존하며 허구 category를 만들지 않는다. Partial과 표현 불가는 as_gold로 반환하지 않는다.

unknown JSON field와 잘못된 중첩 span도 거부한다. 외부 decoder는 4 MiB를 넘는 입력을
거부하고 serde의 원본 오류를 버린다. C1 민감 컨테이너의 Debug와 HumanError에는
주석·정답·원문을 담지 않는다. 직렬화는 권한을 통과한 전달/보존 용도이며 logging 용도가 아니다.

| 주체·행위 | 전제 / 결과 |
|---|---|
| 작성자 packet·revision | 본인 principal + participant + study 일치; 다른 배정은 거부 |
| 작성자 peer revision | 본인 활성 lock + peer exposure receipt; 상대 현재 locked submission만 반환, 초안 거부 |
| 작성자 prediction/sealed gold | custodian/operator 역할을 함께 가져도 거부 |
| 판정자 | case 배정에 같은 principal/participant로 참여한 이력이 있으면 거부 |
| owner | reopen/withdraw만 추가 허용; 다른 사람 label 열람·제출 권한 없음 |
| custodian/operator | 판정 완료 상태에서 각 gold/prediction 정책만 허용, case participant는 거부 |
| auditor | 노출 기록 가능, label·판정 권한 없음 |
| 노출된 participant | 계정·round 변경과 reopen 이후에도 같은 case/task의 독립 제출 거부 |

participant 동일성은 계정 ID가 아닌 외부 `(authority, subject)`로 비교하고 proof reference
회전은 다른 인간으로 세지 않는다. 합성 participant는 fixture 독립 입력일 뿐 인간 증거가 아니다.
외부 인증/identity 선언 생성자도 실제 신원을 인증하거나 연구 게이트를 통과시키지 않는다.

## 상태 전이와 결정성

| 전이 | 권한·전제 | 보존 결과 |
|---|---|---|
| Assigned → Draft → Submitted | 본인·미노출; NotAttempted 제출 거부 | 매 명령 새 revision |
| Submitted → Locked | 본인·미노출, 제출 존재 | immutable SubmissionRef와 lock 이력 |
| Locked/기타 → Exposed | auditor/operator 또는 잠긴 본인의 peer receipt | 노출 append; 과거 독립 lock 보존 |
| → AdjudicationPending | 비참여 판정자, 같은 binding과 서로 다른 participant의 활성 lock ≥2 | 입력 revision 집합과 판정자 peer exposure |
| Pending → Adjudicated | 현재 입력집합·head·actor 일치 | 새 후보 결정과 판정 노출 이력 |
| → Reopened | owner, 제출/잠금/노출 상태 | 활성 lock/pending만 해제; 과거 revision/lock/결정 보존 |
| → Withdrawn | owner, 미철회 상태 | 활성 참조만 해제; 이력 보존 |

모든 명령은 expected head/input fingerprint/key/reason/logical time을 검증한다.
같은 key와 canonical payload·actor는 멱등 처리하고, 변경 payload는 충돌 처리한다.
새 key의 stale head와 역행 logical time은 거부한다. 현재 시각/RNG/DB/network 호출은 없다.
unordered collection은 정규화하지만 modality stack은 순서를 유지한다.

판정자는 peer 입력을 받거나 결정할 때도 노출 이력을 남긴다. 다른 판정자의 과거 후보 읽기는
자기 PriorAdjudication receipt 뒤에만 허용된다. 이 ledger를 후속 round에 넘기면 판정자를
독립 작성자로 재배정하더라도 제출할 수 없다. C1은 이 모델의 DB commit을 구현하지 않는다.

## TDD와 수정 이력

1. [tdd-red.txt](tdd-red.txt): 24개 필수 반례를 먼저 작성했다. 구현 모듈 부재로
   unresolved imports, exit 101. 이 단계는 테스트 본문 실행 24 FAIL이라는 뜻이 아니다.
2. [green-attempt-1.txt](green-attempt-1.txt): 첫 구현에서 command enum의 `kind` tag와
   exposure 필드 충돌로 컴파일 실패. wire tag를 `action`으로 분리했다.
3. [green-attempt-2.txt](green-attempt-2.txt): 필수 24/24 PASS. 이후 warning과 추가 경계를 보강했다.
4. [policy-counterexample-red.txt](policy-counterexample-red.txt): 32개 중 31 PASS / 1 FAIL.
   peer 노출 후 상대의 초안 revision까지 읽히는 실제 정책 결함을 잡았다.
   현재 잠긴 submitted revision만 반환하도록 수정해 [32/32 GREEN](policy-counterexample-green.txt).
5. [extended-attempt-1.txt](extended-attempt-1.txt): 중복 decoder 검사 제거 중 남은 식별자로
   컴파일 실패. 기존 v2 DTO의 unknown-field 검증을 재사용하는 단일 decoder로 정리했다.
6. [human-tests.txt](human-tests.txt): 확장 테스트 39 PASS. 판정자 관찰 이력까지 추가한
   최종 41개는 아래 전체 Rust 로그에서 PASS다.
7. Clippy 첫 시도는 큰 GoldCandidate enum, 두 번째는 fixture의 존재하지 않는 Scope::default,
   세 번째는 중첩 if 스타일을 지적했다. 각각 Box, 명시적 Scope fixture, let chain으로 수정했다.
   [첫 시도](clippy-attempt-1.txt), [두 번째](clippy-attempt-2.txt), [세 번째](clippy-attempt-3.txt)를 보존했다.

필수 반례 1–8은 actor/packet/UTF-8/evidence/hash 테스트, 9–12는 identity·미시도·부분·category
테스트, 13–16은 participant/노출/판정 충돌/study-round 테스트, 17–21은 stale/idempotency/
이력/canonical/modality 테스트, 22–24는 표현 불가/합성 증거/기존 계약 및 해시 보존으로 확인했다.
추가로 flat role, provenance 위조, nested unknown field, 전체 출처, peer 초안 차단,
외부 identity alias/proof 회전, 후속 round 원장, 판정자의 노출과 후보 history를 검증했다.
기대값은 수기 fixture·고정 참조·명시적 거부/카운트로 작성했다.

## 실행 결과

모든 검증 stdout/stderr는 `set -o pipefail`과 `2>&1 | tee <log>`로 저장했다.
실행 위치는 위 worktree다. Rust 1.100.0 / Cargo 1.100.0 / Python 3.14.4를 사용했다.
자세한 도구 존재 및 비밀값을 제외한 설정 유무는 [environment.json](environment.json)에 있다.

| 실제 실행 명령 | 결과 | 로그 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS, exit 0 | [fmt](fmt.txt) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, exit 0 | [Clippy](clippy.txt) |
| `cargo test --workspace --locked` (기본 sandbox) | FAIL: 기존 loopback fixture 3개 소켓 생성 EPERM; C1 41/A 36 PASS 이후 중단 | [제약 재현](rust-tests-sandbox.txt) |
| `cargo test --workspace --locked` (허용된 호스트 실행) | **144 PASS / 0 FAIL / 38 ignored**, exit 0; C1 41 + 기존 103 | [전체 Rust](rust-tests.txt) |
| `cargo build --workspace --locked` | PASS, exit 0 | [build](build.txt) |
| `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'` | **3 PASS**, exit 0 | [Python](python-tests.txt) |
| `git diff --check` 및 신규 파일 whitespace 확인 | PASS | [최종 검토](diff-review.json) |
| 기존 38 DB·Neo4j ignored 테스트 | **SKIP — 이번 실행 0개** | 아래 사유 |
| `graphify update .` | SKIP — graphify가 PATH에 없음 | environment.json |

초기 Python 실행에서 추적된 pyc 3개가 갱신됐다. 해당 부수효과만 preflight HEAD의 검증된
바이트로 복구했고, 최종 실행에는 PYTHONDONTWRITEBYTECODE를 사용했다. 기존 파일의 사용자
변경을 덮어쓰거나 삭제하지 않았다.

PostgreSQL 17.12 psql/pg_dump와 Docker는 실행 환경에 존재한다. `TEST_DATABASE_URL`과
Neo4j 인증 설정이 없다. 이는 호스트에 서비스가 없다는 판정이 아니며, 전용 테스트 DB에
연결할 수 있는 확인된 설정이 이번 세션에 없다는 뜻이다. DB 생성·migration·데이터 쓰기나
Neo4j namespace 작업을 하지 않았다. 기존 M3B INTEGRATION_REPORT의 사용자 보고 38/38 PASS는
그대로 보존하며 이번 C1 실행 PASS로 다시 세지 않는다. C1 자체는 DB 테스트를 필수로 하지 않는다.

## 보존 근거와 최종 diff

[최종 SHA-256 대조](preservation.json): 기존 tracked 파일 556개 중 허용된 `evaluation.rs`
3개 export 추가 외 **555/555 바이트 동일**, 누락 0. migration **0001–0009 9/9 동일**.
Phase 2.75 frozen manifest와 artifacts, 기존 source evidence/fixture, A/B 구현·보고서,
extractor/scorer/replay adapter, DB/그래프 코드, Cargo.toml/Cargo.lock 모두 보존했다.

기존 코드 diff는 export 3줄뿐이다. 신규 Rust 모듈·테스트와 문서/로그도 별도로 검토했다.
실제 DB/Neo4j 상태 보존을 새 통합 실행으로 측정했다는 뜻은 아니다. 이 작업은 해당 서비스에
접속하거나 기존 namespace를 변경하지 않았다는 실행 범위와 파일 해시 보존으로 한정된다.

## 한계와 C2 인터페이스

- AuthenticatedActor는 trusted external auth 계약이다. actor·roles·participant 증빙을 HTTP
  입력에서 복사해서는 안 된다. 실제 인증, role revocation, cross-authority 동일인 매핑과
  인간 독립성은 검증하지 않았다.
- C2는 study/case registry, immutable assignment/target plan/context 승인 증빙, 전체 노출 원장,
  canonical command·revision·이벤트의 원자적 append와 unique key/head 검사를 제공해야 한다.
  `new`를 새 round처럼 호출해 이력을 생략하는 우회도 authoritative registry에서 막아야 한다.
- C2는 receipt commit 뒤 label을 공개하고, private read API 및 안전 decoder를 경유해야 한다.
  순수 AccessState 값을 요청자의 주장으로 구성해서는 안 된다. 현재 이벤트 hash chain은
  서명·tamper-proof 저장·DB 동시성 보장이 아니다.
- 새 context/지침은 새 binding이 필요하다. 표현 불가와 미판정을 억지로 Gold로 채우지 않으며
  후속 연구에서는 실제 reviewer·independence·adjudication 증거가 필요하다.
- Gold candidate는 후보에 한정된다. 실제 독립 인간 Gold 승인/봉인과 연구 PASS를 만들지 않는다.
  자동 identity promotion/fact verification은 계속 false다.

C2·C3·C4·C5의 인증·DB·UI·실제 인간 판정 구현은 시작하지 않았다.
