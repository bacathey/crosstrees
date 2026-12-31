//! Planning-pipeline sizing (ADR 0033): the T-shirt scale, poker numbers
//! and the consensus rule for a proposer/adversarial voter pair. Pure logic,
//! no IO — the store persists votes, the shell launches the runs.
//!
//! The consensus rule is deliberately conservative: the adversarial voter is
//! the check on the proposer, so when the two votes land within one ordinal
//! step (on either scale) the **adversarial vote wins**; a larger spread
//! flags the card for discussion instead of silently averaging.

/// The T-shirt scale, smallest first.
pub const TSHIRT_SCALE: [&str; 5] = ["xs", "s", "m", "l", "xl"];

/// The poker scale: Fibonacci, smallest first.
pub const POKER_SCALE: [i64; 7] = [1, 2, 3, 5, 8, 13, 21];

/// Votes per voter role — the pipeline runs exactly a proposer and an
/// adversarial voter (ADR 0033).
pub const VOTER_ROLES: [&str; 2] = ["proposer", "adversarial"];

/// Ordinal index of a T-shirt label (`xs` → 0 … `xl` → 4), or None.
pub fn tshirt_index(label: &str) -> Option<usize> {
    TSHIRT_SCALE
        .iter()
        .position(|s| *s == label.trim().to_lowercase())
}

/// Ordinal index of a poker number, or None.
pub fn poker_index(points: i64) -> Option<usize> {
    POKER_SCALE.iter().position(|p| *p == points)
}

/// One recorded vote (mirrors the store's `sizing_votes` row shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizingVote {
    /// `proposer` or `adversarial`.
    pub voter_role: String,
    /// Model identifier that cast the vote (attribution only).
    pub voter_model: String,
    /// T-shirt label (`xs`…`xl`).
    pub tshirt_size: String,
    /// Poker number (Fibonacci).
    pub poker_points: i64,
    /// The voter's rationale.
    pub rationale: String,
}

/// Validate a vote's values against the scales; the role is checked by the
/// caller (it comes from the store's CHECK constraint too).
pub fn valid_vote(tshirt: &str, points: i64) -> bool {
    tshirt_index(tshirt).is_some() && poker_index(points).is_some()
}

/// The consensus outcome for a set of votes on one card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consensus {
    /// Not enough votes yet to decide (fewer than both roles voted).
    Incomplete,
    /// Both votes landed within one ordinal step: the adversarial vote is
    /// adopted as the card's final size.
    Adopted {
        /// The adversarial T-shirt label.
        tshirt_size: String,
        /// The adversarial poker number.
        poker_points: i64,
        /// How far apart the two votes were, in ordinal steps (0 = identical).
        spread_steps: usize,
    },
    /// Both votes landed but spread beyond one step: the card is flagged for
    /// discussion (operator/coordinator), nothing is adopted automatically.
    Disputed {
        /// Largest ordinal spread across the two scales.
        spread_steps: usize,
    },
}

/// Apply the consensus rule to a card's votes. Only the newest vote per role
/// counts (a re-vote supersedes), which is why the shell feeds votes in
/// insertion order and this takes the last of each role.
pub fn consensus(votes: &[SizingVote]) -> Consensus {
    let mut proposer: Option<&SizingVote> = None;
    let mut adversarial: Option<&SizingVote> = None;
    for v in votes {
        match v.voter_role.as_str() {
            "proposer" => proposer = Some(v),
            "adversarial" => adversarial = Some(v),
            _ => {}
        }
    }
    let (Some(p), Some(a)) = (proposer, adversarial) else {
        return Consensus::Incomplete;
    };
    let spread = spread_steps(p, a);
    if spread <= 1 {
        Consensus::Adopted {
            tshirt_size: a.tshirt_size.clone(),
            poker_points: a.poker_points,
            spread_steps: spread,
        }
    } else {
        Consensus::Disputed {
            spread_steps: spread,
        }
    }
}

/// Largest ordinal spread between two votes across both scales. Unparseable
/// values count as a full-scale spread (fail toward discussion).
pub fn spread_steps(a: &SizingVote, b: &SizingVote) -> usize {
    let t = match (tshirt_index(&a.tshirt_size), tshirt_index(&b.tshirt_size)) {
        (Some(x), Some(y)) => x.abs_diff(y),
        _ => TSHIRT_SCALE.len() - 1,
    };
    let p = match (poker_index(a.poker_points), poker_index(b.poker_points)) {
        (Some(x), Some(y)) => x.abs_diff(y),
        _ => POKER_SCALE.len() - 1,
    };
    t.max(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vote(role: &str, tshirt: &str, points: i64) -> SizingVote {
        SizingVote {
            voter_role: role.into(),
            voter_model: "test-model".into(),
            tshirt_size: tshirt.into(),
            poker_points: points,
            rationale: String::new(),
        }
    }

    #[test]
    fn scales_are_ordinal() {
        assert_eq!(tshirt_index("xs"), Some(0));
        assert_eq!(tshirt_index("XL"), Some(4));
        assert_eq!(tshirt_index("xxl"), None);
        assert_eq!(poker_index(5), Some(3));
        assert_eq!(poker_index(4), None);
        assert!(valid_vote("m", 5));
        assert!(!valid_vote("m", 4));
        assert!(!valid_vote("huge", 5));
    }

    #[test]
    fn incomplete_until_both_roles_voted() {
        assert_eq!(consensus(&[]), Consensus::Incomplete);
        assert_eq!(
            consensus(&[vote("proposer", "m", 5)]),
            Consensus::Incomplete
        );
    }

    #[test]
    fn adjacent_votes_adopt_the_adversarial_vote() {
        let votes = [vote("proposer", "l", 8), vote("adversarial", "m", 5)];
        assert_eq!(
            consensus(&votes),
            Consensus::Adopted {
                tshirt_size: "m".into(),
                poker_points: 5,
                spread_steps: 1,
            }
        );
    }

    #[test]
    fn identical_votes_adopt_cleanly() {
        let votes = [vote("proposer", "s", 3), vote("adversarial", "s", 3)];
        assert_eq!(
            consensus(&votes),
            Consensus::Adopted {
                tshirt_size: "s".into(),
                poker_points: 3,
                spread_steps: 0,
            }
        );
    }

    #[test]
    fn a_two_step_spread_disputes_the_card() {
        let votes = [vote("proposer", "xl", 21), vote("adversarial", "s", 2)];
        assert_eq!(consensus(&votes), Consensus::Disputed { spread_steps: 5 });
        // A one-step poker spread with an aligned t-shirt still adopts.
        let votes = [vote("proposer", "m", 8), vote("adversarial", "m", 5)];
        assert!(matches!(
            consensus(&votes),
            Consensus::Adopted {
                spread_steps: 1,
                ..
            }
        ));
    }

    #[test]
    fn spread_is_the_max_across_both_scales() {
        let a = vote("proposer", "xs", 1);
        let b = vote("adversarial", "l", 8);
        assert_eq!(spread_steps(&a, &b), 4); // xs→l is 3 steps; 1→8 is 4 (Fib gaps)
    }

    #[test]
    fn the_newest_vote_per_role_supersedes() {
        // Insertion order: the shell appends; consensus takes the last of
        // each role so a re-vote replaces the earlier one.
        let votes = [
            vote("proposer", "xl", 21),
            vote("proposer", "m", 5),
            vote("adversarial", "l", 8),
        ];
        assert_eq!(
            consensus(&votes),
            Consensus::Adopted {
                tshirt_size: "l".into(),
                poker_points: 8,
                spread_steps: 1,
            }
        );
    }

    #[test]
    fn unparseable_values_dispute_rather_than_adopt() {
        let votes = [vote("proposer", "huge", 3), vote("adversarial", "m", 5)];
        assert!(matches!(consensus(&votes), Consensus::Disputed { .. }));
    }
}
