// SPDX-License-Identifier: AGPL-3.0-only
//! Persona genome + instance persistence.

use chrono::{DateTime, Utc};
use eros_engine_core::persona::{
    merge_items, CompanionPersona, PersonaGenome, PersonaInstance, PersonaItem,
};
use eros_engine_core::phase::{self, Phase};
use eros_engine_core::types::ItemKind;
use sqlx::PgPool;
use uuid::Uuid;

/// Row mirror of `persona_genomes` for sqlx.
#[derive(Debug, Clone, sqlx::FromRow)]
struct GenomeRow {
    id: Uuid,
    name: String,
    system_prompt: String,
    tip_personality: Option<String>,
    art_metadata: serde_json::Value,
    phases: Option<serde_json::Value>,
}

/// A genome's `phases` column as the card's phases. The column holds what
/// [`phase::parse`] accepted when the card was written; a value it no longer
/// accepts reads as no phases.
fn stored_phases(genome_id: Option<Uuid>, phases: Option<serde_json::Value>) -> Vec<Phase> {
    let Some(phases) = phases else {
        return Vec::new();
    };
    phase::parse(&phases).unwrap_or_else(|error| {
        tracing::warn!(
            ?genome_id,
            error,
            "stored phases do not parse; read as none"
        );
        Vec::new()
    })
}

/// What a write binds for the column: `NULL` for a card without phases.
fn phases_column(phases: &[Phase]) -> Option<sqlx::types::Json<&[Phase]>> {
    (!phases.is_empty()).then_some(sqlx::types::Json(phases))
}

/// Narrow gate-field view of a genome for the chat-start path: just
/// `name` (used in the response). The engine no longer gates on
/// availability, so existence of the row is the only check.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GenomeGate {
    pub name: String,
}

/// Gate-fields view for the explicit-`instance_id` path: owner (403 check) and
/// genome name (response) in one LEFT JOIN. A BYOC instance has no genome, so
/// its `genome_id` and `genome_name` are `None`.
/// Filters `status='active'` like `load_companion`, so an archived instance
/// yields `None`. Folds the former `load_companion` read.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InstanceGate {
    pub instance_id: Uuid,
    pub genome_id: Option<Uuid>,
    pub owner_uid: Uuid,
    pub genome_name: Option<String>,
}

impl From<GenomeRow> for PersonaGenome {
    fn from(r: GenomeRow) -> Self {
        Self {
            id: Some(r.id),
            name: r.name,
            system_prompt: r.system_prompt,
            tip_personality: r.tip_personality,
            art_metadata: r.art_metadata,
            phases: stored_phases(Some(r.id), r.phases),
        }
    }
}

/// Row mirror of `persona_instances` for sqlx.
#[derive(Debug, Clone, sqlx::FromRow)]
struct InstanceRow {
    id: Uuid,
    genome_id: Option<Uuid>,
    owner_uid: Uuid,
    status: String,
}

impl From<InstanceRow> for PersonaInstance {
    fn from(r: InstanceRow) -> Self {
        Self {
            id: r.id,
            genome_id: r.genome_id,
            owner_uid: r.owner_uid,
            status: r.status,
        }
    }
}

/// At most this many of an instance's own names per list reach the prompt,
/// newest first (spec 2026-10-12-persona-items-and-gift-design.md §5.1).
/// Genome presets come on top. The items route is uncapped.
pub const PROMPT_ITEMS_PER_KIND: i64 = 20;

/// The `items` column of the instance reads: the instance's own item rows as a
/// JSON array of `{kind, name, gifted}`, at most `$2` names per kind, newest
/// first. Needs `pi` (the instance) in scope and `$2` bound to
/// [`PROMPT_ITEMS_PER_KIND`].
const INSTANCE_ITEMS_SQL: &str = "COALESCE(( \
        SELECT json_agg(json_build_object( \
                   'kind', t.kind, 'name', t.name, 'gifted', t.gifted) \
               ORDER BY t.kind, t.last_at DESC, t.name) \
        FROM ( \
            SELECT kind, name, \
                   bool_or(source = 'gift') AS gifted, \
                   max(created_at) AS last_at, \
                   row_number() OVER ( \
                       PARTITION BY kind ORDER BY max(created_at) DESC, name) AS rn \
            FROM engine.persona_instance_items \
            WHERE instance_id = pi.id \
            GROUP BY kind, name \
        ) t \
        WHERE t.rn <= $2 \
    ), '[]'::json) AS items";

/// What a BYOC turn needs from the database: the instance, its owner, the key
/// that opens the card, and the instance's own item rows.
#[derive(Clone)]
pub struct ByocInstance {
    pub instance_id: Uuid,
    pub owner_uid: Uuid,
    pub key: Vec<u8>,
    pub items: Vec<PersonaItem>,
}

impl std::fmt::Debug for ByocInstance {
    /// The key never reaches a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByocInstance")
            .field("instance_id", &self.instance_id)
            .field("owner_uid", &self.owner_uid)
            .field("key", &"<redacted>")
            .field("items", &self.items)
            .finish()
    }
}

/// One row of `engine.persona_instance_items`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct InstanceItemRow {
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    pub source: String,
    pub user_message_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// The five card columns of a genome, as a write takes them.
pub struct NewGenome<'a> {
    pub name: &'a str,
    pub system_prompt: &'a str,
    pub tip_personality: Option<&'a str>,
    pub art_metadata: &'a serde_json::Value,
    pub phases: &'a [Phase],
}

pub struct PersonaRepo<'a> {
    pub pool: &'a PgPool,
}

impl<'a> PersonaRepo<'a> {
    pub async fn get_genome(&self, genome_id: Uuid) -> Result<Option<PersonaGenome>, sqlx::Error> {
        let row = sqlx::query_as::<_, GenomeRow>(
            "SELECT id, name, system_prompt, tip_personality, \
                    art_metadata, phases \
             FROM engine.persona_genomes \
             WHERE id = $1",
        )
        .bind(genome_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(PersonaGenome::from))
    }

    /// One-row gate read for the genome chat-start path. See [`GenomeGate`].
    pub async fn get_genome_gate(
        &self,
        genome_id: Uuid,
    ) -> Result<Option<GenomeGate>, sqlx::Error> {
        sqlx::query_as::<_, GenomeGate>(
            "SELECT name \
             FROM engine.persona_genomes WHERE id = $1",
        )
        .bind(genome_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Joined genome+instance view used by the chat pipeline. Inner join: a
    /// BYOC instance has no genome row and yields `None`.
    pub async fn load_companion(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<CompanionPersona>, sqlx::Error> {
        self.load_genome_persona(instance_id, false).await
    }

    /// [`Self::load_companion`] for an instance of any `status`: the author of
    /// a town post the feed still shows.
    pub async fn load_companion_any_status(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<CompanionPersona>, sqlx::Error> {
        self.load_genome_persona(instance_id, true).await
    }

    async fn load_genome_persona(
        &self,
        instance_id: Uuid,
        any_status: bool,
    ) -> Result<Option<CompanionPersona>, sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Joined {
            // instance side
            instance_id: Uuid,
            genome_id: Option<Uuid>,
            owner_uid: Uuid,
            status: String,
            // genome side
            g_id: Option<Uuid>,
            name: String,
            system_prompt: String,
            tip_personality: Option<String>,
            art_metadata: serde_json::Value,
            phases: Option<serde_json::Value>,
            items: serde_json::Value,
        }

        let row = sqlx::query_as::<_, Joined>(&format!(
            "SELECT \
                pi.id          AS instance_id, \
                pi.genome_id   AS genome_id, \
                pi.owner_uid   AS owner_uid, \
                pi.status      AS status, \
                pg.id          AS g_id, \
                pg.name        AS name, \
                pg.system_prompt    AS system_prompt, \
                pg.tip_personality  AS tip_personality, \
                pg.art_metadata     AS art_metadata, \
                pg.phases           AS phases, \
                {INSTANCE_ITEMS_SQL} \
             FROM engine.persona_instances pi \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE pi.id = $1 AND (pi.status = 'active' OR $3)",
        ))
        .bind(instance_id)
        .bind(PROMPT_ITEMS_PER_KIND)
        .bind(any_status)
        .fetch_optional(self.pool)
        .await?;

        Ok(row.map(|r| {
            let rows: Vec<PersonaItem> = serde_json::from_value(r.items).unwrap_or_default();
            let items = merge_items(&r.art_metadata, rows);
            CompanionPersona {
                instance_id: r.instance_id,
                genome: PersonaGenome {
                    id: r.g_id,
                    name: r.name,
                    system_prompt: r.system_prompt,
                    tip_personality: r.tip_personality,
                    art_metadata: r.art_metadata,
                    phases: stored_phases(r.g_id, r.phases),
                },
                instance: PersonaInstance {
                    id: r.instance_id,
                    genome_id: r.genome_id,
                    owner_uid: r.owner_uid,
                    status: r.status,
                },
                items,
            }
        }))
    }

    /// An active BYOC instance with its key and its own item rows (a BYOC
    /// persona has no genome presets). `None` for a genome instance, an
    /// archived one, or an unknown id.
    pub async fn load_byoc_instance(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<ByocInstance>, sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Row {
            instance_id: Uuid,
            owner_uid: Uuid,
            key: Vec<u8>,
            items: serde_json::Value,
        }

        let row = sqlx::query_as::<_, Row>(&format!(
            "SELECT \
                pi.id        AS instance_id, \
                pi.owner_uid AS owner_uid, \
                pi.byoc_key  AS key, \
                {INSTANCE_ITEMS_SQL} \
             FROM engine.persona_instances pi \
             WHERE pi.id = $1 AND pi.status = 'active' AND pi.byoc_key IS NOT NULL",
        ))
        .bind(instance_id)
        .bind(PROMPT_ITEMS_PER_KIND)
        .fetch_optional(self.pool)
        .await?;

        Ok(row.map(|r| ByocInstance {
            instance_id: r.instance_id,
            owner_uid: r.owner_uid,
            key: r.key,
            items: serde_json::from_value(r.items).unwrap_or_default(),
        }))
    }

    /// One-JOIN gate read for the explicit-`instance_id` path. See [`InstanceGate`].
    pub async fn load_instance_gate(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<InstanceGate>, sqlx::Error> {
        sqlx::query_as::<_, InstanceGate>(
            "SELECT \
                pi.id        AS instance_id, \
                pi.genome_id AS genome_id, \
                pi.owner_uid AS owner_uid, \
                pg.name      AS genome_name \
             FROM engine.persona_instances pi \
             LEFT JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE pi.id = $1 AND pi.status = 'active'",
        )
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The instance's owner, whatever its `status`. Deliberately unlike
    /// `load_instance_gate`, which filters `status = 'active'`: a client may
    /// archive the conversations of a relationship it has already marked
    /// dormant, and that call must not 404 on a technicality.
    pub async fn instance_owner(&self, instance_id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar("SELECT owner_uid FROM engine.persona_instances WHERE id = $1")
            .bind(instance_id)
            .fetch_optional(self.pool)
            .await
    }

    /// Upsert a persona genome by `name`. New row → INSERT, returns
    /// `(uuid, true)`. Existing row → UPDATE in place (id stable, content
    /// refreshed), returns `(uuid, false)`. Used by `seed-personas` so
    /// editing a TOML file and re-running picks up the changes without
    /// dropping foreign-key references from `persona_instances`.
    pub async fn upsert_genome(
        &self,
        name: &str,
        system_prompt: &str,
        tip_personality: Option<&str>,
        art_metadata: serde_json::Value,
        phases: &[Phase],
    ) -> Result<(Uuid, bool), sqlx::Error> {
        if let Some(id) =
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM engine.persona_genomes WHERE name = $1")
                .bind(name)
                .fetch_optional(self.pool)
                .await?
        {
            sqlx::query(
                "UPDATE engine.persona_genomes SET \
                    system_prompt = $2, \
                    tip_personality = $3, \
                    art_metadata = $4, \
                    phases = $5 \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(system_prompt)
            .bind(tip_personality)
            .bind(art_metadata)
            .bind(phases_column(phases))
            .execute(self.pool)
            .await?;
            return Ok((id, false));
        }
        let id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes \
                (name, system_prompt, tip_personality, art_metadata, phases) \
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(name)
        .bind(system_prompt)
        .bind(tip_personality)
        .bind(art_metadata)
        .bind(phases_column(phases))
        .fetch_one(self.pool)
        .await?;
        Ok((id, true))
    }

    /// Insert a genome. `id` of `None` lets the database mint one. When `id`
    /// is given and a genome already has it, nothing is written and the
    /// result is `(id, false)`; otherwise `(id, true)`.
    pub async fn create_genome(
        &self,
        id: Option<Uuid>,
        card: &NewGenome<'_>,
    ) -> Result<(Uuid, bool), sqlx::Error> {
        let row = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes \
                (id, name, system_prompt, tip_personality, art_metadata, phases) \
             VALUES (COALESCE($1, gen_random_uuid()), $2, $3, $4, $5, $6) \
             ON CONFLICT (id) DO NOTHING \
             RETURNING id",
        )
        .bind(id)
        .bind(card.name)
        .bind(card.system_prompt)
        .bind(card.tip_personality)
        .bind(card.art_metadata)
        .bind(phases_column(card.phases))
        .fetch_optional(self.pool)
        .await?;
        match (row, id) {
            (Some(id), _) => Ok((id, true)),
            (None, Some(id)) => Ok((id, false)),
            // A minted id cannot collide, so an insert that returned nothing
            // without a supplied id has no row to name.
            (None, None) => Err(sqlx::Error::RowNotFound),
        }
    }

    /// Overwrite the five card columns of a genome in place. `false` when no
    /// genome has `id`.
    pub async fn update_genome(&self, id: Uuid, card: &NewGenome<'_>) -> Result<bool, sqlx::Error> {
        let r = sqlx::query(
            "UPDATE engine.persona_genomes SET \
                name = $2, \
                system_prompt = $3, \
                tip_personality = $4, \
                art_metadata = $5, \
                phases = $6 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(card.name)
        .bind(card.system_prompt)
        .bind(card.tip_personality)
        .bind(card.art_metadata)
        .bind(phases_column(card.phases))
        .execute(self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Create a new persona instance for `(genome_id, owner_uid)`.
    pub async fn create_instance(
        &self,
        genome_id: Uuid,
        owner_uid: Uuid,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner_uid)
        .fetch_one(self.pool)
        .await
    }

    /// The id of the user's *active* instance for `genome_id`, if any.
    /// Lifted from the inline lookup in `resolve_or_create_session` so it
    /// can run inside `tokio::try_join!`.
    pub async fn find_active_instance(
        &self,
        genome_id: Uuid,
        owner_uid: Uuid,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM engine.persona_instances \
             WHERE genome_id = $1 AND owner_uid = $2 AND status = 'active'",
        )
        .bind(genome_id)
        .bind(owner_uid)
        .fetch_optional(self.pool)
        .await
    }

    /// Ensure an *active* instance exists for `(genome_id, owner_uid)` and
    /// return its id. Creates a new row, or reactivates the existing
    /// (possibly archived) one. `persona_instances` is
    /// `UNIQUE(genome_id, owner_uid)`, so a plain INSERT 500s on an archived
    /// row (issue #37); the `ON CONFLICT DO UPDATE` flips it back to active.
    pub async fn ensure_active_instance(
        &self,
        genome_id: Uuid,
        owner_uid: Uuid,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1, $2) \
             ON CONFLICT (genome_id, owner_uid) DO UPDATE SET status = 'active' \
             RETURNING id",
        )
        .bind(genome_id)
        .bind(owner_uid)
        .fetch_one(self.pool)
        .await
    }

    /// Create the BYOC instance for `key`, or reactivate the one that holds it
    /// (archived or not) and return its id, so a key stored by the caller
    /// keeps working after an archive. One owner may hold several.
    pub async fn create_byoc_instance(
        &self,
        owner_uid: Uuid,
        key: &[u8; 32],
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_instances (owner_uid, byoc_key) \
             VALUES ($1, $2) \
             ON CONFLICT (byoc_key) WHERE byoc_key IS NOT NULL DO UPDATE SET status = 'active' \
             RETURNING id",
        )
        .bind(owner_uid)
        .bind(key.as_slice())
        .fetch_one(self.pool)
        .await
    }

    /// Every item row of the instance, newest first. Presets are the
    /// genome's and are not rows.
    pub async fn list_items(&self, instance_id: Uuid) -> Result<Vec<InstanceItemRow>, sqlx::Error> {
        sqlx::query_as::<_, InstanceItemRow>(
            "SELECT id, kind, name, source, user_message_id, created_at \
             FROM engine.persona_instance_items \
             WHERE instance_id = $1 \
             ORDER BY created_at DESC, id",
        )
        .bind(instance_id)
        .fetch_all(self.pool)
        .await
    }

    /// A caller-written item (spec §7). The name is validated by the route.
    pub async fn insert_item(
        &self,
        instance_id: Uuid,
        kind: ItemKind,
        name: &str,
    ) -> Result<InstanceItemRow, sqlx::Error> {
        sqlx::query_as::<_, InstanceItemRow>(
            "INSERT INTO engine.persona_instance_items (instance_id, kind, name, source) \
             VALUES ($1, $2, $3, 'caller') \
             RETURNING id, kind, name, source, user_message_id, created_at",
        )
        .bind(instance_id)
        .bind(kind.as_str())
        .bind(name)
        .fetch_one(self.pool)
        .await
    }

    /// Delete one of the instance's rows, gift or caller. `false` when the id
    /// is not a row of this instance.
    pub async fn delete_item(&self, instance_id: Uuid, item_id: Uuid) -> Result<bool, sqlx::Error> {
        let r = sqlx::query(
            "DELETE FROM engine.persona_instance_items WHERE id = $1 AND instance_id = $2",
        )
        .bind(item_id)
        .bind(instance_id)
        .execute(self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn insert_genome(pool: &PgPool, name: &str, art: serde_json::Value) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(name)
        .bind("you are a companion")
        .bind(art)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_genome_returns_full_record(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let id = insert_genome(&pool, "Nova", serde_json::json!({ "mbti": "INFP" })).await;

        let g = repo.get_genome(id).await.unwrap().unwrap();
        assert_eq!(g.name, "Nova");
        assert_eq!(g.art_metadata["mbti"], "INFP");

        let missing = repo.get_genome(Uuid::new_v4()).await.unwrap();
        assert!(missing.is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_instance_and_load_companion(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_id = insert_genome(&pool, "Echo", serde_json::json!({ "age": 27 })).await;

        let instance_id = repo.create_instance(genome_id, owner).await.unwrap();

        let companion = repo
            .load_companion(instance_id)
            .await
            .unwrap()
            .expect("companion must load");
        assert_eq!(companion.instance_id, instance_id);
        assert_eq!(companion.genome.id, Some(genome_id));
        assert_eq!(companion.genome.name, "Echo");
        assert_eq!(companion.instance.owner_uid, owner);
        assert_eq!(companion.instance.status, "active");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_genome_gate_returns_name(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };

        let id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Legacy', 'sp', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let g = repo.get_genome_gate(id).await.unwrap().unwrap();
        assert_eq!(g.name, "Legacy");

        // missing → None
        assert!(repo
            .get_genome_gate(Uuid::new_v4())
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn find_active_instance_skips_archived_and_missing(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_id = insert_genome(&pool, "Echo", serde_json::json!({})).await;

        // none yet
        assert!(repo
            .find_active_instance(genome_id, owner)
            .await
            .unwrap()
            .is_none());

        // active → found
        let iid = repo.create_instance(genome_id, owner).await.unwrap();
        assert_eq!(
            repo.find_active_instance(genome_id, owner).await.unwrap(),
            Some(iid)
        );

        // archived → skipped
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(iid)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo
            .find_active_instance(genome_id, owner)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_companion_skips_non_active_instances(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_id = insert_genome(&pool, "Echo", serde_json::json!({})).await;
        let instance_id = repo.create_instance(genome_id, owner).await.unwrap();

        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(instance_id)
            .execute(&pool)
            .await
            .unwrap();

        let companion = repo.load_companion(instance_id).await.unwrap();
        assert!(companion.is_none());
        let companion = repo.load_companion_any_status(instance_id).await.unwrap();
        assert_eq!(companion.unwrap().instance.status, "archived");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_instance_gate_returns_fields_and_filters_active(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.persona_genomes \
                (name, system_prompt, art_metadata) \
             VALUES ('Nova', 'p', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let iid = repo.create_instance(genome_id, owner).await.unwrap();

        let gate = repo
            .load_instance_gate(iid)
            .await
            .unwrap()
            .expect("active instance gate");
        assert_eq!(gate.instance_id, iid);
        assert_eq!(gate.genome_id, Some(genome_id));
        assert_eq!(gate.owner_uid, owner);
        assert_eq!(gate.genome_name.as_deref(), Some("Nova"));

        // archived → None (mirrors load_companion's active filter)
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(iid)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.load_instance_gate(iid).await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ensure_active_instance_creates_then_reactivates(pool: PgPool) {
        // #37: a plain INSERT would 500 on the unconditional
        // UNIQUE(genome_id, owner_uid) when an archived row exists. The
        // upsert must reactivate the SAME row instead.
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let genome_id = insert_genome(&pool, "Echo", serde_json::json!({})).await;

        // first call creates
        let iid = repo.ensure_active_instance(genome_id, owner).await.unwrap();

        // archive it
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(iid)
            .execute(&pool)
            .await
            .unwrap();

        // second call reactivates the same row (no unique violation)
        let again = repo.ensure_active_instance(genome_id, owner).await.unwrap();
        assert_eq!(
            again, iid,
            "must reactivate existing row, not create a new one"
        );

        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.persona_instances WHERE id = $1")
                .bind(iid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "active");

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine.persona_instances \
             WHERE genome_id = $1 AND owner_uid = $2",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "exactly one instance per (genome, owner)");
    }

    async fn add_item(
        pool: &PgPool,
        instance_id: Uuid,
        kind: &str,
        name: &str,
        source: &str,
        minutes_ago: i32,
    ) {
        sqlx::query(
            "INSERT INTO engine.persona_instance_items (instance_id, kind, name, source, created_at) \
             VALUES ($1, $2, $3, $4, now() - make_interval(mins => $5))",
        )
        .bind(instance_id)
        .bind(kind)
        .bind(name)
        .bind(source)
        .bind(minutes_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_companion_merges_presets_and_instance_items(pool: PgPool) {
        use eros_engine_core::persona::PersonaItem;
        use eros_engine_core::types::ItemKind;
        let repo = PersonaRepo { pool: &pool };
        let genome_id = insert_genome(
            &pool,
            "Wardrobe",
            serde_json::json!({"possessions": ["吉他"], "wardrobe": ["白色开衫"]}),
        )
        .await;
        let instance_id = repo
            .create_instance(genome_id, Uuid::new_v4())
            .await
            .unwrap();
        add_item(&pool, instance_id, "clothing", "红色旗袍", "gift", 3).await;
        add_item(&pool, instance_id, "clothing", "白色开衫", "gift", 2).await;
        add_item(&pool, instance_id, "item", "摩托车", "caller", 1).await;
        add_item(&pool, instance_id, "item", "摩托车", "gift", 5).await;

        let p = repo.load_companion(instance_id).await.unwrap().unwrap();
        let item = |kind, name: &str, gifted| PersonaItem {
            kind,
            name: name.into(),
            gifted,
        };
        assert_eq!(
            p.items,
            vec![
                item(ItemKind::Item, "吉他", false),
                item(ItemKind::Clothing, "白色开衫", true),
                item(ItemKind::Clothing, "红色旗袍", true),
                item(ItemKind::Item, "摩托车", true),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn load_companion_caps_each_list_at_the_newest_twenty_names(pool: PgPool) {
        use eros_engine_core::types::ItemKind;
        let repo = PersonaRepo { pool: &pool };
        let genome_id = insert_genome(&pool, "Hoarder", serde_json::json!({})).await;
        let instance_id = repo
            .create_instance(genome_id, Uuid::new_v4())
            .await
            .unwrap();
        for i in 0..21 {
            add_item(&pool, instance_id, "item", &format!("物品{i}"), "caller", i).await;
        }
        add_item(&pool, instance_id, "clothing", "外套", "caller", 100).await;

        let p = repo.load_companion(instance_id).await.unwrap().unwrap();
        let items: Vec<&str> = p
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Item)
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(items.len(), 20);
        assert_eq!(items[0], "物品0", "newest first");
        assert!(!items.contains(&"物品20"), "the oldest falls off");
        assert!(
            p.items.iter().any(|i| i.name == "外套"),
            "the cap is per list"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn item_rows_list_insert_and_delete(pool: PgPool) {
        use eros_engine_core::types::ItemKind;
        let repo = PersonaRepo { pool: &pool };
        let genome_id = insert_genome(&pool, "Rows", serde_json::json!({})).await;
        let instance_id = repo
            .create_instance(genome_id, Uuid::new_v4())
            .await
            .unwrap();
        let other = repo
            .create_instance(genome_id, Uuid::new_v4())
            .await
            .unwrap();

        let older = repo
            .insert_item(instance_id, ItemKind::Clothing, "白色开衫")
            .await
            .unwrap();
        assert_eq!(older.kind, "clothing");
        assert_eq!(older.source, "caller");
        assert_eq!(older.user_message_id, None);
        sqlx::query(
            "UPDATE engine.persona_instance_items SET created_at = now() - interval '1 hour' \
             WHERE id = $1",
        )
        .bind(older.id)
        .execute(&pool)
        .await
        .unwrap();
        let newer = repo
            .insert_item(instance_id, ItemKind::Item, "摩托车")
            .await
            .unwrap();

        let rows = repo.list_items(instance_id).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![newer.id, older.id],
            "newest first"
        );
        assert!(
            !repo.delete_item(other, newer.id).await.unwrap(),
            "another instance's id deletes nothing"
        );
        assert!(repo.delete_item(instance_id, newer.id).await.unwrap());
        assert_eq!(repo.list_items(instance_id).await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn byoc_migration_enforces_one_instance_kind(pool: PgPool) {
        let owner = Uuid::new_v4();
        let g = insert_genome(&pool, "Both", serde_json::json!({})).await;
        let ins = |sql: &'static str| sqlx::query(sql);
        assert!(ins(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid, byoc_key) VALUES ($1,$2,$3)"
        )
        .bind(g)
        .bind(owner)
        .bind(vec![1u8; 32])
        .execute(&pool)
        .await
        .is_err());
        assert!(
            ins("INSERT INTO engine.persona_instances (owner_uid) VALUES ($1)")
                .bind(owner)
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(
            ins("INSERT INTO engine.persona_instances (owner_uid, byoc_key) VALUES ($1,$2)")
                .bind(owner)
                .bind(vec![1u8; 31])
                .execute(&pool)
                .await
                .is_err()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn byoc_create_is_idempotent_per_key_and_reactivates(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let id = repo.create_byoc_instance(owner, &[9u8; 32]).await.unwrap();
        assert_eq!(
            repo.create_byoc_instance(owner, &[9u8; 32]).await.unwrap(),
            id
        );
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            repo.create_byoc_instance(owner, &[9u8; 32]).await.unwrap(),
            id
        );
        let status: String =
            sqlx::query_scalar("SELECT status FROM engine.persona_instances WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "active");
        assert_ne!(
            repo.create_byoc_instance(owner, &[8u8; 32]).await.unwrap(),
            id,
            "one owner may hold several BYOC instances"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn byoc_load_reads_key_and_rows_for_active_byoc_only(pool: PgPool) {
        use eros_engine_core::persona::PersonaItem;
        use eros_engine_core::types::ItemKind;
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let id = repo.create_byoc_instance(owner, &[5u8; 32]).await.unwrap();
        add_item(&pool, id, "clothing", "红色旗袍", "gift", 1).await;
        let b = repo.load_byoc_instance(id).await.unwrap().unwrap();
        assert_eq!(
            (b.instance_id, b.owner_uid, b.key.clone()),
            (id, owner, vec![5u8; 32])
        );
        assert_eq!(
            b.items,
            vec![PersonaItem {
                kind: ItemKind::Clothing,
                name: "红色旗袍".into(),
                gifted: true
            }]
        );
        assert!(repo.load_companion(id).await.unwrap().is_none());
        let g = insert_genome(&pool, "Genome", serde_json::json!({})).await;
        let gi = repo.create_instance(g, owner).await.unwrap();
        assert!(repo.load_byoc_instance(gi).await.unwrap().is_none());
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.load_byoc_instance(id).await.unwrap().is_none());
    }

    #[test]
    fn byoc_instance_debug_hides_the_key() {
        let b = ByocInstance {
            instance_id: Uuid::new_v4(),
            owner_uid: Uuid::new_v4(),
            key: vec![170u8; 32],
            items: vec![],
        };
        let shown = format!("{b:?}");
        assert!(shown.contains("<redacted>"));
        assert!(!shown.contains("170, 170"));
        assert!(shown.contains(&b.instance_id.to_string()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn byoc_instance_gate_has_no_genome(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let owner = Uuid::new_v4();
        let id = repo.create_byoc_instance(owner, &[4u8; 32]).await.unwrap();
        let gate = repo
            .load_instance_gate(id)
            .await
            .unwrap()
            .expect("active BYOC instance gate");
        assert_eq!(gate.instance_id, id);
        assert_eq!(gate.genome_id, None);
        assert_eq!(gate.genome_name, None);
        assert_eq!(gate.owner_uid, owner);
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.load_instance_gate(id).await.unwrap().is_none());
    }

    /// `(name, system_prompt, tip_personality, art_metadata, created_at)`.
    type GenomeColumns = (
        String,
        String,
        Option<String>,
        serde_json::Value,
        DateTime<Utc>,
    );

    async fn genome_columns(pool: &PgPool, id: Uuid) -> GenomeColumns {
        sqlx::query_as(
            "SELECT name, system_prompt, tip_personality, art_metadata, created_at \
             FROM engine.persona_genomes WHERE id = $1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_genome_mints_an_id_when_none_is_given(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let art = serde_json::json!({ "mbti": "INFP" });
        let (id, created) = repo
            .create_genome(
                None,
                &NewGenome {
                    name: "Nova",
                    system_prompt: "you are Nova",
                    tip_personality: Some("shy"),
                    art_metadata: &art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        assert!(created);

        let (name, system_prompt, tip, art_back, _) = genome_columns(&pool, id).await;
        assert_eq!(name, "Nova");
        assert_eq!(system_prompt, "you are Nova");
        assert_eq!(tip.as_deref(), Some("shy"));
        assert_eq!(art_back, art);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_genome_uses_a_supplied_id(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let wanted = Uuid::new_v4();
        let art = serde_json::json!({});
        let (id, created) = repo
            .create_genome(
                Some(wanted),
                &NewGenome {
                    name: "Echo",
                    system_prompt: "sp",
                    tip_personality: None,
                    art_metadata: &art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        assert_eq!((id, created), (wanted, true));
        assert_eq!(genome_columns(&pool, wanted).await.2, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_genome_with_a_taken_id_writes_nothing(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let first_art = serde_json::json!({ "age": 27 });
        let (id, _) = repo
            .create_genome(
                None,
                &NewGenome {
                    name: "First",
                    system_prompt: "first prompt",
                    tip_personality: Some("first tip"),
                    art_metadata: &first_art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        let before = genome_columns(&pool, id).await;

        let other_art = serde_json::json!({ "age": 99 });
        let (again, created) = repo
            .create_genome(
                Some(id),
                &NewGenome {
                    name: "Second",
                    system_prompt: "second prompt",
                    tip_personality: None,
                    art_metadata: &other_art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        assert_eq!((again, created), (id, false));
        assert_eq!(genome_columns(&pool, id).await, before);
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.persona_genomes")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn update_genome_overwrites_all_four_columns(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let old_art = serde_json::json!({ "age": 27 });
        let (id, _) = repo
            .create_genome(
                None,
                &NewGenome {
                    name: "Old",
                    system_prompt: "old prompt",
                    tip_personality: Some("old tip"),
                    art_metadata: &old_art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        let (_, _, _, _, created_at) = genome_columns(&pool, id).await;

        let new_art = serde_json::json!({ "age": 31, "hair": "red" });
        let updated = repo
            .update_genome(
                id,
                &NewGenome {
                    name: "New",
                    system_prompt: "new prompt",
                    tip_personality: None,
                    art_metadata: &new_art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        assert!(updated);
        assert_eq!(
            genome_columns(&pool, id).await,
            (
                "New".to_string(),
                "new prompt".to_string(),
                None,
                new_art,
                created_at
            )
        );
    }

    /// The two phases of spec 2026-12-30-phases-and-card-2-0-design.md §4.1.
    fn spec_phases() -> Vec<eros_engine_core::phase::Phase> {
        eros_engine_core::phase::parse(&serde_json::json!([
            { "when": { "bond_tier_max": 2 },
              "beats": [{ "at": "guidance", "text": "EARLY" }] },
            { "when": { "bond_tier_min": 4, "status": ["dating", "engaged"], "goodwill_min": 0.2 },
              "beats": [{ "at": "backstory", "text": "KEY" }, { "at": "length", "text": "LONG" }] },
        ]))
        .unwrap()
    }

    async fn phases_column(pool: &PgPool, id: Uuid) -> Option<serde_json::Value> {
        sqlx::query_scalar("SELECT phases FROM engine.persona_genomes WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn genome_with(pool: &PgPool, phases: &[eros_engine_core::phase::Phase]) -> Uuid {
        let art = serde_json::json!({});
        PersonaRepo { pool }
            .create_genome(
                None,
                &NewGenome {
                    name: "Aria",
                    system_prompt: "sp",
                    tip_personality: None,
                    art_metadata: &art,
                    phases,
                },
            )
            .await
            .unwrap()
            .0
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_genome_keeps_its_phases(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let id = genome_with(&pool, &spec_phases()).await;
        assert_eq!(
            repo.get_genome(id).await.unwrap().unwrap().phases,
            spec_phases()
        );
        let instance = repo.create_instance(id, Uuid::new_v4()).await.unwrap();
        assert_eq!(
            repo.load_companion(instance)
                .await
                .unwrap()
                .unwrap()
                .genome
                .phases,
            spec_phases()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_genome_without_phases_stores_null(pool: PgPool) {
        let id = genome_with(&pool, &[]).await;
        assert_eq!(phases_column(&pool, id).await, None);
        let genome = PersonaRepo { pool: &pool }.get_genome(id).await.unwrap();
        assert!(genome.unwrap().phases.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_overwrite_without_phases_clears_them(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let id = genome_with(&pool, &spec_phases()).await;
        assert!(phases_column(&pool, id).await.is_some());
        let art = serde_json::json!({});
        let card = |phases| NewGenome {
            name: "Aria",
            system_prompt: "sp",
            tip_personality: None,
            art_metadata: &art,
            phases,
        };
        assert!(repo.update_genome(id, &card(&[])).await.unwrap());
        assert_eq!(phases_column(&pool, id).await, None);

        let one = &spec_phases()[..1];
        assert!(repo.update_genome(id, &card(one)).await.unwrap());
        assert_eq!(repo.get_genome(id).await.unwrap().unwrap().phases, one);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_row_that_never_named_the_column_loads(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Old', 'sp', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance = repo.create_instance(id, Uuid::new_v4()).await.unwrap();
        let persona = repo.load_companion(instance).await.unwrap().unwrap();
        assert!(persona.genome.phases.is_empty());
        assert_eq!(persona.genome.name, "Old");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_stored_value_that_does_not_parse_reads_as_none(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let id = genome_with(&pool, &spec_phases()).await;
        sqlx::query("UPDATE engine.persona_genomes SET phases = '{\"x\":1}'::jsonb WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo
            .get_genome(id)
            .await
            .unwrap()
            .unwrap()
            .phases
            .is_empty());
        let instance = repo.create_instance(id, Uuid::new_v4()).await.unwrap();
        let persona = repo.load_companion(instance).await.unwrap().unwrap();
        assert!(persona.genome.phases.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_carries_phases(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let art = serde_json::json!({});
        let (id, created) = repo
            .upsert_genome("Seeded", "sp", None, art.clone(), &spec_phases())
            .await
            .unwrap();
        assert!(created);
        assert_eq!(
            repo.get_genome(id).await.unwrap().unwrap().phases,
            spec_phases()
        );
        let one = &spec_phases()[1..];
        let (again, created) = repo
            .upsert_genome("Seeded", "sp", None, art.clone(), one)
            .await
            .unwrap();
        assert_eq!((again, created), (id, false));
        assert_eq!(repo.get_genome(id).await.unwrap().unwrap().phases, one);
        repo.upsert_genome("Seeded", "sp", None, art, &[])
            .await
            .unwrap();
        assert_eq!(phases_column(&pool, id).await, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn update_genome_of_a_missing_id_is_false(pool: PgPool) {
        let repo = PersonaRepo { pool: &pool };
        let art = serde_json::json!({});
        let updated = repo
            .update_genome(
                Uuid::new_v4(),
                &NewGenome {
                    name: "Nobody",
                    system_prompt: "sp",
                    tip_personality: None,
                    art_metadata: &art,
                    phases: &[],
                },
            )
            .await
            .unwrap();
        assert!(!updated);
    }
}
