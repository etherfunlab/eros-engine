// SPDX-License-Identifier: AGPL-3.0-only
//! The domains a memory about the user is labelled with, and what each decides.

/// What a memory is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    Romance,
    Everyday,
    Limit,
    Circumstance,
    Health,
    Other,
}

/// Labels of the subjects memory does not keep: a row carrying one is dropped.
pub const DROPPED_LABELS: [&str; 7] = [
    "sexuality",
    "kink",
    "politics",
    "religion",
    "ideology",
    "friendship",
    "personality",
];

impl Domain {
    pub const ALL: [Domain; 6] = [
        Domain::Romance,
        Domain::Everyday,
        Domain::Limit,
        Domain::Circumstance,
        Domain::Health,
        Domain::Other,
    ];

    pub fn as_str(self) -> &'static str {
        self.labels()[0]
    }

    /// Every label [`normalise`] reads as this domain by name, the domain's
    /// own name first.
    pub fn labels(self) -> &'static [&'static str] {
        match self {
            Domain::Romance => &["romance"],
            Domain::Everyday => &[
                "everyday",
                "lifestyle",
                "hobby",
                "communication",
                "technology",
            ],
            Domain::Limit => &["limit"],
            Domain::Circumstance => &[
                "circumstance",
                "career",
                "education",
                "finance",
                "family",
                "basic_profile",
                "location_culture",
            ],
            Domain::Health => &["health", "mental_health"],
            Domain::Other => &["other"],
        }
    }

    /// Whether the memory belongs to one relationship rather than to every
    /// persona of the user.
    pub fn is_private(self) -> bool {
        matches!(self, Domain::Circumstance | Domain::Health)
    }

    pub fn is_pinned(self) -> bool {
        matches!(self, Domain::Limit | Domain::Circumstance | Domain::Health)
    }
}

/// The stored labels a list of recallable domains admits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallFilter {
    /// Every label of every listed domain.
    pub named: Vec<&'static str>,
    /// `other` is listed: a row with no label, or with one that is neither a
    /// domain's nor a dropped one, is admitted.
    pub unlabelled: bool,
}

/// The filter of `domains` (spec 2026-12-26-v3-3-2-recall-domains-view-rotation-
/// scan-basis-and-no-contraception-design.md §5.1).
pub fn recall_filter(domains: &[Domain]) -> RecallFilter {
    RecallFilter {
        named: domains.iter().flat_map(|d| d.labels()).copied().collect(),
        unlabelled: domains.contains(&Domain::Other),
    }
}

/// Every label of every domain, then [`DROPPED_LABELS`].
pub fn known_labels() -> Vec<&'static str> {
    Domain::ALL
        .into_iter()
        .flat_map(Domain::labels)
        .copied()
        .chain(DROPPED_LABELS)
        .collect()
}

/// A label without its ASCII whitespace padding, lowercased. The SQL that
/// compares stored labels trims the same six characters.
fn canonical(label: &str) -> String {
    label
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{0B}')
        .to_ascii_lowercase()
}

/// The domain of a label, or `None` for one of [`DROPPED_LABELS`]. A label no
/// domain claims is [`Domain::Other`].
pub fn normalise(label: &str) -> Option<Domain> {
    let label = canonical(label);
    if DROPPED_LABELS.contains(&label.as_str()) {
        return None;
    }
    let domain = Domain::ALL
        .into_iter()
        .find(|d| d.labels().contains(&label.as_str()));
    Some(domain.unwrap_or(Domain::Other))
}

/// The name a stored label is listed under. A dropped label keeps its own.
pub fn listed(stored: Option<&str>) -> String {
    let Some(label) = stored else {
        return Domain::Other.as_str().to_string();
    };
    match normalise(label) {
        Some(domain) => domain.as_str().to_string(),
        None => canonical(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CIRCUMSTANCE: [&str; 7] = [
        "circumstance",
        "career",
        "education",
        "finance",
        "family",
        "basic_profile",
        "location_culture",
    ];
    const HEALTH: [&str; 2] = ["health", "mental_health"];
    const EVERYDAY: [&str; 5] = [
        "everyday",
        "lifestyle",
        "hobby",
        "communication",
        "technology",
    ];

    #[test]
    fn the_six_domains_have_their_names() {
        assert_eq!(
            Domain::ALL.map(Domain::as_str),
            [
                "romance",
                "everyday",
                "limit",
                "circumstance",
                "health",
                "other"
            ]
        );
    }

    #[test]
    fn the_map_reads_every_label_of_the_design() {
        use Domain::*;

        assert_eq!(normalise("romance"), Some(Romance));
        assert_eq!(normalise("everyday"), Some(Everyday));
        assert_eq!(normalise("limit"), Some(Limit));
        assert_eq!(normalise("circumstance"), Some(Circumstance));
        assert_eq!(normalise("health"), Some(Health));
        assert_eq!(normalise("other"), Some(Other));

        assert_eq!(normalise("career"), Some(Circumstance));
        assert_eq!(normalise("education"), Some(Circumstance));
        assert_eq!(normalise("finance"), Some(Circumstance));
        assert_eq!(normalise("family"), Some(Circumstance));
        assert_eq!(normalise("basic_profile"), Some(Circumstance));
        assert_eq!(normalise("location_culture"), Some(Circumstance));
        assert_eq!(normalise("mental_health"), Some(Health));
        assert_eq!(normalise("lifestyle"), Some(Everyday));
        assert_eq!(normalise("hobby"), Some(Everyday));
        assert_eq!(normalise("communication"), Some(Everyday));
        assert_eq!(normalise("technology"), Some(Everyday));

        assert_eq!(normalise("sexuality"), None);
        assert_eq!(normalise("kink"), None);
        assert_eq!(normalise("politics"), None);
        assert_eq!(normalise("religion"), None);
        assert_eq!(normalise("ideology"), None);
        assert_eq!(normalise("friendship"), None);
        assert_eq!(normalise("personality"), None);

        assert_eq!(normalise("weather"), Some(Other));
        assert_eq!(normalise(""), Some(Other));

        assert_eq!(normalise(" Career "), Some(Circumstance));
        assert_eq!(normalise("KINK"), None);
    }

    #[test]
    fn a_label_padded_with_non_ascii_space_is_an_unknown_label() {
        assert_eq!(normalise("\u{00a0}health\u{00a0}"), Some(Domain::Other));
        assert_eq!(normalise("\u{212A}INK"), Some(Domain::Other));
        assert_eq!(
            normalise(" \t\n\u{0B}\u{0C}\rHealth "),
            Some(Domain::Health)
        );
    }

    #[test]
    fn a_domains_labels_normalise_to_it() {
        for domain in Domain::ALL {
            assert_eq!(domain.labels()[0], domain.as_str());
            for label in domain.labels() {
                assert_eq!(normalise(label), Some(domain), "{label}");
                assert!(!DROPPED_LABELS.contains(label), "{label}");
                let owners = Domain::ALL
                    .iter()
                    .filter(|d| d.labels().contains(label))
                    .count();
                assert_eq!(owners, 1, "{label}");
            }
        }
        assert_eq!(Domain::Circumstance.labels(), CIRCUMSTANCE);
        assert_eq!(Domain::Health.labels(), HEALTH);
        assert_eq!(Domain::Everyday.labels(), EVERYDAY);
        assert_eq!(Domain::Romance.labels(), ["romance"]);
        assert_eq!(Domain::Limit.labels(), ["limit"]);
        assert_eq!(Domain::Other.labels(), ["other"]);
    }

    #[test]
    fn private_and_pinned_domains() {
        use Domain::*;

        let private: Vec<_> = Domain::ALL.into_iter().filter(|d| d.is_private()).collect();
        assert_eq!(private, [Circumstance, Health]);
        let pinned: Vec<_> = Domain::ALL.into_iter().filter(|d| d.is_pinned()).collect();
        assert_eq!(pinned, [Limit, Circumstance, Health]);
    }

    #[test]
    fn no_memory_domain_is_an_insight_category_and_the_reverse() {
        let insight_categories = crate::views::Category::ALL.map(crate::views::Category::as_str);
        for domain in Domain::ALL {
            assert!(!insight_categories.contains(&domain.as_str()));
        }
        for category in insight_categories {
            assert!(
                matches!(normalise(category), None | Some(Domain::Other)),
                "{category}"
            );
        }
    }

    #[test]
    fn listed_reads_a_stored_label_through_the_map() {
        assert_eq!(listed(Some("career")), "circumstance");
        assert_eq!(listed(Some(" Kink ")), "kink");
        assert_eq!(listed(Some("weather")), "other");
        assert_eq!(listed(None), "other");
        assert_eq!(listed(Some("limit")), "limit");
    }

    #[test]
    fn a_recall_filter_names_the_labels_of_its_domains() {
        use Domain::*;
        assert_eq!(
            recall_filter(&[Everyday]),
            RecallFilter {
                named: EVERYDAY.to_vec(),
                unlabelled: false
            }
        );
        assert_eq!(
            recall_filter(&[Romance, Other]),
            RecallFilter {
                named: vec!["romance", "other"],
                unlabelled: true
            }
        );
        assert_eq!(
            recall_filter(&[]),
            RecallFilter {
                named: vec![],
                unlabelled: false
            }
        );
    }

    #[test]
    fn the_known_labels_are_every_domains_and_the_dropped_ones() {
        let known = known_labels();
        for domain in Domain::ALL {
            for label in domain.labels() {
                assert!(known.contains(label), "{label}");
            }
        }
        for label in DROPPED_LABELS {
            assert!(known.contains(&label), "{label}");
        }
        assert_eq!(known.len(), 17 + 7);
    }
}
