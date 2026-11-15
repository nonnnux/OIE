# 인간 주석 계약과 blind 정책 커널 — M3.0-C1

C1은 메모리 안에서 동작하는 Rust 계약이다. 인증된 호출자, 봉인된 입력,
노출 이력과 명령을 받아 검증된 revision 및 이벤트를 계산한다. HTTP 인증,
DB 권한·RLS·원자적 저장, 실제 인간 독립성 검증과 Gold 봉인은 C2 이후의 책임이다.
`Blindness is an access contract, not a UI decoration.`

## 입력과 신뢰 경계

- `HumanStudyDefinitionV1`: manifest hash, synthetic/external 구분, 작업 종류,
  동결된 instruction·KB·target plan 참조 및 검증 가능한 context excerpt.
- `AssignmentDefinitionV1`: study/round/case/task, 문서/evidence, 본인 principal,
  participant, 원문 그대로의 UTF-8 byte 구간. 대상 구간은 사전에 동결한 계획에서
  제공해야 한다. C1은 그 계획이 prediction으로 만들어지지 않았다는 외부 증빙을 검증하지 않는다.
- `AuthenticatedActor::from_trusted_auth`: 외부 인증 계층의 검증 결과를 받는 명시적
  경계다. `Deserialize`를 구현하지 않는다. 생성자를 호출하는 것 자체는 인증이 아니다.
- participant는 principal과 다르다. 외부 identity의 `(authority, subject)`가 같으면
  다른 계정이나 다른 proof reference도 동일 participant다. authority 사이의 동일인
  매핑과 증빙 유효성은 외부 검증 계층이 보장해야 한다.
- `Synthetic` study는 synthetic participant만, `External` study는 외부 검증 선언과
  비합성 manifest만 받는다. 이 구분을 통과해도 human evidence는 검증 완료가 아니다.

`HumanWorkflow::new`는 노출 이력이 없는 새 case의 시작이다. 후속 round, 역할 변경,
다른 계정으로 계속하는 경우 `new_with_exposures`에 **전체 case/task 노출 원장**을
넘겨야 한다. C2는 case registry와 원장 완전성을 강제해야 한다. 이력을 생략한
호출자의 거짓 선언을 C1이 DB나 인증 계층 없이 탐지할 수는 없다.

## Blind packet과 wire contract

`make_blind_packet(study, manifest, assignment, actor)`의 결과는 명시적인 allowlist DTO다.

| 필드 | 내용 |
|---|---|
| schema_version | C1 envelope version 1 |
| assignment | 본인 배정 및 계획된 대상 구간 |
| document | 문서/evidence UUID와 정확한 저장 title/body |
| attributions | manifest에 있는 해당 문서의 모든 source/evidence attribution |
| instructions, kb_snapshot | 동결된 ID와 SHA-256 참조 |
| context | 동결 revision과 원문에서 검증한 excerpt |
| binding | study/round/case/task/doc/evidence 및 instruction/KB/context/input hashes |

prediction, extractor identity, confidence, peer label, 이전 판정, sealed gold를 입력으로
받거나 출력 필드로 갖지 않는다. 본인 assignment를 제외한 배정 목록도 반환하지 않는다.
원문이나 허용된 context가 실제로 포함하는 단어는 원문으로 보존한다.

입력 fingerprint는 manifest, 정확한 문서와 모든 출처, 계획된 구간, 작업 및 동결 참조를
포함한다. assignee는 제외하므로 같은 case를 독립 주석하는 두 배정은 같은 binding을 가진다.
manifest를 재검증하고, context와 대상 구간의 문서/evidence·인용·UTF-8 경계를 검증한다.

외부 JSON은 `decode_blind_packet`, `decode_annotation`, `decode_command`로 읽는다.
4 MiB 한도와 unknown-field 거부를 적용하고 serde 오류 원문을 정적 `HumanError` 코드로
바꾼다. 민감한 C1 컨테이너의 `Debug`는 `[redacted]`다. `Serialize`는 의도적으로
내용을 반환하므로 권한 확인 후 사용해야 하며 로그에 넣지 않는다. 기존 v2 Gold,
Span 등 원래 타입의 Debug나 직접 serde 오류를 외부 로그로 전달하지 않는다.
디코딩은 wire 검증이며 authoritative manifest와 actor 검증을 대신하지 않는다.

## 주석과 후보의 의미

`validate_annotation`은 authoritative 입력에서 packet을 다시 만들고 version, 모든 binding,
외부 작성자 선언/인증 actor/Gold provenance의 일치, KB snapshot, v2 Gold 검증,
대상 구간과 작업별 coverage, 노출 이력을 검증한다.

| AnnotationAttempt | 의미 | Gold 자동 변환 |
|---|---|---|
| NotAttempted | 미시도; draft만 가능 | 없음 |
| Completed | 모든 대상 coverage와 완전한 claim annotation; 명시적 빈 결과도 가능 | `as_gold()`로 v2 구성 요소 조회 |
| Partial | 빠진 coverage/claim 필드 또는 category 미판정 | 없음 |
| ExplicitAbstention | 이유를 명시한 기권 | 없음 |
| NotRepresentableV2 | 원문 anchor와 표현 불가 이유 | 없음 |

`Known`, `Nil`, `Undetermined`, `NotEntity`는 v2 의미 그대로다. category 미판정은
`UnresolvedCategoryMention`으로 별도 보존한다. 임의 category나 NotEntity를 만들지 않는다.
Partial 안의 v2 구성 요소를 단독으로 scorer나 sealed gold로 전달해서는 안 된다.
Completed의 identity가 Undetermined인 것은 annotation 전체가 미시도라는 의미가 아니다.

`GoldCandidate`는 RepresentableV2 / Unresolved / NotRepresentableV2 /
AdditionalContextRequired 중 하나다. 표현 불가 또는 category 미판정 입력을 기존
binding에서 곧바로 RepresentableV2 후보로 강제 변환하는 결정은 거부한다. 새로운
context/지침은 새로운 binding과 별도 검토가 필요하다. 어느 후보도 봉인된 인간 Gold가 아니다.

## 역할과 접근

기존 Public/Reader/Admin 계층을 재사용하지 않는다. 역할은 study에 한정된 평면 집합이다.
`authorize_action`의 `AccessState`는 검증된 내부 상태다. 요청 JSON에서 복사하면 안 된다.
실제 workflow는 private stream·잠금·노출 이력에서 이 값을 만든다.

| 역할 | 허용 범위와 조건 |
|---|---|
| AnnotationAuthor | 본인 packet, 본인 revision, 미노출 상태의 draft/submit/lock |
| AnnotationAuthor의 peer 읽기 | 본인 활성 lock과 peer exposure receipt 이후, 상대의 현재 잠긴 submitted revision만 |
| Adjudicator | 동일 principal 또는 participant로 case 배정에 참여한 이력이 없을 때만 판정 |
| DatasetOwner | 재개·철회; 다른 작성자의 label 열람/제출 권한은 없음 |
| EvaluationOperator | 노출 기록; 판정 완료 후 prediction 정책 허용, 작성자/participant면 거부 |
| GoldCustodian | 판정 완료 후 sealed-gold 정책 허용, 작성자/participant면 거부; 다른 권한으로 승격되지 않음 |
| ResearchAuditor | 노출 기록; 주석 열람·제출·판정 권한 없음 |
| 모든 인증된 역할 | 자신의 노출 선언 기록; 그 기록이 다른 읽기 권한을 만들지는 않음 |

작성자 역할을 가진 actor는 다른 역할도 보유해도 prediction/sealed gold 정책에서 거부된다.
판정자의 peer 입력 수신 시 노출을 기록하고, 결정자는 과거 판정 노출도 기록한다.
다른 판정자가 과거 후보를 읽으려면 자신의 PriorAdjudication receipt를 먼저 기록한다.
작성자의 노출은 round나 계정이 바뀌어도 같은 case/task participant의 독립 재제출을 막는다.
이미 잠긴 독립 제출 이후의 노출은 그 과거 잠금을 소급 삭제하지 않는다.

## 순수 workflow

`HumanWorkflow`와 `SubmissionRef`는 외부에서 역직렬화하거나 내부 필드를 조작할 수 없다.
`apply_command(&state, &actor, &command)`는 새 상태를 반환하며 오류에서는 원본을 바꾸지 않는다.
모든 명령에는 version, key, expected head, input fingerprint, 명시적 reason과 증가하는
호출자 logical time이 필요하다. 현재 시각/RNG/DB/네트워크를 사용하지 않는다.

| 명령 | 전제 | 결과 |
|---|---|---|
| new | owner, 동일 case/round/binding의 검증된 배정 | Assigned |
| SaveDraft | Assigned/Draft/Reopened, 본인·미노출, 판정 진행/완료 중 아님 | 새 Draft revision |
| Submit | 같은 조건, NotAttempted 아님 | 새 Submitted revision |
| Lock | Submitted, 본인·미노출 | Locked + immutable SubmissionRef |
| RecordExposure | auditor/operator 또는 잠긴 본인(peer만) | receipt + Exposed; 기존 lock은 보존 |
| RecordOwnExposure | 인증된 study actor의 자기 노출 선언 | receipt; 오염된 작성자의 pending 판정 무효화 |
| BeginAdjudication | 비참여 판정자, 서로 다른 participant의 활성 lock 2개 이상 | AdjudicationPending + 판정자 peer receipt |
| Decide | 현재 pending 입력과 revision 집합 정확히 일치 | Adjudicated + 새 결정 이력 |
| Reopen | owner; Submitted/Locked/Exposed | Reopened; 활성 lock/pending 해제, 과거 기록 보존 |
| Withdraw | owner; 아직 철회되지 않은 배정 | Withdrawn; 활성 lock/pending 해제, 과거 기록 보존 |

같은 key, actor 및 canonical payload를 재시도하면 head 검증에 앞서 현재 상태를 그대로
반환한다. 다른 payload/actor이면 CommandConflict다. 새로운 key의 stale predecessor는 거부한다.
배정·대상 구간·context·label 목록·coverage·조건 conjunction·후보 revision 집합은 정규화한다.
modality stack 순서는 의미를 가지므로 정렬하지 않는다. 재제출은 같은 내용이라도 별도
revision ID를 받는다. 이전 revision, 잠금 reference, 노출 및 판정 이력을 삭제하지 않는다.

이벤트는 predecessor/head, command key, actor, logical time, reason, payload hash 및
결과 stage를 갖는다. 민감한 명령/주석 본문은 이벤트 metadata와 별도 접근 제어하여 보존해야 한다.
C1 hash chain은 서명이나 인증된 외부 감사 원장이 아니며 실제 DB 동시성 성공을 의미하지 않는다.

## C2 연결 계약

C2는 인증·역할 scope·participant 증빙과 alias 정규화, immutable assignment와 plan의 출처,
완전한 노출 원장을 authoritative 저장소에서 제공해야 한다. expected head와 command key
유일성, canonical command/주석/이벤트의 원자적 append, 노출 receipt commit 후 label release,
재시작 재생 및 DB 접근 격리를 구현·검증해야 한다. 기존 평가 v1/v2 HTTP row를 human packet으로
통째로 직렬화해서는 안 된다. C1은 이 저장·인증 계층을 추가하지 않는다.

모든 C1 runtime 결과의 research_status는 INCONCLUSIVE다. synthetic study의 human evidence는
ABSENT, external 선언은 UNVERIFIED_DECLARATION이다. 자동 신원 승격과 사실 검증은 계속 비활성이다.
실제 실행과 보존 근거는 [C1 검증 보고서](validation/m30c1/REPORT.md)를 참조한다.
