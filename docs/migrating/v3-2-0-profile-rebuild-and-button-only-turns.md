# Migrating to v3.2.0: the profile rebuild, button-only turns, and together actions on a vehicle

**Applies to:** operators who read `engine.human_insights_events` or budget
the `profile_rebuild` task, and code that embeds the crates. Nothing on the
HTTP surface changes here, and there is no migration and no configuration
key. The other notes for this release:
[her needs, her sleep and card 1.7.4](v3-2-0-need-system-2-0-and-sleep.md),
[the migration baseline](v3-2-0-migration-baseline.md).
**Design:** [`2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md`](../superpowers/specs/2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md),
[`2026-12-21-together-actions-on-a-vehicle-design.md`](../superpowers/specs/2026-12-21-together-actions-on-a-vehicle-design.md)

## What changes for a deployment nobody touches

- **A rebuild makes up to two model calls.** Both resolve
  `[tasks.profile_rebuild]`. A reality call writes every profile field but
  `kinks`; a kinks call writes `kinks`. A ledger with only real-life facts,
  or only roleplay, still makes one. See
  [what a rebuild reads](../superpowers/specs/2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md).
- **A large ledger is read by importance, not as a prefix.** One line per
  fact group; long-term real-life facts first, within 16,000 characters. A
  profile whose real-life fields had gone empty on a heavy ledger fills
  again at that user's next rebuild. A user with no new facts is not
  rebuilt: to rebuild one by hand, see the operator notes in
  [Insights](../superpowers/specs/2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md).
- **Roleplay cannot reach a real-life field.** Before, that was one sentence
  of the prompt. Now no roleplay fact is in the input of the call that
  writes those fields.
- **A failed call no longer blocks the other half.** The half of a failed
  call keeps its stored values; the other half is written; the rebuild
  counts as failed and is retried as before.
- **`kinks` of a user with no fact for it is cleared** at their next
  rebuild: no roleplay fact and no real-life fact of the `kink` or
  `sexuality` domain means no kinks call, and a half whose call is not made
  is cleared.
- **A button-only turn writes no fact.** A turn with an action, no typed
  text and no words of the user's inside the action makes no
  `insight_extraction` call. A ledger stops growing by one row for every
  button press.
- **A together action is refused while she is on a vehicle**, at no cost,
  and no longer replaces the vehicle event. `sex_together` and
  `custom_together` stay the judge's; accepted, their event is recorded for
  one second beside the ride. See
  [life events](../life-events-needs.md).

## Reading the audit

- **Count rebuilds by `run_id`.** A rebuild writes one `profile` row per call
  that returned a response, so up to two; they share a `run_id`.
- **`payload._half`** is `"reality"` or `"kinks"` on every `profile` row: a
  key the engine adds to the model's object, or to the parse-error record.
- **`status` is per half:** `ok` (that half replaced), `empty` (cleared),
  `parse_error` (left as stored).
- A pure button turn has no `facts` row.

## Crate users

- `eros-engine-core`: `UserAction::carries_user_words`,
  `EventKind::VEHICLES`, `EventKind::is_vehicle` and `pde::vehicle_ruled_out`
  are new.
- `eros-engine-store`: `FactGroup::fold` and `FactGroup::persistence` are
  new. `HumanInsightRepo::write_halves_if_claimed` writes a profile by
  halves; `ProjectedColumns` is `Clone` and gains `reality_is_empty`.
  `EventRepo::place_together_in_tx` writes beside a vehicle under way, or
  not at all, where it ended the foreground before; `EventRepo::current`
  returns a vehicle under way as the foreground over a row written beside
  it. `events::BESIDE_A_VEHICLE` is that row's length.

## Rolling back

Nothing stored by this change stops the previous release from reading it.
A previous image counts two `profile` rows of one rebuild as two rebuilds,
and reads a one-second `having_sex_together` or `custom_together` row as any
other past event.
