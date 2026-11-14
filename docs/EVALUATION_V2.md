# Evaluation v2 — M3.0-A

이 계약은 저장된 title/body와 명시적 v2 정답·예측을 받아 **기술적인 정확 일치**를
계산한다. 외부 DB·네트워크·시계·LLM·환경변수·추출 규칙을 사용하지 않는다.
실제 의미 이해 성능이나 독립 사람 검증의 통과를 선언하는 인터페이스가 아니다.

## 진입점과 호환성

```rust,ignore
use oie::evaluation::{protocol_v2::{EvidenceText, Gold, Prediction}, scoring::{score, Score}};

// Deserialize caller-supplied, explicitly versioned v2 data, then:
gold.validate(&source)?;       // Result<()>; strict, non-mutating
prediction.validate(&source)?; // Result<()>; strict, non-mutating
let result: Score = score(&source, &gold, &prediction)?;
```

`Gold`, `Prediction`의 `schema_version`은 2여야 한다. `EvidenceText`는 호출자가
확인하여 공급한 document/evidence UUID와 **저장된** title/body이다. scorer 자체가
DB 원본이나 KB snapshot의 존재·진위·라이선스를 인증하지는 않는다. ingestion 이전
원문으로 다시 offset을 계산하거나 NFC/공백 정규화를 반복하지 않는다.

기존 `evaluation::Labels`, DB 저장/샘플링/리뷰/내보내기, CLI/API는 그대로이다.
legacy `identity: null`은 NIL인지 미판정인지 알 수 없으므로 자동 변환하지 않는다.
DB v2 저장 경로와 새로운 migration은 이 마일스톤에 없다.

## 정답 타입

- `EvidenceAnchor`: document/evidence UUID와 재사용한 `semantic::Span`. span은
  title/body의 반열린 UTF-8 **byte** 범위 `[start, end)`와 정확한 quote를 보존한다.
- `MentionLabel`: local ID, anchor, 단일 category, `Identity`.
  `Known { identifier, kb_snapshot }`, `Nil { kb_snapshot }`, `Undetermined`,
  `NotEntity`는 서로 다른 상태이다. `knowledge::Identifier`를 재사용한다.
  category는 `NotEntity`일 때만 `None`이다. snapshot/identifier는 비어 있을 수 없다.
- `ClaimContent`: subject, predicate, mention-object 또는 재사용한 `semantic::Literal`,
  polarity, outer-to-inner modality stack, attribution, 재사용한 `semantic::Scope`,
  조건 span의 conjunction. object variant로 mention과 literal의 동시 존재를 방지한다.
  literal의 단위·canonical pair·context도 정확 일치에 포함한다.
- `ClaimAnnotation`: 위 각 필드를 `Annotation::Value(T)`, `Unannotated`,
  `Undetermined`로 보존한다. `Value(None)` attribution과 `Value([])` conditions는
  각각 명시적 화자 없음·조건 없음을 뜻한다. missing JSON field와 동일하지 않다.
  `ClaimAnnotation::complete(ClaimContent)`로 모든 필드가 주석된 값을 만들 수 있다.
- `ClaimLabel.completeness`: `Complete`는 모든 슬롯이 Value, `Partial`은 적어도
  하나가 미완료이고 전체가 Undetermined는 아닌 경우, `Undetermined`는 모든 슬롯이
  Undetermined인 경우이다. 알려진 일부 값은 Partial에서 보존한다.
- `AnnotationProvenance`: actor, assistant/model/human_claimed 구분, 주석 방법·버전,
  구현과의 독립성 선언, 선택적 외부 attestation 참조. 사람을 인증하는 자료는 아니다.

JSON의 완전 claim에서 nullable attribution을 생략할 수 없다. Scope의 모든 필드와
Literal의 모든 필드도 명시해야 한다(null은 허용). 기존 DTO의 source/serde 정책은
변경하지 않고 v2의 역직렬화 경계에서 누락·알 수 없는 필드를 거부한다.

검증은 quote·UTF-8 경계·문서 연결, 고유 local ID, 존재하는 entity mention 참조,
claim anchor 안의 subject/object/speaker/time/conditions, 유효한 시간 구간,
완전성·identity 모순을 확인한다. 시간 숫자나 literal이 원문의 의미를 올바르게
해석했는지는 인증하지 않는다. 기존 언어별 parser 규칙을 정답 검증기에 강제하지 않는다.

## 평가 범위와 일대일 매칭

`Coverage.mentions`와 `.claims`에는 **완전 주석을 약속하는 구간**만 넣는다.
동일 task의 coverage는 겹칠 수 없다. 구간 밖의 명시적 정답(positive/negative)은
평가하고, 그 밖의 예측은 unannotated로 분리한다. 미주석 구간의 실제 누락 개체 수는
알 수 없으므로 만들어내지 않는다.

Partial/Undetermined claim anchor와 겹치는 유효한 예측은 각각 미주석/판단 불가로
분리하며, broad coverage보다 이 제외가 우선한다. 둘 다 겹치면 Undetermined가 우선한다.
완전 claim과 미완료 claim anchor의 겹침은 거부한다. 같은 문장에서 일부 claim만
완전 주석되었다면 anchor를 세분하거나 전체를 Partial로 남겨야 한다.
이는 미지의 claim을 거짓 FP로 세는 일을 막는 보수적 정책이다.

각 지표는 **별도로** canonical key별 gold 수와 prediction 수를 센다.
`TP = Σ min(gold[key], prediction[key])`, `FP = predictions - TP`,
`FN = gold - TP`. 서로 다른 key 간 fuzzy/overlap credit은 없다.
동률은 동일 key의 동치 예측이므로 그중 하나만 gold를 소비하고 나머지는 FP이다.
특정 local ID를 고르지 않으므로 입력 순서와 ID 변경이 결과에 영향을 주지 않는다.

다중 정답 대안 정책은 다음과 같다. 한 mention span에는 하나의 정답만 허용한다.
서로 다른 identity/category 대안도 중복 span으로 거부하며, 독립 판정 전에는
Undetermined로 남긴다. 동일 canonical full claim을 여러 gold ID로 반복하는 것도
거부한다. 같은 anchor의 서로 다른 완전 claim은 별도의 정답이다. 동의어·대체
시간 표현을 자동으로 동치화하지 않으며, 대안 정답 집합은 후속 계약의 과제이다.

claim key는 term의 local ID를 span 좌표로 치환하고 predicate/object-or-literal,
polarity, ordered modality, attribution, 전체 Scope, conditions와 evidence anchor를
함께 비교한다. 조건은 순서 없는 conjunction이며 중복 조건은 거부한다. mention의
category/identity 정답 여부는 각각 typed/link 지표에서 따로 측정한다.

## 지표와 분모

| 지표 | key / 분모 |
|---|---|
| Mention P/R/F1 | field/start/end; NotEntity gold는 명시적 negative |
| Typed mention P/R/F1 | mention key + 단일 category |
| Identity link P/R/F1 | mention key + identifier namespace/value + KB snapshot; Known만 positive |
| NIL P/R/F1 | mention key + KB snapshot; NIL만 positive |
| Abstention | grounded Known/NIL 예측이 하나도 없는 gold Known/NIL mention / gold Known/NIL mention 수 |
| Wrong-link rate | unmatched Known 예측(FP, 중복 포함) / 평가 가능한 Known 시도 수 |
| Full claim P/R/F1 | 위의 canonical full claim; Complete gold만 positive |
| Evidence anchor validity | 유효한 제출 예측 anchor 수 / 모든 제출 예측 anchor 수 |

P=`TP/(TP+FP)`, R=`TP/(TP+FN)`, F1=`2TP/(2TP+FP+FN)`.
모든 비율에는 numerator/denominator/value, PRF에는 TP/FP/FN을 기록한다.
분모가 0이면 value는 JSON `null`이다. F1은 P/R에서 재계산하지 않고 원시 수를 쓴다.
출력이 없고 gold가 있으면 P=null, R=0, F1=0이다.

잘못된 Known은 link FP+FN을 모두 만든다. Known 대신 NIL은 link FN과 NIL FP를,
NIL 대신 Known은 NIL FN과 link FP를 만든다. 다른 KB snapshot도 불일치이다.
Undetermined gold mention은 detection/type 평가에는 남고 identity 지표에서만 제외한다.
Undetermined 예측이나 출력 누락은 Known/NIL gold에 대한 abstention이다.

`Accounting`은 mention/identity/claim마다 평가 가능한 positive gold, 명시적 negative,
기록된 미주석/판단 불가 gold, 평가/미주석/판단 불가 prediction 수를 보존한다.
`unannotated_gold`는 **기록된 Partial claim 수**이며, 아직 발견하지 못한 언급 수의
추정치가 아니다. `undetermined_predictions`는 판단 불가 **gold로 인해 제외된 출력**이다.
출력의 Identity::Undetermined 자체와 혼동하지 않는다.

Gold는 항상 strict validation에 실패하면 채점을 거부한다. prediction의 foreign
UUID·잘못된 내부 참조·잘못된 typed content도 거부한다. `Prediction::validate`는
quote/range 오류도 거부하지만, `score`는 **구조가 유효한** prediction의 잘못된
quote/range를 측정할 수 있도록 invalid anchor로 집계하고 매칭 불가능한 FP로 센다.
유효하지 않은 출력은 coverage/미완료 제외로 숨기지 않는다. 명시적 NotEntity 출력은
entity 검출/identity 시도가 아니며 anchor validity에는 포함한다.

anchor validity는 mention/claim anchor와 claim 내부 time/condition span을 각각
한 번씩 센다. 미주석 구간의 제출 anchor도 분모에 포함한다. 원문 인용이 유효하다는
사실은 주장 내용이 참이거나 의미 해석이 올바르다는 증명이 아니다.

## 상태와 후속 작업

scorer의 `engineering_status = COMPUTED`는 계산 성공을 의미한다. 실제 fmt/clippy/
test/build의 PASS는 별도의 [실행 보고서](validation/m30a/REPORT.md)에 기록한다.
현재 `research_status = INCONCLUSIVE`이고 사람 증거 상태는 `ABSENT` 또는
`UNVERIFIED_DECLARATION`뿐이다. human_claimed/independent/attestation 문자열로
연구 검증을 통과시키지 않는다. 자동 신원 확정·자동 사실 판정 플래그는 항상 false다.

M3.0-B는 이 입력/결과 타입을 감싼 불변 sample·stored-text hash·model/config freeze·
prediction·score·protocol version·재생 이력 계약을 별도로 설계해야 한다. M3.0-C의
실제 독립 주석·검증·대안 정답·판정 증거 계약은 구현하지 않았다. API 호출자는 gold와
prediction을 같은 revision/문서에 묶는 외부 provenance를 보존해야 한다.
