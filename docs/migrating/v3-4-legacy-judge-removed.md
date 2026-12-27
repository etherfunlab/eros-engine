# Migrating to v3.4: the old judge contract and product QA are removed

**A configuration with `mode = "legacy"` in `[tasks.pde_decision]` does not start on v3.4.** Rewrite the judge prompt before you upgrade ([how](#rewriting-the-judge-prompt)).

**Applies to:**
- deployments with `mode = "legacy"`: the engine refuses to boot;
- deployments with a judge prompt written for v3.2 and no `mode`: it starts, as it did on v3.3, and the judge attaches few pictures or none;
- deployments with `[tasks.chat_product_qa]`: the section is ignored, with one boot warning;
- crate users of `eros-engine-core`'s `pde`, `eros-engine-llm`'s `ModelConfig` or `eros-engine-store`'s `ChatRepo`.

A deployment that already runs the v3.3 contract has nothing to change, and nor does one without a judge prompt, unless it set `mode = "legacy"` to keep the old silence ([below](#without-a-judge-prompt)).

No migration belongs to this change.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [groups of 64](v3-4-groups-of-64.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the withheld picture](v3-4-withheld-picture.md), [the migration baseline](v3-4-migration-baseline.md).

The rules are in [the model config](../model-config.md#taskspde_decision--opt-in-llm-pde-judge).

## What is gone

| Removed | What happens now |
|---|---|
| `mode = "legacy"` | The configuration fails to parse. `mode` takes `"decisions"` alone, which is the default, so leave the key out |
| The judge choosing the action on every turn, silence and product QA included | The judge answers one question, on a turn that has one: does she accept the action, or does she attach a picture |
| The judge's `inner_state`, `reply_mode`, `clothing` and `signal` on a 1:1 turn | Nothing reads them. [Who does each instead](v3-3-pde-2-0.md#what-the-judge-no-longer-does) |
| The rule engine that went silent whenever the score said so | [`ghost_chance`](../ghost-mechanics.md#the-roll) |
| `[tasks.chat_product_qa]` | Nothing. A user's question about the product is answered by the companion like any other message |

## Rewriting the judge prompt

Start from the commented `filter_prompt` in [`examples/model_config.d/decision.toml`](../../examples/model_config.d/decision.toml), and add your own rules on what she accepts and when she sends a picture. The contract, what to take out, and where the rules on how she behaves should go are in [the v3.3 note](v3-3-pde-2-0.md#the-judge-prompt-rewrite-it-or-set-mode--legacy).

v3.3 runs both contracts, so try the new prompt there first: remove `mode`, put the new prompt in, and read `engine.companion_decision_events` for a day or two. Rows with `status = 'ok'` are answers that parsed; `payload` has the ruling. When the pictures and the accepted actions look right, upgrade.

## Without a judge prompt

If `mode = "legacy"` was there to keep the companion silent on every turn whose score qualifies, replace it:

```toml
[tasks.pde_decision]
ghost_chance = 1.0
```

## Product QA

Remove `[tasks.chat_product_qa]`, or leave it and accept the boot warning. If users ask about your product in the chat, answer that outside the engine, or put the few facts that matter in the persona's prompt.

Answers stored before the upgrade stay as they were: they keep `channel = 'product_qa'`, both history routes return it, a replay of such a turn still reports `action_type: "product_qa"`, and no prompt, memory or judge reads them. No new row has the marker, so a client can keep its handling or drop it once it no longer shows old history.

## Upgrading

1. On v3.3, run the new judge prompt without `mode` and read its rulings.
2. Remove `mode` and `[tasks.chat_product_qa]` from the configuration.
3. Deploy v3.4.

### Rolling back

Redeploy v3.3 with the configuration it had. `mode = "legacy"` works there again.

## Crate users

- `eros-engine-core`: `pde::decide` is removed; `pde::plan_for` turns a decided action into a plan. `ActionType` loses `ProductQa` and `Proactive`.
- `eros-engine-llm`: `PdeMode` has the one variant `Decisions`, and the product-QA resolvers and `pde_mode` are removed from `ModelConfig`.
- `eros-engine-store`: the functions of `ChatRepo` that wrote and read product-QA answers are removed.
