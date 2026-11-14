# Version 1.0.1 correction, after primary held-out evaluation

The frozen 1.0.0 kernel, configuration and development cases are preserved in
`extractor-1.0.0.tar.gz`; `extractor-freeze.json` and `freeze-verification.json`
record their hashes. Primary held-out results and 200/2000 workloads remain
unchanged. The benchmark release binary was 1.0.0 for those original measurements.

Held-out case h192 exposed a numeric-validation defect: `5,00 people` was retained
as an opaque quantity because unit conversion failed without rejecting the numeric
syntax. 1.0.1 requires valid bounded numeric syntax independently of unit support.
Unknown units still retain valid source numbers without inventing a conversion.
A focused malformed-quantity regression covers commas, signs, NaN and precision.

This correction is informed by the held-out set. The 1.0.1 results on that set are
**post-hoc regression measurements**, never an independent held-out generalization
result. Do not replace primary results, retune unrelated rules, or enable automatic
identity promotion. Storage/API corrections do not change extraction labels.
