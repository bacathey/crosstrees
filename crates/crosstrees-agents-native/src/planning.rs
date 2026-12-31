//! Planning-pipeline helpers (ADR 0033): the sizing consensus settlement and
//! the `SIZE:` verdict-line parser. Both the orchestrator's `propose_sizing`
//! tool (proposer votes) and the shell's sizing-run stamper (adversarial
//! votes) settle a card through [`settle_sizing`], so consensus behaviour
//! lives in exactly one place.

use crosstrees_core::sizing::{consensus, valid_vote, Consensus, SizingVote};
use crosstrees_store::{control_plane::SizingVoteRow, Store, StoreError};

/// What settling a card's votes produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SizingOutcome {
    /// Fewer than both roles voted; the card stays unsized.
    Incomplete,
    /// Both votes landed within one ordinal step: the adversarial vote was
    /// adopted as the card's final size (and a notification recorded).
    Adopted {
        /// The adopted T-shirt label.
        tshirt_size: String,
        /// The adopted poker number.
        poker_points: i64,
        /// Ordinal spread between the two newest votes.
        spread_steps: usize,
    },
    /// The votes spread beyond one step: the card is flagged for discussion
    /// (a `size_disputed` notification); nothing is adopted automatically.
    Disputed {
        /// Largest ordinal spread across the two scales.
        spread_steps: usize,
    },
}

/// Apply the consensus rule to a card's recorded votes (newest per role
/// wins, per [`crosstrees_core::sizing::consensus`]). Adoption stamps the
/// card's final size; disputes notify the operator. Every path is safe to
/// re-run: votes are idempotent inputs and the stamps are final-state writes.
pub async fn settle_sizing(store: &Store, work_order_id: i64) -> Result<SizingOutcome, StoreError> {
    let rows = store.sizing_votes_for(work_order_id).await?;
    let votes: Vec<SizingVote> = rows
        .into_iter()
        .map(|r: SizingVoteRow| SizingVote {
            voter_role: r.voter_role,
            voter_model: r.voter_model,
            tshirt_size: r.tshirt_size,
            poker_points: r.poker_points,
            rationale: r.rationale,
        })
        .collect();
    match consensus(&votes) {
        Consensus::Incomplete => Ok(SizingOutcome::Incomplete),
        Consensus::Adopted {
            tshirt_size,
            poker_points,
            spread_steps,
        } => {
            store
                .set_size(work_order_id, &tshirt_size, poker_points)
                .await?;
            store
                .record_notification(
                    "size_adopted",
                    &format!(
                        "work order {work_order_id} sized {tshirt_size}/{poker_points} \
                         (adversarial vote adopted, spread {spread_steps})"
                    ),
                    Some(work_order_id),
                    None,
                    "work_order",
                    work_order_id,
                )
                .await?;
            Ok(SizingOutcome::Adopted {
                tshirt_size,
                poker_points,
                spread_steps,
            })
        }
        Consensus::Disputed { spread_steps } => {
            store
                .record_notification(
                    "size_disputed",
                    &format!(
                        "work order {work_order_id} sizing disputed (spread \
                         {spread_steps}) — discuss and re-vote"
                    ),
                    Some(work_order_id),
                    None,
                    "work_order",
                    work_order_id,
                )
                .await?;
            Ok(SizingOutcome::Disputed { spread_steps })
        }
    }
}

/// One verdict parsed from a sizing run's final answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizingVerdict {
    /// The work order the line sizes.
    pub work_order_id: i64,
    /// T-shirt label (`xs`…`xl`).
    pub tshirt_size: String,
    /// Poker number (Fibonacci).
    pub poker_points: i64,
    /// The voter's rationale (everything after the separator).
    pub rationale: String,
}

/// Parse `SIZE:` verdict lines from a sizing run's final answer (ADR 0033).
/// The established protocol (mirroring the `REVIEW:` line): one line per
/// card —
///
/// `SIZE: #<id> tshirt=<xs|s|m|l|xl> points=<1|2|3|5|8|13|21> — <rationale>`
///
/// Lines that do not carry a valid id, on-scale values, or the separator are
/// skipped rather than guessed at. Tolerant of `--`/`-` separators and
/// surrounding whitespace.
pub fn parse_sizing_verdicts(summary: &str) -> Vec<SizingVerdict> {
    let mut out = Vec::new();
    for line in summary.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("SIZE:")
            .or_else(|| line.strip_prefix("Size:"))
            .map(str::trim_start)
        else {
            continue;
        };
        let mut tokens = rest.split_whitespace();
        let Some(id_tok) = tokens.next() else {
            continue;
        };
        let Some(id) = id_tok.strip_prefix('#').and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        let mut tshirt: Option<String> = None;
        let mut points: Option<i64> = None;
        for tok in tokens.by_ref() {
            if let Some(v) = tok.strip_prefix("tshirt=") {
                tshirt = Some(v.trim_end_matches(['.', ',', ';']).to_lowercase());
            } else if let Some(v) = tok.strip_prefix("points=") {
                points = v.trim_end_matches(['.', ',', ';']).parse::<i64>().ok();
            }
        }
        let (Some(tshirt), Some(points)) = (tshirt, points) else {
            continue;
        };
        if !valid_vote(&tshirt, points) {
            continue;
        }
        // Rationale: everything after the first separator following the
        // points token; the separator itself is dropped.
        let sep_pos = rest
            .char_indices()
            .find(|(_, c)| *c == '—' || *c == '–')
            .or_else(|| {
                rest.match_indices('-')
                    .find(|(i, _)| rest[..*i].contains("points="))
                    .map(|(i, _)| (i, '-'))
            });
        let rationale = match sep_pos {
            Some((i, _)) => {
                // Skip the whole separator character (may be multi-byte).
                let skip = rest[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                rest[i + skip..]
                    .trim()
                    .trim_start_matches(['-', '–', '—'])
                    .trim()
                    .to_string()
            }
            None => String::new(),
        };
        out.push(SizingVerdict {
            work_order_id: id,
            tshirt_size: tshirt,
            poker_points: points,
            rationale,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_size_verdict_lines() {
        let summary = "Here is my sizing pass.\n\
             SIZE: #12 tshirt=m points=5 — well-understood, few seams\n\
             SIZE: #13 tshirt=xl points=21 -- touches every subsystem\n\
             SIZE: #14 tshirt=m points=4 — off-scale, skipped\n\
             REVIEW: LGTM\n\
             SIZE: nonsense";
        let parsed = parse_sizing_verdicts(summary);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].work_order_id, 12);
        assert_eq!(parsed[0].tshirt_size, "m");
        assert_eq!(parsed[0].poker_points, 5);
        assert_eq!(parsed[0].rationale, "well-understood, few seams");
        assert_eq!(parsed[1].work_order_id, 13);
        assert_eq!(parsed[1].tshirt_size, "xl");
        assert_eq!(parsed[1].poker_points, 21);
        assert_eq!(parsed[1].rationale, "touches every subsystem");
    }

    #[test]
    fn verdicts_without_separator_keep_empty_rationale() {
        let parsed = parse_sizing_verdicts("SIZE: #3 tshirt=s points=3");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].rationale, "");
    }

    #[tokio::test]
    async fn settle_adopts_disputes_and_waits() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // No votes: incomplete, nothing stamped.
        assert_eq!(
            settle_sizing(&store, wo.id).await.unwrap(),
            SizingOutcome::Incomplete
        );

        // One vote: still incomplete.
        store
            .record_sizing_vote(wo.id, "proposer", "coord", "m", 5, "looks like a 5")
            .await
            .unwrap();
        assert_eq!(
            settle_sizing(&store, wo.id).await.unwrap(),
            SizingOutcome::Incomplete
        );

        // Adjacent adversarial vote: adopted (adversarial wins).
        store
            .record_sizing_vote(wo.id, "adversarial", "rev", "l", 8, "bigger")
            .await
            .unwrap();
        assert_eq!(
            settle_sizing(&store, wo.id).await.unwrap(),
            SizingOutcome::Adopted {
                tshirt_size: "l".into(),
                poker_points: 8,
                spread_steps: 1,
            }
        );
        let detail = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(detail.tshirt_size.as_deref(), Some("l"));
        let notes = store.pending_notifications().await.unwrap();
        assert!(notes.iter().any(|n| n.kind == "size_adopted"));

        // A wide spread disputes instead of adopting.
        let wo2 = store
            .create_work_order_detail(project.id, None, "card2", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .record_sizing_vote(wo2.id, "proposer", "coord", "xs", 1, "tiny")
            .await
            .unwrap();
        store
            .record_sizing_vote(wo2.id, "adversarial", "rev", "xl", 21, "no way")
            .await
            .unwrap();
        assert_eq!(
            settle_sizing(&store, wo2.id).await.unwrap(),
            // Spread is the max across both scales: poker 1→21 spans 6 steps.
            SizingOutcome::Disputed { spread_steps: 6 }
        );
        let detail2 = store.work_order_detail(wo2.id).await.unwrap().unwrap();
        assert_eq!(detail2.tshirt_size, None, "a dispute stamps nothing");
        let notes = store.pending_notifications().await.unwrap();
        assert!(notes.iter().any(|n| n.kind == "size_disputed"));
    }
}
