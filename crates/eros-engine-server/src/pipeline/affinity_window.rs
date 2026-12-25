// SPDX-License-Identifier: AGPL-3.0-only
//! What a turn asks of each relationship line, decided before its one affinity
//! judge call (spec 2026-12-24-affinity-52-design.md §4, §5.1, §7.1): which
//! windows close on it, which of the engine's nudges it still takes, and the
//! stretch of conversation the judge reads. `post_process` makes the call and
//! commits the verdict.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use eros_engine_core::affinity::{AffinityDeltas, AxisGrades};
use eros_engine_core::affinity_window::{turn_kind, LineTurn, TurnKind};
use eros_engine_store::affinity::{AffinityRepo, LastCloses, WindowEvent};
use eros_engine_store::chat::ChatRepo;

use super::activity::transcript_line;
use crate::prompt::{action_from_metadata, action_response_from_metadata};
use crate::state::AppState;

/// The newest rows of a stretch the judge reads.
pub(crate) const STRETCH_ROWS: i64 = 40;

/// How a turn is judged.
#[derive(Debug)]
pub(crate) enum TurnPlan {
    /// A demo session: all four axes on every turn, at the demo boost.
    PerTurn,
    Windowed(Box<WindowPlan>),
}

/// What a turn does to each line, and what the judge reads for it.
#[derive(Debug)]
pub(crate) struct WindowPlan {
    /// The closes the plan was made from; the write checks them again.
    pub closes: LastCloses,
    pub bond: LineTurn,
    pub chemistry: LineTurn,
    /// The engine's rule deltas, without those the window has already taken.
    pub nudges: AffinityDeltas,
    /// `Some` when a line closes.
    pub stretch: Option<Stretch>,
}

/// The conversation before this turn that a close is judged over, one rendered
/// line each, oldest first, with `omitted` older rows left out. `*_from` is
/// where that line's window opens in `earlier` (`earlier.len()` when it holds
/// this turn alone); `None` for a line that is not closing.
#[derive(Debug)]
pub(crate) struct Stretch {
    pub earlier: Vec<String>,
    pub omitted: i64,
    pub bond_from: Option<usize>,
    pub chemistry_from: Option<usize>,
}

impl TurnPlan {
    /// The plan of a turn whose window could not be read: both lines held and
    /// no nudge taken, so the turn still writes its event and its levels.
    pub(crate) fn unread() -> Self {
        TurnPlan::Windowed(Box::new(WindowPlan {
            closes: LastCloses::default(),
            bond: LineTurn::Held,
            chemistry: LineTurn::Held,
            nudges: AffinityDeltas::default(),
            stretch: None,
        }))
    }

    /// `grades` with the axes of every line the turn did not ask for at zero.
    pub(crate) fn asked(&self, mut grades: AxisGrades) -> AxisGrades {
        if let TurnPlan::Windowed(p) = self {
            if p.bond == LineTurn::Held {
                (grades.trust, grades.intrigue) = (0, 0);
            }
            if p.chemistry == LineTurn::Held {
                (grades.intimacy, grades.tension) = (0, 0);
            }
        }
        grades
    }
}

/// Whether an earlier turn counts toward a window's length: it was judged, and
/// the user row it answers is still there and is of a kind that counts.
fn counted(e: &WindowEvent) -> bool {
    e.judged
        && e.user_message.as_ref().is_some_and(|(content, meta)| {
            let action = action_from_metadata(meta.as_ref());
            let response = action_response_from_metadata(meta.as_ref());
            turn_kind(action.as_ref(), content, response).counts()
        })
}

/// Plan the turn of the user message `user_message_id`, before its judge call.
/// `evaluated` = that call will be made, `rule_deltas` = the engine's nudges
/// on this turn.
///
/// A line closes when this turn and the counted turns since the line's last
/// close reach its window's length. An action she refused is judged alone on
/// both lines. Any other turn holds them, as does a turn with no user message,
/// which no later close could read back.
#[allow(clippy::too_many_arguments)] // each arg is a distinct per-turn concern
pub(crate) async fn plan_turn(
    state: &AppState,
    session_id: Uuid,
    persona_name: &str,
    is_demo: bool,
    kind: TurnKind,
    user_message_id: Option<Uuid>,
    evaluated: bool,
    rule_deltas: &AffinityDeltas,
) -> Result<TurnPlan, sqlx::Error> {
    if is_demo {
        return Ok(TurnPlan::PerTurn);
    }
    let repo = AffinityRepo { pool: &state.pool };
    let tuning = &state.config.affinity_tuning;

    // `None` is the session's start, which orders before every moment.
    let closes = repo.last_closes(session_id).await?;
    let bond_start = closes.bond.map(|c| c.at);
    let chem_start = closes.chemistry.map(|c| c.at);
    let events = repo
        .window_events(session_id, bond_start.min(chem_start), user_message_id)
        .await?;
    let since = |start| events.iter().filter(move |e| Some(e.at) > start);

    let judged = evaluated && user_message_id.is_some();
    let line = |start, window: u32, weight| match kind {
        TurnKind::Refused { button_only } if judged => LineTurn::Alone {
            gains: !button_only,
        },
        _ if judged && kind.counts() => {
            let turns = 1 + since(start).filter(|e| counted(e)).count() as u32;
            if turns >= window {
                LineTurn::Close { turns, weight }
            } else {
                LineTurn::Held
            }
        }
        _ => LineTurn::Held,
    };
    let bond = line(
        bond_start,
        tuning.bond_window_turns,
        tuning.bond_window_weight,
    );
    let chemistry = line(
        chem_start,
        tuning.chem_window_turns,
        tuning.chem_window_weight,
    );

    let taken = |start, axis: &str| since(start).any(|e| e.nudged.iter().any(|n| n == axis));
    let mut nudges = rule_deltas.clone();
    if taken(bond_start, "intrigue") {
        nudges.intrigue = 0.0;
    }
    if taken(chem_start, "tension") {
        nudges.tension = 0.0;
    }

    let closing = |line, start| matches!(line, LineTurn::Close { .. }).then_some(start);
    let stretch = match user_message_id {
        Some(id) => {
            let starts = [closing(bond, bond_start), closing(chemistry, chem_start)];
            read_stretch(state, session_id, persona_name, id, starts).await?
        }
        None => None,
    };

    Ok(TurnPlan::Windowed(Box::new(WindowPlan {
        closes,
        bond,
        chemistry,
        nudges,
        stretch,
    })))
}

/// The stretch before the user message `before`, from the earliest of
/// `starts`: where the bond's and the chemistry's window begins, the outer
/// `None` for a line that is not closing. `None` when neither is.
async fn read_stretch(
    state: &AppState,
    session_id: Uuid,
    persona_name: &str,
    before: Uuid,
    starts: [Option<Option<DateTime<Utc>>>; 2],
) -> Result<Option<Stretch>, sqlx::Error> {
    let Some(since) = starts.into_iter().flatten().min() else {
        return Ok(None);
    };
    let repo = ChatRepo { pool: &state.pool };
    let (rows, omitted) = repo
        .window_rows(session_id, since, before, STRETCH_ROWS)
        .await?;

    // A row is dated by its turn's user row, which is right before her answers
    // to it, unless the cut fell between them.
    let mut turn_at = match rows.first().and_then(|r| r.user_message_id) {
        Some(id) => repo
            .message_by_id_in_session(session_id, id)
            .await?
            .map(|u| u.sent_at),
        None => None,
    };
    let mut lines = Vec::with_capacity(rows.len());
    for r in &rows {
        if r.role == "user" {
            turn_at = Some(r.sent_at);
        }
        let at = r.user_message_id.and(turn_at).unwrap_or(r.sent_at);
        if let Some(text) = transcript_line(r, persona_name) {
            lines.push((at, text));
        }
    }

    let [bond_from, chemistry_from] = starts.map(|start| {
        start.map(|start| {
            lines
                .iter()
                .position(|(at, _)| Some(*at) > start)
                .unwrap_or(lines.len())
        })
    });
    Ok(Some(Stretch {
        earlier: lines.into_iter().map(|(_, text)| text).collect(),
        omitted,
        bond_from,
        chemistry_from,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        one_turn_windows, seed_genome, seed_instance, seed_session,
    };
    use serde_json::json;
    use sqlx::PgPool;

    struct Scene {
        pool: PgPool,
        state: AppState,
        session: Uuid,
        affinity: Uuid,
    }

    fn stamp(secs: i64) -> DateTime<Utc> {
        "2026-12-01T08:00:00Z".parse::<DateTime<Utc>>().unwrap() + chrono::Duration::seconds(secs)
    }

    impl Scene {
        async fn new(pool: PgPool) -> Self {
            let owner = Uuid::new_v4();
            let genome = seed_genome(&pool, "Aria").await;
            let instance = seed_instance(&pool, genome, owner).await;
            let session = seed_session(&pool, owner, instance).await;
            let affinity = AffinityRepo { pool: &pool }
                .load_or_create(session, owner, instance)
                .await
                .unwrap()
                .id;
            Self {
                state: test_state(pool.clone()),
                pool,
                session,
                affinity,
            }
        }

        async fn row(&self, role: &str, content: &str, answers: Option<Uuid>, secs: i64) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.chat_messages \
                   (session_id, role, content, user_message_id, sent_at) \
                 VALUES ($1, $2, $3, $4, $5) RETURNING id",
            )
            .bind(self.session)
            .bind(role)
            .bind(content)
            .bind(answers)
            .bind(stamp(secs))
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// The turn `n`: 「问n」 at `n` minutes, and her 「答n」 ten seconds on.
        async fn exchange(&self, n: i64) -> Uuid {
            let user = self.row("user", &format!("问{n}"), None, n * 60).await;
            self.row("assistant", &format!("答{n}"), Some(user), n * 60 + 10)
                .await;
            user
        }

        /// The close of `user`'s turn on the line of `axis`.
        async fn closed(&self, user: Uuid, axis: &str) {
            sqlx::query(
                "INSERT INTO engine.companion_affinity_events \
                   (affinity_id, event_type, context, user_message_id) \
                 VALUES ($1, 'message', $2, $3)",
            )
            .bind(self.affinity)
            .bind(json!({ "grades": { axis: 0 } }))
            .bind(user)
            .execute(&self.pool)
            .await
            .unwrap();
        }

        async fn plan(&self, kind: TurnKind, user: Option<Uuid>, evaluated: bool) -> WindowPlan {
            let plan = plan_turn(
                &self.state,
                self.session,
                "Aria",
                false,
                kind,
                user,
                evaluated,
                &AffinityDeltas::default(),
            )
            .await
            .unwrap();
            match plan {
                TurnPlan::Windowed(p) => *p,
                TurnPlan::PerTurn => panic!("not a demo"),
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn each_kind_of_turn_does_its_own_to_the_lines(pool: PgPool) {
        let mut s = Scene::new(pool).await;
        one_turn_windows(&mut s.state);
        let user = Some(s.row("user", "这一句", None, 0).await);
        let close = LineTurn::Close {
            turns: 1,
            weight: 1.0,
        };
        let refused = |button_only| TurnKind::Refused { button_only };
        for (kind, user, evaluated, line) in [
            (TurnKind::Typed, user, true, close),
            (TurnKind::Typed, user, false, LineTurn::Held),
            (TurnKind::Typed, None, true, LineTurn::Held),
            (TurnKind::ButtonOnly, user, true, LineTurn::Held),
            (refused(true), user, true, LineTurn::Alone { gains: false }),
            (refused(false), user, true, LineTurn::Alone { gains: true }),
            (refused(false), user, false, LineTurn::Held),
            (refused(false), None, true, LineTurn::Held),
        ] {
            let p = s.plan(kind, user, evaluated).await;
            assert_eq!((p.bond, p.chemistry), (line, line), "{kind:?}");
            assert_eq!(p.stretch.is_some(), line == close, "{kind:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn each_window_opens_after_its_own_close(pool: PgPool) {
        let mut s = Scene::new(pool).await;
        one_turn_windows(&mut s.state);
        let first = s.exchange(1).await;
        s.closed(first, "trust").await;
        let second = s.exchange(2).await;
        s.closed(second, "intimacy").await;
        // Blank to the judge, so no line of the stretch.
        s.row("assistant", " ", None, 150).await;
        s.exchange(3).await;
        s.row("assistant", "在忙吗", None, 200).await;
        let now = s.row("user", "现在", None, 600).await;

        let p = s.plan(TurnKind::Typed, Some(now), true).await;
        let stretch = p.stretch.unwrap();
        assert_eq!(
            stretch.earlier,
            [
                "对方：问2",
                "Aria：答2",
                "对方：问3",
                "Aria：答3",
                "Aria：在忙吗"
            ]
        );
        assert_eq!(
            (stretch.omitted, stretch.bond_from, stretch.chemistry_from),
            (0, Some(0), Some(2))
        );

        // Nothing since the chemistry's close: its window is this turn alone.
        let third = s.exchange(11).await;
        s.closed(third, "intimacy").await;
        let now = s.row("user", "现在", None, 700).await;
        let stretch = s
            .plan(TurnKind::Typed, Some(now), true)
            .await
            .stretch
            .unwrap();
        assert_eq!(stretch.chemistry_from, Some(stretch.earlier.len()));
    }

    /// The cut leaves her answer to the turn that closed chemistry as the
    /// oldest row, without the user row that dates it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_answer_cut_from_its_message_keeps_its_turns_time(pool: PgPool) {
        let mut s = Scene::new(pool).await;
        one_turn_windows(&mut s.state);
        let first = s.exchange(1).await;
        s.closed(first, "trust").await;
        s.exchange(2).await;
        let third = s.exchange(3).await;
        s.closed(third, "intimacy").await;
        for n in 4..23 {
            s.exchange(n).await;
        }
        s.row("assistant", "在忙吗", None, 23 * 60).await;
        let now = s.row("user", "现在", None, 24 * 60).await;

        let p = s.plan(TurnKind::Typed, Some(now), true).await;
        let stretch = p.stretch.unwrap();
        assert_eq!(stretch.earlier.len() as i64, STRETCH_ROWS);
        assert_eq!(stretch.earlier[0], "Aria：答3");
        assert_eq!(
            (stretch.omitted, stretch.bond_from, stretch.chemistry_from),
            (3, Some(0), Some(1))
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_demo_session_is_planned_per_turn(pool: PgPool) {
        let s = Scene::new(pool).await;
        let user = s.row("user", "这一句", None, 0).await;
        let plan = plan_turn(
            &s.state,
            s.session,
            "Aria",
            true,
            TurnKind::ButtonOnly,
            Some(user),
            true,
            &AffinityDeltas::default(),
        )
        .await
        .unwrap();
        assert!(matches!(plan, TurnPlan::PerTurn));
    }

    #[test]
    fn a_failed_window_read_still_writes_the_levels() {
        let plan = TurnPlan::unread();
        let up = AxisGrades {
            trust: 1,
            intrigue: 1,
            intimacy: 1,
            tension: 1,
        };
        assert_eq!(plan.asked(up), AxisGrades::default());
        let TurnPlan::Windowed(p) = plan else {
            panic!("not a per-turn plan");
        };
        assert_eq!((p.bond, p.chemistry), (LineTurn::Held, LineTurn::Held));
        assert_eq!(p.closes, LastCloses::default());
        assert_eq!(p.nudges, AffinityDeltas::default());
        assert!(p.stretch.is_none());
    }
}
