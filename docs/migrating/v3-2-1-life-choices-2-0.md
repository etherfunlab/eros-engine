# Migrating to v3.2.1: her asks follow what she wants, and the bath after sex together

**Applies to:**
- downstreams that author character cards, above all cards with no `timezone`;
- clients that answer her life choices on `POST /v2/comp/session/{session_id}/life-choices/{choice_id}` and can show a picture;
- clients that tell the user what a refusal or a declined ask costs, or that schedule on when a shower or a bath together ends;
- deployments with or without the opt-in LLM judge (`[tasks.pde_decision].filter_prompt` set): both change, in different ways.

No migration, no config key, no card version. One optional request field and one optional response field are added to the life-choice answer route; nothing is removed or renamed.

**Design:** [`2026-12-22-life-choices-2-0-design.md`](../superpowers/specs/2026-12-22-life-choices-2-0-design.md)

The rules are in:
- [when she asks](../life-events-needs.md#when-she-asks) (what she wants, and which state is read);
- [the romantic choices](../life-events-needs.md#the-romantic-choices), [going away together](../life-events-needs.md#going-away-together), [a bath together](../life-events-needs.md#a-bath-together), [a meal or a formal dinner](../life-events-needs.md#a-meal-or-a-formal-dinner);
- [what a refusal costs](../life-events-needs.md#what-a-refusal-costs) and [when chemistry falls, the intimate event ends](../life-events-needs.md#when-chemistry-falls-the-intimate-event-ends);
- [the API reference](../api-reference.md#post-v2compsessionsession_idlife-choiceschoice_id) (`image` and `image_request`).

## What changes for a deployment nobody touches

- **Six asks wait for her state.** `eat_together`, `formal_dinner`, `travel_together`, `sleep_together` and `fall_asleep_together` keep their affinity conditions, cooldowns, decline costs and words; `bathe_together` keeps its cooldown and words, its trigger is replaced and a decline of it is free (both below). All six also wait until she wants the thing:

  | Kind | She wants it when |
  |---|---|
  | `eat_together` | `social` reads `high`, or the card sets `gluttony` or `cooking` to `true` and `indulgence` reads `high` |
  | `formal_dinner` | `elation` reads `high` |
  | `travel_together` | `outing` reads `high` |
  | `sleep_together`, `fall_asleep_together` | `play` or `elation` reads `high` |
  | `bathe_together` | `elation` reads `mid` or `high`, and no negative feeling reads `mid` or `high` |

  None of the first five comes while `anxiety`, `dejection`, `irritability` or `fear` reads `high`. Expect fewer of these asks, each after something that explains it. `confess`, `partner_up`, `propose`, `break_up`, the cold war and `bail_out` are unchanged.
- **With the judge, a turn with no stored state asks none of the six.** A persona's first run of messages (each user message less than 30 minutes after the one before) has no state before it, so none of the six comes in it. The other kinds are asked as before.
- **Without the judge, every condition on her state counts as met.** The six asks stay, under the clock, bedtime and sex-together rules below.
- **Cards with no `timezone` lose three asks.** `eat_together` and `formal_dinner` read the hour on the card's `timezone` alone; the fallback to the request's `user_timezone` and then to `Asia/Singapore` is gone for them. `fall_asleep_together` is asked only from an hour before the start of her sleep window to an hour after it, on the card's clock (00:00 to 02:00, or 03:00 to 05:00 for a `nightowl`). A card with no valid IANA `timezone` raises none of the three; a pair whose status calls for `fall_asleep_together` then gets no sleep ask at all. The meal hours themselves do not change and do not follow `chronotype`.
- **`bathe_together` comes only after sex together.** She asks it when the persona's newest `having_sex_together` was placed in this session, started at least 20 minutes ago and ended no more than 2 hours ago, she has not showered, bathed or been in the water since, her foreground is that event or nothing, she has not asked for a bath since it started, and she is in good spirits. The chemistry tier floor and the warm-turn count are gone, so `hygienic: true` and an absent `hygienic` read the same; `hygienic: false` still never asks. Sex in the foreground now raises the bath ask instead of holding it back; it still holds `sleep_together` back.
- **No `eat_together` soon after a meal.** She does not ask it when the two started a meal together in the last 4 hours: `eating_together`, `formal_dinner_together`, `eating_hotpot_together`, `barbecuing_together`, `eating_seafood_together` or `cooking_together`, in any session of the persona, whoever's ask placed it. `formal_dinner` is not held back by it. The rule reads her events, not her state, so it holds without the judge too.
- **Declining her `bathe_together` ask costs nothing.** It used to drop chemistry one tier. Bathing together is an everyday activity with no sexual meaning, and declining the ask declines a bath. With no drop, the decline ends no event under way, a `having_sex_together` still running included. Declining `sleep_together`, `fall_asleep_together` or `confess` still drops chemistry, and `propose` both lines.
- **Refused bathing actions drop bond.** When she refuses the user's `shower_together`, `bath_together`, `hot_spring_together` or `sauna_together`, bond drops up to one tier where chemistry did, and `context.tier_drop` on the affinity event row reads `bond`; a refusal her period makes, or the vehicle she is on rules out, drops no line. `hot_spring_naked_together` still drops chemistry.
- **A chemistry drop no longer ends a shower or a bath together.** `showering_together` and `bathing_together` go on when the chemistry tier falls. The other naturism kinds and `having_sex_together` still end. Both kinds stay in the naturism group: the `naturism` roll before the judge, her `emotional` reply and what she wears in a picture are unchanged.
- **Two rows of the needs tables.** `having_sex_together` adds `elation` +0.20 when it starts (with `emotional` −0.15 and `anxiety` −0.10 as before; `asleep_together` keeps those two alone). An accepted `sex_together` with `protection: false` adds `play` +0.20 on its own turn; with protection, or refused, it adds nothing. In a deployment with the judge, her `[mood]` can carry the `elation` line after sex together, and the `play` line after accepted sex without protection. Without the judge there is no state, and nothing shows.

## Added

| Where | What |
|---|---|
| `POST …/life-choices/{choice_id}` request | `image`: optional, the events route's `{"style", "aspect_ratio", "prompt_variant"}`. |
| `POST …/life-choices/{choice_id}` JSON response | `image_request`: the payload of `GET …/image-request` (base64 `composed_prompt`, `image_ref`, `aspect_ratio`). Absent when there is no picture. |
| `POST …/life-choices/{choice_id}` stream | an `image_request` frame after `done` and before `final`. |

A picture comes only when all hold: the kind is `bathe_together`, the answer is `accept`, the request carries `image`, and the deployment configures `[tasks.chat_image_prompt_compose]`. A composition that fails sends her words without a picture, where an event message falls back to a portrait; the answer stands either way. The picture's audit row in `engine.chat_images_events` has `source = 'event'`.

`image` is validated as on the events route, for every kind and answer, before the answer is committed: an unsupported `aspect_ratio` is a `422` (`code: "unprocessable"`) with nothing written. A client that sends no `image` sees no change.

## Clients

1. To show her picture on an accepted bath, send `image` on the answer route, as on `POST …/events`.
2. Send `affinity_scope` with it, the value your chat turns carry. The engine reads the pair from this request's own scopes, never from the ones earlier turns recorded, and a request without `affinity_scope` reads as `"bond"` (warmth, intimacy and tension, no chemistry axis): a pair that is not romance-compatible. The clothing in this picture does not depend on it, since she wears nothing (`什么都没穿`) in a shower or a bath with any pair. Her reply does, and the picture is composed from what she says: without a chemistry axis her prompt leaves out trust, intrigue and patience and names the relationship as if chemistry were at tier 1, and the reply is never in the `erotic` tone, which `tones.erotic` otherwise allows here.
3. Read `image_request` from the JSON response, or the `image_request` frame from the stream (`resolved` → `meta` → `delta`… → `done` → `image_request`? → `final`), and render it as a chat turn's `image_request`.
4. Send only an `aspect_ratio` the chat routes accept (`1:1`, `3:4`, `4:3`, `9:16`, `16:9`): anything else is now a `422` on this route, whatever the kind.
5. If your client states costs, show none for a declined `bathe_together`, and bond for a refused `shower_together`, `bath_together`, `hot_spring_together` or `sauna_together`, but none when her period or the vehicle she is on refused it.
6. If your client treats a shower or a bath together as over when the chemistry tier falls, stop: it runs to its `ends_at` unless something else ends it.

## Operators

1. List the cards with no valid `timezone` in `art_metadata`. Set one on each card that should keep `eat_together`, `formal_dinner` and `fall_asleep_together`. A valid zone also makes her sleep six hours a night on that clock ([her sleep](../life-events-needs.md#sleep)); that is the same key, and there is no way to have the asks without the sleep.
2. Nothing else to do: no migration, no config. Deploy the new image.

### Rolling back

Start the previous image. There is no migration to reverse and no stored format changed, so nothing needs undoing. On the previous image the old triggers return (the meal clock falls back to the user's zone, `bathe_together` reads the chemistry tier and warm turns again, a recent meal does not hold `eat_together` back), a declined `bathe_together` and the four refused bathing actions drop chemistry, a chemistry drop ends a shower or a bath together, the two needs rows revert for every later fold (a state already stored keeps what was applied to it), and the answer route ignores `image`.

## Crate users

- `eros_engine_core::needs`: `Want` and `wants` are new; `accepted_deltas` returns `play` +0.20 for `UserAction::SexTogether { protection: false, .. }`; `event_deltas(EventKind::HavingSexTogether)` adds `elation` +0.20.
- `eros_engine_core::needs::is_shared_meal` is new.
- `eros_engine_core::sleep::near_bedtime` is new.
- `eros_engine_core::types::UserAction::refusal_lines` returns `[Bond]` for `ShowerTogether`, `BathTogether`, `HotSpringTogether` and `SaunaTogether`.
- `eros_engine_core::events::EventKind::ENDS_ON_CHEMISTRY_DROP` loses `ShoweringTogether` and `BathingTogether`, so its type goes from `[EventKind; 15]` to `[EventKind; 13]`.
- `eros_engine_core::events::EventKind::HOLDS_BACK_INTIMATE_ASKS` is unchanged; the engine reads it for `sleep_together` only.
- `eros-engine-store`: `ChatRepo::latest_needs_through` and `ChatRepo::user_messages_before` are new.
