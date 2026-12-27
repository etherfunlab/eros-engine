// SPDX-License-Identifier: AGPL-3.0-only
//! Fills in what a Venice call was charged (spec
//! 2026-12-27-venice-real-cost-design.md). OpenRouter's responses carry the
//! amount, so their rows never come here.

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use eros_engine_llm::venice_billing::VeniceBilling;
use eros_engine_store::generation::{LlmGenerationRepo, PricedGeneration};
use sqlx::PgPool;

const TICK: std::time::Duration = std::time::Duration::from_secs(3600);
/// A row still without an amount after this long is given up.
const LOOKBACK_DAYS: i64 = 7;
/// The entries of one call land apart: a younger row could be priced on part
/// of them.
const SETTLE_MINUTES: i64 = 10;
/// The charge can precede the row, which is written when the reply ends.
const MARGIN_MINUTES: i64 = 60;

/// Price the rows without an amount, now and every hour. Returns at once
/// without an admin key.
pub async fn sweeper(pool: PgPool, admin_key: Option<String>) {
    let key = admin_key.as_deref().map(str::trim).unwrap_or("");
    if key.is_empty() {
        tracing::info!("venice cost sweeper disabled (no VENICE_ADMIN_API_KEY)");
        return;
    }
    let ledger = VeniceBilling::new(key.to_string());
    tracing::info!(tick = ?TICK, "venice cost sweeper starting");
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match sweep_once(&pool, &ledger, Utc::now()).await {
            Ok(0) => {}
            Ok(priced) => tracing::info!(priced, "venice cost: generations priced"),
            Err(e) => tracing::warn!("venice cost: sweep failed: {e:#}"),
        }
    }
}

/// One round. Returns how many rows got an amount.
async fn sweep_once(
    pool: &PgPool,
    ledger: &VeniceBilling,
    now: DateTime<Utc>,
) -> anyhow::Result<u64> {
    let repo = LlmGenerationRepo { pool };
    let since = now - Duration::days(LOOKBACK_DAYS);
    let settled = now - Duration::minutes(SETTLE_MINUTES);
    let Some(oldest) = repo.oldest_unpriced(since, settled).await? else {
        return Ok(0);
    };
    let start =
        (oldest - Duration::minutes(MARGIN_MINUTES)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let charges: Vec<PricedGeneration> = ledger
        .charges_since(&start)
        .await?
        .into_iter()
        .map(|(generation_id, charge)| PricedGeneration {
            generation_id,
            cost: charge.usd(),
            billed: serde_json::json!(charge.billed),
        })
        .collect();
    Ok(repo.price(&charges, since, settled).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::{matchers::any, Mock, MockServer, ResponseTemplate};

    async fn row(pool: &PgPool, id: &str, usage: Value, at: DateTime<Utc>) {
        sqlx::query(
            "INSERT INTO engine.llm_generations (generation_id, task, usage, created_at) \
             VALUES ($1, 'chat_companion', $2, $3)",
        )
        .bind(id)
        .bind(usage)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn ledger(status: u16, expect: u64) -> (MockServer, VeniceBilling) {
        let server = MockServer::start().await;
        let entry = |amount: f64| {
            json!({
                "amount": amount, "currency": "USD",
                "inferenceDetails": { "requestId": "r1" }
            })
        };
        Mock::given(any())
            .respond_with(ResponseTemplate::new(status).set_body_json(
                json!({ "data": [entry(-0.001), entry(-0.0002)], "nextCursor": null }),
            ))
            .expect(expect)
            .mount(&server)
            .await;
        let billing = VeniceBilling::with_url(server.uri(), "admin".into());
        (server, billing)
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_round_prices_the_row_and_the_next_asks_nobody(pool: PgPool) {
        let (server, billing) = ledger(200, 1).await;
        let now = at("2026-12-27T12:00:00Z");
        row(
            &pool,
            "r1",
            json!({ "total_tokens": 5 }),
            at("2026-12-27T10:30:00Z"),
        )
        .await;
        assert_eq!(sweep_once(&pool, &billing, now).await.unwrap(), 1);
        let usage: Value = sqlx::query_scalar("SELECT usage FROM engine.llm_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            usage,
            json!({ "total_tokens": 5, "cost": 0.0012, "billed": { "USD": 0.0012 } })
        );
        let asked = server.received_requests().await.unwrap();
        assert_eq!(
            asked[0].url.query_pairs().next().unwrap(),
            ("startTimestamp".into(), "2026-12-27T09:30:00Z".into())
        );
        assert_eq!(sweep_once(&pool, &billing, now).await.unwrap(), 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_to_price_asks_nobody(pool: PgPool) {
        let (_server, billing) = ledger(200, 0).await;
        let now = at("2026-12-27T12:00:00Z");
        row(
            &pool,
            "r0",
            json!({ "cost": 0.1 }),
            at("2026-12-27T10:30:00Z"),
        )
        .await;
        row(&pool, "r1", json!({}), at("2026-12-27T11:55:00Z")).await;
        assert_eq!(sweep_once(&pool, &billing, now).await.unwrap(), 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_ledger_that_fails_leaves_the_rows_for_the_next_round(pool: PgPool) {
        let (_server, billing) = ledger(500, 1).await;
        let now = at("2026-12-27T12:00:00Z");
        row(&pool, "r1", json!({}), at("2026-12-27T10:30:00Z")).await;
        assert!(sweep_once(&pool, &billing, now).await.is_err());
        let usage: Value = sqlx::query_scalar("SELECT usage FROM engine.llm_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(usage, json!({}));
    }
}
