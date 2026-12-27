// SPDX-License-Identifier: AGPL-3.0-only
//! Venice's billing ledger: what each request was charged (spec
//! 2026-12-27-venice-real-cost-design.md). Venice's completions carry no
//! amount, so the ledger is the only source of one.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde::Deserialize;

use crate::error::LlmError;
use crate::openrouter::{parse_error_body, ParsedErrorBody};

pub const VENICE_USAGE_HISTORY_URL: &str = "https://api.venice.ai/api/v1/billing/usage-history";

/// Far above a week of entries at a thousand a page; a cursor that never ends
/// is an error, not a loop.
const MAX_PAGES: usize = 200;

/// What one request was charged, over all of its ledger entries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Charge {
    /// The amount per ledger currency (`USD`, `DIEM`, `BUNDLED_CREDITS`,
    /// `EARNED_CREDITS`), positive for a charge.
    pub billed: BTreeMap<String, f64>,
}

impl Charge {
    /// The total in USD. A DIEM and a credit each buy a dollar of inference.
    pub fn usd(&self) -> f64 {
        trimmed(self.billed.values().sum())
    }
}

/// `x` without the residue of adding decimals as floats.
fn trimmed(x: f64) -> f64 {
    (x * 1e12).round() / 1e12
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    data: Vec<Entry>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// Negative for a charge, positive for a refund.
    amount: f64,
    currency: String,
    /// Absent on an entry no request id is kept for: an image, a purchase.
    inference_details: Option<InferenceDetails>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InferenceDetails {
    request_id: Option<String>,
}

pub struct VeniceBilling {
    http: reqwest::Client,
    url: String,
    admin_key: String,
}

impl VeniceBilling {
    pub fn new(admin_key: String) -> Self {
        Self::with_url(VENICE_USAGE_HISTORY_URL.into(), admin_key)
    }

    pub fn with_url(url: String, admin_key: String) -> Self {
        Self {
            http: reqwest::Client::new(),
            url,
            admin_key,
        }
    }

    /// Every request with a ledger entry since `start` (ISO 8601, UTC), by its
    /// id. All pages or an error: a request's entries can fall on two pages.
    pub async fn charges_since(&self, start: &str) -> Result<HashMap<String, Charge>, LlmError> {
        let mut charges: HashMap<String, Charge> = HashMap::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            // The ledger refuses a cursor that comes with any other parameter.
            let query = match &cursor {
                Some(c) => vec![("cursor", c.as_str())],
                None => vec![("startTimestamp", start), ("pageSize", "1000")],
            };
            let page = self.page(&query).await?;
            for entry in page.data {
                let Some(id) = entry.inference_details.and_then(|d| d.request_id) else {
                    continue;
                };
                let charge = charges.entry(id).or_default();
                *charge.billed.entry(entry.currency).or_default() -= entry.amount;
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                for sum in charges.values_mut().flat_map(|c| c.billed.values_mut()) {
                    *sum = trimmed(*sum);
                }
                return Ok(charges);
            }
        }
        Err(LlmError::Provider(ParsedErrorBody::message_only(&format!(
            "venice ledger: more than {MAX_PAGES} pages"
        ))))
    }

    async fn page(&self, query: &[(&str, &str)]) -> Result<Page, LlmError> {
        let resp = self
            .http
            .get(&self.url)
            .query(query)
            .bearer_auth(&self.admin_key)
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(LlmError::Status(status, parse_error_body(&text), None));
        }
        Ok(serde_json::from_str(&text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::matchers::{header, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn entry(request: Option<&str>, amount: f64, currency: &str) -> Value {
        json!({
            "timestamp": "2026-12-27T00:00:00.000Z",
            "sku": "some-model-llm-output-mtoken",
            "units": 0.0002,
            "pricePerUnitUsd": 2.8,
            "amount": amount,
            "currency": currency,
            "notes": "API Inference",
            "apiKeyId": null,
            "inferenceDetails": request.map(|id| json!({
                "requestId": id,
                "promptTokens": 10,
                "completionTokens": null,
                "inferenceExecutionTime": 900
            })),
        })
    }

    async fn first_page(server: &MockServer, data: Vec<Value>, next: Option<&str>) {
        Mock::given(header("authorization", "Bearer admin"))
            .and(query_param("startTimestamp", "2026-12-26T00:00:00Z"))
            .and(query_param("pageSize", "1000"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": data, "nextCursor": next })),
            )
            .mount(server)
            .await;
    }

    async fn read(server: &MockServer) -> Result<HashMap<String, Charge>, LlmError> {
        VeniceBilling::with_url(server.uri(), "admin".into())
            .charges_since("2026-12-26T00:00:00Z")
            .await
    }

    #[tokio::test]
    async fn the_entries_of_a_request_add_up() {
        let server = MockServer::start().await;
        first_page(
            &server,
            vec![
                entry(Some("a"), -0.1, "USD"),
                entry(Some("a"), -0.2, "USD"),
                entry(Some("b"), -0.5, "DIEM"),
                entry(Some("b"), -0.25, "USD"),
                entry(Some("refunded"), -0.4, "USD"),
                entry(Some("refunded"), 0.4, "USD"),
                entry(None, -9.0, "USD"),
                json!({ "amount": -9.0, "currency": "USD", "inferenceDetails": {} }),
            ],
            None,
        )
        .await;
        let charges = read(&server).await.unwrap();
        assert_eq!(charges.len(), 3);
        assert_eq!(charges["a"].usd(), 0.3);
        assert_eq!(charges["a"].billed, BTreeMap::from([("USD".into(), 0.3)]));
        assert_eq!(charges["b"].usd(), 0.75);
        assert_eq!(
            charges["b"].billed,
            BTreeMap::from([("DIEM".into(), 0.5), ("USD".into(), 0.25)])
        );
        assert_eq!(charges["refunded"].usd(), 0.0);
    }

    #[tokio::test]
    async fn the_next_page_is_asked_with_the_cursor_alone() {
        let server = MockServer::start().await;
        first_page(&server, vec![entry(Some("a"), -0.1, "USD")], Some("c1")).await;
        Mock::given(query_param("cursor", "c1"))
            .and(query_param_is_missing("startTimestamp"))
            .and(query_param_is_missing("pageSize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "data": [entry(Some("a"), -0.2, "USD")], "nextCursor": null }),
            ))
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(read(&server).await.unwrap()["a"].usd(), 0.3);
    }

    #[tokio::test]
    async fn a_page_that_fails_fails_the_read() {
        let server = MockServer::start().await;
        first_page(&server, vec![entry(Some("a"), -0.1, "USD")], Some("c1")).await;
        Mock::given(query_param("cursor", "c1"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        assert!(matches!(
            read(&server).await,
            Err(LlmError::Status(s, ..)) if s == 500
        ));
    }

    #[tokio::test]
    async fn a_refused_key_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({ "error": "Authentication failed" })),
            )
            .mount(&server)
            .await;
        let err = read(&server).await.unwrap_err().to_string();
        assert!(err.contains("Authentication failed"), "{err}");
    }
}
