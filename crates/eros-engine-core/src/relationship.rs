// SPDX-License-Identifier: AGPL-3.0-only
//! Relationship status, the composed relation, and the rules that move them
//! (spec 2026-11-23-affinity-50-design.md). Pure functions over the two
//! lines and the judge's patience levels; storage and the turn pipeline live
//! in the store and server crates.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::affinity::{Affinity, AffinityLine};

/// The settled conclusion about the pair, independent of the two lines. The
/// wire keys are the snake_case variant names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipStatus {
    #[default]
    None,
    Dating,
    Partner,
    Peer,
    Fwb,
    Situationship,
    Engaged,
    Ex,
}

impl RelationshipStatus {
    /// Every status, in wire order.
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::Dating,
        Self::Partner,
        Self::Peer,
        Self::Fwb,
        Self::Situationship,
        Self::Engaged,
        Self::Ex,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dating => "dating",
            Self::Partner => "partner",
            Self::Peer => "peer",
            Self::Fwb => "fwb",
            Self::Situationship => "situationship",
            Self::Engaged => "engaged",
            Self::Ex => "ex",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// Whether a break-up can end this status.
    pub fn is_breakable(self) -> bool {
        matches!(
            self,
            Self::Dating | Self::Partner | Self::Fwb | Self::Situationship | Self::Engaged
        )
    }

    /// Gender-neutral Chinese wording, read by the judge line for every
    /// status but `none` and by the prompt's status line for every status
    /// but `dating` and `engaged`, which take gendered nouns.
    pub fn zh(self) -> &'static str {
        match self {
            Self::None => "未确定",
            Self::Dating => "伴侣",
            Self::Partner => "伙伴",
            Self::Peer => "同事",
            Self::Fwb => "床伴",
            Self::Situationship => "同事，私下在交往",
            Self::Engaged => "已订婚",
            Self::Ex => "前任",
        }
    }
}

/// A session's status plus its cold-war flag. `cold_war_since` is the one
/// carrier of the flag: `Some` means a cold war is on, since that instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Relationship {
    pub status: RelationshipStatus,
    pub cold_war_since: Option<DateTime<Utc>>,
}

impl Relationship {
    pub fn cold_war(&self) -> bool {
        self.cold_war_since.is_some()
    }
}

/// The four asks that can change the status. Her three (`Confess`,
/// `PartnerUp`, `BreakUp`) and the user's `Propose` / `BreakUp` share one
/// transition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusAsk {
    Confess,
    PartnerUp,
    Propose,
    BreakUp,
}

impl StatusAsk {
    /// Whether this ask can be made from `status` at all.
    pub fn asked_from(self, status: RelationshipStatus) -> bool {
        use RelationshipStatus as S;
        match self {
            Self::Confess => matches!(status, S::None | S::Ex | S::Partner | S::Peer),
            Self::PartnerUp => matches!(status, S::None | S::Ex | S::Peer),
            Self::Propose => matches!(status, S::Dating | S::Fwb | S::Situationship),
            Self::BreakUp => status.is_breakable(),
        }
    }
}

/// The relationship after `ask` is answered, or `None` when the ask cannot be
/// made from `from.status`. A refused `BreakUp` starts a cold war at `now`
/// unless one is already under way; an accepted one ends it.
pub fn settle(
    ask: StatusAsk,
    from: Relationship,
    accepted: bool,
    now: DateTime<Utc>,
) -> Option<Relationship> {
    use RelationshipStatus as S;
    if !ask.asked_from(from.status) {
        return None;
    }
    let status = match (ask, accepted) {
        (StatusAsk::Confess, true) => match from.status {
            S::Partner => S::Fwb,
            S::Peer => S::Situationship,
            _ => S::Dating,
        },
        (StatusAsk::PartnerUp, true) => S::Partner,
        (StatusAsk::PartnerUp, false) => S::Peer,
        (StatusAsk::Propose, true) => S::Engaged,
        (StatusAsk::BreakUp, true) => {
            return Some(Relationship {
                status: S::Ex,
                cold_war_since: None,
            });
        }
        (StatusAsk::BreakUp, false) => {
            return Some(Relationship {
                status: from.status,
                cold_war_since: from.cold_war_since.or(Some(now)),
            });
        }
        (StatusAsk::Confess | StatusAsk::Propose, false) => from.status,
    };
    Some(Relationship { status, ..from })
}

/// What the pair's two tiers add up to, in words that name no status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComposedRelation {
    pub key: &'static str,
    pub zh: &'static str,
}

/// Rows are bond tiers −3, −2, 1..=5, columns chemistry tiers −2, 1..=5
/// (spec 2026-12-08-affinity-51-design.md §6). Tier −1 is nameless and has no
/// row or column of its own. The cell at bond 1, chemistry 1 is empty: two
/// strangers have no composed relation.
const COMPOSED: [[(&str, &str); 6]; 7] = [
    [
        ("estranged_couple", "怨偶"),
        ("arch_enemies", "宿敌"),
        ("dangerous_rivals", "危情宿敌"),
        ("love_hexed_enemies", "情蛊宿敌"),
        ("tormented_lovers", "孽侣"),
        ("life_and_death_foes", "生死冤家"),
    ],
    [
        ("rift_marred_pair", "嫌怨之交"),
        ("incompatible_company", "话不投机之人"),
        ("bantering_mock_foes", "打情骂俏之人"),
        ("fated_nemeses", "天生克星"),
        ("bickering_sweethearts", "欢喜冤家"),
        ("lifelong_exasperating_loves", "老冤家"),
    ],
    [
        ("one_meeting_grudge", "一面之怨"),
        ("", ""),
        ("flirtatious_stranger", "眉来眼去的人"),
        ("heady_stranger", "让你上头的陌生人"),
        ("fling", "露水情人"),
        ("love_at_first_sight", "一见倾心的人"),
    ],
    [
        ("piqued_friends", "薄怨之友"),
        ("casual_friend", "普通朋友"),
        ("flirtatious_buddy", "暧昧搭子"),
        ("cherished_crush", "心头好"),
        ("fast_burning_lover", "干柴烈火之人"),
        ("dizzying_blind_love", "神魂颠倒之人"),
    ],
    [
        ("resentful_close_friends", "怀怨故交"),
        ("best_buddy", "死党"),
        ("more_than_friends", "友达以上"),
        ("almost_lovers", "恋人未满"),
        ("fond_close_sweetheart", "两情相悦的人"),
        ("inseparable", "难分难舍的人"),
    ],
    [
        ("brooding_confidants", "耿耿于怀的知己"),
        ("kindred_spirit", "知音"),
        ("knowing_confidant", "心照不宣的知己"),
        ("smitten_confidant", "暗生情愫的知己"),
        ("heart_lover", "知心爱人"),
        ("beloved", "挚爱"),
    ],
    [
        ("aching_kindred_souls", "意难平的灵魂至交"),
        ("lifelong_kindred_spirit", "莫逆之交"),
        ("stirred_kindred", "动了心的灵魂之交"),
        ("platonic_love", "柏拉图式的爱人"),
        ("destined_lover", "灵犀恋人"),
        ("destined", "命中注定的人"),
    ],
];

/// The composed relation for a pair of signed tiers. Tier −1 (and `0`) reads
/// as tier 1; out-of-range tiers clamp to each line's ends. `None` only at
/// bond 1, chemistry 1.
pub fn composed_relation(bond_tier: i8, chem_tier: i8) -> Option<ComposedRelation> {
    let row = match bond_tier {
        ..=-3 => 0,
        -2 => 1,
        b => b.clamp(1, 5) as usize + 1,
    };
    let col = match chem_tier {
        ..=-2 => 0,
        c => c.clamp(1, 5) as usize,
    };
    let (key, zh) = COMPOSED[row][col];
    (!key.is_empty()).then_some(ComposedRelation { key, zh })
}

/// The ex relations: what the pair's two tiers add up to while the status is
/// `ex` (spec
/// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
/// §3.1). Rows are the signed bond tier in three bands (−3 and −2; −1, 1 and
/// 2; 3..=5), columns the signed chemistry tier in four (−2; −1 and 1; 2 and
/// 3; 4 and 5). Every cell has a name.
const EX_RELATIONS: [[(&str, &str); 4]; 3] = [
    [
        ("severed_ex", "恩断义绝之人"),
        ("estranged_ex", "形同陌路之人"),
        ("ill_fated_ex", "孽缘未了之人"),
        ("love_hate_ex", "相爱相杀的旧人"),
    ],
    [
        ("bitter_ex", "不欢而散的旧人"),
        ("parted_ex", "一别两宽的故人"),
        ("lingering_ex", "藕断丝连的旧人"),
        ("rekindled_ex", "旧情复燃的人"),
    ],
    [
        ("entangled_ex", "剪不断理还乱的故人"),
        ("amicable_ex", "好聚好散的老友"),
        ("tender_ex", "余情未了的故人"),
        ("mending_ex", "只差破镜重圆的人"),
    ],
];

/// The ex relation for a pair of signed tiers. Tier −1 (and `0`) reads as
/// tier 1; out-of-range tiers clamp to each line's ends.
pub fn ex_relation(bond_tier: i8, chem_tier: i8) -> ComposedRelation {
    let row = match bond_tier {
        ..=-2 => 0,
        -1..=2 => 1,
        _ => 2,
    };
    let col = match chem_tier {
        ..=-2 => 0,
        -1..=1 => 1,
        2..=3 => 2,
        _ => 3,
    };
    let (key, zh) = EX_RELATIONS[row][col];
    ComposedRelation { key, zh }
}

/// The name of the pair's relation at `status`: the ex relation while the
/// status is `ex`, the composed relation at every other status.
pub fn relation_name(
    status: RelationshipStatus,
    bond_tier: i8,
    chem_tier: i8,
) -> Option<ComposedRelation> {
    match status {
        RelationshipStatus::Ex => Some(ex_relation(bond_tier, chem_tier)),
        _ => composed_relation(bond_tier, chem_tier),
    }
}

/// The line with the higher tier leads; on equal tiers the higher score does,
/// and an exact tie is bond's.
pub fn leading_line(a: &Affinity) -> AffinityLine {
    let (bond, chem) = (a.bond_tier(), a.chem_tier());
    if chem > bond || (chem == bond && a.chemistry_score() > a.bond_score()) {
        AffinityLine::Chemistry
    } else {
        AffinityLine::Bond
    }
}

/// The judge's lowest patience level (`patience_grade` runs 1..=3).
pub const LOWEST_PATIENCE: i16 = 1;

/// Streak length that starts and ends a cold war and grounds a her-side
/// break-up.
const STREAK: usize = 3;
/// The newest judged turns the patience rules read, the widest of their
/// windows: a cold war also starts on five lowest levels among this many.
pub const COLD_WAR_WINDOW: usize = 7;
const RECENT_LOWEST: usize = 5;

fn newest_streak_all(levels: &[i16], pred: impl Fn(i16) -> bool) -> bool {
    levels.len() >= STREAK && levels[..STREAK].iter().all(|&l| pred(l))
}

/// A cold war starts: the newest three levels are all the lowest, or at least
/// five of the newest seven are. `levels` are the judge's patience levels
/// since the streak anchor, newest first.
pub fn cold_war_starts(levels: &[i16]) -> bool {
    newest_streak_all(levels, |l| l == LOWEST_PATIENCE)
        || levels
            .iter()
            .take(COLD_WAR_WINDOW)
            .filter(|&&l| l == LOWEST_PATIENCE)
            .count()
            >= RECENT_LOWEST
}

/// How many of the newest judged turns must all qualify before she confesses
/// or offers a partnership, by `art_metadata.avoidant` (spec 2026-12-09-card-v1-6-1-design.md
/// §4.2): five for an avoidant persona (`Some(true)`), two for an anxious one
/// (`Some(false)`), three for a secure one (`None`).
pub fn status_ask_streak(avoidant: Option<bool>) -> usize {
    match avoidant {
        Some(true) => 5,
        None => STREAK,
        Some(false) => 2,
    }
}

/// How many warm turns among the newest eight she proposes on, by
/// `art_metadata.avoidant` (§4.2): seven, five or three.
pub fn propose_hits(avoidant: Option<bool>) -> usize {
    match avoidant {
        Some(true) => 7,
        None => 5,
        Some(false) => 3,
    }
}

/// How many of the newest levels must all be above the lowest for a cold war
/// to end, by `art_metadata.avoidant` (§4.3): four, three or two.
pub fn cold_war_end_streak(avoidant: Option<bool>) -> usize {
    match avoidant {
        Some(true) => 4,
        None => STREAK,
        Some(false) => 2,
    }
}

/// A cold war ends: the newest [`cold_war_end_streak`] levels are all above
/// the lowest.
pub fn cold_war_ends(levels: &[i16], avoidant: Option<bool>) -> bool {
    levels
        .get(..cold_war_end_streak(avoidant))
        .is_some_and(|newest| newest.iter().all(|&l| l > LOWEST_PATIENCE))
}

/// She asks to break up: the newest three levels are all the lowest.
pub fn wants_break_up(levels: &[i16]) -> bool {
    newest_streak_all(levels, |l| l == LOWEST_PATIENCE)
}

/// Whether her `sleep` ask means sex rather than falling asleep side by side:
/// a couple's status always does, a bare partner's only at chemistry tier 4+.
pub fn sleep_ask_is_sex(status: RelationshipStatus, chem_tier: u8) -> bool {
    use RelationshipStatus as S;
    match status {
        S::Dating | S::Engaged | S::Fwb | S::Situationship => true,
        S::Partner => chem_tier >= 4,
        S::None | S::Peer | S::Ex => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::affinity::{Affinity, AffinityLine};
    use chrono::Utc;

    #[test]
    fn status_keys_round_trip_and_breakable_set() {
        let keys = [
            "none",
            "dating",
            "partner",
            "peer",
            "fwb",
            "situationship",
            "engaged",
            "ex",
        ];
        for (s, k) in RelationshipStatus::ALL.into_iter().zip(keys) {
            assert_eq!(s.as_str(), k);
            assert_eq!(RelationshipStatus::parse(k), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), serde_json::json!(k));
        }
        assert_eq!(RelationshipStatus::parse("married"), Option::None);
        use RelationshipStatus::*;
        let breakable: Vec<_> = RelationshipStatus::ALL
            .into_iter()
            .filter(|s| s.is_breakable())
            .collect();
        assert_eq!(breakable, [Dating, Partner, Fwb, Situationship, Engaged]);
    }

    #[test]
    fn settle_follows_the_transition_table() {
        use RelationshipStatus::*;
        let now = Utc::now();
        let at = |status| Relationship {
            status,
            cold_war_since: Option::None,
        };
        let to = |ask, from, ok| settle(ask, at(from), ok, now).map(|r| r.status);
        // confess
        for (from, won) in [
            (None, Dating),
            (Ex, Dating),
            (Partner, Fwb),
            (Peer, Situationship),
        ] {
            assert_eq!(to(StatusAsk::Confess, from, true), Some(won), "{from:?}");
            assert_eq!(to(StatusAsk::Confess, from, false), Some(from), "{from:?}");
        }
        for from in [Dating, Fwb, Situationship, Engaged] {
            assert_eq!(to(StatusAsk::Confess, from, true), Option::None, "{from:?}");
        }
        // partner_up
        for from in [None, Ex, Peer] {
            assert_eq!(to(StatusAsk::PartnerUp, from, true), Some(Partner));
            assert_eq!(to(StatusAsk::PartnerUp, from, false), Some(Peer));
        }
        for from in [Partner, Dating, Fwb, Situationship, Engaged] {
            assert_eq!(
                to(StatusAsk::PartnerUp, from, true),
                Option::None,
                "{from:?}"
            );
        }
        // propose
        for from in [Dating, Fwb, Situationship] {
            assert_eq!(to(StatusAsk::Propose, from, true), Some(Engaged));
            assert_eq!(to(StatusAsk::Propose, from, false), Some(from));
        }
        for from in [None, Partner, Peer, Engaged, Ex] {
            assert_eq!(to(StatusAsk::Propose, from, true), Option::None, "{from:?}");
        }
        // break_up
        for from in [Dating, Partner, Fwb, Situationship, Engaged] {
            let accepted = settle(
                StatusAsk::BreakUp,
                Relationship {
                    status: from,
                    cold_war_since: Some(now),
                },
                true,
                now,
            )
            .unwrap();
            assert_eq!(
                accepted,
                Relationship {
                    status: Ex,
                    cold_war_since: Option::None
                },
                "an accept ends the cold war"
            );
            let refused = settle(StatusAsk::BreakUp, at(from), false, now).unwrap();
            assert_eq!(
                refused,
                Relationship {
                    status: from,
                    cold_war_since: Some(now)
                }
            );
        }
        let earlier = now - chrono::Duration::hours(5);
        let kept = settle(
            StatusAsk::BreakUp,
            Relationship {
                status: Dating,
                cold_war_since: Some(earlier),
            },
            false,
            now,
        )
        .unwrap();
        assert_eq!(
            kept.cold_war_since,
            Some(earlier),
            "a cold war under way keeps its start"
        );
        for from in [None, Peer, Ex] {
            assert_eq!(to(StatusAsk::BreakUp, from, true), Option::None, "{from:?}");
        }
    }

    #[test]
    fn composed_relation_names_forty_one_cells_and_folds_tier_minus_one() {
        let bonds = [-3i8, -2, 1, 2, 3, 4, 5];
        let chems = [-2i8, 1, 2, 3, 4, 5];
        let mut keys = std::collections::HashSet::new();
        for b in bonds {
            for c in chems {
                if (b, c) == (1, 1) {
                    assert_eq!(composed_relation(b, c), None);
                    continue;
                }
                let r = composed_relation(b, c).unwrap();
                assert!(keys.insert(r.key), "duplicate key {}", r.key);
                for word in [
                    "伴侣",
                    "伙伴",
                    "同事",
                    "前任",
                    "未婚",
                    "床伴",
                    "好朋友",
                    "快被磨光耐心的朋友",
                    "没什么交情的人",
                    "死对头",
                ] {
                    assert!(!r.zh.contains(word), "{} uses a reserved word", r.zh);
                }
            }
        }
        assert_eq!(keys.len(), 41);
        for b in bonds {
            assert_eq!(composed_relation(b, -1), composed_relation(b, 1));
        }
        for c in chems {
            assert_eq!(composed_relation(-1, c), composed_relation(1, c));
        }
    }

    #[test]
    fn composed_relation_spot_checks() {
        let cell = |b: i8, c: i8| {
            let r = composed_relation(b, c).unwrap();
            (r.key, r.zh)
        };
        assert_eq!(cell(3, 2), ("more_than_friends", "友达以上"));
        assert_eq!(cell(4, 4), ("heart_lover", "知心爱人"));
        assert_eq!(cell(5, 5), ("destined", "命中注定的人"));
        assert_eq!(cell(2, 1).1, "普通朋友");
        // Spec 2026-12-08-affinity-51-design.md §6.4: each new row and column.
        assert_eq!(cell(-3, -2), ("estranged_couple", "怨偶"));
        assert_eq!(cell(-3, 1), ("arch_enemies", "宿敌"));
        assert_eq!(cell(-3, 5), ("life_and_death_foes", "生死冤家"));
        assert_eq!(cell(-2, 1), ("incompatible_company", "话不投机之人"));
        assert_eq!(cell(-2, 4), ("bickering_sweethearts", "欢喜冤家"));
        assert_eq!(cell(1, -2), ("one_meeting_grudge", "一面之怨"));
        assert_eq!(cell(5, -2), ("aching_kindred_souls", "意难平的灵魂至交"));
        // Out of range clamps to each line's ends.
        assert_eq!(cell(-9, -9), cell(-3, -2));
        assert_eq!(cell(9, 9), cell(5, 5));
        assert_eq!(cell(-3, -3), cell(-3, -2));
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md §3.1.
    #[test]
    fn ex_relation_names_twelve_cells_and_folds_tier_minus_one() {
        type Row = [(&'static str, &'static str); 4];
        let table: [(&[i8], Row); 3] = [
            (
                &[-3, -2],
                [
                    ("severed_ex", "恩断义绝之人"),
                    ("estranged_ex", "形同陌路之人"),
                    ("ill_fated_ex", "孽缘未了之人"),
                    ("love_hate_ex", "相爱相杀的旧人"),
                ],
            ),
            (
                &[-1, 1, 2],
                [
                    ("bitter_ex", "不欢而散的旧人"),
                    ("parted_ex", "一别两宽的故人"),
                    ("lingering_ex", "藕断丝连的旧人"),
                    ("rekindled_ex", "旧情复燃的人"),
                ],
            ),
            (
                &[3, 4, 5],
                [
                    ("entangled_ex", "剪不断理还乱的故人"),
                    ("amicable_ex", "好聚好散的老友"),
                    ("tender_ex", "余情未了的故人"),
                    ("mending_ex", "只差破镜重圆的人"),
                ],
            ),
        ];
        let chem_bands: [&[i8]; 4] = [&[-2], &[-1, 1], &[2, 3], &[4, 5]];
        let mut keys = std::collections::HashSet::new();
        for (bonds, row) in table {
            for (chems, (key, zh)) in chem_bands.into_iter().zip(row) {
                assert!(keys.insert(key), "duplicate key {key}");
                for word in ["伴侣", "伙伴", "同事", "前任", "未婚", "床伴"] {
                    assert!(!zh.contains(word), "{zh} uses a status word");
                }
                for &b in bonds {
                    for &c in chems {
                        let r = ex_relation(b, c);
                        assert_eq!((r.key, r.zh), (key, zh), "bond {b}, chemistry {c}");
                    }
                }
            }
        }
        assert_eq!(keys.len(), 12);
        for b in [-3i8, -2, 1, 2, 3, 4, 5] {
            assert_eq!(ex_relation(b, -1), ex_relation(b, 1));
        }
        for c in [-2i8, 1, 2, 3, 4, 5] {
            assert_eq!(ex_relation(-1, c), ex_relation(1, c));
        }
        // `0` reads as tier 1; out of range clamps to each line's ends.
        assert_eq!(ex_relation(0, 0), ex_relation(1, 1));
        assert_eq!(ex_relation(-9, -9), ex_relation(-3, -2));
        assert_eq!(ex_relation(9, 9), ex_relation(5, 5));
    }

    #[test]
    fn relation_name_reads_the_ex_table_only_at_ex() {
        let tiers = [-3i8, -2, -1, 1, 2, 3, 4, 5];
        for status in RelationshipStatus::ALL {
            for b in tiers {
                for c in tiers {
                    let named = relation_name(status, b, c);
                    if status == RelationshipStatus::Ex {
                        assert_eq!(named, Some(ex_relation(b, c)), "{b}, {c}");
                    } else {
                        assert_eq!(named, composed_relation(b, c), "{status:?} {b}, {c}");
                    }
                }
            }
        }
        // Two strangers have no composed relation; two exes have a name.
        assert_eq!(
            relation_name(RelationshipStatus::Ex, 1, 1).map(|r| r.key),
            Some("parted_ex")
        );
        assert_eq!(relation_name(RelationshipStatus::None, 1, 1), Option::None);
    }

    #[test]
    fn the_higher_tier_leads_and_a_tie_goes_to_the_higher_score() {
        // bond (trust+intrigue)/2, chemistry (intimacy+tension)/2
        let a = |trust: f64, intimacy: f64| {
            let mut x = Affinity::unrecorded();
            x.trust = trust;
            x.intrigue = trust;
            x.intimacy = intimacy;
            x.tension = intimacy;
            x
        };
        assert_eq!(leading_line(&a(0.40, 0.70)), AffinityLine::Chemistry); // 3 vs 4
        assert_eq!(leading_line(&a(0.70, 0.40)), AffinityLine::Bond);
        assert_eq!(leading_line(&a(0.40, 0.45)), AffinityLine::Chemistry); // both tier 3
        assert_eq!(leading_line(&a(0.45, 0.40)), AffinityLine::Bond);
        assert_eq!(
            leading_line(&a(0.40, 0.40)),
            AffinityLine::Bond,
            "an exact tie is bond's"
        );
    }

    #[test]
    fn patience_streaks() {
        // newest first
        assert!(cold_war_starts(&[1, 1, 1]));
        assert!(!cold_war_starts(&[1, 1]));
        assert!(!cold_war_starts(&[1, 1, 2, 1]));
        assert!(cold_war_starts(&[1, 2, 1, 1, 2, 1, 1]), "five of seven");
        assert!(!cold_war_starts(&[1, 2, 1, 1, 2, 1, 2]), "four of seven");
        assert!(
            !cold_war_starts(&[2, 1, 1, 1, 1, 2, 2, 1]),
            "only the newest seven count"
        );
        assert!(cold_war_ends(&[2, 3, 2], None));
        assert!(!cold_war_ends(&[2, 3], None));
        assert!(!cold_war_ends(&[2, 1, 2], None));
        assert!(wants_break_up(&[1, 1, 1, 3]));
        assert!(!wants_break_up(&[1, 1]));
    }

    /// Spec 2026-12-09-card-v1-6-1-design.md §4.2, §4.3.
    #[test]
    fn attachment_sets_the_three_counts() {
        let (avoidant, secure, anxious) = (Some(true), None, Some(false));
        assert_eq!(
            [avoidant, secure, anxious].map(status_ask_streak),
            [5, 3, 2]
        );
        assert_eq!([avoidant, secure, anxious].map(propose_hits), [7, 5, 3]);
        assert_eq!(
            [avoidant, secure, anxious].map(cold_war_end_streak),
            [4, 3, 2]
        );
    }

    #[test]
    fn a_cold_war_ends_sooner_for_the_anxious_and_later_for_the_avoidant() {
        let (avoidant, anxious) = (Some(true), Some(false));
        assert!(cold_war_ends(&[2, 3], anxious));
        assert!(cold_war_ends(&[2, 3, 1], anxious), "only the newest two");
        assert!(!cold_war_ends(&[2], anxious));
        assert!(!cold_war_ends(&[2, 1], anxious));
        assert!(!cold_war_ends(&[2, 3, 2], avoidant));
        assert!(cold_war_ends(&[2, 3, 2, 2], avoidant));
        assert!(!cold_war_ends(&[2, 3, 2, 1], avoidant));
        assert!(!cold_war_ends(&[], avoidant));
    }

    #[test]
    fn her_sleep_ask_is_sex_for_couples_and_close_partners() {
        use RelationshipStatus::*;
        for s in [Dating, Engaged, Fwb, Situationship] {
            assert!(sleep_ask_is_sex(s, 3), "{s:?}");
        }
        assert!(!sleep_ask_is_sex(Partner, 3));
        assert!(sleep_ask_is_sex(Partner, 4));
        for s in [None, Peer, Ex] {
            assert!(!sleep_ask_is_sex(s, 5), "{s:?}");
        }
    }
}
