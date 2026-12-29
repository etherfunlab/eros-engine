# Phases: what a card adds to her reply prompt while the relationship stands somewhere, and card 2.0

Status: Draft, waiting for the owner's approval.

## 1. Intent

A character's author wants her to behave differently as the relationship
moves: guarded while the two are strangers, teasing once they are close,
writing long messages once they are a couple, curt as an ex. Today the card
says who she is once, and the engine decides everything that changes with
the relationship.

A phase lets the author say it. A phase is a condition on where the
relationship stands plus text of the author's own; on every turn the
condition holds, the engine places that text in her reply prompt.

The engine evaluates the conditions and places the text. It does not read
the text, and it does not check one phase's text against another's or
against its own prompt: what the sentences do to the model is the author's
business.

## 2. Goals, non-goals, anti-goals

- Goal: an array of phases on the card, each with a flat condition and one
  or more beats; a beat names one of three positions in the reply prompt and
  carries the text placed there.
- Goal: card `spec_version` `"2.0"`. Every 1.x card is still accepted and
  read as it is today.
- Goal: a card without phases builds prompts byte-identical to today's.
- Non-goal: nested conditions, `or`, `not`. A condition is a flat list of
  bounds joined by `and`. An author who wants `or` writes two phases.
- Non-goal: a phase that fires once on entering. Nothing is stored about
  phases; a phase is on for exactly the turns its condition holds.
- Non-goal: the cold war as a condition. First version reads the seven
  values in §4.2 only.
- Non-goal: phases in a voice prompt or in a group seat's prompt.
- Non-goal: phases read by any task but the reply: not the judge, the image
  composer, the scene tasks, the wardrobe steward or the World system. A
  phase changes how she talks, not what the judge rules.
- Non-goal: any record of which phases matched. The prompt log shows the
  prompt.
- Anti-goal: the engine judging the author's text (contradictions between
  phases, or with the engine's own lines).
- Anti-goal: phase text reaching a prompt other than her 1:1 reply prompt.
  This is why phases are not a key of `art_metadata`: the World system's
  directors take `art_metadata` whole.

## 3. Approaches

Where the phases live:

1. **`data.phases`, a fifth field of the card beside `art_metadata`**
   (chosen by the owner). The genome table gains one column. A malformed
   phase is refused when the card is written, with a fixed message. Nothing
   that reads `art_metadata` whole ever sees it.
2. `art_metadata.phases`. No column and no migration, but the three places
   the World system hands `art_metadata` to a director would each have to
   strip the key, and `art_metadata`'s rule is that a value of the wrong
   shape reads as absent, so an author's mistake would be silent.

What a length beat replaces:

1. **The whole `[reply_length]` block** (chosen by the owner): the sentence
   ceiling and the character ceiling both go, so an author can ask for a
   long message.
2. What a deployment style replaces today, the sentence ceiling only. No new
   code, but no reply could pass 120 characters.

Which replies read phases:

1. **Every 1:1 text message, in every tone** (chosen by the owner): the
   surface deployment styles have.
2. The default tone only. An author's stage behaviour would vanish on an
   emotional or a focused turn.
3. Voice and group seats too. Two more assembly paths for a first version.

## 4. The card

### 4.1 Shape

```json
{
  "spec": "eros-character",
  "spec_version": "2.0",
  "data": {
    "name": "Aria",
    "system_prompt": "…",
    "art_metadata": { "backstory": "…" },
    "phases": [
      {
        "when": { "bond_tier_max": 2 },
        "beats": [
          { "at": "guidance", "text": "你对他还有戒心，不主动聊自己的事。" }
        ]
      },
      {
        "when": { "bond_tier_min": 4, "status": ["dating", "engaged"], "goodwill_min": 0.2 },
        "beats": [
          { "at": "backstory", "text": "你已经把家里的备用钥匙给了他。" },
          { "at": "guidance",  "text": "你会主动撒娇，也会吃醋。" },
          { "at": "length",    "text": "想说多少说多少，可以写成一小段。" }
        ]
      }
    ]
  }
}
```

`data.phases` is optional. Absent, `null` or `[]` all mean no phases.

| Field | Type | Required | Meaning |
|---|---|---|---|
| `phases[].when` | object | yes | The condition, §4.2. At least one key. |
| `phases[].beats` | array | yes | At least one beat. |
| `beats[].at` | string | yes | `backstory`, `guidance` or `length`, §5.2. |
| `beats[].text` | string | yes | Not blank. Used as written, with surrounding whitespace trimmed. |

Unknown keys in a phase, in `when` or in a beat are rejected, as unknown
keys in `data` are.

### 4.2 Conditions

Every key of `when` must hold for the phase to match. Bounds are inclusive.

| Key | Type | Reads |
|---|---|---|
| `bond_min`, `bond_max` | number | The bond line's score, −0.62 to 1. |
| `chem_min`, `chem_max` | number | The chemistry line's score, −0.35 to 1. |
| `bond_tier_min`, `bond_tier_max` | integer | The bond tier: −3 to −1 and 1 to 5. No tier is 0. |
| `chem_tier_min`, `chem_tier_max` | integer | The chemistry tier: −2 to −1 and 1 to 5. |
| `goodwill_min`, `goodwill_max` | number | Goodwill, −1 to 1. |
| `fame_min`, `fame_max` | number | The user's fame, −1 to 1. |
| `status` | array of strings | The relationship status is one of the names listed: `none`, `dating`, `partner`, `peer`, `fwb`, `situationship`, `engaged`, `ex`. Not empty. |

"Only early on" is `{ "bond_tier_max": 2 }`; one tier exactly is
`{ "bond_tier_min": 3, "bond_tier_max": 3 }`.

### 4.3 What the engine refuses

When a card is written (the genome routes) or opened (a BYOC request), each
of these refuses it with a fixed message that quotes none of the card:

- `phases` that is not an array, a phase that is not an object, a missing or
  empty `when` or `beats`;
- an unknown key in a phase, in `when` or in a beat;
- a bound that is not a number, a tier bound that is not an integer, a
  `status` that is not a non-empty array of known names;
- a `_min` above its own `_max`;
- an `at` that is not one of the three words, a `text` that is blank or not
  a string.

A bound outside the value's range is accepted: it is merely always true or
never true. (My call: the engine checks shape, not sense.)

No limit on the number of phases beyond the card's 64 KiB.

### 4.4 Versions

- `spec_version` `"2.0"` is accepted. `"2"` stays rejected.
- Every 1.x version stays accepted and is read as today.
- `phases` is read on a card of any accepted version. (My call: every key
  added since `"1"` is read whatever the version, and the parser needs no
  version branch.)
- `phases` is the first key added to `data`, which is a closed list, where
  every earlier addition went into the open `art_metadata`. An engine older
  than this change therefore refuses the whole card, for the unknown field
  or for `"2.0"`. §9's migrating note carries what follows from that.

## 5. Behaviour

### 5.1 What a condition reads

On each turn that builds a 1:1 text message's system prompt, the engine
reads, from the affinity the turn started with (before this turn's
evaluation) and under the affinity scope the turn's own request carries, in
every tone, the tones whose prompt shows no `[relationship]` block included:

- the bond and chemistry scores and their signed tiers;
- the relationship status;
- goodwill;
- fame, from `user_metadata`. It is read only when some phase of the card
  names `fame_min` or `fame_max`, alongside the reads the turn already makes
  and not as a round trip of its own where one can be joined. A failed read
  counts as 0 and logs a warning, as the recall roll's fame read does.

On a turn whose scope is not romance compatible
(`scope::romance_compatible`), the chemistry score reads as 0 and the
chemistry tier as 1, whatever the stored line says. (My call: the
`[relationship]` block reads such a pair's chemistry tier as 1, and a phase
that injected "you flirt openly" beside "you are his good friend" would be
the engine's contradiction, not the author's.)

The scope is the request's, not the instance's, and three things follow.
(My calls, each the reading the turn's own `[relationship]` block already
has.)

- A request that sends no `affinity_scope` runs under the default scope,
  which is not romance compatible: on such a deployment a chemistry
  condition reads 0 and tier 1 on every turn. The card document says so.
- The text sent beside an edited picture, and the message with which she
  opens a cold war, are built under the default scope whatever the pair's
  own, so on those messages a chemistry condition reads 0 and tier 1.
- Under an empty scope the engine writes nothing about the relationship,
  and phases are still matched: they are the author's text, and the bond,
  status, goodwill and fame they read are still there.

Nothing about phases is stored. A phase whose condition stops holding stops
injecting on that turn; one whose condition holds again injects again.

### 5.2 Where a beat's text goes

Phases are tried in array order, and every phase that matches contributes
all its beats, in the order written.

- **`backstory`**: each text is its own line at the end of the `[backstory]`
  section, after the card's `backstory`, in match order. With no card
  `backstory` the texts are the section's whole body.
- **`guidance`**: each text is one bullet (`- {text}`) under
  `[additional_guidance]`, after the bullets of the caller's `prompt_traits`,
  in match order. With no caller traits the section is rendered for the
  phase bullets alone.
- **`length`**: only the last matched `length` beat is used (owner's
  decision: length instructions exclude one another). Its text goes on its
  own line directly after the `[output]` line, where a deployment style
  goes, and the `[reply_length]` block, header and line, is left out of the
  prompt. This holds in every tone, the ones that pin `[reply_length]` to
  the lowest tier included.

When a deployment style and a `length` beat apply to the same turn, both are
placed: the deployment's lines first, the card's line after them, both ahead
of `[limits]` and everything else appended after the built prompt. With a
`length` beat the whole `[reply_length]` block is gone, so the deployment
style's own edit of that block has nothing left to do. (My call: the two
come from different people; the engine does not pick between them.)

### 5.3 Which messages

Every 1:1 text message, in each of the six tones: a reply, a proactive or
app-open message, an event's start message, the text sent beside a picture.
These are the messages a deployment style reaches today.

A group seat's prompt and a voice prompt read no phase.

A BYOC instance reads the phases of the card sent with the request, like the
rest of the card.

## 6. Storage and the routes

- `engine.persona_genomes` gains `phases jsonb`, nullable; `NULL` means no
  phases. One migration, numbered after the newest on `dev` when the work
  starts. No backfill. The next `x.y.0` folds it into the baseline as usual.
- `POST /svc/v1/genomes` and the route that overwrites a genome store
  `data.phases` with the other fields. An overwrite whose card has no
  `phases` clears the column, as it replaces the other fields.
- `seed-personas` carries a seed file's top-level `phases`
  (`[[phases]]` with a `when` table and `[[phases.beats]]`) into the column,
  so a seed file still converts to a card field for field.
- No route returns phases to an end user.

## 7. What two existing statements become

Goodwill and fame are each documented as reaching no prompt
(`docs/affinity-model.md`, the `fame` module's header). After this, neither
value is ever written into a prompt, but an author's text may be placed
because of one. Both statements are reworded to say that.

## 8. Left to the builder

- Whether the matched texts reach the prompt builder as parameters or are
  applied to the built prompt. `backstory` and `guidance` sit in the middle
  of the prompt, and `prompt_traits` is already a parameter of every
  builder; `length` sits where `apply_styles` works on the built prompt.
- Where the phase types and the matching function live. They are pure
  functions over the card and the values of §5.1 and belong in
  `eros-engine-core`.
- Whether the genome's stored `phases` is parsed when the persona is loaded
  or when the prompt is built. A stored value that no longer parses reads as
  no phases and logs a warning.
- Tests: the byte-identical prompt for a card without phases; each position;
  the order of several matches; last-match-wins for `length`; each condition
  key at its bounds; the incompatible pair's chemistry reading; each refusal
  of §4.3; a phase that names fame reads it and one that does not, does not.

## 9. Documentation

Its own pull request, after the code one.

- `docs/eros-character/eros-character-v2.0.md`: the current card document,
  with a "Phases" section, the `"2.0"` version entry, and a paragraph in the
  guidance for an agent writing a card. `eros-character-v1.7.6.md` stays as
  the record of 1.7.6.
- `docs/byoc.md`, `docs/api-reference.md` and its `.zh` twin, the genome
  routes' OpenAPI text: `data.phases`.
- `docs/affinity-model.md`: §7's two statements.
- An example persona under `examples/personas/` gains a short `phases`
  block.
- A short migrating note for the release. Nothing a downstream already
  sends changes meaning, but the order matters: run the migration, then
  start the new image, and only then send a card with `data.phases` or
  `"2.0"`; an engine rolled back below this release refuses every such
  card, a BYOC request's included. A downstream that wants authors to write
  phases passes `data.phases` through.
