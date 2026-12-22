// SPDX-License-Identifier: AGPL-3.0-only
//! Philia: what two of a user's personas grew to be to each other, and how one
//! meeting moves it (spec 2026-12-22-persona-relations-frith-and-philia-
//! design.md §7). Pure functions. Each side's feeling for the other is a pair
//! of lines moved by the affinity functions; the status and the cold war are
//! the pair's.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::affinity::{
    grade_turn, scale_positive_line_deltas, tier_floor, tier_mid, Affinity, AffinityDeltas,
    AffinityLine, AffinityTuning, AxisGrades, BondLabel, ChemistryLabel, PendingDeltas,
};
use crate::relationship::{
    cold_war_ends, cold_war_starts, leading_line, relation_name, settle, wants_break_up,
    ComposedRelation, Relationship, RelationshipStatus, StatusAsk,
};

/// What is left of a gain while the two are in a cold war.
const COLD_WAR_GROWTH: f64 = 0.5;
/// Clear of the tier above, as a dropped line is of its edges.
const CAP_EPS: f64 = 1e-6;

/// One of the two, in the pair's stored order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    A,
    B,
}

/// What one side feels for the other: the four line axes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Direction {
    pub trust: f64,
    pub intrigue: f64,
    pub intimacy: f64,
    pub tension: f64,
}

impl Direction {
    fn affinity(&self) -> Affinity {
        Affinity {
            trust: self.trust,
            intrigue: self.intrigue,
            intimacy: self.intimacy,
            tension: self.tension,
            ..Affinity::unrecorded()
        }
    }

    pub fn bond_label(&self) -> BondLabel {
        self.affinity().bond_label()
    }

    pub fn chemistry_label(&self) -> ChemistryLabel {
        self.affinity().chemistry_label()
    }

    /// What the other is to this side while the pair stands at `status`.
    pub fn relation(&self, status: RelationshipStatus) -> Option<ComposedRelation> {
        let a = self.affinity();
        relation_name(status, a.bond_tier_signed(), a.chem_tier_signed())
    }
}

impl From<&Affinity> for Direction {
    fn from(a: &Affinity) -> Self {
        Self {
            trust: a.trust,
            intrigue: a.intrigue,
            intimacy: a.intimacy,
            tension: a.tension,
        }
    }
}

/// The pair: a's feeling for b, b's for a, and what they are together. The
/// default is two strangers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Philia {
    pub ab: Direction,
    pub ba: Direction,
    #[serde(flatten)]
    pub relationship: Relationship,
}

impl Philia {
    /// The pair as every reader takes it: family has no chemistry, and a
    /// romantic status reads without its romance (§7.1).
    pub fn read(mut self, kin: bool) -> Self {
        use RelationshipStatus as S;
        if kin {
            for d in [&mut self.ab, &mut self.ba] {
                (d.intimacy, d.tension) = (0.0, 0.0);
            }
            self.relationship.status = match self.relationship.status {
                S::Dating | S::Engaged | S::Ex => S::None,
                S::Fwb => S::Partner,
                S::Situationship => S::Peer,
                s => s,
            };
        }
        self
    }

    /// `side`'s own feeling for the other.
    pub fn of(&self, side: Side) -> &Direction {
        match side {
            Side::A => &self.ab,
            Side::B => &self.ba,
        }
    }

    fn of_mut(&mut self, side: Side) -> &mut Direction {
        match side {
            Side::A => &mut self.ab,
            Side::B => &mut self.ba,
        }
    }
}

/// What her status with the user leaves of her chemistry toward another
/// persona (§7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChemBound {
    /// No limit of the engine's own.
    Open,
    /// Moves, and stops under tier 5.
    Capped,
    /// Does not rise.
    Frozen,
}

impl ChemBound {
    pub fn of(with_user: RelationshipStatus) -> Self {
        use RelationshipStatus as S;
        match with_user {
            S::Dating | S::Engaged => Self::Frozen,
            S::Fwb | S::Situationship => Self::Capped,
            S::None | S::Partner | S::Peer | S::Ex => Self::Open,
        }
    }

    /// The highest score a line standing at `s0` may reach.
    fn limit(self, s0: f64) -> Option<f64> {
        match self {
            Self::Open => None,
            Self::Capped => Some(s0.max(tier_floor(5) - CAP_EPS)),
            Self::Frozen => Some(s0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SideContext {
    pub bound: ChemBound,
    /// The card's `avoidant`.
    pub avoidant: Option<bool>,
    /// Her patience levels since the status or the cold war last changed,
    /// newest first.
    pub patience: Vec<i16>,
}

/// Everything a settlement reads besides the pair and the meeting.
#[derive(Debug, Clone)]
pub struct Context<'t> {
    pub kin: bool,
    pub a: SideContext,
    pub b: SideContext,
    pub now: DateTime<Utc>,
    pub tuning: &'t AffinityTuning,
}

impl Context<'_> {
    fn of(&self, side: Side) -> &SideContext {
        match side {
            Side::A => &self.a,
            Side::B => &self.b,
        }
    }
}

/// Where a given relation seats the pair: a status and, for each direction, a
/// bond and a chemistry tier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Start {
    pub status: RelationshipStatus,
    pub ab: (i64, i64),
    pub ba: (i64, i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub from: Side,
    pub kind: StatusAsk,
    pub accepted: bool,
}

/// One side's verdict on a meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grades {
    pub axes: AxisGrades,
    /// 1..=3.
    pub patience: i16,
}

/// One meeting: a's grades, then b's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Meeting {
    pub start: Option<Start>,
    pub grades: Option<(Grades, Grades)>,
    pub ask: Option<Ask>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settled {
    pub after: Philia,
    /// Whether the meeting's ask was open and so was settled.
    pub ask_taken: bool,
}

/// The asks each side can make, from the pair as it stands before the round
/// (§7.3).
pub fn open_asks(p: &Philia, ctx: &Context<'_>) -> Vec<(Side, StatusAsk)> {
    let p = p.read(ctx.kin);
    let free = [&ctx.a, &ctx.b].iter().all(|s| s.bound == ChemBound::Open);
    let cold = p.relationship.cold_war();
    let mut open = Vec::new();
    for side in [Side::A, Side::B] {
        let own = p.of(side).affinity();
        let leads = |line| leading_line(&own) == line;
        for (ask, met) in [
            (
                StatusAsk::Confess,
                free && !ctx.kin && !cold && leads(AffinityLine::Chemistry) && own.chem_tier() >= 3,
            ),
            (
                StatusAsk::PartnerUp,
                !cold && leads(AffinityLine::Bond) && own.bond_tier() >= 3,
            ),
            (
                StatusAsk::Propose,
                free && !ctx.kin && !cold && own.chem_tier() >= 4,
            ),
            (
                StatusAsk::BreakUp,
                cold && wants_break_up(&ctx.of(side).patience),
            ),
        ] {
            if met && ask.asked_from(p.relationship.status) {
                open.push((side, ask));
            }
        }
    }
    open
}

/// One side's position after its grades: what `grade_turn` commits, halved
/// where it is a gain in a cold war, held to `bound` and to one tier a round.
fn graded(
    from: &Direction,
    grades: &AxisGrades,
    bound: ChemBound,
    kin: bool,
    cold: bool,
    tuning: &AffinityTuning,
) -> Direction {
    let grades = if kin {
        AxisGrades {
            intimacy: 0,
            tension: 0,
            ..*grades
        }
    } else {
        *grades
    };
    // Nothing keeps a pending balance here, so no meeting is held back.
    let tuning = AffinityTuning {
        delta_threshold: 0.0,
        ..tuning.clone()
    };
    let before = from.affinity();
    let mut committed = grade_turn(
        &before,
        &grades,
        &AffinityDeltas::default(),
        &PendingDeltas::default(),
        1.0,
        &tuning,
    )
    .committed;
    if cold {
        scale_positive_line_deltas(&mut committed, COLD_WAR_GROWTH);
    }
    let mut now = before.clone();
    now.apply_deltas(&committed);
    let (s0, s1) = (before.chemistry_score(), now.chemistry_score());
    if let Some(limit) = bound.limit(s0).filter(|l| s1 > *l) {
        let k = (limit - s0) / (s1 - s0);
        now.intimacy = before.intimacy + (now.intimacy - before.intimacy) * k;
        now.tension = before.tension + (now.tension - before.tension) * k;
    }
    for line in [AffinityLine::Bond, AffinityLine::Chemistry] {
        now.cap_line_shift(&before, line);
    }
    Direction::from(&now)
}

/// A line seated at the middle of `tier`, or of the nearest one it may start
/// at: tier 5 has to be earned, −1 is a buffer with no name, and chemistry
/// starts above zero.
fn seated((bond, chem): (i64, i64)) -> Direction {
    let bond = if bond < 0 { -2 } else { bond.clamp(1, 4) as i8 };
    let (bond, chem) = (tier_mid(bond), tier_mid(chem.clamp(1, 4) as i8));
    Direction {
        trust: bond,
        intrigue: bond,
        intimacy: chem,
        tension: chem,
    }
}

/// What a refusal costs the one who asked, in tiers of her own lines.
fn refusal_cost(ask: StatusAsk) -> &'static [AffinityLine] {
    match ask {
        StatusAsk::Confess => &[AffinityLine::Chemistry],
        StatusAsk::Propose => &[AffinityLine::Bond, AffinityLine::Chemistry],
        StatusAsk::PartnerUp | StatusAsk::BreakUp => &[],
    }
}

/// The pair after one meeting (§7.2).
pub fn settle_meeting(before: &Philia, m: &Meeting, ctx: &Context<'_>) -> Settled {
    let mut ctx = ctx.clone();
    let mut from = before.read(ctx.kin);
    if let Some(start) = m.start {
        from = Philia {
            ab: seated(start.ab),
            ba: seated(start.ba),
            relationship: Relationship {
                status: start.status,
                cold_war_since: None,
            },
        }
        .read(ctx.kin);
        // The levels before it belong to where they stood before.
        ctx.a.patience.clear();
        ctx.b.patience.clear();
    }
    let mut after = from;
    let cold = from.relationship.cold_war();
    if let Some((a, b)) = &m.grades {
        for (side, g) in [(Side::A, a), (Side::B, b)] {
            *after.of_mut(side) = graded(
                from.of(side),
                &g.axes,
                ctx.of(side).bound,
                ctx.kin,
                cold,
                ctx.tuning,
            );
        }
    }

    let ask = m
        .ask
        .filter(|a| open_asks(&from, &ctx).contains(&(a.from, a.kind)));
    let settled = ask.and_then(|a| settle(a.kind, from.relationship, a.accepted, ctx.now));
    if let (Some(ask), Some(relationship)) = (ask, settled) {
        after.relationship = relationship;
        if ask.kind == StatusAsk::BreakUp && ask.accepted {
            for side in [Side::A, Side::B] {
                let mut own = after.of(side).affinity();
                own.break_up_chemistry();
                *after.of_mut(side) = Direction::from(&own);
            }
        }
        if !ask.accepted {
            let stood = from.of(ask.from).affinity();
            let mut own = after.of(ask.from).affinity();
            for &line in refusal_cost(ask.kind) {
                own.drop_line_tier(&stood, line, 0.0);
            }
            *after.of_mut(ask.from) = Direction::from(&own);
        }
    }

    // A new status starts the streaks over; otherwise this meeting's levels
    // join them.
    if let Some((a, b)) = m.grades.filter(|_| after.relationship == from.relationship) {
        let levels = |g: Grades, side: Side| -> Vec<i16> {
            std::iter::once(g.patience)
                .chain(ctx.of(side).patience.iter().copied())
                .collect()
        };
        let (a, b) = (levels(a, Side::A), levels(b, Side::B));
        after.relationship.cold_war_since = if cold {
            let over = cold_war_ends(&a, ctx.a.avoidant) && cold_war_ends(&b, ctx.b.avoidant);
            from.relationship.cold_war_since.filter(|_| !over)
        } else {
            (cold_war_starts(&a) || cold_war_starts(&b)).then_some(ctx.now)
        };
    }
    Settled {
        after: after.read(ctx.kin),
        ask_taken: settled.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::affinity::BREAK_UP_CHEMISTRY;
    use RelationshipStatus as S;

    const NEUTRAL: i16 = 2;

    fn side() -> SideContext {
        SideContext {
            bound: ChemBound::Open,
            avoidant: None,
            patience: vec![],
        }
    }

    fn ctx(t: &AffinityTuning) -> Context<'_> {
        Context {
            kin: false,
            a: side(),
            b: side(),
            now: DateTime::from_timestamp(1_790_000_000, 0).unwrap(),
            tuning: t,
        }
    }

    fn axes(trust: i8, intrigue: i8, intimacy: i8, tension: i8) -> AxisGrades {
        AxisGrades {
            trust,
            intrigue,
            intimacy,
            tension,
        }
    }

    fn grades(axes: AxisGrades, patience: i16) -> Grades {
        Grades { axes, patience }
    }

    /// Both sides graded alike.
    fn met(g: AxisGrades) -> Meeting {
        Meeting {
            grades: Some((grades(g, NEUTRAL), grades(g, NEUTRAL))),
            ..Default::default()
        }
    }

    fn patience(a: i16, b: i16) -> Meeting {
        Meeting {
            grades: Some((
                grades(AxisGrades::default(), a),
                grades(AxisGrades::default(), b),
            )),
            ..Default::default()
        }
    }

    fn dir(bond: f64, chem: f64) -> Direction {
        Direction {
            trust: bond,
            intrigue: bond,
            intimacy: chem,
            tension: chem,
        }
    }

    fn pair(ab: Direction, ba: Direction, status: S) -> Philia {
        Philia {
            ab,
            ba,
            relationship: Relationship {
                status,
                cold_war_since: None,
            },
        }
    }

    fn cold(mut p: Philia, c: &Context<'_>) -> Philia {
        p.relationship.cold_war_since = Some(c.now - chrono::Duration::days(3));
        p
    }

    fn bond(d: &Direction) -> f64 {
        d.affinity().bond_score()
    }

    fn chem(d: &Direction) -> f64 {
        d.affinity().chemistry_score()
    }

    fn tiers(d: &Direction) -> (i8, i8) {
        let a = d.affinity();
        (a.bond_tier_signed(), a.chem_tier_signed())
    }

    fn ask(from: Side, kind: StatusAsk, accepted: bool) -> Meeting {
        Meeting {
            ask: Some(Ask {
                from,
                kind,
                accepted,
            }),
            ..met(AxisGrades::default())
        }
    }

    #[test]
    fn a_direction_moves_as_affinity_does() {
        let t = AffinityTuning::default();
        let g = axes(1, 1, 1, 1);
        let mut by_affinity = Affinity::unrecorded();
        let out = grade_turn(
            &by_affinity,
            &g,
            &AffinityDeltas::default(),
            &PendingDeltas::default(),
            1.0,
            &t,
        );
        by_affinity.apply_deltas(&out.committed);
        let after = settle_meeting(&Philia::default(), &met(g), &ctx(&t)).after;
        assert_eq!(after.ab, Direction::from(&by_affinity));
        assert_eq!(after.ba, after.ab);
        assert!(bond(&after.ab) > 0.0 && chem(&after.ab) > 0.0);
    }

    /// The deployment's commit threshold does not hold a meeting back: there
    /// is no pending balance to keep it in.
    #[test]
    fn a_threshold_buffers_nothing() {
        let open = AffinityTuning::default();
        let held = AffinityTuning {
            delta_threshold: 0.5,
            ..AffinityTuning::default()
        };
        let m = met(axes(1, 1, 1, 1));
        assert_eq!(
            settle_meeting(&Philia::default(), &m, &ctx(&held)).after,
            settle_meeting(&Philia::default(), &m, &ctx(&open)).after
        );
    }

    #[test]
    fn twenty_eight_meetings_reach_bond_tier_five() {
        let t = AffinityTuning::default();
        let mut p = Philia::default();
        let mut reached = Vec::new();
        for n in 1..=28 {
            p = settle_meeting(&p, &met(axes(1, 1, 0, 0)), &ctx(&t)).after;
            if tiers(&p.ab).0 as usize > reached.len() + 1 {
                reached.push(n);
            }
        }
        assert_eq!(reached, [2, 6, 13, 28]);
    }

    #[test]
    fn one_round_moves_a_line_one_tier() {
        let t = AffinityTuning::default();
        let p = pair(dir(0.149, 0.0), dir(0.149, 0.0), S::None);
        let up = settle_meeting(&p, &met(axes(4, 4, 0, 0)), &ctx(&t)).after;
        assert_eq!(tiers(&up.ab).0, 2);
        let down = settle_meeting(&p, &met(axes(-4, -4, 0, 0)), &ctx(&t)).after;
        assert_eq!(tiers(&down.ab).0, -1);
    }

    #[test]
    fn kin_have_no_chemistry_and_no_romance() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        c.kin = true;
        for (from, to) in [
            (S::None, S::None),
            (S::Dating, S::None),
            (S::Engaged, S::None),
            (S::Ex, S::None),
            (S::Fwb, S::Partner),
            (S::Situationship, S::Peer),
            (S::Partner, S::Partner),
            (S::Peer, S::Peer),
        ] {
            let p = pair(dir(0.5, 0.95), dir(0.5, 0.95), from);
            assert_eq!(p.read(false), p);
            let after = settle_meeting(&p, &met(axes(1, 1, 4, 4)), &c).after;
            assert_eq!(after.relationship.status, to, "{from:?}");
            assert_eq!(chem(&after.ab), 0.0);
            assert!(bond(&after.ab) > 0.5);
            assert!(
                open_asks(&p, &c)
                    .iter()
                    .all(|(_, k)| matches!(k, StatusAsk::PartnerUp | StatusAsk::BreakUp)),
                "{from:?}"
            );
        }
    }

    #[test]
    fn frozen_chemistry_can_only_fall() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        c.a.bound = ChemBound::Frozen;
        let p = pair(dir(0.2, 0.4), dir(0.2, 0.4), S::None);
        let up = settle_meeting(&p, &met(axes(1, 1, 4, 4)), &c).after;
        assert!((chem(&up.ab) - 0.4).abs() < 1e-9, "{}", chem(&up.ab));
        assert!(chem(&up.ba) > 0.4, "the other side is hers");
        assert!(bond(&up.ab) > 0.2, "bond is never bounded");
        let down = settle_meeting(&p, &met(axes(0, 0, -2, -2)), &c).after;
        assert!(chem(&down.ab) < 0.4);
    }

    #[test]
    fn capped_chemistry_stops_under_tier_five() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        c.a.bound = ChemBound::Capped;
        let p = pair(dir(0.0, 0.89), dir(0.0, 0.89), S::None);
        let up = settle_meeting(&p, &met(axes(0, 0, 4, 4)), &c).after;
        assert_eq!((tiers(&up.ab).1, tiers(&up.ba).1), (4, 5));
        assert!(chem(&up.ab) > 0.89);
        // Already past it: it stays, and does not rise.
        let p = pair(dir(0.0, 0.95), dir(0.0, 0.95), S::None);
        let up = settle_meeting(&p, &met(axes(0, 0, 4, 4)), &c).after;
        assert!((chem(&up.ab) - 0.95).abs() < 1e-9);
    }

    #[test]
    fn bounds_by_status() {
        for (status, bound) in [
            (S::Dating, ChemBound::Frozen),
            (S::Engaged, ChemBound::Frozen),
            (S::Fwb, ChemBound::Capped),
            (S::Situationship, ChemBound::Capped),
            (S::None, ChemBound::Open),
            (S::Partner, ChemBound::Open),
            (S::Peer, ChemBound::Open),
            (S::Ex, ChemBound::Open),
        ] {
            assert_eq!(ChemBound::of(status), bound, "{status:?}");
        }
    }

    /// Each ask's own condition, one step to either side of it.
    #[test]
    fn which_asks_are_open() {
        let t = AffinityTuning::default();
        let c = ctx(&t);
        let kinds = |p: &Philia, c: &Context<'_>| -> Vec<StatusAsk> {
            open_asks(p, c)
                .into_iter()
                .filter(|(s, _)| *s == Side::A)
                .map(|(_, k)| k)
                .collect()
        };
        let at = |b: f64, ch: f64, s: S| pair(dir(b, ch), dir(0.0, 0.0), s);
        use StatusAsk::*;
        assert_eq!(kinds(&at(0.2, 0.36, S::None), &c), [Confess]);
        assert_eq!(kinds(&at(0.2, 0.34, S::None), &c), []);
        assert_eq!(kinds(&at(0.5, 0.4, S::None), &c), [PartnerUp], "bond leads");
        assert_eq!(kinds(&at(0.34, 0.1, S::None), &c), []);
        assert_eq!(kinds(&at(0.2, 0.63, S::Dating), &c), [Propose]);
        assert_eq!(kinds(&at(0.2, 0.61, S::Dating), &c), []);
        assert_eq!(kinds(&at(0.5, 0.0, S::Partner), &c), [], "partners already");

        // A cold war closes the three and opens the last, on her streak.
        let mut tired = c.clone();
        tired.a.patience = vec![1, 1, 1];
        let dating = at(0.2, 0.7, S::Dating);
        assert_eq!(
            kinds(&dating, &tired),
            [Propose],
            "no cold war, no break-up"
        );
        assert_eq!(kinds(&cold(dating, &c), &tired), [BreakUp]);
        assert_eq!(kinds(&cold(dating, &c), &c), []);
    }

    #[test]
    fn an_ask_to_a_bounded_side_is_not_open() {
        let t = AffinityTuning::default();
        let p = pair(dir(0.0, 0.5), dir(0.0, 0.5), S::None);
        assert_eq!(open_asks(&p, &ctx(&t)).len(), 2);
        for (a, b) in [
            (ChemBound::Open, ChemBound::Frozen),
            (ChemBound::Capped, ChemBound::Open),
        ] {
            let mut c = ctx(&t);
            (c.a.bound, c.b.bound) = (a, b);
            assert_eq!(open_asks(&p, &c), [], "{a:?} {b:?}");
            let mut m = met(axes(1, 1, 0, 0));
            m.ask = Some(Ask {
                from: Side::A,
                kind: StatusAsk::Confess,
                accepted: true,
            });
            let s = settle_meeting(&p, &m, &c);
            assert!(!s.ask_taken);
            assert_eq!(s.after.relationship.status, S::None);
            assert!(bond(&s.after.ab) > 0.0, "the grades still land");
            // Partnership is not romance.
            let friends = pair(dir(0.5, 0.0), dir(0.5, 0.0), S::None);
            assert_eq!(open_asks(&friends, &c).len(), 2);
        }
    }

    #[test]
    fn refusals_cost_the_asker_only() {
        let t = AffinityTuning::default();
        let c = ctx(&t);
        // (kind, position, status, tiers of the asker after, status after)
        for (kind, d, status, after, status_after) in [
            (StatusAsk::Confess, dir(0.2, 0.5), S::None, (2, 2), S::None),
            (
                StatusAsk::Propose,
                dir(0.5, 0.7),
                S::Dating,
                (2, 3),
                S::Dating,
            ),
            (
                StatusAsk::PartnerUp,
                dir(0.5, 0.2),
                S::None,
                (3, 2),
                S::Peer,
            ),
        ] {
            let p = pair(d, d, status);
            let s = settle_meeting(&p, &ask(Side::B, kind, false), &c);
            assert!(s.ask_taken, "{kind:?}");
            assert_eq!(tiers(&s.after.ba), after, "{kind:?}");
            assert_eq!(s.after.ab, d, "{kind:?}: the one asked pays nothing");
            assert_eq!(s.after.relationship.status, status_after);

            let yes = settle_meeting(&p, &ask(Side::B, kind, true), &c).after;
            assert_eq!((yes.ab, yes.ba), (d, d), "{kind:?}: a yes costs nothing");
        }
        let p = pair(dir(0.2, 0.5), dir(0.2, 0.5), S::Partner);
        let yes = settle_meeting(&p, &ask(Side::A, StatusAsk::Confess, true), &c);
        assert_eq!(yes.after.relationship.status, S::Fwb);
    }

    #[test]
    fn an_accepted_break_up_lands_both() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        c.a.patience = vec![1, 1, 1];
        let p = cold(pair(dir(0.4, 0.7), dir(0.4, -0.2), S::Dating), &c);
        let s = settle_meeting(&p, &ask(Side::A, StatusAsk::BreakUp, true), &c).after;
        assert_eq!(
            s.relationship,
            Relationship {
                status: S::Ex,
                cold_war_since: None
            }
        );
        assert_eq!(chem(&s.ab), BREAK_UP_CHEMISTRY);
        assert_eq!(chem(&s.ba), -0.2, "a break-up raises nothing");

        let refused = settle_meeting(&p, &ask(Side::A, StatusAsk::BreakUp, false), &c).after;
        assert_eq!(refused, p, "a refused one keeps the cold war");
    }

    #[test]
    fn a_cold_war_starts_from_either_side_and_ends_on_both() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        let p = pair(dir(0.4, 0.0), dir(0.4, 0.0), S::Peer);
        let on = |p: &Philia, a, b, c: &Context<'_>| {
            settle_meeting(p, &patience(a, b), c)
                .after
                .relationship
                .cold_war_since
        };
        c.b.patience = vec![1, 1, 3];
        assert_eq!(on(&p, 3, 1, &c), Some(c.now), "b's third low in a row");
        assert_eq!(on(&p, 1, 2, &c), None);

        let p = cold(p, &c);
        let since = p.relationship.cold_war_since;
        (c.a.patience, c.b.patience) = (vec![2, 2], vec![2, 1]);
        assert_eq!(on(&p, 2, 2, &c), since, "b is one short");
        c.b.patience = vec![2, 2];
        assert_eq!(on(&p, 2, 3, &c), None);
        c.a.avoidant = Some(true);
        assert_eq!(on(&p, 2, 3, &c), since, "an avoidant one takes four");
        c.a.avoidant = Some(false);
        c.a.patience = vec![2, 1];
        assert_eq!(on(&p, 2, 3, &c), None, "an anxious one takes two");
    }

    #[test]
    fn a_cold_war_halves_growth_and_not_loss() {
        let t = AffinityTuning::default();
        let c = ctx(&t);
        let p = pair(dir(0.4, 0.4), dir(0.4, 0.4), S::Peer);
        let moved = |p: &Philia, g| bond(&settle_meeting(p, &met(g), &c).after.ab) - 0.4;
        let (up, down) = (axes(1, 1, 0, 0), axes(-1, -1, 0, 0));
        assert!((moved(&cold(p, &c), up) - moved(&p, up) / 2.0).abs() < 1e-9);
        assert!((moved(&cold(p, &c), down) - moved(&p, down)).abs() < 1e-9);
    }

    #[test]
    fn a_start_seats_the_pair_at_the_middle_of_its_tiers() {
        let t = AffinityTuning::default();
        let mut c = ctx(&t);
        c.a.bound = ChemBound::Frozen;
        c.a.patience = vec![1, 1];
        let before = cold(pair(dir(-0.5, 0.0), dir(0.9, 0.0), S::Peer), &c);
        let start = |ab, ba| Meeting {
            start: Some(Start {
                status: S::Partner,
                ab,
                ba,
            }),
            ..Default::default()
        };
        let s = settle_meeting(&before, &start((3, 2), (-2, 1)), &c).after;
        assert_eq!((tiers(&s.ab), tiers(&s.ba)), ((3, 2), (-2, 1)));
        assert!((bond(&s.ab) - 0.485).abs() < 1e-9 && s.ab.trust == s.ab.intrigue);
        assert_eq!(
            s.relationship,
            Relationship {
                status: S::Partner,
                cold_war_since: None
            }
        );
        // Tier 5 has to be earned, and nothing is between −2 and 1.
        for (given, seated) in [(5, 4), (9, 4), (0, 1), (-1, -2), (-3, -2)] {
            let s = settle_meeting(&before, &start((given, given), (1, 1)), &c).after;
            assert_eq!(tiers(&s.ab), (seated, seated.max(1)), "{given}");
        }
        // With grades in the same entry the seat comes first, and what she
        // felt before it is no streak.
        let m = Meeting {
            grades: patience(1, 2).grades,
            ..start((3, 1), (3, 1))
        };
        let s = settle_meeting(&before, &m, &c).after;
        assert_eq!((tiers(&s.ab).0, s.relationship.cold_war_since), (3, None));
    }
}
