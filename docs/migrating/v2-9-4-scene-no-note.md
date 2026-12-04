# Migrating to v2.9.4: the secretary's "nothing to note", and the place in the picture prompts

**Applies to:**
- deployments with `[tasks.scene_extraction]` on (one prompt line);
- deployments that use the built-in composer prompt, or that turned the scene director on with their own composer or wardrobe steward prompt;
- deployments that read `engine.chat_scene_events`.

No migration, no config key, no route, frame, field, action, event kind or card key. The scene secretary can now answer `（无）` to say there is nothing to note, and the built-in composer prompt says what the `[此刻所在]` section is.
**Design:** [`2026-12-04-scene-no-note-and-place-line-design.md`](../superpowers/specs/2026-12-04-scene-no-note-and-place-line-design.md)

The rules are in:
- [the scene secretary](../model-config.md#tasksscene_extraction--the-scene-secretary-opt-in), [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns) and [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in);
- [the scene table](../llm-audit.md#scene-director-and-secretary).

## What users will notice

- **Nothing, with both scene tasks off.**
- **She is no longer "somewhere unknown".** A deployment that ran the v2.9.3 example secretary prompt could store `不确定` as her place and carry it into her next messages as `刚才所在：不确定`. With the new prompt line the secretary notes nothing on such a turn, and the earlier note, or the director's own judgement, stands.
- **With the scene director on, her picture is set where the director placed her.** The built-in composer prompt now says so; before, the model received the place without being told what it was.

## Deployments

Nothing to run. Deploy the image as for any release.

1. **Change your secretary prompt.** Where it tells the model what to write when it cannot tell where she is, have it answer `（无）` and nothing else; the shipped example's line is `都没有就按对话能确定的写,确定不了就只输出（无）。`. Any other word (`不确定`, `未知`) is still stored as her place. An answer that is exactly `（无）` or `(无)`, with or without closing full stops (`。` or `.`), is an answer: no further model is called, the row is `ok` with an empty `scene`, and nothing reads it as a note.
2. **Notes already stored are not touched.** A `不确定` note stays the newest note of its instance until a later turn writes a place. For as long as it is the newest, the director and the secretary read it as `[上次所在]`, with its age; her reply prompts carry it only while it is at most 45 minutes old.
3. **The built-in composer prompt changed.** It names `[此刻所在]` in its list of sections and adds one paragraph: `When a [此刻所在] section is present, set the picture there, over what the recent scene implies. Where it disagrees with [此刻状态], the state wins.` The section is present only on a 1:1 chat picture the scene director placed, so with the director off the new text applies to nothing. A deployment with its own composer `filter_prompt` is unchanged; add the same instruction to it if the director is on.
4. **The shipped steward example reads `[此刻所在]`.** Its dressing line is now `按 [此刻所在]、[此刻状态] 和 [此刻时间] 穿:在家、出门、睡前、运动各不一样;`. Copy it into your own steward prompt if the director is on.

### Reading the audit

A secretary row in `engine.chat_scene_events` can now be `status = 'ok'` with `scene = ''`: the secretary answered that there is nothing to note. Tell the rows apart by `status` and `scene`: a note has a non-empty `scene`; an `exhausted` row has `scene` `NULL`; a row an erasure blanked has `scene` and `payload` both `NULL`. A query that counts `ok` secretary rows as notes adds `scene <> ''`.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. The previous image stores an answer of `（无）` as her place: the row becomes the newest note and hides the earlier one, the director and the secretary read it as `[上次所在]`, and her prompts carry `刚才所在：（无）`. Restore the old prompt line while it runs. Empty-scene rows this release wrote are skipped by the previous image's note read as well.
