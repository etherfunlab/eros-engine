// SPDX-License-Identifier: AGPL-3.0-only
//! Relations between two of a user's personas (spec 2026-12-22-persona-
//! relations-frith-and-philia-design.md): Frith, the fixed text a caller
//! writes, and Philia, which the world director moves. A pair is stored once,
//! the smaller instance id first.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use eros_engine_core::philia::{Direction, Philia};
use eros_engine_core::relationship::{Relationship, RelationshipStatus, COLD_WAR_WINDOW};
use sqlx::PgPool;
use uuid::Uuid;

/// The pair as it is stored.
pub fn ordered(x: Uuid, y: Uuid) -> (Uuid, Uuid) {
    (x.min(y), x.max(y))
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct FrithRow {
    pub content: String,
    /// Family: no romance between the two.
    pub kin: bool,
    /// Kept when the text is replaced.
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The grown bond of a pair and what happened between them lately.
#[derive(Debug, Clone, PartialEq)]
pub struct PhiliaRow {
    pub philia: Philia,
    pub updated_at: DateTime<Utc>,
    /// The newest three meetings, newest first.
    pub recent: Vec<(DateTime<Utc>, String)>,
}

/// One pair, both sides active.
#[derive(Debug, Clone, PartialEq)]
pub struct RelationRow {
    pub a: Uuid,
    pub b: Uuid,
    pub a_name: String,
    pub b_name: String,
    pub frith: Option<FrithRow>,
    /// `None` when they never met, or the reader did not ask for it.
    pub philia: Option<PhiliaRow>,
}

/// What a settlement reads of a pair's history.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PairInputs {
    /// The pair has a Frith and was not seated since it was written.
    pub needs_start: bool,
    /// Each side's patience levels since the pair was seated or the status or
    /// the cold war last changed, newest first, at most [`COLD_WAR_WINDOW`].
    pub patience_ab: Vec<i16>,
    pub patience_ba: Vec<i16>,
}

/// One settled meeting to write: the pair's row and its event.
#[derive(Debug, Clone, PartialEq)]
pub struct PhiliaWrite {
    pub a: Uuid,
    pub b: Uuid,
    /// `None` when they had no row.
    pub before: Option<Philia>,
    pub after: Philia,
    pub content: Option<String>,
    /// The accepted entry: `start`, `ab`, `ba`, `patience`, `ask`.
    pub verdict: serde_json::Value,
    pub generation_id: Option<String>,
}

/// One settled meeting that has something to tell.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Meeting {
    pub id: Uuid,
    pub a: Uuid,
    pub b: Uuid,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub status_changed: bool,
}

impl RelationRow {
    /// Family.
    pub fn kin(&self) -> bool {
        self.frith.as_ref().is_some_and(|f| f.kin)
    }

    /// Where the pair stands, as every reader reads it; `None` when they never
    /// met.
    pub fn standing(&self) -> Option<Relationship> {
        Some(self.philia.as_ref()?.philia.read(self.kin()).relationship)
    }

    /// The other side as `reader` sees her: instance and name.
    pub fn other(&self, reader: Uuid) -> (Uuid, &str) {
        if reader == self.a {
            (self.b, &self.b_name)
        } else {
            (self.a, &self.a_name)
        }
    }
}

pub struct RelationRepo<'a> {
    pub pool: &'a PgPool,
}

impl RelationRepo<'_> {
    /// Create or replace a pair's Frith. The caller has checked that both
    /// sides are one user's.
    pub async fn put_frith(
        &self,
        x: Uuid,
        y: Uuid,
        content: &str,
        kin: bool,
    ) -> Result<FrithRow, sqlx::Error> {
        let (a, b) = ordered(x, y);
        sqlx::query_as(
            "INSERT INTO engine.persona_friths (a_instance_id, b_instance_id, content, kin) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (a_instance_id, b_instance_id) DO UPDATE \
             SET content = EXCLUDED.content, kin = EXCLUDED.kin, updated_at = now() \
             RETURNING content, kin, created_at, updated_at",
        )
        .bind(a)
        .bind(b)
        .bind(content)
        .bind(kin)
        .fetch_one(self.pool)
        .await
    }

    /// `false` when the pair had none.
    pub async fn delete_frith(&self, x: Uuid, y: Uuid) -> Result<bool, sqlx::Error> {
        let (a, b) = ordered(x, y);
        let done = sqlx::query(
            "DELETE FROM engine.persona_friths WHERE a_instance_id = $1 AND b_instance_id = $2",
        )
        .bind(a)
        .bind(b)
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Her relations with active personas, the newest update first; with the
    /// Philia of each when `philia`.
    pub async fn of(
        &self,
        id: Uuid,
        philia: bool,
        limit: i64,
    ) -> Result<Vec<RelationRow>, sqlx::Error> {
        self.read("OR", &[id], philia, limit).await
    }

    /// The relations between any two of `ids`, the newest update first.
    pub async fn among(&self, ids: &[Uuid], philia: bool) -> Result<Vec<RelationRow>, sqlx::Error> {
        self.read("AND", ids, philia, i64::MAX).await
    }

    /// Pairs whose one side (`OR`) or both sides (`AND`) are in `ids`.
    async fn read(
        &self,
        sides: &str,
        ids: &[Uuid],
        philia: bool,
        limit: i64,
    ) -> Result<Vec<RelationRow>, sqlx::Error> {
        let scope = format!("a_instance_id = ANY($1) {sides} b_instance_id = ANY($1)");
        let sql = format!(
            "WITH pairs AS ( \
                 SELECT a_instance_id, b_instance_id FROM engine.persona_friths WHERE {scope} \
                 UNION \
                 SELECT a_instance_id, b_instance_id FROM engine.persona_philias \
                 WHERE $2 AND ({scope}) \
             ) \
             SELECT k.a_instance_id, k.b_instance_id, ga.name AS a_name, gb.name AS b_name, \
                    f.content, f.kin, f.created_at AS frith_created_at, \
                    f.updated_at AS frith_updated_at, \
                    p.ab_trust, p.ab_intrigue, p.ab_intimacy, p.ab_tension, \
                    p.ba_trust, p.ba_intrigue, p.ba_intimacy, p.ba_tension, \
                    p.status, p.cold_war_since, p.updated_at AS philia_updated_at, \
                    coalesce(ev.times, '{{}}') AS times, coalesce(ev.texts, '{{}}') AS texts \
             FROM pairs k \
             JOIN engine.persona_instances ia ON ia.id = k.a_instance_id AND ia.status = 'active' \
             JOIN engine.persona_instances ib ON ib.id = k.b_instance_id AND ib.status = 'active' \
             JOIN engine.persona_genomes ga ON ga.id = ia.genome_id \
             JOIN engine.persona_genomes gb ON gb.id = ib.genome_id \
             LEFT JOIN engine.persona_friths f \
               ON (f.a_instance_id, f.b_instance_id) = (k.a_instance_id, k.b_instance_id) \
             LEFT JOIN engine.persona_philias p \
               ON $2 AND (p.a_instance_id, p.b_instance_id) = (k.a_instance_id, k.b_instance_id) \
             LEFT JOIN LATERAL ( \
                 SELECT array_agg(e.created_at ORDER BY e.created_at DESC) AS times, \
                        array_agg(e.content ORDER BY e.created_at DESC) AS texts \
                 FROM (SELECT created_at, content FROM engine.persona_philia_events \
                       WHERE a_instance_id = p.a_instance_id AND b_instance_id = p.b_instance_id \
                         AND content IS NOT NULL \
                       ORDER BY created_at DESC LIMIT 3) e \
             ) ev ON true \
             ORDER BY greatest(f.updated_at, p.updated_at) DESC, k.a_instance_id, k.b_instance_id \
             LIMIT $3"
        );
        let rows: Vec<PairRow> = sqlx::query_as(&sql)
            .bind(ids)
            .bind(philia)
            .bind(limit)
            .fetch_all(self.pool)
            .await?;
        Ok(rows.into_iter().map(PairRow::into_relation).collect())
    }

    /// One keyset page of what happened between any two of `ids`, newest first.
    /// A meeting that left no text is skipped.
    pub async fn meetings_page(
        &self,
        ids: &[Uuid],
        limit: i64,
        cursor: Option<(DateTime<Utc>, Uuid)>,
    ) -> Result<Vec<Meeting>, sqlx::Error> {
        let (cur_ts, cur_id) = cursor.unzip();
        sqlx::query_as(
            "SELECT id, a_instance_id AS a, b_instance_id AS b, content, created_at, \
                    coalesce(state_before ->> 'status', 'none') \
                        IS DISTINCT FROM state_after ->> 'status' AS status_changed \
             FROM engine.persona_philia_events \
             WHERE a_instance_id = ANY($1) AND b_instance_id = ANY($1) AND content <> '' \
               AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3)) \
             ORDER BY created_at DESC, id DESC LIMIT $4",
        )
        .bind(ids)
        .bind(cur_ts)
        .bind(cur_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The settlement inputs of every pair among `ids` that has a relation.
    pub async fn pair_inputs(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<(Uuid, Uuid), PairInputs>, sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Row {
            a: Uuid,
            b: Uuid,
            needs_start: bool,
            ab: Vec<i16>,
            ba: Vec<i16>,
        }
        let rows: Vec<Row> = sqlx::query_as(
            "WITH pairs AS ( \
                 SELECT a_instance_id AS a, b_instance_id AS b FROM engine.persona_friths \
                 WHERE a_instance_id = ANY($1) AND b_instance_id = ANY($1) \
                 UNION \
                 SELECT a_instance_id, b_instance_id FROM engine.persona_philias \
                 WHERE a_instance_id = ANY($1) AND b_instance_id = ANY($1) \
             ) \
             SELECT k.a, k.b, \
                    f.a_instance_id IS NOT NULL AND NOT EXISTS ( \
                        SELECT 1 FROM engine.persona_philia_events e \
                        WHERE e.a_instance_id = k.a AND e.b_instance_id = k.b \
                          AND e.verdict ? 'start' AND e.created_at >= f.created_at \
                    ) AS needs_start, \
                    coalesce(l.ab, '{}') AS ab, coalesce(l.ba, '{}') AS ba \
             FROM pairs k \
             LEFT JOIN engine.persona_friths f \
               ON f.a_instance_id = k.a AND f.b_instance_id = k.b \
             LEFT JOIN LATERAL ( \
                 SELECT max(e.created_at) AS at FROM engine.persona_philia_events e \
                 WHERE e.a_instance_id = k.a AND e.b_instance_id = k.b \
                   AND (e.verdict ? 'start' \
                        OR coalesce(e.state_before ->> 'status', 'none') \
                            <> e.state_after ->> 'status' \
                        OR (e.state_before ->> 'cold_war_since' IS NULL) \
                            <> (e.state_after ->> 'cold_war_since' IS NULL)) \
             ) anchor ON true \
             LEFT JOIN LATERAL ( \
                 SELECT array_agg(n.ab ORDER BY n.created_at DESC) AS ab, \
                        array_agg(n.ba ORDER BY n.created_at DESC) AS ba \
                 FROM (SELECT e.created_at, \
                              (e.verdict #>> '{patience,ab}')::smallint AS ab, \
                              (e.verdict #>> '{patience,ba}')::smallint AS ba \
                       FROM engine.persona_philia_events e \
                       WHERE e.a_instance_id = k.a AND e.b_instance_id = k.b \
                         AND e.verdict ? 'patience' \
                         AND (anchor.at IS NULL OR e.created_at > anchor.at) \
                       ORDER BY e.created_at DESC LIMIT $2) n \
             ) l ON true",
        )
        .bind(ids)
        .bind(COLD_WAR_WINDOW as i64)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    (r.a, r.b),
                    PairInputs {
                        needs_start: r.needs_start,
                        patience_ab: r.ab,
                        patience_ba: r.ba,
                    },
                )
            })
            .collect())
    }

    /// What each persona is to the user, read from her most recently active
    /// session as `StoryRepo::affinity_snapshot` reads it. One with no
    /// recorded relationship is left out.
    pub async fn statuses_with_user(
        &self,
        owner_uid: Uuid,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, RelationshipStatus>, sqlx::Error> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT DISTINCT ON (ca.instance_id) ca.instance_id, ca.relationship_status \
             FROM engine.companion_affinity ca \
             JOIN engine.chat_sessions cs ON cs.id = ca.session_id AND NOT cs.archived \
             WHERE ca.user_id = $1 AND ca.instance_id = ANY($2) \
             ORDER BY ca.instance_id, cs.last_active_at DESC",
        )
        .bind(owner_uid)
        .bind(ids)
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, s)| Some((id, RelationshipStatus::parse(&s)?)))
            .collect())
    }
}

/// Write one settled meeting inside the director round's transaction.
pub(crate) async fn write_philia(
    tx: &mut sqlx::PgConnection,
    w: &PhiliaWrite,
) -> Result<(), sqlx::Error> {
    let Philia {
        ab,
        ba,
        relationship,
    } = &w.after;
    sqlx::query(
        "INSERT INTO engine.persona_philias \
             (a_instance_id, b_instance_id, ab_trust, ab_intrigue, ab_intimacy, ab_tension, \
              ba_trust, ba_intrigue, ba_intimacy, ba_tension, status, cold_war_since) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
         ON CONFLICT (a_instance_id, b_instance_id) DO UPDATE \
         SET ab_trust = EXCLUDED.ab_trust, ab_intrigue = EXCLUDED.ab_intrigue, \
             ab_intimacy = EXCLUDED.ab_intimacy, ab_tension = EXCLUDED.ab_tension, \
             ba_trust = EXCLUDED.ba_trust, ba_intrigue = EXCLUDED.ba_intrigue, \
             ba_intimacy = EXCLUDED.ba_intimacy, ba_tension = EXCLUDED.ba_tension, \
             status = EXCLUDED.status, cold_war_since = EXCLUDED.cold_war_since, \
             updated_at = now()",
    )
    .bind(w.a)
    .bind(w.b)
    .bind(ab.trust)
    .bind(ab.intrigue)
    .bind(ab.intimacy)
    .bind(ab.tension)
    .bind(ba.trust)
    .bind(ba.intrigue)
    .bind(ba.intimacy)
    .bind(ba.tension)
    .bind(relationship.status.as_str())
    .bind(relationship.cold_war_since)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO engine.persona_philia_events \
             (a_instance_id, b_instance_id, content, verdict, state_before, state_after, \
              generation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(w.a)
    .bind(w.b)
    .bind(&w.content)
    .bind(&w.verdict)
    .bind(w.before.map(sqlx::types::Json))
    .bind(sqlx::types::Json(w.after))
    .bind(&w.generation_id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// A pair as [`RelationRepo::read`] selects it.
#[derive(sqlx::FromRow)]
struct PairRow {
    a_instance_id: Uuid,
    b_instance_id: Uuid,
    a_name: String,
    b_name: String,
    content: Option<String>,
    kin: Option<bool>,
    frith_created_at: Option<DateTime<Utc>>,
    frith_updated_at: Option<DateTime<Utc>>,
    ab_trust: Option<f64>,
    ab_intrigue: Option<f64>,
    ab_intimacy: Option<f64>,
    ab_tension: Option<f64>,
    ba_trust: Option<f64>,
    ba_intrigue: Option<f64>,
    ba_intimacy: Option<f64>,
    ba_tension: Option<f64>,
    status: Option<String>,
    cold_war_since: Option<DateTime<Utc>>,
    philia_updated_at: Option<DateTime<Utc>>,
    times: Vec<DateTime<Utc>>,
    texts: Vec<String>,
}

impl PairRow {
    fn into_relation(self) -> RelationRow {
        let philia = || {
            Some(PhiliaRow {
                philia: Philia {
                    ab: Direction {
                        trust: self.ab_trust?,
                        intrigue: self.ab_intrigue?,
                        intimacy: self.ab_intimacy?,
                        tension: self.ab_tension?,
                    },
                    ba: Direction {
                        trust: self.ba_trust?,
                        intrigue: self.ba_intrigue?,
                        intimacy: self.ba_intimacy?,
                        tension: self.ba_tension?,
                    },
                    relationship: Relationship {
                        status: RelationshipStatus::parse(self.status.as_deref()?)
                            .unwrap_or_default(),
                        cold_war_since: self.cold_war_since,
                    },
                },
                updated_at: self.philia_updated_at?,
                recent: self
                    .times
                    .iter()
                    .copied()
                    .zip(self.texts.iter().cloned())
                    .collect(),
            })
        };
        let philia = philia();
        let frith = || {
            Some(FrithRow {
                content: self.content?,
                kin: self.kin?,
                created_at: self.frith_created_at?,
                updated_at: self.frith_updated_at?,
            })
        };
        RelationRow {
            a: self.a_instance_id,
            b: self.b_instance_id,
            frith: frith(),
            philia,
            a_name: self.a_name,
            b_name: self.b_name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::seed_persona_instance;

    async fn archive(pool: &PgPool, id: Uuid) {
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }

    async fn seed(pool: &PgPool, n: usize) -> Vec<Uuid> {
        let owner = Uuid::new_v4();
        let mut ids = Vec::new();
        for _ in 0..n {
            ids.push(seed_persona_instance(pool, owner).await);
        }
        ids
    }

    fn texts(rows: &[RelationRow]) -> Vec<&str> {
        rows.iter()
            .map(|r| r.frith.as_ref().unwrap().content.as_str())
            .collect()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_frith_reads_the_same_from_either_side(pool: PgPool) {
        let ids = seed(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        for (x, y, text) in [(ids[0], ids[1], "同事"), (ids[1], ids[0], "姐妹")] {
            repo.put_frith(x, y, text, false).await.unwrap();
            let from_one = repo.of(ids[0], false, 8).await.unwrap();
            assert_eq!(texts(&from_one), [text], "one row, replaced");
            assert_eq!(from_one, repo.of(ids[1], false, 8).await.unwrap());
        }
        let row = &repo.of(ids[0], false, 8).await.unwrap()[0];
        for (me, other) in [(ids[0], ids[1]), (ids[1], ids[0])] {
            let (id, name) = row.other(me);
            let want: String = sqlx::query_scalar(
                "SELECT g.name FROM engine.persona_instances i \
                 JOIN engine.persona_genomes g ON g.id = i.genome_id WHERE i.id = $1",
            )
            .bind(other)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!((id, name), (other, want.as_str()));
        }
        assert!(repo.delete_frith(ids[0], ids[1]).await.unwrap());
        assert!(!repo.delete_frith(ids[1], ids[0]).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_replace_keeps_created_at(pool: PgPool) {
        let ids = seed(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        let first = repo.put_frith(ids[0], ids[1], "同事", false).await.unwrap();
        let second = repo.put_frith(ids[0], ids[1], "姐妹", true).await.unwrap();
        assert_eq!(second.created_at, first.created_at);
        assert!(second.updated_at > first.updated_at);
        assert!(second.kin && !first.kin);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_archived_side_hides_the_pair(pool: PgPool) {
        let ids = seed(&pool, 3).await;
        let repo = RelationRepo { pool: &pool };
        repo.put_frith(ids[0], ids[1], "同事", false).await.unwrap();
        repo.put_frith(ids[0], ids[2], "姐妹", true).await.unwrap();
        archive(&pool, ids[1]).await;
        assert_eq!(texts(&repo.of(ids[0], false, 8).await.unwrap()), ["姐妹"]);
        assert_eq!(texts(&repo.of(ids[1], false, 8).await.unwrap()), [""; 0]);
        assert_eq!(texts(&repo.among(&ids, false).await.unwrap()), ["姐妹"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn among_needs_both_sides_and_of_is_newest_first(pool: PgPool) {
        let ids = seed(&pool, 4).await;
        let repo = RelationRepo { pool: &pool };
        for (other, text) in [(1, "一"), (2, "二"), (3, "三")] {
            repo.put_frith(ids[0], ids[other], text, false)
                .await
                .unwrap();
        }
        repo.put_frith(ids[1], ids[0], "一改", false).await.unwrap();
        assert_eq!(
            texts(&repo.of(ids[0], false, 2).await.unwrap()),
            ["一改", "三"]
        );
        assert_eq!(
            texts(&repo.among(&ids[..3], false).await.unwrap()),
            ["一改", "二"]
        );
        assert!(repo.among(&ids[1..], false).await.unwrap().is_empty());
    }

    const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

    /// An enrolled owner with `n` personas and a world state.
    async fn world(pool: &PgPool, n: usize) -> (Uuid, Vec<Uuid>) {
        let ids = seed(pool, n).await;
        let owner: Uuid =
            sqlx::query_scalar("SELECT owner_uid FROM engine.persona_instances WHERE id = $1")
                .bind(ids[0])
                .fetch_one(pool)
                .await
                .unwrap();
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(pool)
            .await
            .unwrap();
        crate::world::WorldRepo { pool }
            .ensure_states_for_enrollments()
            .await
            .unwrap();
        let mut ids = ids;
        ids.sort();
        (owner, ids)
    }

    /// One director round that writes `philias`. `lose` takes the claim away
    /// before it commits.
    async fn round(
        pool: &PgPool,
        owner: Uuid,
        philias: &[PhiliaWrite],
        reset: bool,
        lose: bool,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE engine.world_states SET last_run_at = NULL WHERE owner_uid = $1")
            .bind(owner)
            .execute(pool)
            .await
            .unwrap();
        let repo = crate::world::WorldRepo { pool };
        let (_, token) = repo.claim_due(HOUR, HOUR, 5, "h", None).await.unwrap()[0];
        if lose {
            sqlx::query("UPDATE engine.world_states SET claimed_at = NULL")
                .execute(pool)
                .await
                .unwrap();
        }
        repo.persist_round(
            owner,
            &serde_json::json!({"arc": "x"}),
            &serde_json::json!({}),
            &[],
            &[],
            philias,
            Utc::now().date_naive(),
            30,
            "h",
            reset,
            None,
            token,
        )
        .await
    }

    fn philia(trust: f64, status: RelationshipStatus, cold: bool) -> Philia {
        Philia {
            ab: Direction {
                trust,
                intrigue: 0.2,
                intimacy: 0.3,
                tension: 0.4,
            },
            ba: Direction {
                trust: -0.1,
                ..Default::default()
            },
            relationship: Relationship {
                status,
                cold_war_since: cold.then(|| DateTime::from_timestamp(1_790_000_000, 0).unwrap()),
            },
        }
    }

    fn write(
        ids: &[Uuid],
        before: Option<Philia>,
        after: Philia,
        patience: (i16, i16),
    ) -> PhiliaWrite {
        PhiliaWrite {
            a: ids[0],
            b: ids[1],
            before,
            after,
            content: Some(format!("见面{}", patience.0)),
            verdict: serde_json::json!({"patience": {"ab": patience.0, "ba": patience.1}}),
            generation_id: Some("gen-1".into()),
        }
    }

    async fn inputs(repo: &RelationRepo<'_>, ids: &[Uuid]) -> Option<PairInputs> {
        repo.pair_inputs(ids)
            .await
            .unwrap()
            .remove(&(ids[0], ids[1]))
    }

    async fn events(pool: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.persona_philia_events")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_settlement_writes_the_row_and_its_event(pool: PgPool) {
        use RelationshipStatus as S;
        let (owner, ids) = world(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        let first = philia(0.1, S::None, false);
        let second = philia(0.6, S::Peer, true);
        round(
            &pool,
            owner,
            &[write(&ids, None, first, (1, 2))],
            false,
            false,
        )
        .await
        .unwrap();
        for n in 2..=4 {
            let w = write(&ids, Some(first), second, (n, 2));
            round(&pool, owner, &[w], false, false).await.unwrap();
        }
        let rows = repo.of(ids[1], true, 8).await.unwrap();
        assert_eq!(rows, repo.among(&ids, true).await.unwrap());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].frith, None);
        let row = rows[0].philia.as_ref().unwrap();
        assert_eq!(row.philia, second);
        let recent: Vec<&str> = row.recent.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(recent, ["见面4", "见面3", "见面2"], "the newest three");
        assert!(repo.of(ids[1], false, 8).await.unwrap().is_empty());

        let (before, after): (Option<serde_json::Value>, serde_json::Value) = sqlx::query_as(
            "SELECT state_before, state_after FROM engine.persona_philia_events \
             ORDER BY created_at LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(before, None);
        assert_eq!(after["ab"]["trust"], 0.1);
        assert_eq!(after["status"], "none");
        assert_eq!(events(&pool).await, 4);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_relation_can_be_both(pool: PgPool) {
        let (owner, ids) = world(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        repo.put_frith(ids[1], ids[0], "姐妹", true).await.unwrap();
        let p = philia(0.1, RelationshipStatus::None, false);
        round(&pool, owner, &[write(&ids, None, p, (2, 2))], false, false)
            .await
            .unwrap();
        let rows = repo.of(ids[0], true, 8).await.unwrap();
        assert_eq!(rows.len(), 1, "one row per pair");
        assert!(rows[0].frith.is_some() && rows[0].philia.is_some());
        assert_eq!(repo.of(ids[0], false, 8).await.unwrap()[0].philia, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_lost_claim_writes_no_philia(pool: PgPool) {
        let (owner, ids) = world(&pool, 2).await;
        let w = write(
            &ids,
            None,
            philia(0.1, RelationshipStatus::None, false),
            (2, 2),
        );
        assert!(round(&pool, owner, &[w], false, true).await.is_err());
        assert_eq!(events(&pool).await, 0);
        let rows = RelationRepo { pool: &pool }
            .among(&ids, true)
            .await
            .unwrap();
        assert!(rows.is_empty());
    }

    /// A first round has no earlier world to clear; a later reset does, and
    /// keeps what the round itself settled.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_worldview_change_clears_philia_and_keeps_frith(pool: PgPool) {
        let (owner, ids) = world(&pool, 3).await;
        let repo = RelationRepo { pool: &pool };
        repo.put_frith(ids[0], ids[1], "姐妹", true).await.unwrap();
        let p = philia(0.1, RelationshipStatus::None, false);
        // Rows from an earlier enrollment, before any round of this one.
        let mut conn = pool.acquire().await.unwrap();
        write_philia(&mut conn, &write(&ids, None, p, (2, 2)))
            .await
            .unwrap();
        round(&pool, owner, &[], true, false).await.unwrap();
        assert_eq!(events(&pool).await, 1, "the first round clears neither");

        let other = write(&ids[1..], None, p, (3, 3));
        round(&pool, owner, &[other], true, false).await.unwrap();
        let rows = repo.among(&ids, true).await.unwrap();
        let found = |x: usize, y: usize| {
            let r = rows
                .iter()
                .find(|r| (r.a, r.b) == (ids[x], ids[y]))
                .unwrap();
            (r.frith.is_some(), r.philia.is_some())
        };
        assert_eq!((found(0, 1), found(1, 2)), ((true, false), (false, true)));
        assert_eq!(events(&pool).await, 1, "the old events went with their row");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn needs_start_follows_the_frith(pool: PgPool) {
        let (owner, ids) = world(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        let needs = || async { inputs(&repo, &ids).await.map(|i| i.needs_start) };
        assert_eq!(needs().await, None, "strangers have no entry");

        let p = philia(0.1, RelationshipStatus::None, false);
        round(&pool, owner, &[write(&ids, None, p, (2, 2))], false, false)
            .await
            .unwrap();
        assert_eq!(needs().await, Some(false), "met, and nothing given");
        repo.put_frith(ids[0], ids[1], "姐妹", false).await.unwrap();
        assert_eq!(needs().await, Some(true), "written after they met");

        let mut seated = write(&ids, Some(p), p, (2, 2));
        seated.verdict = serde_json::json!({"start": {"status": "partner"}});
        round(&pool, owner, &[seated], false, false).await.unwrap();
        assert_eq!(needs().await, Some(false));
        repo.put_frith(ids[0], ids[1], "表姐妹", false)
            .await
            .unwrap();
        assert_eq!(needs().await, Some(false), "a replaced text reseats nobody");
        repo.delete_frith(ids[0], ids[1]).await.unwrap();
        assert_eq!(needs().await, Some(false));
        repo.put_frith(ids[0], ids[1], "姐妹", false).await.unwrap();
        assert_eq!(needs().await, Some(true), "deleted and written again");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn patience_counts_from_the_anchor(pool: PgPool) {
        use RelationshipStatus as S;
        let (owner, ids) = world(&pool, 2).await;
        let repo = RelationRepo { pool: &pool };
        let none = philia(0.1, S::None, false);
        let peer = philia(0.1, S::Peer, false);
        let cold = philia(0.1, S::Peer, true);
        let patience = || async {
            let i = inputs(&repo, &ids).await.unwrap();
            (i.patience_ab, i.patience_ba)
        };
        for (before, after, levels, want) in [
            (None, none, (1, 2), (vec![1], vec![2])),
            (Some(none), none, (2, 3), (vec![2, 1], vec![3, 2])),
            (Some(none), peer, (3, 3), (vec![], vec![])),
            (Some(peer), peer, (1, 2), (vec![1], vec![2])),
            (Some(peer), cold, (1, 1), (vec![], vec![])),
            (Some(cold), cold, (2, 1), (vec![2], vec![1])),
            (Some(cold), peer, (2, 2), (vec![], vec![])),
        ] {
            round(
                &pool,
                owner,
                &[write(&ids, before, after, levels)],
                false,
                false,
            )
            .await
            .unwrap();
            assert_eq!(patience().await, want, "{levels:?}");
        }
        for _ in 0..8 {
            round(
                &pool,
                owner,
                &[write(&ids, Some(peer), peer, (2, 2))],
                false,
                false,
            )
            .await
            .unwrap();
        }
        assert_eq!(patience().await.0.len(), COLD_WAR_WINDOW);
        // A new seat starts the streak over, with the status as it was.
        let mut seated = write(&ids, Some(peer), peer, (1, 1));
        seated.verdict["start"] = serde_json::json!({"status": "peer"});
        round(&pool, owner, &[seated], false, false).await.unwrap();
        assert_eq!(patience().await, (vec![], vec![]));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn statuses_read_the_live_session(pool: PgPool) {
        let (owner, ids) = world(&pool, 3).await;
        for (id, status, hours, archived) in [
            (ids[0], "dating", 5, false),
            (ids[0], "partner", 1, false),
            (ids[0], "engaged", 0, true),
            (ids[1], "fwb", 9, false),
        ] {
            sqlx::query(
                "WITH s AS (INSERT INTO engine.chat_sessions \
                                (user_id, instance_id, last_active_at, archived) \
                            VALUES ($1, $2, now() - make_interval(hours => $3), $4) RETURNING id) \
                 INSERT INTO engine.companion_affinity \
                     (session_id, user_id, instance_id, relationship_status) \
                 SELECT id, $1, $2, $5 FROM s",
            )
            .bind(owner)
            .bind(id)
            .bind(hours)
            .bind(archived)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
        }
        let got = RelationRepo { pool: &pool }
            .statuses_with_user(owner, &ids)
            .await
            .unwrap();
        assert_eq!(
            got,
            HashMap::from([
                (ids[0], RelationshipStatus::Partner),
                (ids[1], RelationshipStatus::Fwb)
            ])
        );
    }
}
