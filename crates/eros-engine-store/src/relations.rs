// SPDX-License-Identifier: AGPL-3.0-only
//! Relations between two of a user's personas (spec 2026-12-22-persona-
//! relations-frith-and-philia-design.md): Frith, the fixed text a caller
//! writes. A pair is stored once, the smaller instance id first.

use chrono::{DateTime, Utc};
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

/// One pair, both sides active.
#[derive(Debug, Clone, PartialEq)]
pub struct RelationRow {
    pub a: Uuid,
    pub b: Uuid,
    pub a_name: String,
    pub b_name: String,
    pub frith: Option<FrithRow>,
}

impl RelationRow {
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

    /// Her relations with active personas, the newest update first.
    pub async fn of(&self, id: Uuid, limit: i64) -> Result<Vec<RelationRow>, sqlx::Error> {
        self.read("OR", &[id], limit).await
    }

    /// The relations between any two of `ids`, the newest update first.
    pub async fn among(&self, ids: &[Uuid]) -> Result<Vec<RelationRow>, sqlx::Error> {
        self.read("AND", ids, i64::MAX).await
    }

    /// Pairs whose one side (`OR`) or both sides (`AND`) are in `ids`.
    async fn read(
        &self,
        sides: &str,
        ids: &[Uuid],
        limit: i64,
    ) -> Result<Vec<RelationRow>, sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Row {
            a: Uuid,
            b: Uuid,
            a_name: String,
            b_name: String,
            #[sqlx(flatten)]
            frith: FrithRow,
        }
        let sql = format!(
            "SELECT f.a_instance_id AS a, f.b_instance_id AS b, \
                    ga.name AS a_name, gb.name AS b_name, \
                    f.content, f.kin, f.created_at, f.updated_at \
             FROM engine.persona_friths f \
             JOIN engine.persona_instances ia ON ia.id = f.a_instance_id AND ia.status = 'active' \
             JOIN engine.persona_instances ib ON ib.id = f.b_instance_id AND ib.status = 'active' \
             JOIN engine.persona_genomes ga ON ga.id = ia.genome_id \
             JOIN engine.persona_genomes gb ON gb.id = ib.genome_id \
             WHERE f.a_instance_id = ANY($1) {sides} f.b_instance_id = ANY($1) \
             ORDER BY f.updated_at DESC, f.a_instance_id, f.b_instance_id \
             LIMIT $2"
        );
        let rows: Vec<Row> = sqlx::query_as(&sql)
            .bind(ids)
            .bind(limit)
            .fetch_all(self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| RelationRow {
                a: r.a,
                b: r.b,
                a_name: r.a_name,
                b_name: r.b_name,
                frith: Some(r.frith),
            })
            .collect())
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
            let from_one = repo.of(ids[0], 8).await.unwrap();
            assert_eq!(texts(&from_one), [text], "one row, replaced");
            assert_eq!(from_one, repo.of(ids[1], 8).await.unwrap());
        }
        let row = &repo.of(ids[0], 8).await.unwrap()[0];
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
        assert_eq!(texts(&repo.of(ids[0], 8).await.unwrap()), ["姐妹"]);
        assert_eq!(texts(&repo.of(ids[1], 8).await.unwrap()), [""; 0]);
        assert_eq!(texts(&repo.among(&ids).await.unwrap()), ["姐妹"]);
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
        assert_eq!(texts(&repo.of(ids[0], 2).await.unwrap()), ["一改", "三"]);
        assert_eq!(texts(&repo.among(&ids[..3]).await.unwrap()), ["一改", "二"]);
        assert!(repo.among(&ids[1..]).await.unwrap().is_empty());
    }
}
