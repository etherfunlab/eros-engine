# Migrating to v3.5: card 2.0 and phases

**Applies to:**
- every deployment: one migration to run before the new image starts;
- downstreams that write genomes through `POST /svc/v1/genomes` and `PUT /svc/v1/genomes/{id}`, or seal BYOC cards, and want authors to write phases;
- deployments that rely on the engine's limit on a reply's length: a card can now lift it.

A downstream that sends the cards it sends today has nothing to change: no card it already writes is read differently.

The other notes for this release: [the event scriptwriter](v3-5-event-scriptwriter.md), [the migration baseline](v3-5-migration-baseline.md).

**Design:** [`2026-12-30-phases-and-card-2-0-design.md`](../superpowers/specs/2026-12-30-phases-and-card-2-0-design.md)

## What is new

A card can carry `data.phases`: conditions on where the relationship stands (the two lines and their tiers, the status, goodwill, fame), each with text of the author's own that the engine places in her reply prompt on every turn the condition holds. The format, the three positions and what is refused are in [the card document](../eros-character/eros-character-v2.0.md#phases).

`spec_version` `"2.0"` is accepted beside every 1.x version. The engine reads `data.phases` on a card of any version it accepts.

## The order to deploy in

1. **Run the migrations.** `0114` adds one nullable column, `engine.persona_genomes.phases`. An engine of this release names the column whenever it loads a persona, so no turn is answered without it.
2. **Start the new image.**
3. **Only then send a card with `data.phases` or `"2.0"`.** `data` is a closed list: an engine older than v3.5 refuses the whole card for the field it does not know, and refuses `"2.0"` as an unknown version. Wait until no older image is still serving: an older engine that overwrites a genome leaves the `phases` column as it was, so a card replaced through it would keep the phases of the card before.

Rolling the engine back below v3.5 after step 3 has the same effect: a genome write with such a card is a `400`, and every BYOC request that carries one is refused. Genomes already stored keep working under the older engine, without their phases. Start the older image without its `migrate` step: its `migrate` refuses a database that has run a migration it does not carry.

## What a downstream changes to use it

- **Genome routes.** Put the author's phases in `card.data.phases`. A phase the validator refuses is a `400` whose message names the place (`data.phases[1].when.bond_tier_min must be an integer`) and quotes none of the card. `PUT` replaces the phases with the card's: a card without `phases` clears the ones the genome had.
- **BYOC.** Seal the phases in the card; they are read on every turn, as the rest of the card is.
- **Seed files.** `[[phases]]` tables at the top level of a persona file, with a `when` table and `[[phases.beats]]`.

## What to know before letting authors write them

- **A `length` text takes the `[reply_length]` limit away.** On a turn where a matched phase carries one, the block, with the engine's ceiling on sentences and characters, is left out of the prompt and the author's line stands after `[output]`, after the deployment's own [`styles`](../model-config.md#styles) lines. A downstream that wants a ceiling on what its authors can ask for checks the text before it writes the card.
- **The engine does not read the text**, and does not reconcile two phases that both match. It checks shape only.
- **Chemistry conditions need a romance-compatible scope.** A request that sends no `affinity_scope` runs under the default scope, under which a chemistry condition reads score 0 and tier 1 on every turn ([the condition](../eros-character/eros-character-v2.0.md#the-condition)).
- **Fame costs one read.** A card that names `fame_min` or `fame_max` adds one read of the user's fame to each of its 1:1 text turns, made alongside the turn's other reads. A card that does not name it adds none.
- **Only her 1:1 text messages read phases.** Group seats, voice, the judge, the image tasks and the World system do not.
