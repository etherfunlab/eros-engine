# v3.3.2: shared recall by domain, limits in every scope, views by category in turn, room at the cap, the scan's `basis`, and the `no_contraception` premise

Status: Approved by the owner, 2026-12-26. Ships in v3.3.2.

## 1. Intent

v3.3 split what the engine keeps about a user into views (how the user
regards people and things, one capped list per user) and memories (what the
user said and did, in a shared layer and a private one). One day of a
production deployment on v3.3 shows where the two meet badly:

- The shared layer is a log. Its scan runs per relationship, never sees the
  rows already stored, and checks for a duplicate only on `limit`. Almost all
  of it predates v3.3: of about 6,250 shared rows, 46% carry labels the scan
  no longer writes, 27% are `romance`, 25% `everyday`. A persona that recalls
  such a row can repeat what the user did with another persona, and the next
  scan can write the repetition down as a new memory.
- Views now hold what was meant to cross personas, but little of it reaches a
  prompt. With the five neutral categories alone a user gets a median of one
  line and a third of the users get none. `love` and `kink` are 80% of all
  views. Once a caller sends `memory_scope = "full"`, `kink` takes the whole
  budget of the group for one user in six, because lines are taken by level
  and recency only.
- A full list turns away every new view once all of its views are `mid` or
  `high`, and the model that writes the list never merged two views in 370
  calls. What is turned away is mostly the categories with little material:
  the largest category fills the list first.
- `[limits]` follows the scope's shared-layer flag, so a caller that sends
  `neutral_only` (more than half of the relationships of that deployment),
  `insights_only`, `relationship_only` or `none` never shows the persona what
  the user asked not to be done.
- The scan is told to record the user's side only, and nothing checks it.
  Views already refuse a write that cites a line of the persona's.

This release lets a deployment choose which shared domains chat recalls,
reads `[limits]` in every scope, takes view lines by category in turn, lets a
small category make room in a full list, checks the rows a scanned memory
cites, and adds one world premise the owner asked for.

## 2. Goals, non-goals, anti-goals

- Goal: a deployment can keep a shared domain as a record without recalling
  it into chat, by configuration.
- Goal: `[limits]` reaches every reply that has a `[limits]` block today,
  whatever the scope.
- Goal: a user with many `kink` views still gets lines of their other
  categories within the same budget.
- Goal: at the cap, a view of a category with few views is not turned away
  while another category holds many.
- Goal: a scanned memory that cites a row of the persona's is not written.
- Goal: the premise `no_contraception`, with card 1.7.5.
- Non-goal: deduplicating or rewriting stored shared rows. The stored rows
  are untouched; the scan keeps writing every domain it writes today.
- Non-goal: a duplicate check on `everyday` at write time.
- Non-goal: a new `memory_scope` value, or a change to what `full`,
  `neutral_and_relationship`, `neutral_only` and `insights_only` admit of
  views. A caller that wants `love` and `kink` views sends `full`.
- Non-goal: a cap per category, or any new number in the configuration.
- Non-goal: views for the world director.
- Anti-goal: removing a capability. Every change here is a list, a gate or a
  check a deployment can leave open; with a configuration written for v3.3.1
  the engine boots and recalls the shared layer as it did.
- Anti-goal: a migration. v3.3.2 has none.

## 3. Constraints

- Patch release: no migration, no new required configuration key, no change
  to a request or response shape. `no_contraception` is one more accepted
  value of a card key, as every earlier premise was.
- The public repository names no downstream. Follow-up for a web client is
  filed with that client, not here.
- Prompts the engine writes stay byte-identical where this design does not
  say otherwise.

## 4. Approaches

**Which shared rows chat recalls.** Three ways were considered.

1. A list of domains in the configuration, absent meaning "as today"
   (chosen). The stop is a deployment's policy; the engine keeps the
   mechanism and its default. Easy to reverse: delete the key.
2. Stop recall in code for `romance`, `other` and the retired labels. One
   release later nobody can measure what recall of them did, and a deployment
   that wants them back needs a new engine.
3. Use the existing similarity floors, set so high that no row passes. Works
   today without code, but stops every domain at once, `everyday` with them,
   and the director's read is not covered.

**Which view lines fit the budget.** Two ways.

1. Take the lines by category in turn (chosen): no new number, and every
   admitted category is represented before any category gets a second line.
2. A share of the budget per category in the configuration: seven more
   numbers to set and nothing to set them from yet.

**Where the `basis` check lives.** In the engine, at the point the candidate
is read (chosen), as views do it. Leaving it to the prompt is what v3.3.1
does.

## 5. Design

### 5.1 `recall_domains`: the shared domains chat may recall

A new optional key on the embedding task, beside `recall_floors`:

```toml
[tasks.embedding]
recall_domains = ["everyday"]
```

- Absent: recall is what it is in v3.3.1.
- Present: the shared layer's categorised recall returns only rows whose
  stored label reads, through `memory_domain::normalise`, as one of the
  listed domains. A row with a retired label (`DROPPED_LABELS`) reads as no
  domain and is never returned. A row with no label or an unknown one reads
  as `other`, as it does everywhere else.
- Accepted names: `romance`, `everyday`, `other`. Any other name refuses the
  boot with a message that names the key and the value: `limit` because
  `[limits]` reads it whole and this key does not govern it, `circumstance`
  and `health` because they belong to the private layer. A name given twice
  refuses the boot. An empty list is valid and means no shared row is
  recalled.
- Shared rows whose label reads as `circumstance` or `health` exist: the
  v3.3 migration left those of a session without an instance where they
  were. With the key present they are never returned, under any list; with
  the key absent they are recalled as today. So a list of all three names is
  not the same as no key.
- The key is accepted on `[tasks.embedding]` only, as `recall_floors` is.
- A row outside the list is, for recall, a row that does not exist: it takes
  no place among the candidates of either search (`search_profile_grouped`,
  `search_profile_ranked`) and is never returned. Its user still reads as one
  who has rows, as a user whose rows the gate withholds does: the prompt does
  not say she has just met him. The recall gate and the floors apply to what
  is left, unchanged: `romance` in the list still waits for chemistry tier 2.
- Every site that recalls through `recall_memory` /
  `recall_memory_with_embedding` follows the list.
- The world director's read of the newest shared rows
  (`recent_extracted_memories`) follows the list too. `limit` rows stay in
  that read as they are today, list or no list.

Not changed by the key: what the scan writes, the `[limits]` block, the
private layer, the relationship's raw lines, the routes that list, export
and delete a user's rows.

### 5.2 `[limits]` in every scope

`[limits]` is read for every `memory_scope`, all six. Today the sites that
build the block pass the scope's shared-layer flag to the read (the two
builders of a 1:1 reply in `handlers.rs` through `read_limits`, and the voice
bootstrap in `voice.rs`), so `neutral_only`, `insights_only`,
`relationship_only` and `none` get no block. The flag goes; a site that builds
`[limits]` builds it whenever the user has a limit. Budget, order and wording
of the block are unchanged.

The scope still decides everything else it decides: with `none` no view, no
shared row, no private row and no raw line reaches the prompt. A limit is the
one thing about the user a caller cannot switch off by scope.

### 5.3 View lines by category in turn

`gated_lines` (`view_context.rs`) today walks the lines in the order
`injectable` gives them (level, then newest evidence, then creation, then
id) and keeps each one that fits. The new rule, applied to the lines the
gate admits:

1. Group the admitted lines by category, each group in the order above.
2. Round 1 takes the first line of every group; round 2 the second; and so
   on until no group has a line left.
3. Inside a round the groups go in the order of the line each offers: the
   same four keys, best first.
4. The budget is counted as today, and a line that does not fit is still
   skipped without ending the walk.

The lines appear in the prompt in the order taken. A list of one category
renders as before. A list that fits the budget whole renders the same lines
in a different order. `injectable` itself is unchanged.

### 5.4 Room at the cap for a small category

`make_room` (`views.rs`) today evicts, when the list is full, the `low` or
`past` view whose newest evidence is oldest, and rejects the `add` as `full`
when every view is `mid` or `high`. One step is added between the two:

1. As today: a `low` or `past` view, the one with the oldest newest evidence.
2. New, when step 1 finds none: count the views the list holds by category,
   the views added earlier in the same reply included. When the category of
   the `add` holds at least two fewer than the largest category, evict from
   the largest category its view of the lowest level, and among those the one
   whose newest evidence is oldest. When several categories are the largest,
   the same choice is made across all of them.
3. Otherwise the `add` is rejected as `full`, as today.

"At least two fewer" is what keeps two categories of nearly equal size from
evicting each other in turn: after the exchange the smaller one is not the
larger. The eviction is counted in `evicted`, like the first step's. A view
of the same reply can be the one evicted, as today.

A view removed this way was `mid` or `high`; its evidence goes with it.

### 5.5 The scan's `basis`

A scan prompt may ask each memory to cite the rows it rests on:
`"basis": ["#3", "#7"]`, numbers of the transcript the scan was shown. Since
v3.2.2 the engine accepts the key and drops it before storing. Now it reads
it first:

- A candidate whose `basis` is a non-empty array is written only when every
  element names a row of this scan's transcript and that row is the user's
  (the row's role is `user`; a counted button press rendered as a user row is
  one). An element names row `n` when it is the string `"#n"`, the string
  `"n"` or the integer `n`. One element that names no rendered row, names a
  row that is not the user's, or is anything else (`"#3-#5"`, `0`, an object)
  drops the candidate. A number given twice is one citation.
- A candidate with no `basis`, an empty array, or a `basis` that is not an
  array is written as today. A deployment whose prompt does not ask for
  `basis` sees no change.
- The rule covers every memory candidate of the scan, shared and private. It
  does not cover the episode or the journal.
- `basis` is still never stored.
- The scan logs how many candidates the check dropped, in the scan's
  existing log line or beside it. No column is added.

The example configuration's scan prompt asks for `basis` on every memory and
says that a memory resting on a line of the persona's is not to be written.

The check stops a memory that cites the persona's row. It does not stop one
that cites the user's row and misstates it.

### 5.6 The premise `no_contraception`

A world without contraception. Key `no_contraception`, `Setting::NoContraception`,
a premise (`is_premise`), read alone the way `no_toilets` is. The premise
count goes from 25 to 26; the caps (5 places, 8 premises) do not move.

- Scene line: `世界：没有避孕措施的世界`.
- `sex_together`: with this premise among her worlds a `sex_together` is
  taken in as one with protection, whatever `protection` the request carries.
  The send routes have her card at hand before they store the action; the
  field is set there, so the stored action carries no `protection: false`.
  Every reader then agrees without a rule of its own: the action line does
  not say 不戴套, the roll before the judge on `risky` and `is_virgin` is not
  made, the lifts and softening that goodwill, bond and fame give that roll
  do not apply, an accepted one does not move her needs the way an
  unprotected one does, the marker in later history and in the scan's
  transcript says nothing of it, and the counted button habits do not count
  it as unprotected. The judge decides as for any `sex_together`.
- A caller reading the history back sees a plain `sex_together` for that
  press. Actions stored before her card gained the premise stay as they are.
- `pregnancy_scare`: `world_factor` weighs it by `PREFERENCE_FACTOR` with this
  premise among her worlds, the way `always_raining` weighs `raining`. Who can
  draw it (female, not a machine, the desire rung) and the other factors
  (the factor for a persona who has never had sex, the factor after sex)
  are unchanged and multiply with it.
- Nothing else is ruled in or out: the lists of events, actions and items
  are those of her other worlds.
- Card 1.7.5: the accept list of `setting` gains the key. Nothing else
  changes from 1.7.4. `docs/eros-character/eros-character-v1.7.5.md` follows
  the form of the 1.7.4 document.

### 5.7 The example configuration's cap

`examples/model_config.toml` ships `max_views = 99` instead of `60`, and the
documents that print the example's value follow. The engine sets no bound
above 1 on the key and none is added; a deployment's own value is its own.

### 5.8 Documents

- `docs/memory-layers.md` and `.zh.md`: `recall_domains`, `[limits]` in every
  scope, the `basis` check.
- `docs/insights.md` and `.zh.md`: the order of the lines in a prompt, the
  eviction rule, the example cap.
- `docs/model-config.md` and `.zh.md`: the new key, the example cap.
- `docs/world-system.md` and `.zh.md` where the director's read of shared
  rows is described.
- The documents that list the worlds and the premises, the card document for
  1.7.5, and the passages on `sex_together`'s `protection` and on
  `pregnancy_scare`.
- `docs/migrating/v3-3-2-recall-domains-limits-views-and-no-contraception.md`,
  in English: what a caller sees change without touching anything (limits in
  the four scopes that had none, the order of view lines, a full list making
  room for a small category), what is opt-in (`recall_domains`, a scan prompt
  that asks for `basis`, the new premise), and that the release has no
  migration.
- New text in the Chinese documents is in Simplified Chinese.

### 5.9 Release

v3.3.2 by the release checklist: release PR into `dev`, fast-forward of
`main`, signed tag, image, GitHub release, crates `3.3.2` of core, store and
llm. After the three crates are published, `3.3.1` of the same three crates
is yanked on crates.io; its tag, GitHub release and image stay. The release
notes say so.

The rule of `sex_together` in §5.6 is described in the documents and the
guide, not in the GitHub release notes; the notes name the premise.

## 6. What a production deployment showed

Read-only aggregates of one deployment, the day after its upgrade to v3.3.

| | |
|---|---|
| Users with views / views | 146 / 1,712 |
| Views by category | `kink` 60%, `love` 20%, the five neutral categories 20% |
| Views at `mid` or `high` | 76% |
| Lines a user gets, neutral categories only | median 1; 49 of 146 users get none |
| The same with `love` | median 2; 27 users get none |
| The same with `love` and `kink` | median 6; 8 users get none |
| Users whose lines exceed the 400-character budget, all categories | 30; 28 of them lose a line that is not `kink`; for 23 users every line kept is `kink` |
| Extraction calls / adds / supports / opposes / revisions / merges | 370 / 1,656 / 1,747 / 6 / 5 / 0 |
| Users at the cap of 60 / at 40 or more | 2 / 8 |
| Shared rows / users with one | about 6,250 / 738 |
| Shared rows written after the upgrade | 17 |
| Relationships of the last 30 days sent as `neutral_only` | 127 of 214 |
| Relationships active in the last 7 days that recall the shared layer | 44 of 82, 42 of them of users with two or more personas |

The scan prompts of that deployment and of the example configuration did
not ask for `basis`.

## 7. Who decided what

**The owner:**

- A deployment keeps `everyday` recalled and stops `romance`, `other` and the
  retired labels; the engine offers this as a list, absent meaning as today.
- `love` and `kink` views are opened by the caller sending `full`; the engine
  does not change what a scope admits.
- `[limits]` in every scope.
- View lines by category in turn.
- At the cap, a category with fewer views may evict from the one with the
  most.
- The premise is a world without contraception (not "without condoms");
  `protection` is not read there, and `pregnancy_scare` is likelier.
- The cap goes to 99.
- v3.3.2 is released after promotion, then crates 3.3.1 are yanked.

**The author's, open to change:**

- The key's name and place, `recall_domains` on `[tasks.embedding]`; the
  three accepted names; an empty list being valid.
- The director follows the list and gets no views.
- A user whose shared rows are all outside the list still reads as one who has
  rows.
- "Every scope" includes `none` and `relationship_only`.
- A list never returns the shared rows that read as `circumstance` or
  `health`.
- At the cap: "fewer" is at least two fewer; the view evicted is the largest
  category's lowest level, then its stalest.
- A candidate without `basis` is written; an empty array reads as none; the
  three forms of a row number; one unreadable element drops the candidate;
  the count of dropped candidates is a log line.
- The premise's key `no_contraception`, its scene line, and the factor being
  `PREFERENCE_FACTOR`.
- Under the premise the action is stored as one with protection, so no
  reader needs a rule; the counted button habits lose that press as an
  unprotected one.
- The view lines appear in the order taken.
- "The cap goes to 99" is the example configuration's value; the engine adds
  no bound.

**Left to the builder:**

- How the two searches and the director's read express the list in SQL, with
  `other` covering a missing or unknown label.
- Which routes take an action in (§5.6) and so set the field.
- The wording the example scan prompt uses to ask for `basis`.
- The tests, and which existing tests change because the behaviour they pin
  is changed by this design (the order `gated_lines` returns, the limits of
  the four scopes, `full` at the cap).
- The split into pull requests, one open at a time, documents apart from
  code.
