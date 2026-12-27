# The amount a provider sends beside `usage`

OpenRouter puts what a call was charged in `usage.cost`. Venice sends it one level up,
beside `usage`: `"cost": {"usd": 0.0108, "diem": 0}`, on a whole response and on the
usage frame of a stream. The two are portions of one amount, bundled credits are
counted in `usd`, and a web search is included. It equals what Venice's billing ledger
charges for the same request.

The engine reads that object and stores the sum of the two portions as `usage.cost`, so a
row of `engine.llm_generations` says what the call cost whichever provider served it.

- It applies to every chat completion, streamed or not, vision calls included, and to any
  provider that sends the same shape. Any other shape is ignored.
- An amount already inside `usage` is kept.
- `OPENROUTER_USAGE_HIDDEN_KEYS` hides it from the `done` frame as it hides OpenRouter's.
- No management key is needed for either provider. No migration, no setting.

Rows written earlier stay without an amount.
