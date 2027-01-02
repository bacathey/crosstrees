//! Setup-coverage tracking: the grilling persona's checklist of dimensions
//! every project description must cover. The coordinator records coverage
//! per dimension as the conversation confirms it; the UI renders it, and
//! the record is store-persisted (per project, one row per dimension).

/// The canonical coverage dimensions, in the order the grilling persona
/// works through them: `(dimension, label)`.
pub const COVERAGE_DIMENSIONS: [(&str, &str); 9] = [
    ("purpose", "Purpose & success criteria"),
    ("users", "Users"),
    ("capabilities", "Capabilities"),
    ("domain_data", "Domain & data"),
    ("integrations", "Integrations"),
    ("platform_constraints", "Platform & constraints"),
    ("non_functional", "Non-functional requirements"),
    ("risks", "Risks"),
    ("out_of_scope", "Out of scope"),
];

/// Whether `dimension` is a canonical coverage dimension.
pub fn valid_coverage_dimension(dimension: &str) -> bool {
    COVERAGE_DIMENSIONS.iter().any(|(d, _)| *d == dimension)
}

/// Coverage states a dimension can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageStatus {
    /// Not yet confirmed.
    Open,
    /// Confirmed with a concrete, operator-verified answer.
    Covered,
    /// Deliberately not relevant for this project.
    Skipped,
}

impl CoverageStatus {
    /// The persisted name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Covered => "covered",
            Self::Skipped => "skipped",
        }
    }

    /// Parse a persisted status name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            "covered" => Some(Self::Covered),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_are_canonical_and_ordered() {
        assert_eq!(COVERAGE_DIMENSIONS.len(), 9);
        assert!(valid_coverage_dimension("purpose"));
        assert!(valid_coverage_dimension("out_of_scope"));
        assert!(!valid_coverage_dimension("vibes"));
        // Dimensions are unique — one row per dimension ever.
        let mut names: Vec<&str> = COVERAGE_DIMENSIONS.iter().map(|(d, _)| *d).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n);
    }

    #[test]
    fn status_roundtrips() {
        for s in ["open", "covered", "skipped"] {
            let st = CoverageStatus::parse(s).expect("parses");
            assert_eq!(st.as_str(), s);
        }
        assert_eq!(CoverageStatus::parse("maybe"), None);
    }
}
