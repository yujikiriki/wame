//! Chat id and name resolution (FR-023).

use std::fmt;

/// A chat id, or a display name to match.
#[derive(Debug)]
pub enum ChatRef<'a> {
    /// Index `chat.id`.
    Id(i64),
    /// Display name, matched case-insensitively.
    Name(&'a str),
}

/// One chat that matched a name which did not resolve to a single chat.
#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Index `chat.id`.
    pub id: i64,
    /// Display name as stored.
    pub name: String,
}

/// The id is absent, the name is blank, or the name is not one exact match or one unique prefix.
#[derive(Debug, PartialEq, Eq)]
pub struct ResolveError {
    /// Decimal id, or the name as given, truncated to 100 characters.
    pub query: String,
    /// First matches in name-byte then id order. At most 10. Empty when nothing matched.
    pub candidates: Vec<Candidate>,
    /// Matches that were not listed in [`Self::candidates`].
    pub more: usize,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.candidates.is_empty() {
            write!(
                f,
                "No chat matches '{}'. Use list_chats to browse.",
                self.query
            )
        } else {
            let names = listed_names(&self.candidates);
            if self.more == 0 {
                write!(
                    f,
                    "No chat matches '{}'. Candidates: {names}. Use list_chats to browse.",
                    self.query
                )
            } else {
                write!(
                    f,
                    "No chat matches '{}'. Candidates: {names} and {} more. Use list_chats to browse.",
                    self.query, self.more
                )
            }
        }
    }
}

fn listed_names(candidates: &[Candidate]) -> String {
    candidates
        .iter()
        .map(|candidate| {
            let shared = candidates
                .iter()
                .filter(|other| other.name == candidate.name)
                .count()
                > 1;
            if shared {
                let name = &candidate.name;
                let id = candidate.id;
                format!("{name} (id {id})")
            } else {
                candidate.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl std::error::Error for ResolveError {}

/// Resolve `chat_ref` against `chats` entries of `(id, display name)`.
///
/// An id matches that id. A name matches one case-insensitive display name, or,
/// when there is no exact name, one name it prefixes case-insensitively. A blank
/// name matches nothing. Any other result is [`ResolveError`]: at most 10
/// candidates, with [`ResolveError::more`] counting the rest.
pub fn resolve(chats: &[(i64, String)], chat_ref: &ChatRef<'_>) -> Result<i64, ResolveError> {
    match chat_ref {
        ChatRef::Id(id) => resolve_id(chats, *id),
        ChatRef::Name(name) => resolve_name(chats, name),
    }
}

fn resolve_id(chats: &[(i64, String)], id: i64) -> Result<i64, ResolveError> {
    if chats.iter().any(|(chat_id, _)| *chat_id == id) {
        Ok(id)
    } else {
        Err(ResolveError {
            query: id.to_string(),
            candidates: Vec::new(),
            more: 0,
        })
    }
}

fn resolve_name(chats: &[(i64, String)], query: &str) -> Result<i64, ResolveError> {
    if query.trim().is_empty() {
        return Err(ResolveError {
            query: echoed(query),
            candidates: Vec::new(),
            more: 0,
        });
    }
    let key = query.to_lowercase();
    let mut exact = Vec::new();
    let mut prefix = Vec::new();
    for (id, name) in chats {
        let folded = name.to_lowercase();
        if folded == key {
            exact.push((*id, name.as_str()));
        } else if folded.starts_with(&key) {
            prefix.push((*id, name.as_str()));
        }
    }
    if exact.len() == 1 {
        return Ok(exact[0].0);
    }
    if !exact.is_empty() {
        return Err(unresolved(query, &mut exact));
    }
    if prefix.len() == 1 {
        return Ok(prefix[0].0);
    }
    Err(unresolved(query, &mut prefix))
}

fn unresolved(query: &str, rows: &mut [(i64, &str)]) -> ResolveError {
    rows.sort_by(|left, right| {
        left.1
            .as_bytes()
            .cmp(right.1.as_bytes())
            .then(left.0.cmp(&right.0))
    });
    let listed = rows.len().min(10);
    ResolveError {
        query: echoed(query),
        candidates: rows
            .iter()
            .take(listed)
            .map(|(id, name)| Candidate {
                id: *id,
                name: (*name).to_string(),
            })
            .collect(),
        more: rows.len() - listed,
    }
}

fn echoed(query: &str) -> String {
    query.chars().take(100).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn proptest_config() -> ProptestConfig {
        ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        }
    }

    fn owned(rows: &[(i64, &str)]) -> Vec<(i64, String)> {
        rows.iter()
            .map(|(id, name)| (*id, (*name).to_string()))
            .collect()
    }

    fn ascii_case_flip(text: &str, bits: u128) -> String {
        text.chars()
            .enumerate()
            .map(|(index, ch)| {
                let flip = (bits >> (index % 120)) & 1 == 1;
                if flip && ch.is_ascii_lowercase() {
                    ch.to_ascii_uppercase()
                } else if flip && ch.is_ascii_uppercase() {
                    ch.to_ascii_lowercase()
                } else {
                    ch
                }
            })
            .collect()
    }

    /// Spec oracle: blank names fail; else exact case-insensitive name, else a unique prefix.
    /// On failure, candidates are the first 10 in name-byte then id order.
    fn expected_name(
        chats: &[(i64, String)],
        query: &str,
    ) -> Result<i64, (String, Vec<Candidate>, usize)> {
        let echoed: String = query.chars().take(100).collect();
        if query.trim().is_empty() {
            return Err((echoed, Vec::new(), 0));
        }
        let key = query.to_lowercase();
        let mut exact = Vec::new();
        let mut rest = Vec::new();
        for (id, name) in chats {
            let folded = name.to_lowercase();
            if folded == key {
                exact.push((*id, name.as_str()));
            } else if folded.starts_with(&key) {
                rest.push((*id, name.as_str()));
            }
        }
        if exact.len() == 1 {
            Ok(exact[0].0)
        } else if !exact.is_empty() {
            Err(capped(&echoed, &exact))
        } else if rest.len() == 1 {
            Ok(rest[0].0)
        } else {
            Err(capped(&echoed, &rest))
        }
    }

    fn capped(echoed: &str, rows: &[(i64, &str)]) -> (String, Vec<Candidate>, usize) {
        let mut rows = rows.to_vec();
        by_name_then_id(&mut rows);
        let listed = rows.len().min(10);
        (
            echoed.to_string(),
            as_candidates(&rows[..listed]),
            rows.len() - listed,
        )
    }

    fn by_name_then_id(rows: &mut [(i64, &str)]) {
        rows.sort_by(|left, right| {
            left.1
                .as_bytes()
                .cmp(right.1.as_bytes())
                .then(left.0.cmp(&right.0))
        });
    }

    /// Names that appear more than once in `rows` are rendered with their id.
    fn rendered(rows: &[(i64, String)]) -> String {
        rows.iter()
            .map(|(id, name)| {
                let shared = rows.iter().filter(|(_, other)| other == name).count() > 1;
                if shared {
                    format!("{name} (id {id})")
                } else {
                    name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn as_candidates(rows: &[(i64, &str)]) -> Vec<Candidate> {
        rows.iter()
            .map(|(id, name)| Candidate {
                id: *id,
                name: (*name).to_string(),
            })
            .collect()
    }

    #[test]
    fn exact_name_wins_over_a_longer_prefix() {
        let chats = owned(&[(1, "Ana Gómez"), (2, "Ana")]);
        assert_eq!(resolve(&chats, &ChatRef::Name("ana")).unwrap(), 2);
    }

    #[test]
    fn unique_prefix_resolves() {
        let chats = owned(&[(4, "Family"), (9, "Work")]);
        assert_eq!(resolve(&chats, &ChatRef::Name("fam")).unwrap(), 4);
    }

    #[test]
    fn blank_name_never_resolves() {
        let chats = owned(&[(1, "Only")]);
        let empty = resolve(&chats, &ChatRef::Name("")).unwrap_err();
        assert!(empty.candidates.is_empty());
        assert_eq!(empty.more, 0);
        assert_eq!(
            empty.to_string(),
            "No chat matches ''. Use list_chats to browse."
        );
        let spaces = resolve(&chats, &ChatRef::Name("  ")).unwrap_err();
        assert!(spaces.candidates.is_empty());
        assert_eq!(spaces.more, 0);
        assert_eq!(
            spaces.to_string(),
            "No chat matches '  '. Use list_chats to browse."
        );
    }

    #[test]
    fn ambiguous_prefix_lists_candidates_in_the_contract_sentence() {
        let chats = owned(&[(2, "Anabel R"), (1, "Ana Gómez")]);
        let err = resolve(&chats, &ChatRef::Name("Ana")).unwrap_err();
        assert_eq!(err.more, 0);
        assert_eq!(
            err.candidates,
            vec![
                Candidate {
                    id: 1,
                    name: "Ana Gómez".to_string(),
                },
                Candidate {
                    id: 2,
                    name: "Anabel R".to_string(),
                },
            ]
        );
        assert_eq!(
            err.to_string(),
            "No chat matches 'Ana'. Candidates: Ana Gómez, Anabel R. Use list_chats to browse."
        );
    }

    #[test]
    fn ambiguous_exact_names_omit_prefix_only_chats() {
        let chats = owned(&[(3, "Ana Gómez"), (2, "ana"), (1, "Ana")]);
        let err = resolve(&chats, &ChatRef::Name("ANA")).unwrap_err();
        assert_eq!(
            err.candidates,
            vec![
                Candidate {
                    id: 1,
                    name: "Ana".to_string(),
                },
                Candidate {
                    id: 2,
                    name: "ana".to_string(),
                },
            ]
        );
        assert_eq!(
            err.to_string(),
            "No chat matches 'ANA'. Candidates: Ana, ana. Use list_chats to browse."
        );
    }

    #[test]
    fn equal_names_tie_break_on_id() {
        let chats = owned(&[(5, "Sam"), (2, "Sam")]);
        let err = resolve(&chats, &ChatRef::Name("sam")).unwrap_err();
        assert_eq!(
            err.candidates,
            vec![
                Candidate {
                    id: 2,
                    name: "Sam".to_string(),
                },
                Candidate {
                    id: 5,
                    name: "Sam".to_string(),
                },
            ]
        );
        assert_eq!(
            err.to_string(),
            "No chat matches 'sam'. Candidates: Sam (id 2), Sam (id 5). Use list_chats to browse."
        );
    }

    #[test]
    fn candidate_order_is_byte_order_not_alphabetic_casefold() {
        let chats = owned(&[(1, "ab"), (2, "aB"), (3, "á")]);
        let err = resolve(&chats, &ChatRef::Name("a")).unwrap_err();
        assert_eq!(
            err.candidates
                .iter()
                .map(|candidate| candidate.name.as_str())
                .collect::<Vec<_>>(),
            vec!["aB", "ab"]
        );
        assert_eq!(err.more, 0);
    }

    #[test]
    fn twenty_five_matches_list_ten_and_count_the_rest() {
        let mut rows = Vec::new();
        for id in (0..25).rev() {
            rows.push((id, format!("c{id:02}")));
        }
        let err = resolve(&rows, &ChatRef::Name("c")).unwrap_err();
        assert_eq!(err.more, 15);
        assert_eq!(
            err.candidates
                .iter()
                .map(|candidate| candidate.id)
                .collect::<Vec<_>>(),
            (0..10).collect::<Vec<_>>()
        );
        assert_eq!(
            err.to_string(),
            "No chat matches 'c'. Candidates: c00, c01, c02, c03, c04, c05, c06, c07, c08, c09 and 15 more. Use list_chats to browse."
        );
    }

    #[test]
    fn a_repeated_name_past_the_cap_stays_plain_in_the_list() {
        let mut rows = Vec::new();
        for i in 0..9 {
            rows.push((100 + i, format!("p{i:02}")));
        }
        rows.push((3, "p09".to_string()));
        rows.push((1, "p09".to_string()));
        rows.push((2, "p09".to_string()));
        let err = resolve(&rows, &ChatRef::Name("p")).unwrap_err();
        assert_eq!(err.more, 2);
        assert_eq!(err.candidates.last().unwrap().id, 1);
        assert_eq!(
            err.to_string(),
            "No chat matches 'p'. Candidates: p00, p01, p02, p03, p04, p05, p06, p07, p08, p09 and 2 more. Use list_chats to browse."
        );
    }

    #[test]
    fn echoed_query_keeps_the_first_hundred_characters() {
        let query = "z".repeat(120);
        let err = resolve(&owned(&[(1, "Family")]), &ChatRef::Name(&query)).unwrap_err();
        let shown = "z".repeat(100);
        assert_eq!(err.query, shown);
        assert_eq!(
            err.to_string(),
            format!("No chat matches '{shown}'. Use list_chats to browse.")
        );

        let query = "a".repeat(100) + &"b".repeat(20);
        let chats = vec![
            (1, format!("{query}x")),
            (2, format!("{}c", "a".repeat(100))),
        ];
        assert_eq!(resolve(&chats, &ChatRef::Name(&query)).unwrap(), 1);
    }

    #[test]
    fn unknown_name_suggests_list_chats_without_candidates() {
        let err = resolve(&owned(&[(1, "Family")]), &ChatRef::Name("Nope")).unwrap_err();
        assert!(err.candidates.is_empty());
        assert_eq!(
            err.to_string(),
            "No chat matches 'Nope'. Use list_chats to browse."
        );
    }

    #[test]
    fn accents_and_whitespace_are_significant() {
        assert_eq!(
            resolve(&owned(&[(1, "José")]), &ChatRef::Name("josé")).unwrap(),
            1
        );
        assert_eq!(
            resolve(&owned(&[(1, "Á")]), &ChatRef::Name("á")).unwrap(),
            1
        );
        let missing = resolve(&owned(&[(1, "José")]), &ChatRef::Name("jose")).unwrap_err();
        assert!(missing.candidates.is_empty());
        let spaced = resolve(&owned(&[(1, "Ana")]), &ChatRef::Name("Ana ")).unwrap_err();
        assert!(spaced.candidates.is_empty());
        let indented = resolve(&owned(&[(1, "Ana")]), &ChatRef::Name(" Ana")).unwrap_err();
        assert!(indented.candidates.is_empty());
    }

    #[test]
    fn a_longer_query_is_not_a_prefix_of_a_shorter_name() {
        let err = resolve(&owned(&[(1, "Ana")]), &ChatRef::Name("Ana Gómez")).unwrap_err();
        assert!(err.candidates.is_empty());
        assert_eq!(
            err.to_string(),
            "No chat matches 'Ana Gómez'. Use list_chats to browse."
        );
        let inner = resolve(&owned(&[(1, "Family group")]), &ChatRef::Name("group")).unwrap_err();
        assert!(inner.candidates.is_empty());
        assert_eq!(
            inner.to_string(),
            "No chat matches 'group'. Use list_chats to browse."
        );
    }

    #[test]
    fn id_matches_the_id_and_a_numeric_name_does_not() {
        let chats = owned(&[(7, "Family"), (4, "A"), (4, "B")]);
        assert_eq!(resolve(&chats, &ChatRef::Id(7)).unwrap(), 7);
        assert_eq!(resolve(&chats, &ChatRef::Id(4)).unwrap(), 4);
        let err = resolve(&chats, &ChatRef::Name("7")).unwrap_err();
        assert!(err.candidates.is_empty());
        assert_eq!(
            err.to_string(),
            "No chat matches '7'. Use list_chats to browse."
        );
    }

    #[test]
    fn unknown_id_uses_decimal_and_suggests_list_chats() {
        let cases = [
            (0, "0"),
            (-1, "-1"),
            (i64::MIN, "-9223372036854775808"),
            (i64::MAX, "9223372036854775807"),
        ];
        for (id, text) in cases {
            let err = resolve(&owned(&[(1, "Family")]), &ChatRef::Id(id)).unwrap_err();
            assert_eq!(err.query, text);
            assert!(err.candidates.is_empty());
            assert_eq!(
                err.to_string(),
                format!("No chat matches '{text}'. Use list_chats to browse.")
            );
        }
    }

    proptest! {
        #![proptest_config(proptest_config())]

        #[test]
        fn any_id_resolves_only_when_that_id_is_present(
            id in any::<i64>(),
            chats in prop::collection::vec((any::<i64>(), ".{0,32}"), 0..16),
        ) {
            let result = resolve(&chats, &ChatRef::Id(id));
            if chats.iter().any(|(chat_id, _)| *chat_id == id) {
                prop_assert_eq!(result.unwrap(), id);
            } else {
                let err = result.unwrap_err();
                let text = id.to_string();
                prop_assert_eq!(err.query.as_str(), text.as_str());
                prop_assert!(err.candidates.is_empty());
                prop_assert_eq!(
                    err.to_string(),
                    format!("No chat matches '{text}'. Use list_chats to browse.")
                );
            }
        }

        #[test]
        fn name_resolution_matches_the_spec_on_arbitrary_chats(
            query in ".{0,24}",
            chats in prop::collection::vec((any::<i64>(), ".{0,24}"), 0..12),
        ) {
            let actual = match resolve(&chats, &ChatRef::Name(&query)) {
                Ok(id) => Ok(id),
                Err(err) => Err((err.query, err.candidates, err.more)),
            };
            prop_assert_eq!(actual, expected_name(&chats, &query));
        }

        #[test]
        fn a_single_case_variant_still_resolves(
            name in ".{1,24}",
            id in any::<i64>(),
        ) {
            let query = name.to_uppercase();
            prop_assume!(query.to_lowercase() == name.to_lowercase());
            prop_assume!(query != name);
            prop_assume!(!query.trim().is_empty());
            let chats = vec![(id, name)];
            prop_assert_eq!(resolve(&chats, &ChatRef::Name(&query)).unwrap(), id);
        }

        #[test]
        fn unique_exact_name_beats_other_chats(
            query in ".{0,24}",
            bits in any::<u128>(),
            exact_id in any::<i64>(),
            suffixes in prop::collection::vec((".{1,8}", any::<i64>()), 0..6),
            noise in prop::collection::vec((any::<i64>(), ".{0,16}"), 0..6),
        ) {
            prop_assume!(!query.trim().is_empty());
            let exact_name = ascii_case_flip(&query, bits);
            prop_assume!(exact_name.to_lowercase() == query.to_lowercase());
            let mut chats = vec![(exact_id, exact_name)];
            for (suffix, id) in suffixes {
                let name = format!("{query}{suffix}");
                prop_assume!(name.to_lowercase() != query.to_lowercase());
                chats.push((id, name));
            }
            for (id, name) in noise {
                prop_assume!(name.to_lowercase() != query.to_lowercase());
                chats.push((id, name));
            }
            prop_assert_eq!(resolve(&chats, &ChatRef::Name(&query)).unwrap(), exact_id);
        }

        #[test]
        fn every_strict_prefix_is_a_candidate_in_byte_then_id_order(
            query in ".{0,12}",
            rows in prop::collection::vec((".{1,8}", any::<i64>()), 2..6),
        ) {
            prop_assume!(!query.trim().is_empty());
            let mut chats = Vec::new();
            for (suffix, id) in rows {
                let name = format!("{query}{suffix}");
                let folded = name.to_lowercase();
                prop_assume!(folded.starts_with(&query.to_lowercase()));
                prop_assume!(folded != query.to_lowercase());
                chats.push((id, name));
            }
            let mut expected = chats.clone();
            expected.sort_by(|left, right| {
                left.1
                    .as_bytes()
                    .cmp(right.1.as_bytes())
                    .then(left.0.cmp(&right.0))
            });
            let err = resolve(&chats, &ChatRef::Name(&query)).unwrap_err();
            prop_assert_eq!(err.more, 0);
            prop_assert_eq!(err.query.as_str(), query.as_str());
            prop_assert_eq!(err.candidates.len(), expected.len());
            for (candidate, (id, name)) in err.candidates.iter().zip(&expected) {
                prop_assert_eq!(candidate.id, *id);
                prop_assert_eq!(&candidate.name, name);
            }
            let listed = rendered(&expected);
            prop_assert_eq!(
                err.to_string(),
                format!("No chat matches '{query}'. Candidates: {listed}. Use list_chats to browse.")
            );
        }

        #[test]
        fn a_disjoint_alphabet_matches_nothing(
            query in "[a-c]{1,12}",
            names in prop::collection::vec(("[x-z]{0,12}", any::<i64>()), 0..8),
        ) {
            let chats: Vec<(i64, String)> = names
                .into_iter()
                .map(|(name, id)| (id, name))
                .collect();
            let err = resolve(&chats, &ChatRef::Name(&query)).unwrap_err();
            prop_assert!(err.candidates.is_empty());
            prop_assert_eq!(
                err.to_string(),
                format!("No chat matches '{query}'. Use list_chats to browse.")
            );
        }
    }
}
