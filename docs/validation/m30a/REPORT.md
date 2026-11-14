# M3.0-A 구현·검증 보고서

실행일: 2026-11-15 (Asia/Seoul). 범위: typed evaluation v2와 CPU 순수 결정론적 채점.
M3.0-B/C의 표본 동결·DB 저장·사람 주석 워크플로는 진행하지 않았다.

**판정: M3.0-A의 인메모리 엔지니어링 구현과 가용 회귀 검증 완료.**
fmt/clippy/locked test/build 및 기존 Python 회귀 검증은 PASS다. 전용 DB가 없어
31개 opt-in 통합 테스트는 미실행이며 DB/그래프 실데이터 호환성은 동적 검증하지 못했다.
독립 실제 정답·사람 검증이 없으므로 **research_status = INCONCLUSIVE**,
**human_evidence_status = ABSENT**다. 자동 개체 확정·자동 사실 판정은 계속 비활성이다.

## A. Repository audit

- 실제 저장소: `/home/skldghk/projects/oie-restore/OIE`.
- 시작 HEAD: `23145c6c18e89360d055632a0327cb1036cf2e62`, 시작 branch: `main`.
  요청서의 커밋은 실제 존재하며 현재 baseline 커밋과 같았다. 저장소에는 복구 baseline
  커밋 한 개가 있었고 working tree는 깨끗했다. 과거 문서의 “HEAD 없음”은 당시 기록이다.
- 작업 branch: `phase3/m30a-evaluation`. HEAD는 그대로이고 변경은 미커밋 상태다.
  파일 삭제·reset·stash·push·기존 인증정보 변경을 수행하지 않았다.
- README, ARCHITECTURE, 기존 evaluation/semantic/general 코드와 관련 Rust/Python
  테스트를 구현 전에 읽었다. 현 구조는 단일 `oie` crate의 `evaluation.rs`이며,
  기존 평가는 DB 샘플링·prediction·annotation·adjudication workflow였다.
  `Labels.entity_mentions/claims`는 `Vec<Value>`이고 summary는 기존에도 INCONCLUSIVE다.
  Python 채점기는 별도 회귀 비교기다. 새 scorer로 기존 결과를 재계산하지 않았다.
- `semantic::{Span, Literal, Scope}`, `knowledge::Identifier`, 기존 anyhow/serde/
  serde_json/uuid 의존성을 재사용했다. extraction/resolve rule과 frozen kernel은 수정하지 않았다.
- 실제 migration 최신 번호는 **0008_discovery.sql**이다. 0007은 evaluation workflow용이다.
  0001–0008을 변경하지 않았고 새 migration도 만들지 않았다.
- Phase 2.75 `PROTOCOL.md`, `kernel-freeze.json`, `kernel-fingerprint.json`, frozen
  tarball이 존재한다. 동결 manifest의 15개 source/config hash가 시작 시 전부 일치했다.
  manifest에는 fresh held-out/public sample와 independent human gold가 없다고 기록돼 있다.
  구현 후 14개 파일은 그대로이고 evaluation.rs는 v2 module export 3줄만 추가됐다.
  기존 evaluation 구현은 이 export를 제거하면 byte 단위로 baseline과 같다.

근거: [preflight.json](preflight.json), [환경](environment.json),
[보존 비교](preservation.json). 시작 시 추적된 424개 파일 중 **422개는 동일**하고,
기존 파일 수정은 README와 evaluation.rs뿐이며 누락/예상 밖 변경은 0개다.

## B. Implemented changes

| 파일 | 역할 |
|---|---|
| `crates/oie/src/evaluation/protocol_v2.rs` | v2 Gold/Prediction, anchor, identity, 부분 주석, provenance 및 strict validation |
| `crates/oie/src/evaluation/scoring.rs` | 순수 exact one-to-one 채점, 원시 수·비율·상태 출력 |
| `crates/oie/src/evaluation.rs` | 위 두 public submodule export만 추가 |
| `crates/oie/tests/evaluation_v2.rs` | 독립 합성 기대값 기반 36개 회귀 테스트 |
| `crates/oie/tests/fixtures/evaluation_v2/accounting.json` | 사람이 읽을 수 있도록 수기로 작성한 TP/FP/FN·분자/분모 oracle (assistant 작성) |
| `docs/EVALUATION_V2.md`, `README.md` | API·범위·지표·미판정 정책 문서 및 진입 링크 |
| `docs/validation/m30a/` | 이 보고서, audit/검증/보존 JSON 및 성공·실패 실행 로그 |

인터페이스:

```rust,ignore
Gold::validate(&EvidenceText) -> anyhow::Result<()>
Prediction::validate(&EvidenceText) -> anyhow::Result<()>
score(&EvidenceText, &Gold, &Prediction) -> anyhow::Result<Score>
ClaimAnnotation::complete(ClaimContent) -> ClaimAnnotation
ClaimAnnotation::as_complete() -> Option<ClaimContent>
```

`Gold`는 schema_version=2, document/evidence UUID, 주석 provenance, task별 exhaustive
coverage, mention/claim labels를 갖는다. `Known`, `Nil`, `Undetermined`, `NotEntity`를
분리하며 KB snapshot도 정확 일치에 포함한다. legacy null identity를 NIL로 추정하는
adapter는 만들지 않았다. 공개 legacy 타입·CLI·HTTP·SQL 경로는 그대로다.

Complete claim은 subject/predicate/object-or-literal, polarity, modality, attribution,
Scope, conditions가 모두 명시된 Value여야 한다. Partial은 아는 값을 보존하면서
미주석/미판정 슬롯을 유지한다. 단위와 canonical quantity/context는 기존 Literal에 있다.
nullable attribution/Scope 필드의 누락과 명시적 null을 구별하고 중첩 typo도 거부한다.

매칭은 지표별 canonical key의 multiset 교집합이다. 하나의 gold에는 최대 하나의 TP만
생기고 중복 예측은 FP다. 동률 예측은 같은 key의 동치 원소라 임의 local ID 선택이
불필요하다. claim 내부 ID는 span으로 치환하고 condition 순서는 정렬한다. 잘못된
Known은 FP와 FN을 동시에 만든다. 비율의 분모가 0이면 JSON null이다.

한 mention span의 여러 gold 대안이나 동등한 full claim 중복은 거부하고 adjudication을
요구한다. 서로 다른 완전 claim은 같은 evidence anchor에도 각각 둘 수 있다. 자동
동의어/시간/단위 의미 동치화를 추가하지 않았다. 이 정책과 부분 주석의 우선순위는
[평가 v2 명세](../../EVALUATION_V2.md)에 정의했다.

Gold의 잘못된 anchor는 오류로 거부한다. Prediction::validate도 strict하다. 다만 scorer는
구조가 맞고 quote/range만 틀린 예측을 invalid anchor 및 매칭 불가능한 FP로 기록한다.
다른 문서/evidence UUID와 잘못된 내부 참조는 scorer에서도 오류다. anchor validity는
유효한 원문 인용 비율이며 주장 진실성·의미 정확성 검증이 아니다.

scorer의 engineering_status는 계산 성공을 나타내는 COMPUTED다. 실행하지 않은 test
suite를 PASS로 추정하지 않는다. 이 보고서의 engineering PASS는 아래 실제 실행 근거에
한정한다. HumanClaimed provenance도 UNVERIFIED_DECLARATION이고 research는 INCONCLUSIVE다.

## C. Verification results

| 실행 명령 | 결과 | 근거 |
|---|---|---|
| `cargo fmt --all -- --check` | PASS, exit 0 | [fmt.txt](fmt.txt) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, exit 0 | [clippy.txt](clippy.txt) |
| `cargo test --workspace --locked` | PASS, 73 passed / 0 failed / 31 ignored | [rust-tests.txt](rust-tests.txt) |
| `cargo build --workspace --locked` | PASS, exit 0 | [build.txt](build.txt) |
| `cargo test --locked --test evaluation_v2` | PASS, 新36 passed / 0 failed | [v2-tests.txt](v2-tests.txt) |
| `python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'` | PASS, 기존 3 tests | [python-tests.txt](python-tests.txt) |
| `TEST_DATABASE_URL=<dedicated-db> cargo test --workspace --locked --test pipeline --test reliability -- --ignored --nocapture` | SKIP | 전용 URL·PG/컨테이너 도구 없음 |
| `graphify update .` | SKIP | 실행 파일·Python module 없음 |

Rust 통과 수는 **새 v2 36 + 기존 37 = 73**이다. 현재 checkout의 기존 기본 실행 대상은
37개이며 기존 opt-in 31개를 통과 수에 넣지 않았다. 요청서의 과거 58개 통과 기록은
이번 환경의 측정치로 재사용하지 않았다. ignored 세부 수:

| 기존 suite | passed | ignored |
|---|---:|---:|
| lib | 19 | 0 |
| discovery / discovery_unit | 2 | 4 |
| evaluation | 0 | 1 |
| general_unit | 3 | 0 |
| pipeline | 4 | 3 |
| reliability | 2 | 9 |
| resilience | 0 | 5 |
| semantic_unit | 7 | 0 |
| semantics | 0 | 5 |
| temporal_graph | 0 | 4 |

TDD·실패 이력은 삭제하지 않았다.

1. 타입·구현보다 먼저 25개 테스트와 수기 oracle을 작성했다. 첫 실행은 v2 module이 없어
   import compile failure였다: [tdd-red.txt](tdd-red.txt).
2. 초기 구현에서 Rust use path 문법 오류를 고친 기록도 보존했다:
   [tdd-implementation.txt](tdd-implementation.txt). 이후 25개 통과:
   [tdd-green.txt](tdd-green.txt).
3. JSON strictness 반례 3개를 추가했다. **26 PASS / 2 FAIL**로 누락 attribution과
   unknown nested Scope 필드 수용을 실제 재현했다:
   [tdd-strict-json-red.txt](tdd-strict-json-red.txt).
   기존 semantic 타입을 바꾸지 않고 v2 deserialization 경계에서 필수 nullable 필드와
   정확한 nested shape를 검사해 **28 PASS**가 됐다:
   [tdd-strict-json-green.txt](tdd-strict-json-green.txt).
4. 동률·복수 claim·조건 순서·판단 불가·잘못된 nested quote 등 8개를 보강해 최종 36개를
   통과했다. 예상값은 scorer 출력으로 생성하지 않고 테스트/JSON에 상수로 기록했다.
5. 첫 전체 Rust 실행은 기존 pipeline의 로컬 fixture socket을 sandbox가 거부하여
   3개 실패했다: [rust-tests-initial.txt](rust-tests-initial.txt).
   동일 명령을 loopback이 허용된 실행으로 재시도해 전체 73개가 통과했다.
   fixture 서버 외 공개 네트워크 수집은 수행하지 않았다.

전용 DB URL은 없고 postgres/psql/pg_ctl/initdb/docker/podman도 없다. sandbox의
5432 probe는 PermissionError여서 실제 DB 부재를 증명하는 자료로 해석하지 않았다.
DB를 설치·생성하거나 기존 URL/인증정보를 추정하지 않았다. 환경과 판정 원시는
[environment.json](environment.json), [verification.json](verification.json)에 있다.

## D. Metric accounting examples

[수기 oracle](../../../crates/oie/tests/fixtures/evaluation_v2/accounting.json)의 정답은
scorer가 생성하지 않았다. 테스트의 source/gold/prediction builder도 추출기 없이
직접 작성한 CC0 성격의 로컬 합성 예제다. 실제 사람 정답으로 표기하지 않는다.
아래 수는 테스트에서 직접 검증한 결과다.

| fixture | 지표 | TP / FP / FN | P / R / F1 |
|---|---|---|---|
| gold Atlas=Known(atlas), prediction=Known(wrong) | mention | 1 / 0 / 0 | 1 / 1 / 1 |
| 동일 | identity link | 0 / 1 / 1 | 0 / 0 / 0 |
| gold Known 1개, 같은 Known 예측 2개 | mention·typed·link 각각 | 1 / 1 / 0 | 0.5 / 1 / 0.666666… |
| gold Known 1개, 출력 없음 | mention·typed·link 각각 | 0 / 0 / 1 | null / 0 / 0 |
| gold Known 1개+NIL 1개, 예측 Undetermined+정확 NIL | identity link | 0 / 0 / 1 | null / 0 / 0 |
| 동일 | NIL | 1 / 0 / 0 | 1 / 1 / 1 |
| gold Undetermined 1개, 예측 Undetermined | mention | 1 / 0 / 0 | 1 / 1 / 1 |
| 동일 | identity link·NIL | 0 / 0 / 0 | null / null / null |
| 정확 claim 한 개를 두 번 출력 | full claim | 1 / 1 / 0 | 0.5 / 1 / 0.666666… |
| polarity/화자/시간/단위/modality/조건 하나만 변경 | full claim | 0 / 1 / 1 | 0 / 0 / 0 |

- 잘못된 Known의 wrong-link rate는 1/1, 중복 Known은 1/2, 출력 없음은 0/0=null이다.
- Known/NIL gold에 Undetermined/정확 NIL을 출력하면 abstention은 1/2=0.5다.
  NIL은 시도·분류 결과이며 보류로 세지 않는다. gold identity 자체가 Undetermined이면
  identity 분모에서 제외하고 판단 불가 gold/prediction 수에 각각 1을 기록한다.
- 부분 주석 테스트는 full-claim TP/FP/FN=0/0/0, unannotated gold claim=1,
  unannotated prediction claim=1, coverage 밖 unannotated mention prediction=1이다.
- 잘못된 prediction quote는 mention TP/FP/FN=0/1/1, anchor validity=0/1이다.
  중첩 condition quote만 잘못된 claim 예제는 validity=4/5지만 full claim은 0/1/1이다.
- 같은 입력의 반복 실행은 직렬화한 결과 bytes가 같았다. 입력 배열·local ID·condition
  순서를 변경해도 의미가 같으면 Score가 같았다. 복수 gold claim/동률 출력도 포함한다.

## E. Compatibility and risk

기존 evaluation 공개 구현은 module export를 제외하고 byte 단위로 같다. 기존
의미 추출/개체 해소/보존/API/DB/graph 코드, Cargo.toml/Cargo.lock, migration 8개,
모든 과거 validation artifact가 그대로다. 새 의존성·외부 API·GPU·모델 다운로드·
운영 수집·DB/그래프 변경·신원 병합·자동 사실 판정은 없다.
기존 raw evidence와 DB/graph에 연결하지 않았으므로 해당 기록에 쓰기를 수행하지 않았다.
파일 보존 근거와 DB 동적 fingerprint 검증의 미실행은 구별한다.

알려진 한계:

- 합성 테스트는 회계·계약의 회귀 검증이다. 실제 성능·독립 gold·사람 신원·KB snapshot의
  실재·원문 authenticity·주장의 진실성을 증명하지 않는다.
- 입력은 문서/evidence 하나 단위다. corpus 샘플링·영속 replay·집계 publication은 없다.
  dataset 집계 시 원시 TP/FP/FN을 더한 뒤 비율을 계산해야 하며 문서별 비율을 평균내면 안 된다.
- mention/category의 복수 대안 gold, fuzzy span, 단위/술어 동의어 credit은 지원하지 않는다.
  동일 문장에 완전·부분 claim이 겹치면 검증에서 거부하므로 주석 scope를 먼저 정해야 한다.
- coverage는 주석자가 명시하는 약속이며 자동 completeness 인증이 아니다. 미주석의 실제
  개체 수·진짜 FN 수를 추정하지 않는다. identity 지표의 Undetermined 제외 수를 함께 읽어야 한다.
- 잘못된 quote/range는 채점 FP로 볼 수 있지만 foreign UUID/잘못된 내부 참조 등 구조 오류는
  점수가 아닌 Result::Err다. runtime 교체 전 caller의 오류 보존 정책이 필요하다.
- PostgreSQL/Neo4j/backup integration 및 graphify는 이번 환경에서 검증하지 못했다.

## F. Next handoff — M3.0-B 선행 조건

M3.0-B는 별도 승인된 작업으로 진행한다. 이 구현에서 재사용할 것은 `EvidenceText`,
`Gold`, `Prediction`, `EvidenceAnchor`, `ClaimAnnotation`, `score`와 원시 `Score`다.
기존 Phase 1.75/2.75 보존·접근·동결 증거를 유지하면서 전용 테스트 PostgreSQL을
준비하고 기존 ignored 통합 회귀를 다시 실행할 수 있어야 한다.

추가 DB 계약의 설계 대상(아직 migration/구현 없음):

1. 불변 sample revision과 document/evidence UUID, 정확한 stored-text/content hash,
   출처·이용 검토·partition·sample manifest 및 model/config freeze 참조.
2. schema/scoring policy·실행 binary/source hash·설정·annotation/provenance revision·
   prediction의 연결, append-only score 원시 수와 상태, supersedes와 실패 이력.
3. idempotent 재생 입력 검증, 순서 독립 canonicalization, publication 전 commit 확인,
   보존/백업/접근 통제 범위. legacy null/annotation의 v2 변환은 명시적 재주석으로 처리.

미해결 판단은 multi-gold 대안·부분 claim scope 정책의 실제 주석 적합성, corpus-level
aggregation/coverage 계약, KB snapshot의 불변 식별·무결성 확인, 독립 사람 증거의 외부
감사·adjudication 인증 방법이다. 이는 M3.0-B/C로 넘기며 여기서 사람 검증이나 자동
승격을 생성하지 않았다.
