# M3.0-B — Dataset manifest v2 and persistent replay

이 기능은 저장된 증거의 모집단을 봉인하고 기존 CPU 추출기를 동일 입력으로 재실행한다.
정확도 개선·사람 검증·출처 독립성·동일 사건을 자동으로 판정하지 않는다.
현재 환경의 DB 검증 차단과 실제 측정 결과는 [실행 보고서](validation/m30b/REPORT.md)에 있다.

## Rust 진입점

- `evaluation::dataset::seal(Population, SealPolicy) -> Result<DatasetManifestV2>`
- `DatasetManifestV2::{verify, manifest_hash, revision, items, selected, counts}`
- `evaluation::replay::ReplayDefinition::new(&manifest, extractor, config, seed, concurrency)`
- `replay::{execute_item, check_commit, pending_items, summarize, summarize_with_gold}`
- `evaluation::replay_store::{capture_and_seal, persist_dataset, load_dataset, register_replay}`
- `replay_store::{claim, renew, publish, finish, pending, committed_results, run}`

기존 evaluation v1, M3.0-A 타입/scorer, extractor의 규칙·버전·CLI·HTTP 응답은 유지한다.
새 모듈은 기존 SQLx/serde/sha2 등 잠금 의존성만 사용한다. 새 migration은 **0009**이며
기존 0001–0008을 수정하지 않는다. migration 적용은 기존 명시적 운영 절차에 따른다.
새 DB 원문/manifest/prediction용 HTTP endpoint를 추가하지 않았다. 함수 호출은 로컬
DB 권한에 의존하며 기존 reader 권한을 자동 확장하지 않는다.

## 봉인 계약과 canonical hash

`Population`은 완전한 모집단의 snapshot reference, 실제로 제공된 captured_at,
Synthetic/PreservedPublic origin, declared document count, complete flag 및 문서 목록이다.
실제 DB 경로는 REPEATABLE READ 안에서 개수·byte 예산을 먼저 확인한 후 같은 snapshot의
문서·**모든 알려진 evidence 귀속**을 읽고 봉인·저장을 커밋한다. selection scope에 없는
출처도 해당 문서에 귀속되어 있으면 포함한다. snapshot reference에 DB snapshot과 scope
해시를 보존한다. 순수 함수의 complete 선언은 호출자가 제공하는 계약이며 원본 DB를
독립 인증하지 않는다. 공개 자료에는 DB capture 경로를 우선 사용한다.

`PopulationDocument`는 기존 document UUID, 정확한 저장 title/body, normalization version,
content hash와 전체 Attribution 목록을 갖는다. Attribution은 evidence UUID, source ID,
source revision UUID, raw response hash, 접근/이용 검토 참조, 선택적 source.category를
보존한다. HTTP entity response의 hash를 문서 원문 필드 hash로 오인하지 않는다.
OIE가 따로 저장하지 않은 “정규화 이전 개별 문서 문자열”의 hash는 만들어내지 않는다.
그 원문은 evidence의 raw response와 item locator로 추적한다.

저장 representation은 `oie.stored_normalized_v1`이다. 실제 추출 입력은 봉인한 title/body
그대로이며 재정규화하지 않는다. 저장 값이 NFC·공백 정규화 v1인지 검증하고,
content hash는 기존 `[1,title,body]` JSON bytes의 SHA-256, 중복 그룹은 정규화 본문의
UTF-8 SHA-256으로 계산한다. title이 달라도 같은 body는 같은 그룹이다.

manifest는 metadata·policy·선택/제외를 포함한 모든 DatasetItem을 가진 private payload와
manifest hash로 구성한다. 외부 수정 API가 없고 역직렬화 후에도 `verify()`가 canonical
seal을 재구성해 비교한다. population hash와 정책의 hash가 revision을 정하고 payload의
hash가 seal이다. 배열·참조는 정렬하고 maps는 BTreeMap을 사용한다. population/snapshot/
policy가 바뀌면 새 revision을 만들고 과거 seal은 갱신하지 않는다. timestamp를 포함한
동일 snapshot 입력은 같은 hash를 만든다. 나중에 DB에 추가된 자료를 과거 표본에 넣지 않는다.
빈 모집단·선택 수 0도 유효하다.

모집단 최대 한도는 명시적으로 1–10000개, title/body 합계 64 MiB 및 문서별 1 MiB다.
문서당 attribution은 최대 1024개다. DB read는 한도+1 sentinel을 확인하고 넘치면 오류다.
모집단을 잘라서 완전한 표본이라고 봉인하지 않는다. selection_limit은 이와 별개의
명시적 표본 선택 예산이며 선택되지 않은 문서도 이유와 함께 manifest에 남긴다.
큰 귀속 메타데이터/정책의 직렬화·정렬 비용은 별도로 고려해야 한다.

## 분할·누수 정책

Partition은 development/calibration/heldout/excluded다. source별 규칙은 SealPolicy에
명시한다. 한 문서의 모든 알려진 출처가 같은 partition에 있어야 하고, 모르는 출처나
충돌이 있으면 제외한다. holdout은 모든 귀속 출처의 검토된 family reference와 과거
사용 inventory 검토 참조도 필요하다. 이를 데이터 수집이나 사람 검증의 자동 승인으로
사용하지 않는다.

확인 가능한 동일 UUID/본문, 선언된 source family overlap, 과거 사용과 partition 충돌은
`Confirmed`, 입력으로 제공된 근접 복제 후보는 `Suspected`, 검사하지 못한 근접 복제는
`Unchecked`다. source family의 Confirmed는 **검토 참조로 제공된 분류 내 충돌**을 뜻하며
실세계 출처 독립성을 새로 입증했다는 의미가 아니다. 비슷한 텍스트를 같은 사건/의존
출처로 확정하지 않는다.

- 본문 그룹의 partition이 다르면 모두 제외한다. 같은 partition에서는 seed+문서 ID의
  SHA-256 순서로 대표 하나만 남기고 다른 제목/재게시 문서도 중복 제외로 기록한다.
- source family가 여러 partition에 걸치면 관련 문서를 모두 제외한다.
- 동일 document/body의 이전 사용이나 이전 partition과의 알려진 family 충돌은 제외한다.
- 근접 복제 의심 후보의 양쪽 문서는 검토 대기로 제외한다. 완전한 near-clone 탐지기는
  없으므로 모든 비어 있지 않은 봉인은 `near_duplicate_review_pending=true`를 기록한다.
  후보가 0개여도 near-clone 검사를 통과한 것으로 해석하지 않는다.
- 남은 대표는 seed+그룹+문서 ID의 hash 순서로 selection_limit까지 선택한다. 나머지도
  SelectionLimit 이유로 보존한다. 복수 제외 이유의 합은 제외 문서 수보다 클 수 있다.

DB capture는 기존 evaluation_samples의 document/body와 모든 알려진 귀속 source를
읽어 현재 검토된 family mapping에 연결한다. 동결된 development/heldout/public JSONL
3개도 content hash 참조와 normalized body hash로 inventory에 넣는다. 외부·별도 시스템의
과거 사용이나 알려지지 않은 family는 자동으로 완전하다고 주장하지 않는다. 추가 prior
inventory/family reference는 호출자가 제공해야 하며 연구 판단은 계속 INCONCLUSIVE다.

## 동일 조건 리플레이와 보류

대상은 실제 코드의 `oie.deterministic_semantics` **1.0.1**과 `oie.semantic_general`
**0.1.0 / Full**이다. 추출기는 변경하지 않았다. primary evidence/source는 귀속 목록의
source ID/evidence UUID 정렬로 고정하고, 나머지 귀속도 보존한다. source 문맥이 다른
경우 모두를 합성한 새 문맥을 만들어 주지 않는다.

ReplayDefinition은 manifest hash, 추출기/버전, 현재 실행 binary bytes의 SHA-256,
실제 포함된 semantic kernel source fingerprint, base config와 hash, representation,
실행 seed/concurrency, adapter version을 고정한다. seed는 기록되지만 기존 추출기는
RNG를 사용하지 않는다. 현재 실행 concurrency는 **1만 지원하며 다른 값은 거부**한다.
General의 document별 prepare_config 결과도 실제 hash로 보존한다. 새 binary/source/
config/seed는 다른 논리 실행 ID이며 과거 결과를 대체하지 않는다. 다른 binary를 현재
실행물인 것처럼 재개하지 않는다. 역사 무결성 검사는 오늘의 binary와 일치할 것을
요구하지 않는다.

ReplayResult는 document/evidence, effective config hash, typed v1 Interpretation 또는
명시적 오류 코드, v2 adapter 결과 및 output hash를 갖는다. 시간·attempt UUID는 결정론적
output hash에서 제외한다. v1 validator와 추가 candidate state/rank 검사를 통과해야 한다.

v1 identity candidate를 확정 Known/NIL로 변환하지 않는다. category가 하나인 mention은
Undetermined identity로만 옮길 수 있다. 여러 category는 보류다. v1 claim에는 조건의
“명시적 부재”가 없으므로 conditions=[]를 추정해 full v2 claim으로 승격하지 않는다.
claim을 포함한 출력은 `ConditionsNotRepresented` adapter deferral로 남기고 원래 v1
해석은 보존한다. 후속 adapter가 필요하면 별도 version·평가가 필요하다.

## PostgreSQL 커밋·복구·보존

0009의 7개 테이블은 dataset, items, all attributions, logical executions, immutable
attempts, append-only events, immutable terminal results를 분리한다. DB trigger와 FK는
원본 document/evidence/source revision, manifest item, 선택 상태와 결과 참조를 검증한다.
raw snapshot/payload는 JSONB와 canonical bytes를 함께 보존한다. 데이터·결과·시도·이벤트의
UPDATE/DELETE/TRUNCATE는 거부한다. 실행 정의/완료도 불변이고 lease/state만 조정한다.
DB owner가 trigger를 해제하는 변조까지 막는 WORM 인증 체계는 아니다.

claim은 실행 행을 잠근 후 현재 DB 시각으로 lease를 확인하고 새 attempt UUID와 증가한
fence를 커밋한다. 기존 `oie_graph_owner()`의 DB/schema owner fingerprint를 읽기 전용으로
재사용하여 복원 DB/schema의 옛 worker token도 차단한다. 추출은 transaction 밖에서 하고
publish는 잠근 현재 attempt/fence/owner/미만료 lease를 검사한다. 결과 insert trigger도
다시 검사한다. 만료 lease를 갱신하거나 결과를 게시할 수 없다.

동일 결과는 Identical, 새 최종 결과는 Insert다. 같은 실행/문서의 다른 출력은 기존
결과를 유지하면서 conflict payload를 **먼저 커밋한 다음 오류**를 돌려준다. 재시도 가능한
WorkerInterrupted는 이벤트만 기록하고 `RetryableRecorded`를 반환하며 최종 결과/완료 수를
늘리지 않는다. 미완료 commit·unknown commit을 성공으로 표시하지 않는다.

pending은 DB에 **커밋된** terminal result의 부재로 결정한다. source text를 다시 읽어
현재 문서로 대체하지 않는다. 중단 후 lease가 만료되면 새 attempt가 남은 항목만 처리한다.
모든 선택 항목의 commit이 있어야 completed가 된다. `run`은 이를 결합한 로컬 DB runner다.
현재 runner의 item 시간은 추출·검증 시간이며 DB commit 시간/총 wall time과 구별해야 한다.

integrity는 seal/definition/output/canonical bytes/참조/완료 누락과 conflict/retryable 이력을
읽기 전용으로 확인한다. backup의 기존 consistent pg_dump와 fingerprint inventory에 7개
테이블을 추가했다. retention dry-run은 counts/holds와 preserve-all 정책만 보고하고 삭제
실행기는 없다. 원본 및 모든 귀속 출처의 접근 제한·검토·보존 hold가 계속 적용된다.
**이번 환경에서는 migration/restore/DB fencing을 실제 PostgreSQL에서 검증하지 못했다.**

## 보고·재현 명령

```sh
cargo test --locked --test replay_v2
cargo build --locked --example evaluation_replay
/usr/bin/time -v target/debug/examples/evaluation_replay 24 > /tmp/oie-replay-24.json
# 별도 전용 TEST_DATABASE_URL이 준비된 경우에만:
cargo test --workspace --locked --test replay_postgres -- --ignored --nocapture
```

CPU example은 source collection·DB 연결을 하지 않으며 같은 sealed 입력을 두 추출기로
각각 두 번 실행한다. 출력 hash를 비교한 경우에만 reproducibility와 conflict 수를 채운다.
문서/mention/claim/candidate, 후보가 없는 mention, unsupported sentence, adapter deferral,
source.category coverage, nearest-rank p50/p95, 실제 process VmHWM와 처리량을 보고한다.
분야 coverage는 출처의 기존 category 또는 unclassified이며 추론한 분야 분류가 아니다.
동일 문서에 여러 출처가 있으면 source coverage 합은 문서 수를 넘을 수 있다.

정답이 없으면 quality=null이다. 명시적 Gold와 변환 가능한 Prediction이 있을 때만
M3.0-A scorer를 호출하고 5개 PRF의 TP/FP/FN을 더해 micro 비율을 계산한다. 지원하지 못한
adapter/정답 문서는 unscored에 남긴다. 정확도 결과를 문서별 비율의 평균으로 만들지 않는다.
synthetic 회귀 gold는 실제 독립 정답이 아니다. engineering/integration/research/human
상태를 분리하며 자동 source activation·identity promotion·fact verification은 항상 false다.
