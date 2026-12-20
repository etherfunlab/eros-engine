# No earlier scene in a picture that starts a together event, a reply model that reads the picture itself, and softening by the reply model

- **Builds on:** `2026-12-05-ask-wear-turn-picture-inputs-design.md` §4.1 (a picture turn whose
  `[最近场景]` is empty because every row of it predates the change, the precedent for §5),
  `2026-12-07-together-turn-without-after-design.md` §4.1 (`starts_event`),
  `2026-12-04-turn-facts-and-scene-state-design.md` §4.4 (`UserImage`, what the turn knows of a
  picture the user sent), `2026-12-14-tone-body-rules-and-reply-reasoning-design.md` (a request
  that differs by what the reply is, precedent for one that differs by hop).
- **Ships as:** v3.1.5. No migration. Nothing a consumer must change.

## 1. Intent

Three independent changes to the 1:1 reply turn.

**No earlier scene in a picture that starts a together event.** One turn read on a production
deployment: a meal together, accepted two hours after a `sex_together` and an hour after its
event had ended. The reference was `face`, the director gave the meal's place, `[此刻状态]` said
eating, and the composer still wrote a sex act into the picture at the table. The only input
that mentioned it was `[最近场景]`, where two of nine rows were the earlier action lines. The
composer reads every row of `[最近场景]` as the scene; on a turn that starts something else,
every row of it is from before.

**A reply model that reads the picture itself.** A picture the user sends is described by
`chat_vision` before the reply, and the reply model reads the description. That was built when
reply models were text-only. Most are multimodal now, and a model that looks at the picture
answers it more accurately than one that reads a description of it. `chat_vision` stays for the
models that cannot see.

**Softening by the reply model.** The output filter is a second model that rewrites the
finished reply. A deployment may now have the reply model soften its own reply instead, by an
instruction put into its system prompt on the turns the filter's trigger passes. Both stay
available; a deployment chooses per tier.

## 2. Goals, non-goals, anti-goals

**Goals**

- The picture of a turn that starts a together event is composed without the conversation from
  before it.
- A reply model declared able to see receives the user's picture itself, and the reply does not
  wait for `chat_vision`.
- Everything that reads a description today (later turns' history and their recall query, the
  scene secretary, the reaction task) still gets one, for a picture the reply model read itself.
- A tier can be set to no filter, the rewriting filter, or softening by the reply model, by one
  value.

**Non-goals**

- The reference of a picture (`image_ref`). The judge's `previous` stands (§3).
- `[最近场景]` on the turns after the one that starts the event. Earlier rows are still in it
  there.
- Fact extraction, the memory write, the affinity judge and the dreaming scan reading a
  picture's description. They do not today.
- Re-attaching a picture on later turns. A consumer may sign `image_url` for minutes; the engine
  stores no picture.
- Detecting what a model can see. The deployment declares it.
- Group chat for the picture change: a group turn carries no picture for the reply model.
- Both filters on one tier at once.
- A built-in softening instruction. The deployment writes it, as it writes `filter_prompt`.

**Anti-goals**

- A `chat_vision` call inside the reply's hop loop.
- A reply that waits on `chat_vision` when its model can see.
- A later turn telling a model that a picture it answered "could not be recognised".
- A softening instruction reaching a model the trigger's `models` does not name.

## 3. Owner's rulings

- On the turn that starts a together event, `[最近场景]` is empty (approach A of §4.1).
- The judge's `previous` is left as it is. The reading behind it: an accepted together action
  already forces `face` on its own turn (all 440 such pictures in thirty days on the deployment
  were `face`). Of 97 `previous` pictures in those days, 18 crossed a foreground boundary on a
  later turn, by the records alone; nobody has looked at one that came out wrong. An event ends
  by the clock, so an override at its end would also take `previous` from a scene still going
  on. A rule waits for a picture that shows the fault.
- After the reply model has read a picture itself, `chat_vision` still runs once, after the
  reply, to leave a description for later turns. Confirmed after the correction that extraction
  and the affinity judge never read one.
- Whether the reply model reads the picture is decided once per turn, by the model picked to
  answer first (approach A of §4.2).
- The switch is a third value of `output_filter` (approach A of §4.3).

## 4. Approaches

### 4.1 `[最近场景]` on a turn that starts an event

- *A. Empty on the turn that starts the event.* **Chosen.** The same reading as an accepted
  `ask_wear`: every row predates the change. One condition in `TurnFacts::picture_scene`. The
  turns that follow still carry the earlier rows.
- *B. Cut at the last foreground change, on every picture turn.* Rows from before the foreground
  last began or ended are left out, an event of her own included. It covers the later turns. An
  event ends by the clock, so it would also cut a conversation that is still going on, and it is
  a new read on every picture.
- *C. Leave it.* The turn of §1 stays as it is.

### 4.2 Who reads the picture

- *A. By the first model.* **Chosen.** The deployment lists the models that can see. When the
  first hop of the turn's chain is listed, the user's message carries the picture and the
  description is written after the reply. A later hop that is not listed gets the message
  without the picture and a neutral placeholder. When the first hop is not listed, the turn runs
  as today for every hop.
- *B. By each hop.* A hop that cannot see calls `chat_vision` on the spot. Closest to "only when
  the reply model cannot see", but it puts an audited LLM call into both hop loops of the burst
  for a path only a failed first model reaches.
- *C. Only when every hop can see.* The least code. The chains read on the production
  deployment are mixed (a weighted first model, then fallbacks), so it would rarely apply.

### 4.3 Choosing how to soften

- *A. A third value of the switch.* **Chosen.** `output_filter = false | true | "inline"` on
  `[tasks.chat_companion]` and its tier blocks. The instruction is `inline_prompt` on
  `[tasks.chat_output_filter]`, beside `filter_prompt`; `trigger` is shared. Changing a tier
  from one way to the other is one value.
- *B. A `mode` key on `[tasks.chat_output_filter]`.* The switch stays a bool, and the choice for
  a tier is written in two blocks.
- *Not built:* a consumer can already send a prompt trait on the turns it wants softened. That
  cannot follow the served model, and it is not a deployment setting.

## 5. No earlier scene on the turn that starts a together event

`TurnFacts::picture_scene` returns nothing when `starts_event` holds, as it does for an accepted
`ask_wear`. The composer and the wardrobe steward of that turn read no `[最近场景]`; they still
read `[此刻状态]`, the place, the clothing and the turn's own user line, which carries the
action. The picture row's `inputs.recent_scene` is empty on such a turn.

`starts_event` is computed today only while the scene director is on
(`2026-12-07-together-turn-without-after-design.md` §4.1). It is now computed on every turn
whose accepted together action places an event, director or not. Its one other reader,
`picture_last_scene`, reads a place only a director wrote, so nothing else moves. Its meaning is
unchanged: another kind than the one under way in its slot, or the same kind with other words;
a foreground that has already ended counts as nothing under way.

Outside this: a continuation (the same kind and words), a date's sub-session, a group picture,
and the pictures of the turns after.

## 6. A reply model that reads the picture itself

### 6.1 Declaring it

`[tasks.chat_companion]` gains `vision_models`, a list of model ids, task-level only. An id
matches as the `models` of `output_regex` does (the bare id, without a provider suffix). Absent
or empty: no model sees, and every turn runs as today. On any other task the key is not read,
like `input_filter` and `output_regex` there. *(My call: no boot gate for it.)*

### 6.2 The turn

On a reply turn that carries `image_url`, the first hop of the chain (`byok::reply_chain`, so a
BYOK model when the turn has one) decides. That model is drawn today inside the reply builders,
after the describe it now gates and after the steward and the composer are spawned with
`facts.user_image`. The chat-model resolve and the chain therefore move ahead of the describe,
and the resolved model is handed to the three builders and to the group caller that shares
them, so the draw still happens once per reply.

- **Listed.** `chat_vision` is not called before the reply. The user row gets
  `metadata.image_seen: true` (§6.5), so the request reads the row as it will on later turns:
  the neutral placeholder `[用户发送了一张图片]` in front of the user's text. The request
  carries the picture for its last user message. Each hop sends it by its own model: a listed
  hop sends the text and the picture; a hop that is not listed sends the same text and no
  picture.
- **Not listed.** As today: `chat_vision` first, the description in front of the user's text,
  no picture on any hop.

`ChatRequest` gains `image_url`, the picture of its last user message, sent as the block array
`build_vision_body` already sends (`text`, then `image_url`). A request without one serialises
byte-identically to today. The hop loops of the burst (live and buffered) send the request
through one function that shapes it for the hop; §7 uses the same function.

The drawn model travels on the turn's facts (`TurnFacts::reply_model`), which every reply
builder already takes; a builder handed none resolves as today.

### 6.3 What the rest of the turn reads

`UserImage` gains a third state, a picture the reply model reads itself, whose preamble is the
neutral placeholder. The composer, the wardrobe steward and anything else that runs beside the
reply read that. The judge runs before the describe today and is unchanged.

### 6.4 The description, after the reply

Post-process runs `chat_vision` before its two readers there, the scene secretary and the
reaction task, and gives them the result as the turn does today (`Described`, or the neutral
state when the describe fails or is not configured). Fact extraction, the memory write and the
affinity judge do not read a picture and do not wait for it. The write to the user row
(`metadata.vision`) and the `chat_vision_events` row are the ones the turn writes today, with
the same statuses and the same denominator (a picture turn that reaches the text reply); only
their moment moves. A turn that produces no post-process (a failed reply) writes neither, as a
ghosted turn writes neither today.

### 6.5 Later turns

The user row of a picture handed to the reply model gets `metadata.image_seen: true`, written
when the turn decides, before the request is built. `model_facing_user_text` reads a row with
`image_url` as: the description when `vision` is there; else the neutral placeholder when
`image_seen` is set; else today's "could not be recognised" line. So a deployment with
`vision_models` and no `[tasks.chat_vision]` gets the neutral placeholder on later turns, and
the turn itself reads its own row the same way. *(My call: one key on the row. Without it a
later turn would tell the model it never saw a picture it answered. A turn whose listed hops
all failed keeps the key; the placeholder is still the truer line.)*

### 6.6 Accepted losses

- Memory recall for a picture sent without text has no description to query with at prompt
  time, as on a deployment without `chat_vision` today.
- The composer and the steward of that turn read the placeholder, not the description.
- A hop that is not listed, reached after a listed first hop, answers without knowing what the
  picture shows.
- A picture a provider cannot fetch or will not accept fails every listed hop. Today such a
  picture fails only the describe and the reply still answers. On a chain where every hop is
  listed the turn now ends as an exhausted chain does: the fallback phrase, or an error on a
  BYOK-only chain. No extra attempt without the picture is added. *(My call.)*

## 7. Softening by the reply model

### 7.1 Configuration

`output_filter` on `[tasks.chat_companion]` and on its tier blocks takes `false`, `true` or
`"inline"`; tier over task over `false`, as today. Any other string refuses to boot.

`[tasks.chat_output_filter]` gains `inline_prompt`, a plain string, with a tier override like
`filter_prompt`. With `"inline"`:

- it is live when the block exists and the resolved `inline_prompt` is not blank; otherwise
  inert, like `true` with a blank `filter_prompt`;
- `trigger` is resolved as today (tier, then the block, then every turn);
- `model`, `fallback`, `retry_depth`, `timing`, the sampling keys and `filter_prompt` are not
  read. A block that holds only `inline_prompt` and `trigger` is valid.

### 7.2 The turn

Where the output filter is resolved today (the 1:1 reply and each speaker of a group turn), the
turn resolves one of: nothing, the rewriting filter, or the inline instruction.

For the inline instruction:

- `random` is drawn where it is today (once per 1:1 turn, once per speaker of a group turn) and
  `traits` reads the kept tags. When the turn-level predicates fail, nothing is added.
- `models` is read per hop against the hop's bare model id. On a hop that passes, the
  instruction is appended to the system prompt as its last paragraph, verbatim. A hop that does
  not pass sends the prompt without it.
- The reply streams live. Nothing is buffered, no second call is made, and `output_regex`
  applies as on any reply.

### 7.3 What it leaves

The assistant row a hop served with the instruction in its prompt gets `metadata.inline_filter`:
the fired predicates as the rewriting filter stores them in `filter_triggers` (an empty object
for a trigger with no predicate). `filter_model`, `pre_filter_content` and `filter_triggers`
stay untouched, so a regex strip on the same reply keeps its own audit. `final.filtered` stays
`false`: the client received the model's own output. *(My call. An earlier note to the owner
proposed `filter_model = "<inline>"`; `output_regex` writes that column on the same row, so the
record moved to `metadata`.)*

## 8. Left to the builder

- The name and place of the per-hop shaping function.
- The type of `output_filter` after it takes a string, and the shape of the resolver's result.
- How the describe runs beside the post-process tasks that do not read it.

## 9. Tests

- §5: `inputs.recent_scene` is empty on a turn that starts a together event, with the director
  off as well, and after an earlier foreground has ended; it is kept on a continuation and on
  the turn after.
- §6: the wire body with and without a picture (the one without is byte-identical to today); a
  listed first hop sends the picture and calls no describe before the reply; a later hop that is
  not listed sends the same text and no picture; a first hop that is not listed runs as today;
  post-process writes `metadata.vision` and one `chat_vision_events` row; the three readings of
  a stored row with `image_url`.
- §7: the three values and a bad string; inert without the block or with a blank
  `inline_prompt`; the instruction present on a passing hop and absent on a hop `models` does
  not name; absent when `random` or `traits` fails; `metadata.inline_filter` on the served row;
  the rewriting filter unchanged under `true`.

## 10. Documentation

A pull request of its own after the code: `model-config` (`vision_models`, `output_filter`,
`inline_prompt`), `api-reference` (the picture input, `metadata.image_seen` and
`metadata.inline_filter`), `llm-audit` (the moment of `chat_vision_events`), `architecture`, the
example configs under `examples/`, and the release notes. Purely additive: no migrating guide.
