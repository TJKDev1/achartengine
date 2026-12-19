- **dev-channel:** `ClientError` has two new variants, `Timeout` and `Unusable`; add arms for them
  to an exhaustive `match`. A request after one that failed once it had started returns
  `Unusable` (#609).
