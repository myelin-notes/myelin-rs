use client::search::{contains_all, match_ranges, terms};

#[test]
fn ranges_are_case_insensitive_and_merged() {
    let t = terms("int PARTS ar");
    assert_eq!(match_ranges("Integration by parts", &t), vec![0..3, 15..20]);
    assert_eq!(match_ranges("aaa", &terms("aa")), vec![0..2]);
}

#[test]
fn every_term_must_match() {
    assert!(contains_all("Dynamic programming", &terms("prog dyn")));
    assert!(!contains_all("Dynamic programming", &terms("prog graph")));
}
