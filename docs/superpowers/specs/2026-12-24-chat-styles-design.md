# Chat styles: lines of the deployment's own after `[output]`, by tone

Status: Approved by the owner, 2026-12-24. Ships in v3.3.

## 1. Intent

A deployment wants to tell the reply model how a message should be written
(for example: this is a text chat on a phone, send one to three short
messages) without the sentence living in the engine, and wants to say it for
some tones and not for others: the everyday and the emotional reply are phone
chat; the tones closer to role play read better without it.

Measured on a production deployment's prompts, with the sentence on the line
after `[output]`: two reply models split most replies into several short
messages and dropped most closing full stops, and the replies did not get
longer. That position is the one this design uses.

## 2. Goals, non-goals, anti-goals

- Goal: per-tone lines, written in the configuration, appended to the reply's
  system prompt at a fixed, tested position.
- Goal: a style that asks for several short messages is not contradicted by
  the engine's own "at most N sentences".
- Non-goal: styles for voice replies or group seats. Neither draws a tone.
- Non-goal: per-tier styles. `tones` is task-level; so is `styles`.
- Non-goal: any record on the message row. The prompt log shows the prompt.
- Anti-goal: text in the engine. With no `styles` configured every prompt is
  byte-identical to what it is without this feature.

## 3. Approaches

1. **An array on `[tasks.chat_companion]`, each entry `{ tones, text }`**
   (chosen). One sentence shared by two tones is written once; a tone that
   wants its own wording gets its own entry; the `tones` list reads the way
   the provider body rules' `tones` already does.
2. A table keyed by tone (`styles = { default = ["…"], emotional = ["…"] }`).
   A sentence shared by two tones is written twice.
3. Named styles with a per-tone list of names. One more level of indirection
   than anything here needs.

## 4. Configuration

```toml
[tasks.chat_companion]
tones  = { emotional = 0.05, focused = 1.0 }
styles = [
  { tones = ["default", "emotional"], text = "这是手机上的文字聊天：想到什么发什么，拆成一到三条短消息，每条之间空一行，句尾不必加句号。" },
]
```

- `text`: required, not blank. Used as written, with surrounding whitespace
  trimmed.
- `tones`: optional. Names from `default`, `emotional`, `focused`, `erotic`,
  `mean`, `drowsy`. Omitted means every tone. An empty array or an unknown
  name refuses boot, as the provider body rules do.
- Read on `[tasks.chat_companion]` only, like `tones`.

## 5. Behaviour

For a 1:1 text message written in tone T (a reply, a proactive or app-open message, an event's start message, the text sent beside a picture):

1. The entries whose `tones` is omitted or contains T, in configuration
   order, are the turn's styles.
2. With none, the prompt is unchanged.
3. With one or more:
   - each text is appended on its own line directly after the `[output]`
     line, before `[limits]` and everything else the turn appends after the
     built prompt (owner's decision: the tested position);
   - `[reply_length]` drops its sentence ceiling and keeps its character
     ceiling: `最多 2 句，不超过 80 字` becomes `不超过 80 字` (owner's
     decision). The tier is chosen as it is today, the `listen` step down
     included.

A group seat's prompt and a voice prompt are never styled.

## 6. Left to the builder

- Whether the styles reach the prompt builder as a parameter or are applied
  to the built prompt. The builder functions have dozens of call sites; the
  plan applies them to the built prompt in the two places a reply's system
  prompt is assembled.

## 7. Documentation

`docs/model-config.md` ("tones") gains the key; the example configuration
gains a commented block. No migration, no API change.
