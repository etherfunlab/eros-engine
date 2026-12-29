# The event scriptwriter

## 1. Intent

While an event runs, every reader knows it by a label: `在看书`, `临时接到工作`. Which job, which
ex, what happened next: each reply makes it up again, nothing holds a detail from one message
to the next, and when a client lets her speak again she has nothing of her own to add.

The scriptwriter is a background task. When an event starts it writes one script for it, from
the conversation, her memories and where the pair stands. Her replies read the script while
the event runs, and a client can have her speak its next part.

A script is written once and never revised, so nothing she says about the event afterwards
can flow back into it.

**Goals**

- One script per event, written in the background when the event starts.
- Her replies during the event agree with it.
- A caller can have her go on with the event, one part per call, through the route that
  already lets her speak first.
- A deployment decides which kinds get a script, and gives each group of kinds its own model,
  parameters and prompt.

**Not goals**

- The together actions' half-hour cooldowns, and dates. They get no script.
- Group chat, voice, BYOC sessions.
- A picture with a beat.
- The judge, the picture composer, the wardrobe steward, the scene tasks, the reaction task
  and the two world directors reading a script.
- Showing a script's text to a client.
- The engine deciding when she speaks a beat. The caller does, as for every occasion.

**Anti-goals**

- A script rewritten from later conversation.
- A reply that tells what has not happened yet.
- A conversation locked into the script: the user can lead it anywhere, and a later beat may
  then sit badly with what was said. That is accepted and not corrected.

## 2. Approaches

How the writer is started:

| | Trade-off |
|---|---|
| **A. The request that wrote the event starts it in-process** (chosen) | The writer needs `memory_scope`, `affinity_scope` and the request's clock, which the engine does not keep between calls; only that request holds them. A restart loses a script being written, and that event has none. |
| B. A sweeper picks up events without a script | Survives a restart and has one entry point, but those request fields would have to be stored on the event row. |
| C. The first call that needs the script writes it | No background work, but the first reply or beat waits for a second model call. |

What a script is, as the user chose:

| | Trade-off |
|---|---|
| **Beats, one spoken per call** (chosen) | The engine knows how far the event has got; the number of beats bounds how often she goes on. |
| One passage, given whole each time | Least to build; the reply model repeats or skips, and nothing bounds the calls. |

Who reads it, as the user chose: **her replies and the beat message** over the beat message
alone (replies would contradict it) and over adding the picture composer (the widest change).

How groups are named, as the user chose: **groups the deployment lists by kind**, a kind in no
group getting no script, over keys fixed to the engine's categories (cannot single out a set
that crosses them) and over supporting both (the most resolution rules).

## 3. A script

```json
{ "premise": "临时被叫回公司改一份明早要交的标书，同组的人都走了",
  "beats": ["改到一半发现数据源是错的", "上司打电话来加了新要求", "终于交了，累得不想说话"] }
```

- `premise`: what this event is, the facts a label leaves open. Read from the moment the
  script is stored.
- `beats`: what happens next, in order. Each is spoken once, by a call (§9).

The writer's answer is read as the first JSON object in it. `premise` must be a non-blank
string and `beats` an array of strings. Whitespace and control characters in each text are folded to one space
and the ends trimmed, so no text can open a section of its own in a prompt. Blank beats are
dropped, and beats after the eighth are dropped. A script with no beats is a script: replies
read its premise and there is nothing to speak. Any other answer is a failed attempt.

How many beats, how long, and the voice (`你` is her, `对方` is the user, as in the engine's own
cues) are the deployment's prompt to say.

## 4. Which events

A kind can be scripted when its slot is `Foreground` or `Background`, except `on_a_date`,
`taking_space` and `fell_out`. So `having_sex_together`, `asleep_together` and
`traveling_together` can; every kind of `Slot::Together` and `Slot::Cycle` cannot.

An event gets a script when all of these hold:

1. a group lists its kind (§5);
2. the event is not offline for her, as the event object's `offline` says: she is out of
   reach, replies are not written and `/open` returns `null`;
3. the request that inserted its row is the one running (§6);
4. it has more than a minute left when the writer starts: a script takes seconds to write,
   and the one-second row of sex on a vehicle could never use one.

## 5. Configuration

```toml
[tasks.event_script]
model = "…"
max_tokens = 600

[tasks.event_script.groups.work]
kinds = ["temp_work", "business_trip", "scolded_by_superior"]
filter_prompt = """…"""

[tasks.event_script.groups.intimate]
kinds = ["sudden_desire", "having_sex_together"]
model = "…"
temperature = 1.1
filter_prompt = """…"""
```

- A group sets `kinds`, and may set `model`, `fallback`, `model_preset`, `retry_depth`,
  `filter_prompt`, `temperature`, `max_tokens`, `top_p`, `frequency_penalty`,
  `presence_penalty` and `repetition_penalty`. A key it does not set is the task block's. A
  group names a model preset under the rule a tier block does. `timeout_secs` is the task's,
  and a provider body rule addresses the task by its one name, `event_script`.
- The task is off unless at least one group exists. The task block alone writes nothing.
- `timeout_secs` defaults to 60 and covers the whole call, fallbacks included. Nothing claims
  the work, so it has no upper limit beyond the common range.
- The engine refuses to boot on: a kind it does not know; a kind in two groups; a kind that
  cannot be scripted (§4); a kind that is offline for every persona, which could never get a
  script; a group without `kinds` or with an empty list; a group whose
  `filter_prompt`, after inheritance, is blank; a `filter_prompt` in a variant shape; a
  `groups` table under any other task.

`examples/model_config.toml` carries the block commented out, with one group and a prompt
that works unchanged.

## 6. Writing

**When.** Once the event's row is committed and her words that start it are stored, so the
writer reads what she already said about it. Three cases:

| The event starts with | The writer starts |
|---|---|
| A drawn event she tells | After the transaction that writes the event and her message. |
| A chat turn that accepted `sex_together` or `fall_asleep_together` | After the event's row, which the turn writes after her reply. |
| The user accepting an ask of hers that places `traveling_together`, `having_sex_together` or `asleep_together` | After her answer is stored. The event is committed before she answers; when her answer is never stored (a failed or blank generation, a user message that landed first, a dropped stream), the event has no script. |

Only the request that inserted the row starts the writer. A call replayed by key, and a turn
driven again that finds the row there, do not.

It runs detached. No response waits for it and it takes no slot of the per-user concurrency
limit.

**An erased user.** The writer derives text from the conversation, so the erasure holds for
it as for every deriving write: for a user in `engine.user_erasures` it makes no model call
and writes no row, and a writer whose chain was running when the tombstone committed writes
no row, as the scene secretary does.

**What it is sent.** The system message is the group's `filter_prompt`. The engine builds the
user payload from what it already builds elsewhere; no new recall path.

| Section | Content |
|---|---|
| `[角色人格]` | As the judge's. |
| `[世界]` | Her card's world, as the story director's `world`. |
| `[亲密度]`, `[关系]` | As the judge's: tiers and status, never raw numbers. |
| `[记忆]` | What a reply's recall returns under the request's `memory_scope`, queried with the event's label and the latest user row, and the relation's three latest episodes. |
| `[界限]` | What the user told her not to do or bring up, as the reply's `[limits]` reads it. |
| `[最近对话]` | The reply's history window, ending with her words that started the event. |
| `[事件]` | The kind's label, its drawn length, the background under way, and whether the user is with her (`traveling_together` under way, or one of the three kinds above). |
| `[此刻]` | Her clock. |

**The call.** The model, then its fallbacks up to `retry_depth`; an answer that is not a
script (§3) is a failed attempt and the next model is tried. One row is written whichever way
it ends (§7).

An event that ended before its script was stored keeps the script; nobody reads the script of
an event that is not under way.

## 7. Storage

One migration, the next free number.

```sql
CREATE TABLE engine.persona_event_scripts (
    event_id       uuid PRIMARY KEY REFERENCES engine.persona_events(id) ON DELETE CASCADE,
    status         text NOT NULL CHECK (status IN ('ok', 'exhausted')),
    group_name     text NOT NULL,
    premise        text,
    beats          jsonb,
    generation_id  text,
    llm_attempts   jsonb,
    gateway_errors jsonb,
    created_at     timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'ok' AND premise IS NOT NULL AND beats IS NOT NULL)
        OR (status = 'exhausted' AND premise IS NULL AND beats IS NULL))
);

CREATE TABLE engine.persona_event_beats (
    event_id   uuid NOT NULL REFERENCES engine.persona_event_scripts(event_id) ON DELETE CASCADE,
    beat       smallint NOT NULL,
    message_id uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    PRIMARY KEY (event_id, beat)
);
CREATE UNIQUE INDEX persona_event_beats_message_uidx
    ON engine.persona_event_beats (message_id) WHERE message_id IS NOT NULL;
```

- The primary key on `event_id` is what makes a script written once. The insert is
  `ON CONFLICT DO NOTHING`.
- An `exhausted` row records a writer that failed. Nothing retries it.
- Neither table carries a user, an instance or a session: the event says all three.
- `persona_event_beats` is the record of beats spoken. `beat` is the index in `beats`. How far
  an event has got is the number of its rows; no pointer is stored.
- `message_id` is nullable with `SET NULL`: a beat whose message was deleted stays spoken.
- The message row does not name the event. The beats table is the only pointer between them.
- Row security is enabled as on every `engine` table.
- A user's erasure deletes both tables' rows, the beats before the scripts, found through the
  events of the user's instances, and the report counts both. The event rows stay, as today:
  a script is text derived from the conversation, an event row is a kind and two times.
- Archiving a relationship deletes the scripts of the instance's events, and their beats with
  them, as it deletes everything else a later reply would read from the cleared conversation.
  The events run on, unscripted. A script is written only while its session is live: a writer
  in flight when the archive or the erase commits writes no row.

## 8. Her replies

Wherever a reply prompt carries `- 正在经历：`, each event listed there that has an `ok` script
adds one line after it, the background's first:

```
- 正在经历：出差（约 14 小时后结束）；临时接到工作（约 2 小时后结束）
- 「临时接到工作」的经过：临时被叫回公司改一份明早要交的标书，同组的人都走了。已经发生的：改到一半发现数据源是错的；上司打电话来加了新要求。
```

With no beat spoken the line ends after the premise. A beat not yet spoken is in no reply
prompt. A text that already ends in sentence punctuation gets no `。` added after it, and a
beat with nothing left once its full stop is trimmed is left out.

That covers the 1:1 text reply on the stream and async routes, the `/open` openers, event
messages and life-choice messages, the emotional event message included since it keeps
`[now]`. Every reader named in §1's not-goals is unchanged.

A text turn reads events as of its user row's `sent_at`, and reads beats the same way: those
whose message was sent before it. A beat whose message is gone counts as spoken.

The turn that starts an event has no script yet and reads none.

## 9. Speaking the next beat

`POST /v2/comp/session/{session_id}/open` takes a fifth caller occasion, `event_beat`, with
an `open_key` like the others.

1. The route's checks apply in the order it runs them for the other four: the session and
   channel checks and BYOC; then a message already stored under the key is returned, offline
   or not.
2. An offline event or a date under way returns `null`.
3. The event is the instance's interlude under way, when it has an `ok` script and a beat not
   yet spoken; otherwise the background under way, on the same condition. With neither,
   `greeting` is `null`, nothing is generated and no slot of the concurrency limit is taken:
   a `null` never costs a `429`. This is by instance: any of her 1:1 text sessions can speak
   the beat.
4. The message is generated as `check_in`'s is. Its prompt carries §8's line, and the stage
   cue, the last `user` message, is the beat alone: `（{beat}）`. No picture.
5. The message and the beat's row are written in one transaction, under the rule every
   caller occasion is written by: a message that landed in the session since the request
   began makes it yield. A beat row that already exists makes it yield too, and so does a
   script that has gone by then: an archive or an erase that committed while she was
   speaking. A call that yields returns the message stored under its key, or `null`.

A beat counts as spoken only once stored: a failed generation, or a call that yields, leaves
it for the next call.

The row is a plain assistant row, `assistant_action_type = 'proactive'`,
`metadata.proactive = 'event_beat'`, `metadata.open_key`, unread until the read route is
called, without post-process, and it counts as someone having spoken that day, as the other
occasions' rows do. The response's `occasion` is `event_beat`. The streamed form is `/open`'s.

Beats are spoken in order. The engine sets no gap between them; how often she goes on is the
caller's. When the event ends, early or on time, its unspoken beats are void.

## 10. `GET …/effects`

The event object gains `beats_left`: the unspoken beats of the event's `ok` script, `0`
without one. A client reads it to know whether an `event_beat` call can yield anything.

The object's shape is shared, so the events route returns it too, `0` there: the script is
not written yet. A script being stored does not move `changes_at`; a client that wants the
count reads the route again a little after the event starts.

## 11. Rollout

- The migration runs before the image is swapped. Without groups in the config the feature is
  inert and every prompt is byte for byte today's.
- Groups go in with a later deploy than the code. While machines of the previous image still
  serve, an erase or an archive one of them handles knows neither table and leaves a script a
  new machine wrote; with no group configured during the swap, there is none to leave.
- Additive on the wire: one occasion value, one field.
- The stored scripts and beat rows are the reading this release leaves: what was written, by
  which group and model, and how many beats were ever asked for.
- Documentation goes in its own pull request after the code: `life-events-needs`,
  `model-config` (the task, the timeouts table, the task names), `api-reference` (`/open`,
  `/effects`), `llm-audit` (the two tables), `insights` (what an erase removes), a migrating
  note for the new occasion. A web
  issue covers the caller side.

## 12. Who decided what

**The user's.** One script per event, written in the background at its start, from the
conversation, memory and the relation. The beat is spoken through the route that lets her
speak first. Per-group model parameters and `filter_prompt`. Her replies read the script, and
only what has happened. Beats, one per call. Groups listed by kind in the config, a kind in
no group unscripted. No script for the together cooldowns.

**The designer's, open to change.** The premise beside the beats. The writer started
in-process (§2). The occasion's name. The two tables, and the beats table instead of an event
id in message metadata. Eight beats at most. The interlude before the background. Unspoken
beats void at the event's end. The cue being the bare beat. No picture on a beat.
`beats_left`. No script for cycle kinds, offline events, dates. Beats by instance, not by
session. `timeout_secs` 60. No script when her answer to an accepted ask is never stored.
Erasure deleting scripts and beats while the event rows stay. `[界限]` in the writer's payload.
Archive deleting scripts. No script with under a minute left. A group listing an always-offline
kind refused at boot.

**Left to the builder.** The wording of the writer's payload sections. Listing the write
sites behind §6's three cases. How a group is represented in the config types. The example
prompt. Test layout.
