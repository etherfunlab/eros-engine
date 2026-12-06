# Migrating to v2.10.3: `sex_together` without protection

**Applies to:**
- clients that send `sex_together`;
- downstreams that author character cards (`risky` and `is_virgin` gain a reader);
- crate users who build or match `UserAction::SexTogether`.

`sex_together` gains one optional field, `protection`, `true` by default. Sent as `false`, the ask is without protection: the judge and her reply read that it is, and two card keys, `risky` and `is_virgin`, are rolled before the judge. No migration, route, frame or config key. Until a client sends `protection: false`, every request and every prompt is what it was.

**Design:** [`2026-12-07-sex-together-protection-design.md`](../superpowers/specs/2026-12-07-sex-together-protection-design.md)

The other note for this release is [groups of seven and `chat_reaction` in a group](v2-10-3-groups-of-seven-and-group-reactions.md).

The rules are in:
- [the send route](../api-reference.md#post-compchatsession_idmessagestream) (the field);
- [the passion group](../life-events-needs.md#the-passion-group), [what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes) and [persona settings](../life-events-needs.md#persona-settings);
- [the character card](../eros-character/eros-character-v1.4.md).

## What users will notice

- **Nothing, until a client sends the field.**
- **Asked without protection, she knows.** The ask reads 想和你上床，不戴套 to the judge and to her reply, and in the history she reads later.
- **Who she is decides how she takes it.** A persona whose card says `risky: "love"` agrees more easily, one whose card says `is_virgin: true` or `risky: "dislike"` less easily, and one who loves risk and is a virgin is taken as one who is neither.

## The roll

With protection nothing is rolled and no key is read. Without, `risky` and `is_virgin` fold into one taste, which takes the roll the `dance`, `naturism` and `risky` keys already take on their actions:

| `risky` | `is_virgin` | before the judge |
|---|---|---|
| `love` | `false` | she takes it two times in three |
| `love` | `true` | no roll: the judge decides |
| `neutral` | `false` | no roll: the judge decides |
| `neutral` | `true` | she turns it down two times in three |
| `dislike` | either | she turns it down two times in three |

- **After the rules that refuse before the judge.** A pair that is not romance-compatible (without `ignore_orientation`) and the roll of her period come first, and the keys are rolled only when neither refused.
- **Before the judge, whatever the pair's closeness.** A persona with `risky: "love"` and no `is_virgin` accepts an unprotected ask two times in three at any chemistry tier and in any relationship status, where the same ask with protection is the judge's to decide. That follows from the roll: it is the `love` side every taste key has. A downstream that does not want it on a card leaves `risky` at `neutral` there, or does not offer the option.
- **A refusal by the roll costs what any refusal of the action costs**: chemistry, or bond and chemistry when the action names its act. An accept by the roll is an accepted `sex_together` in every respect: the event, the picture, the `erotic` moment.
- **The rest go to the judge**, which reads that the ask is without and decides on it. A persona with neither key may be answered differently without protection than with.
- **`is_virgin` is the card's value alone**, as the `erotic` tone reads it. Her first time does not end it here, where the life-event draw stops reading the key after it.
- **The keys reach no prompt.** The judge's line carries the outcome, not a reason: `[用户动作] 对方想和你上床，不戴套，这次你会答应`, or `，这次你不会答应`.

## Clients

1. **The field.** `{"type": "sex_together", "protection": false}` asks for it without protection, on the stream route and the async route. Absent or `true` is with, and is the request a client sends today. It combines with the action's other fields (`name`, `active`, `remain_clothing`, `ignore_orientation`). On any other action type the key is ignored.
2. **History.** The user row's `action` comes back with `"protection": false` on an ask sent without, and with no such key on any other: an explicit `true` is not echoed.
3. **The event.** An accepted ask places `having_sex_together` as before. The event view carries no `protection`; the event's `message_id` points at the user's message, whose `action` does.
4. **The picture.** Nothing is added: her clothing and the `[亲密]` section are as with protection.
5. Nothing else changes: the frames, `action_response` and the other fields are as they were.

## Deployments

Nothing to run: no migration and no config key. Deploy the image as for any release.

- **The judge.** An unprotected ask reaches it as `[用户动作] 对方想和你上床，不戴套`, with an act as `对方想和你上床，不戴套：「{name}」`. A judge `filter_prompt` needs no change to read it; one that lists the action lines it may meet can add these two.
- **Review the cards.** `risky` already rolls on the thrill actions, an `ask_wear` of `topless` and a `bet`; it is now read on an unprotected `sex_together` too, with `is_virgin`. A BYOC card is read the same way.
- **Audit.** `metadata.action` on the user's row holds `"protection": false` for an ask without, and no such key otherwise. The judge's own answer stays in its decision row when the roll decided.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. The previous image ignores the key: a request with `protection: false` runs as a plain `sex_together`, a stored unprotected ask reads back as a plain one, in history and in the prompts, and an async turn queued with the field runs as a plain ask.

## Crate users

- `eros_engine_core::types::UserAction::SexTogether` gains `protection: bool`. A struct literal adds the field; a pattern with `..` is unaffected. `UserAction::sex_together()` is with protection. Deserialising reads an absent key as `true`, and serialising writes the key only when it is `false`, so the plain action stays `{"type":"sex_together"}`.
- `eros_engine_core::pde::taste_roll` returns an outcome for a `SexTogether` with `protection: false`, by the table above; with `protection: true` it returns `None`, as before.
- The server crate's `UserActionDto` gains `protection: Option<bool>`; `to_core()` reads `None` as `true`.
