# Migrating to v3.3: views, and the end of the fact ledger and the profiles

**Applies to:**
- every deployment on v3.2: five migrations, one of which deletes eleven tables, and steps that have to be taken in order ([below](#the-upgrade-in-order));
- deployments that run on the example configuration, the one baked into the image included: it reads every user's chat history in paid calls unless it is told not to;
- clients that call one of the [eleven routes that are gone](#eleven-routes), above all a page that shows users their profile or their facts;
- services that mirror profiles, facts or memories through `/svc/v1/*`;
- anyone who queries the eleven tables, or has a view, a function or a foreign key that depends on them;
- crate users of `eros-engine-store`'s fact and insight modules, `eros-engine-llm`'s extraction resolvers, or `eros-engine-core`'s `IntimateField`.

Migrations `0104` to `0108` run in one `migrate`. The fact ledger, the user's profile, the per-relationship profile of the user and `character_insights` are deleted with their routes, and nothing is converted. Views take their place as what the engine reads about how a user thinks; no profile field has a successor.

The other notes for this release: [shared and private memory](v3-3-memory-3-0.md), [the judge, the reply's history, chat styles, and running with reasoning on](v3-3-pde-2-0.md).

**Design:** [`2026-12-24-insight-3-0-views-design.md`](../superpowers/specs/2026-12-24-insight-3-0-views-design.md)

The rules are in:
- [Insights](../insights.md) (what a view is, how it is read and trusted, where it is used, what an erase does);
- [the model config](../model-config.md#tasksview_extraction--views-opt-in) (the keys of `[tasks.view_extraction]`);
- [the API reference](../api-reference.md#get-v2compuseruser_idviews) (the owner's list) and its [service endpoints](../api-reference.md#service-endpoints) (the streams).

## The upgrade, in order

This is the order for the whole release; the other two guides link here. The commands are subcommands of the `eros-engine` binary. With the image, tag `:3.3`, they are its arguments, as in `docker compose run --rm engine migrate`.

**If your deploy pipeline runs `migrate` as a release step before it starts the new image, take it out for this upgrade** and run steps 5 to 9 by hand. Left in, it changes the schema while v3.2 still serves, which step 5 is there to prevent, and starts v3.3 right after, which skips step 8 and begins the paid reading. If it cannot be taken out, stop v3.2 and back up (steps 5 and 6) before you deploy, and leave `[tasks.view_extraction]` out of the deployed configuration until you have run step 8 with one that has it.

1. **Prepare the configuration v3.3 will start with.** Four things in it need a decision:
   - A judge prompt of your own (`[tasks.pde_decision].filter_prompt`): rewrite it, or set `mode = "legacy"` ([the judge prompt](v3-3-pde-2-0.md#the-judge-prompt-rewrite-it-or-set-mode--legacy)). A deployment with no judge prompt changes too ([without a judge prompt](v3-3-pde-2-0.md#without-a-judge-prompt)).
   - A scan prompt of your own (`[tasks.dreaming_scan].filter_prompt`): replace it ([the scan prompt](v3-3-memory-3-0.md#the-scan-prompt-replace-it)).
   - `[tasks.view_extraction]`: copy the section from [`examples/model_config.d/views.toml`](../../examples/model_config.d/views.toml) to have views, or leave it out to have none. The engine has no default for its keys and refuses to boot when a required one is missing. The example configuration, which the image bakes in, has the section live, so a container without a config of its own has views on.
   - Every `timeout_secs`: the key is read on every LLM task from here on, and a value out of range refuses to boot ([deadlines](v3-3-pde-2-0.md#a-deadline-on-every-task)).

   The [task sections and variables that are gone](#task-sections-and-variables) can be removed now or later. They do not stop the engine from starting.
2. **Decide what happens to the history**, if the section is in the configuration. A user whose messages are older than the section is read from the beginning, one paid call per `batch_lines` lines (60 in the example). The choices are to read it, to leave it unread, or to read only the users named in `only_users`. Leaving it unread is final: the engine never moves a user's reading position back. `only_users` puts the choice off for everyone it leaves out ([step 8](#the-upgrade-in-order)).
3. **Move clients and mirrors off the [eleven routes](#eleven-routes).** They answer `404` as soon as v3.3 serves. `FACTS_EXPORT_SECRET` goes with them: a mirror that read `rows/deletions` with it needs the insights or the views secret ([mirrors](#mirrors)).
4. **Look for objects of your own that depend on what is dropped.** `0107` drops eleven tables and the function `engine.fact_norm(text)` without `CASCADE`, so a view, a foreign key, a generated column, a policy or a function signature that depends on one of them stops the migration. Run this on the v3.2 database, as a role that can read the catalog:

   ```sql
   WITH retired AS (
       SELECT c.oid, c.reltype, t.typarray
         FROM pg_class c
         JOIN pg_type t ON t.oid = c.reltype
        WHERE c.relnamespace = 'engine'::regnamespace
          AND c.relkind = 'r'
          AND c.relname IN (
              'human_facts', 'human_insights', 'human_insights_events',
              'human_insights_snapshot', 'human_profile_state',
              'user_insights', 'user_insights_events', 'user_insights_snapshot',
              'character_insights', 'character_insights_events',
              'character_insights_snapshot')
   ), target AS (
       SELECT 'pg_class'::regclass AS classid, oid AS objid FROM retired
       UNION ALL
       SELECT 'pg_type'::regclass, unnest(ARRAY[reltype, typarray]) FROM retired
       UNION ALL
       SELECT 'pg_proc'::regclass, 'engine.fact_norm(text)'::regprocedure
   )
   SELECT DISTINCT
          pg_describe_object(d.classid, d.objid, d.objsubid) AS dependent,
          pg_describe_object(d.refclassid, d.refobjid, 0)    AS depends_on
     FROM target t
     JOIN pg_depend d ON d.refclassid = t.classid AND d.refobjid = t.objid
    WHERE d.deptype = 'n'
      AND NOT EXISTS (SELECT 1 FROM pg_constraint c JOIN retired r ON r.oid = c.conrelid
                       WHERE d.classid = 'pg_constraint'::regclass AND c.oid = d.objid)
      AND NOT EXISTS (SELECT 1 FROM pg_attrdef a JOIN retired r ON r.oid = a.adrelid
                       WHERE d.classid = 'pg_attrdef'::regclass AND a.oid = d.objid)
    ORDER BY depends_on, dependent;
   ```

   No rows means nothing stands in the way. What blocks is an object outside the eleven tables: a view or materialized view, a foreign key or a generated column of another table, a function, a policy on another table. Drop or rewrite those before step 7. An index, a policy or a trigger that sits on one of the eleven tables can be listed too; it goes with its table and needs nothing. PostgreSQL does not record what the text of a function body reads, so a `plpgsql` function that queries one of the tables is not listed; it does not stop the migration and fails when it is next called.
5. **Stop every v3.2 instance that shares the database**, a test server included. Do not roll instances over one at a time. From here to step 9 the service is down. On the migrated schema a v3.2 instance still answers, and does damage:
   - it writes shared copies of what users type, and shared rows about their situation and health, which nothing cleans up later;
   - its replies carry no profile and no `[character_state]` lines, and take the widest history window;
   - its voice calls never freeze their bootstrap;
   - archiving a relationship fails;
   - the erase route fails after it has committed the user's tombstone.
6. **Back up**, now that nothing writes. Two migrations delete rows, and the engine keeps no copy:
   - `0107` drops the eleven tables: `human_facts`, `human_insights`, `human_insights_events`, `human_insights_snapshot`, `human_profile_state`, `user_insights`, `user_insights_events`, `user_insights_snapshot`, `character_insights`, `character_insights_events` and `character_insights_snapshot`. It also deletes the `fact` rows of `row_deletions`, the ids of facts their owners had deleted.
   - `0105` deletes rows of `companion_memories`: the shared copy of each line a user typed, and the stored situation and health memories whose session is archived.

   A dump of the whole database is the only way back to v3.2 ([rolling back](#rolling-back)):

   ```bash
   pg_dump --dbname="$DATABASE_URL" --format=custom --file=before-v3-3.dump
   ```

   To keep only the rows that go:

   ```bash
   pg_dump --dbname="$DATABASE_URL" --format=custom --file=v3-2-retired-tables.dump \
     -t engine.human_facts -t engine.human_insights -t engine.human_insights_events \
     -t engine.human_insights_snapshot -t engine.human_profile_state \
     -t engine.user_insights -t engine.user_insights_events -t engine.user_insights_snapshot \
     -t engine.character_insights -t engine.character_insights_events \
     -t engine.character_insights_snapshot -t engine.companion_memories
   ```

   A dump taken before step 5 does not hold what v3.2 wrote after it.
7. **Run the migrations** and check that the command exits with status 0:

   ```bash
   eros-engine migrate
   ```

   They take brief exclusive locks on `chat_messages`, `chat_sessions`, `llm_generations` and `persona_instances`, scan `companion_decision_events` once under an exclusive lock, and build an index on `companion_memories`. A transaction another service holds open on one of these tables makes them wait.

   On a large database allow time for `0105`, which deletes one row for every shared copy of a typed line, and for `0106`, which looks through `chat_messages` and marks the image-edit instructions stored there (`metadata.image_edit = true`), so that they are not read as the user's words.

   **If `migrate` stops**, on an object that depends on a dropped table or on a statement timeout of the server's, the file it was in is rolled back and the ones before it stay applied. Remove the cause and run `migrate` again: it goes on from the file that failed. Do not start v3.2 in the meantime, since `0105` may already have moved and deleted memories, and do not start v3.3 either.
8. **Settle the history, before any v3.3 instance serves.** Skip this step if the configuration has no `[tasks.view_extraction]`. These commands need the migrated schema, so they cannot come earlier, and they need the configuration of step 1. First see what there is to read; this calls no model and needs no API key:

   ```bash
   eros-engine backfill-views --dry-run
   ```

   ```
   users: N; unread lines: N; calls: N (at most N for one user)
   ```

   With `only_users` set, check that the number of users is the one you expect: a misspelled key is ignored and everybody is read. What you do next reaches the users in `only_users` and nobody else. The others stay at the beginning of their history, `--skip-history` included, so widening or removing the key later has all of it read, in paid calls. Make the choice again then, with `--dry-run` first.

   Then do one of these:

   - **Leave the history unread.** Only lines typed from now on are read. It calls no model:

     ```bash
     eros-engine backfill-views --skip-history
     ```

     Button presses are the exception: the reader counts those of the last 60 days on every run, wherever the reading position is ([button habits](../insights.md#button-habits)).
   - **Read it now, in paid calls**, about as many as the dry run printed:

     ```bash
     eros-engine backfill-views
     ```

     It can also run beside v3.3 after step 9; the two never read one user at once.
   - **Do neither.** `serve` then reads the history by itself, in the same paid calls: one batch after a turn of a user who has `batch_lines` unread lines, and one batch each for up to 20 idle users every 300 seconds, until the history is read. `VIEW_EXTRACTION_DISABLED` stops the second of these only.
9. **Start v3.3 on every instance.** Never start it before step 7: on the old schema every insert into `llm_generations` fails, so `generation_id` is `NULL` everywhere, and the queries for views fail.
10. **Bring the mirrors up to date.** Drop the facts and profiles they hold, since no stream names them, and let them read the memory tombstones `0105` wrote ([mirrors](#mirrors)).

## What changes for a deployment nobody touches

"Nobody touches" means the configuration: the steps above are needed either way.

- **No persona knows the user's profile any more.** `[user_profile]` carries views and shared memories. Occupation, education, personality traits and an MBTI guess are extracted nowhere. What the user says about their work or family is [memory](v3-3-memory-3-0.md), and private to the persona who heard it.
- **With a configuration of your own, there are no views.** Without `[tasks.view_extraction]` nothing is read, no view enters a prompt and there is no error. The six sections that fed the ledger and the profiles are ignored, each with one boot notice.
- **With the example configuration, reading starts**, on every user's history, as in step 8.
- **Views come slowly.** A view enters a prompt from level `mid`. A scene is one persona on one UTC day, so at the example values a view needs at least two scenes, unless the user said it outright (`stated`). A user whose history was not read starts with none.
- **What a user types to one persona shapes all of them.** A view belongs to the user. One read from a chat with one persona is used by every persona of that user, within the [scope and affinity gates](../insights.md#chat-prompt): `love` from chemistry tier 2, `kink` from chemistry tier 4, both only under a full scope, the other five categories with no affinity gate. `world` holds political and religious positions.
- **Everything typed counts as roleplay.** The reader does not sort what is meant from what is played.
- **The profile and the facts are deleted, not converted.** A user's old profile or fact list cannot be shown again, by them or by you, except from your backup.
- **Old voice calls keep a copy.** A voice call froze profile lines as text on its session. v3.3 does not read them, and an erase removes them, but `0107` does not. To remove them all, run this after step 9. A v3.2 instance cannot read a bootstrap without the key:

  ```sql
  UPDATE engine.chat_sessions
     SET metadata = metadata #- '{voice_bootstrap,insights}'
   WHERE metadata -> 'voice_bootstrap' ? 'insights';
  ```

What a deployment has to tell its users follows from this, and from the [memory guide](v3-3-memory-3-0.md#what-changes-for-a-deployment-nobody-touches):

| Subject | The fact |
|---|---|
| Views | The engine infers how the user regards people and things, sex, politics and religion included, from what they type to any persona, and every persona uses it. |
| Seeing and deleting | The user can list and delete each view, and each extracted memory of either layer. The lines they typed, as memory keeps them, and a relationship's arc, episodes and journal are not listed there and cannot be deleted one at a time. |
| Coming back | A deleted view can return: from what the user does later, or from lines typed before the delete that had not been read yet. |
| Archiving a relationship | It removes the evidence and leaves the sentence. A view that rested on that relationship alone enters no prompt and stays in the user's list, and in the export, until they delete it or it is evicted. |
| The old profile and facts | They are gone. |

## Breaking

### Eleven routes

All of them answer `404`, as any unknown path does.

| Gone | What there is |
|---|---|
| `GET /comp/user/{user_id}/profile` | [`GET /v2/comp/user/{user_id}/views`](../api-reference.md#get-v2compuseruser_idviews): sentences with a category and a level, no fields |
| `GET /v2/comp/user/{user_id}/facts`, `DELETE /v2/comp/user/{user_id}/facts/{fact_id}` | The lists of views and of [memories](../api-reference.md#get-v2compuseruser_idmemories), each with its delete |
| `GET /v2/comp/user/{user_id}/fact-groups`, `DELETE /v2/comp/user/{user_id}/fact-groups/{group_id}` | The same |
| `GET /comp/instance/{instance_id}/profile` | Nothing |
| `GET /v2/comp/instance/{instance_id}/insight/character`, `GET /v2/comp/instance/{instance_id}/insight/user` | Nothing |
| `GET /svc/v1/insights/changes` | [`GET /svc/v1/views/changes`](../api-reference.md#get-svcv1viewschanges), under another secret and with other data ([mirrors](#mirrors)) |
| `GET /svc/v1/facts/changes` | Nothing |
| `GET /svc/v1/facts/deletions` | The same stream of erased users is on `GET /svc/v1/insights/deletions` and `GET /svc/v1/views/deletions` |

### Eleven tables and a function

The tables of step 6 and `engine.fact_norm(text)` do not exist after `0107`. The stored `fact` rows of `engine.row_deletions` are deleted, and its `kind` accepts `memory` and `view` only.

### Task sections and variables

These sections are ignored, each with one boot notice: `insight_extraction`, `profile_rebuild`, `user_insight_extraction`, `user_insight_structuring`, `character_insight_extraction`, `character_insight_structuring`. A `[[providers.<name>.body]]` rule that names one warns as an unknown task and applies to nothing; name `view_extraction` instead where the rule should reach the new reader.

These variables are ignored without a notice:
- `FACTS_EXPORT_SECRET`;
- `SNAPSHOT_DISABLED`, `SNAPSHOT_CRON`, `SNAPSHOT_TZ`;
- `PROFILE_REBUILD_DISABLED`, `PROFILE_REBUILD_TICK_SECS`, `PROFILE_REBUILD_IDLE_SECS`, `PROFILE_REBUILD_BATCH`;
- `FACT_GROUPING_DISABLED`, `FACT_GROUPING_TICK_SECS`, `FACT_GROUPING_BATCH`, `FACT_GROUPING_THRESHOLD`.

### The erase response

In the answer of `POST /svc/v1/users/{user_id}/erase`, the keys of the eleven tables are gone from `deleted` and `blanked`. `deleted` gains `user_views`. `blanked` gains `chat_sessions`, the sessions that held a frozen voice bootstrap: an erase removes that copy of the views, memories and arc. [What an erase leaves](../insights.md#what-an-erase-leaves) lists the tables it does not touch.

## Added

| Where | What |
|---|---|
| `GET /v2/comp/user/{user_id}/views` | The user's views, every level, each with the scenes behind it. No paging. |
| `DELETE /v2/comp/user/{user_id}/views/{view_id}` | Deletes one view: `204`, or `404` when the user has no such view. |
| `GET /svc/v1/views/changes`, `GET /svc/v1/views/deletions` | The views stream and the erased users, for a mirror. |
| `[tasks.view_extraction]` | The reader. Absent means off. |
| `VIEWS_EXPORT_SECRET` | At least 32 bytes, sent as `x-views-export-secret`. |
| `VIEW_EXTRACTION_DISABLED`, `VIEW_EXTRACTION_TICK_SECS` (300), `VIEW_EXTRACTION_BATCH` (20) | The idle sweeper only. Removing the section is what stops all reading. |
| `eros-engine backfill-views` | [The history](../insights.md#backfill). |
| `engine.user_views`, `engine.user_view_evidence`, `engine.view_extraction_events` | The views, the messages behind them, and one row of counts per call. |

## Clients

- Replace a profile page with the list of views, or remove it. `level` is `high`, `mid`, `low` or `past`, and only `high` and `mid` reach a prompt. `level` and `net` are both `null` on a deployment without the task section.
- Offer the delete. A view that comes back has a new id. A voice call in progress keeps the views it froze until it ends.
- `scenes` tells the user which persona a view was read from: `instance_id`, or `session_id` for a group.
- Replace a facts page with the list of memories, which holds [both layers](v3-3-memory-3-0.md#clients).

## Mirrors

A mirror is a service of yours that keeps a copy of what the `/svc/v1/*` streams hand out.

**What a mirror holds from v3.2.** `insights/changes`, `facts/changes` and `facts/deletions` answer `404`. Drop every fact and every profile the mirror holds: `0107` deletes the stored `fact` tombstones and writes none for the rows it drops, so no stream will ever name them. Memories stay mirrored through `memories/changes`; `0105` takes some of them away, and `rows/deletions` names those in one burst ([the memory mirror](v3-3-memory-3-0.md#mirrors)).

**The secrets.** `x-facts-export-secret` opens nothing. A mirror that read `rows/deletions` with it needs `INSIGHTS_EXPORT_SECRET` or `VIEWS_EXPORT_SECRET`.

| Stream | Header |
|---|---|
| `memories/changes`, `insights/deletions` | `x-insights-export-secret` |
| `views/changes`, `views/deletions` | `x-views-export-secret` |
| `rows/deletions` | either |

**`SUPER_SECRET` and `ADMIN_SECRET` mount the views streams.** A deployment that has either of them set serves `views/changes` from the first start of v3.3, with `VIEWS_EXPORT_SECRET` unset, to a caller that sends the master secret in `x-views-export-secret`.

**What the views stream carries is more sensitive than what the profile stream did.** `insights/changes` left out `kinks`, `ideology` and `mental_health`. `views/changes` carries all seven categories, `kink` and `world` included, and all four levels. Mirror it only for a purpose your users know about.

**`rows/deletions` carries two kinds** from here on:
- `memory`: a memory of either layer its owner deleted, and the memories `0105` moved or deleted;
- `view`: a view its owner deleted, or that the reader evicted or merged into another.

It is the same stream under both secrets, so skip a `kind` or an `id` the mirror does not know.

**A mirror of views reads three streams**: `views/changes`, `views/deletions` and `rows/deletions`. An erase writes no `view` tombstones for the user's views; it is announced on `views/deletions` alone, and the mirror drops everything it holds for that user.

**A mirrored `level` lags.** The level is computed when it is read, and a row comes round again only when its statement changes or evidence is added. After a deleted message or an archived relationship the mirrored level stays as it was. After changing the thresholds, or adding or removing the task section, walk the stream again from the start.

Paging is that of the other streams: pass both fields of `next` back as they came, and start each new poll a few seconds before the last row ([service endpoints](../api-reference.md#service-endpoints)).

## Deployments

[The upgrade, in order](#the-upgrade-in-order) is the whole list. To run v3.3 without views, leave `[tasks.view_extraction]` out; to stop reading later, remove it. The stored views stay, are listed without a level and enter no prompt. Adding the section later meets the same choice about the history as step 8, and so does widening or removing `only_users`: run `eros-engine backfill-views --dry-run` before `serve` starts with the new configuration.

### Rolling back

- **Before step 7** nothing has changed: start v3.2 again.
- **Once step 7 has started there is no way back to a v3.2 image without a restore from backup**, also when it stopped halfway: `0105` moves and deletes memories before `0107` drops the tables. If it stopped, the way forward is to fix the cause and run `migrate` again. To go back, restore the full dump of step 6 and start v3.2 on it; what was written since the dump is lost. The dump of the tables alone keeps their rows for you to read. It is not enough for v3.2: it does not hold `engine.fact_norm`, without which `human_facts` cannot be created. The `migrate` of a v3.2 image refuses a database that holds this release's migrations.
- **To undo only part of it**, stay on v3.3: remove `[tasks.view_extraction]` for a deployment without views, and set `mode = "legacy"` for the [old judge contract](v3-3-pde-2-0.md#rolling-back).

## Crate users

The three library crates are `3.3.0`. The [memory](v3-3-memory-3-0.md#crate-users) and [judge](v3-3-pde-2-0.md#crate-users) guides list the rest.

- `eros-engine-core`: `views` is new (the categories, `confidence`, `check`). `scope::IntimateField` has two variants, `LoveValues` and `Kinks`; the other six are gone. `scope::RecallGate::allows_view` is new.
- `eros-engine-llm`: `resolve_insight_extract`, `resolve_profile_rebuild`, `resolve_user_insight_extract`, `resolve_character_insight_extract` and `validate_structuring_prompt_unset` are gone. `ViewSettings`, `resolve_view_extraction`, `view_settings` and `validate_view_extraction` are new.
- `eros-engine-store`:
  - the modules `human_fact`, `human_insight`, `profile_state`, `insight`, `user_insight` and `character_insight` are gone, with `parse_error_payload`, `existing_keys` and `RAW_PAYLOAD_MAX_CHARS`;
  - `user_view` is new (`UserViewRepo`);
  - `row_deletion::KIND_FACT` is gone and `KIND_VIEW` is new. `RowDeletionRepo::insert_many_in_tx` is gone, and `insert_in_tx` keeps an existing tombstone of the same kind and id.
