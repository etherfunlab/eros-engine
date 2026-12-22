// SPDX-License-Identifier: AGPL-3.0-only
//! What a persona's relations read as in a prompt (spec 2026-12-22-persona-
//! relations-frith-and-philia-design.md §8).

use uuid::Uuid;

use eros_engine_core::group::handle;
use eros_engine_store::relations::{RelationRepo, RelationRow};

use crate::state::AppState;

/// Lines in `[acquaintances]`.
const ACQUAINTANCES_CAP: i64 = 8;

/// The relation as `reader` knows it, without the other's name. `None` when
/// there is nothing to say.
pub(crate) fn body(row: &RelationRow, _reader: Uuid) -> Option<String> {
    row.frith.as_ref().map(|f| sentence(&f.content))
}

/// [`body`] after the other's name.
pub(crate) fn line(row: &RelationRow, reader: Uuid) -> Option<String> {
    Some(format!("{}：{}", row.other(reader).1, body(row, reader)?))
}

/// The row of `x` and `y`, whichever way it is stored.
pub(crate) fn between(rows: &[RelationRow], x: Uuid, y: Uuid) -> Option<&RelationRow> {
    let pair = eros_engine_store::relations::ordered(x, y);
    rows.iter().find(|r| (r.a, r.b) == pair)
}

/// One line per related pair of `members`, by handle, for the group director.
pub(crate) fn director_lines(rows: &[RelationRow], members: &[Uuid]) -> Vec<String> {
    let at = |id| members.iter().position(|m| *m == id);
    let mut lines: Vec<(usize, usize, String)> = rows
        .iter()
        .filter_map(|r| {
            let (x, y) = (at(r.a)?, at(r.b)?);
            Some((x.min(y), x.max(y), sentence(&r.frith.as_ref()?.content)))
        })
        .collect();
    lines.sort();
    lines
        .into_iter()
        .map(|(x, y, text)| format!("- {} 与 {}：{text}", handle(x), handle(y)))
        .collect()
}

/// A caller's text, closed as a sentence.
pub(crate) fn sentence(text: &str) -> String {
    const ENDS: &[char] = &['。', '！', '？', '…', '.', '!', '?'];
    if text.ends_with(ENDS) {
        text.to_owned()
    } else {
        format!("{text}。")
    }
}

/// The `[acquaintances]` lines of a 1:1 chat. A failed read leaves them out.
pub(crate) async fn acquaintances(state: &AppState, instance_id: Uuid) -> Vec<String> {
    match (RelationRepo { pool: &state.pool })
        .of(instance_id, false, ACQUAINTANCES_CAP)
        .await
    {
        Ok(rows) => rows.iter().filter_map(|r| line(r, instance_id)).collect(),
        Err(e) => {
            tracing::warn!("relations read failed, [acquaintances] omitted: {e}");
            Vec::new()
        }
    }
}

/// The relations among a group's members. A failed read leaves them out.
pub(crate) async fn among(state: &AppState, ids: &[Uuid]) -> Vec<RelationRow> {
    RelationRepo { pool: &state.pool }
        .among(ids, false)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("relations read failed, the group reads none: {e}");
            Vec::new()
        })
}
