// SPDX-License-Identifier: AGPL-3.0-only
//! The pages of the World system's reads: newest first, by a keyset of a time
//! and a row id.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::AppError;

const LIMIT_DEFAULT: i64 = 20;
const LIMIT_MAX: i64 = 50;

/// The time and id of the last row of a page.
pub(crate) type Cursor = (DateTime<Utc>, Uuid);

/// A request's `limit` and `cursor`; `400` for a cursor no page gave.
pub(crate) fn read(
    limit: Option<i64>,
    cursor: Option<&str>,
) -> Result<(i64, Option<Cursor>), AppError> {
    let cursor = cursor
        .map(|raw| parse(raw).ok_or_else(|| AppError::BadRequest("malformed cursor".into())))
        .transpose()?;
    Ok((limit.unwrap_or(LIMIT_DEFAULT).clamp(1, LIMIT_MAX), cursor))
}

/// The `next_cursor` of a page: present when it is full, so another may exist.
pub(crate) fn next<T>(page: &[T], limit: i64, key: impl Fn(&T) -> Cursor) -> Option<String> {
    let (at, id) = key(page.last()?);
    (page.len() as i64 == limit).then(|| format!("{}|{id}", at.to_rfc3339()))
}

/// Cursor wire format: `<time RFC3339>|<row uuid>`.
fn parse(raw: &str) -> Option<Cursor> {
    let (at, id) = raw.rsplit_once('|')?;
    let at = DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Utc);
    Some((at, Uuid::parse_str(id).ok()?))
}
