//! One shared bound for every tool result (FR-038, research.md R13).

use serde::Serialize;

/// Caps for one tool call.
///
/// `max_messages_per_call` limits how many items the page holds.
/// `max_chars_per_call` limits how many characters the serialised page holds.
pub struct Limits {
    pub max_messages_per_call: u32,
    pub max_chars_per_call: u32,
}

/// Items kept after applying [`Limits`].
///
/// `next_cursor` is set when `truncated` is true and either an item was kept
/// (that item's cursor) or the first item alone exceeds the character cap
/// while the item cap is at least 1 (that first item's cursor, so the next
/// call continues after it). An item cap of 0 leaves `next_cursor` empty.
#[derive(Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

/// Keep a prefix of `items` that fits in `limits`.
///
/// Each pair is an item and the cursor that continues after that item. Each
/// item is serialised once. The character count is the wrapper (it depends on
/// `truncated` and on the last kept item's escaped cursor), plus those item
/// lengths, plus one comma between items. Characters are Unicode scalars.
///
/// The whole list is returned when that page fits. Otherwise items are added
/// until the next one would exceed a cap, and that item is left out. When the
/// first item alone exceeds the character cap and the item cap is at least 1,
/// the page is empty, `truncated` is true, and `next_cursor` is that item's
/// cursor. An item cap of 0 returns no items and no cursor.
pub fn bound<T: Serialize>(items: Vec<(T, String)>, limits: Limits) -> Page<T> {
    let max_items = limits.max_messages_per_call as usize;
    let max_chars = limits.max_chars_per_call as usize;
    if items.is_empty() {
        return Page {
            items: Vec::new(),
            next_cursor: None,
            truncated: false,
        };
    }
    if max_items == 0 {
        return Page {
            items: Vec::new(),
            next_cursor: None,
            truncated: true,
        };
    }

    let total = items.len();
    let counted: Vec<(usize, &str)> = items
        .iter()
        .take(max_items)
        .map(|(item, cursor)| (item_char_len(item), cursor.as_str()))
        .collect();
    let lens: Vec<usize> = counted.iter().map(|(len, _)| *len).collect();
    let cap = lens.len();
    let full_truncated = cap < total;
    let full_cursor = if full_truncated {
        Some(counted[cap - 1].1)
    } else {
        None
    };
    let full_size = prefix_char_len(&lens, page_overhead(full_truncated, full_cursor));
    // The complete page has no cursor, so it can be smaller than a truncated
    // prefix. Accept it before the walk, which stops at the first item whose
    // truncated page does not fit.
    let keep = if full_size <= max_chars {
        cap
    } else {
        let walk_end = if cap == total { cap - 1 } else { cap };
        keep_until(&lens[..walk_end], max_chars, |index| {
            page_overhead(true, Some(counted[index].1))
        })
    };

    if keep == 0 {
        return Page {
            items: Vec::new(),
            next_cursor: Some(items[0].1.clone()),
            truncated: true,
        };
    }
    let next_cursor = if keep < total {
        Some(items[keep - 1].1.clone())
    } else {
        None
    };
    Page {
        items: items
            .into_iter()
            .take(keep)
            .map(|(item, _cursor)| item)
            .collect(),
        next_cursor,
        truncated: keep < total,
    }
}

/// Keep the longest prefix of `items` that fits in `limits` inside a caller-built wrapper.
///
/// `overhead_chars` is the character count of that wrapper serialised with an
/// empty list and `truncated` true. The counted size is `overhead_chars` plus
/// each item's JSON length plus the commas between items. There is no cursor:
/// when the first item alone does not fit it is dropped and `truncated` is true.
pub fn bound_truncated<T: Serialize>(
    items: Vec<T>,
    limits: &Limits,
    overhead_chars: usize,
) -> (Vec<T>, bool) {
    if items.is_empty() {
        return (Vec::new(), false);
    }
    let max_items = limits.max_messages_per_call as usize;
    if max_items == 0 {
        return (Vec::new(), true);
    }
    let lens: Vec<usize> = items.iter().take(max_items).map(item_char_len).collect();
    let keep = keep_until(&lens, limits.max_chars_per_call as usize, |_| {
        overhead_chars
    });
    let truncated = keep < items.len();
    (items.into_iter().take(keep).collect(), truncated)
}

fn item_char_len<T: Serialize>(item: &T) -> usize {
    serde_json::to_string(item)
        .map(|json| json.chars().count())
        .unwrap_or(usize::MAX)
}

fn prefix_char_len(item_lens: &[usize], overhead: usize) -> usize {
    let commas = item_lens.len().saturating_sub(1);
    let body = item_lens
        .iter()
        .copied()
        .fold(0usize, |sum, len| sum.saturating_add(len));
    overhead.saturating_add(body).saturating_add(commas)
}

#[cfg(test)]
fn page_char_len<T: Serialize>(items: &[T], truncated: bool, cursor: Option<&str>) -> usize {
    let lens: Vec<usize> = items.iter().map(item_char_len).collect();
    prefix_char_len(&lens, page_overhead(truncated, cursor))
}

/// Character count of a [`Page`] wrapper with an empty item list.
fn page_overhead(truncated: bool, cursor: Option<&str>) -> usize {
    if !truncated {
        return r#"{"items":[],"truncated":false}"#.len();
    }
    match cursor {
        None => r#"{"items":[],"truncated":true}"#.len(),
        Some(cursor) => {
            let quoted = serde_json::to_string(cursor).expect("cursor serialises");
            r#"{"items":[],"next_cursor":"#.len()
                + quoted.chars().count()
                + r#","truncated":true}"#.len()
        }
    }
}

/// How many leading lengths fit, stopping at the first that does not.
///
/// `overhead_at` receives the index of the last item in the candidate prefix.
/// `index` commas separate `index + 1` items.
fn keep_until(
    item_lens: &[usize],
    max_chars: usize,
    mut overhead_at: impl FnMut(usize) -> usize,
) -> usize {
    let mut sum = 0usize;
    let mut keep = 0usize;
    for (index, len) in item_lens.iter().copied().enumerate() {
        sum = sum.saturating_add(len);
        let size = overhead_at(index).saturating_add(sum).saturating_add(index);
        if size > max_chars {
            break;
        }
        keep = index + 1;
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::{Limits, Page, bound, bound_truncated};
    use proptest::prelude::*;
    use proptest::test_runner::TestCaseError;
    use serde::Serialize;

    fn serialised_chars<T: Serialize>(page: &Page<T>) -> usize {
        serde_json::to_string(page).unwrap().chars().count()
    }

    fn page_chars(items: &[String], next_cursor: Option<&str>, truncated: bool) -> usize {
        serialised_chars(&Page {
            items: items.to_vec(),
            next_cursor: next_cursor.map(str::to_owned),
            truncated,
        })
    }

    #[test]
    fn within_both_limits_returns_every_item_without_a_cursor() {
        let items = ["one", "two", "three"].map(str::to_owned);
        let entries: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.clone(), format!("c{index}")))
            .collect();
        let chars = page_chars(&items, None, false);
        let page = bound(
            entries,
            Limits {
                max_messages_per_call: u32::try_from(items.len()).unwrap(),
                max_chars_per_call: u32::try_from(chars).unwrap(),
            },
        );
        assert_eq!(page.items, items);
        assert!(!page.truncated);
        assert!(page.next_cursor.is_none());
        assert_eq!(serialised_chars(&page), chars);
    }

    #[test]
    fn item_limit_keeps_a_prefix_and_the_last_kept_cursor() {
        let entries: Vec<_> = ["a", "b", "c", "d"]
            .into_iter()
            .enumerate()
            .map(|(index, item)| (item.to_owned(), format!("cur-{index}")))
            .collect();
        let texts: Vec<_> = entries.iter().map(|(item, _)| item.clone()).collect();
        let full = page_chars(&texts, None, false);
        let kept = page_chars(&texts[..2], Some("cur-1"), true);
        let room = full.max(kept);
        let page = bound(
            entries,
            Limits {
                max_messages_per_call: 2,
                max_chars_per_call: u32::try_from(room).unwrap(),
            },
        );
        assert_eq!(page.items, vec!["a".to_owned(), "b".to_owned()]);
        assert!(page.truncated);
        assert_eq!(page.next_cursor.as_deref(), Some("cur-1"));
        assert_eq!(serialised_chars(&page), kept);
    }

    #[test]
    fn char_limit_stops_before_the_serialised_page_exceeds_it() {
        let entries = vec![
            ("aa".to_owned(), "k1".to_owned()),
            ("b\"b".to_owned(), "k2".to_owned()),
            ("c".repeat(40), "k3".to_owned()),
        ];
        let texts: Vec<_> = entries.iter().map(|(item, _)| item.clone()).collect();
        let one = page_chars(&texts[..1], Some("k1"), true);
        let two = page_chars(&texts[..2], Some("k2"), true);
        let all = page_chars(&texts, None, false);
        assert!(one < two, "one {one}, two {two}");
        assert!(two < all, "two {two}, all {all}");

        let at_two = bound(
            entries.clone(),
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(two).unwrap(),
            },
        );
        assert_eq!(at_two.items, texts[..2]);
        assert!(at_two.truncated);
        assert_eq!(at_two.next_cursor.as_deref(), Some("k2"));
        assert_eq!(serialised_chars(&at_two), two);

        let at_one = bound(
            entries,
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(one).unwrap(),
            },
        );
        assert_eq!(at_one.items, texts[..1]);
        assert!(at_one.truncated);
        assert_eq!(at_one.next_cursor.as_deref(), Some("k1"));
        assert_eq!(serialised_chars(&at_one), one);
    }

    #[test]
    fn the_char_cap_accepts_the_exact_page_and_rejects_one_past_it() {
        let entries = vec![
            ("aa".to_owned(), "k1".to_owned()),
            ("b\"b".to_owned(), "k2".to_owned()),
            ("c".repeat(40), "k3".to_owned()),
        ];
        let texts: Vec<_> = entries.iter().map(|(item, _)| item.clone()).collect();
        let one = page_chars(&texts[..1], Some("k1"), true);
        let two = page_chars(&texts[..2], Some("k2"), true);
        let full = page_chars(&texts, None, false);
        assert!(one < two && two < full, "one {one}, two {two}, full {full}");

        let at_full = bound(
            entries.clone(),
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(full).unwrap(),
            },
        );
        assert_eq!(at_full.items, texts);
        assert!(!at_full.truncated);
        assert!(at_full.next_cursor.is_none());
        assert_eq!(serialised_chars(&at_full), full);

        let one_under = bound(
            entries.clone(),
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(full - 1).unwrap(),
            },
        );
        assert!(one_under.truncated);
        assert!(one_under.items.len() < texts.len());
        assert!(serialised_chars(&one_under) < full || one_under.items.is_empty());

        let under_two = bound(
            entries,
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(two - 1).unwrap(),
            },
        );
        assert_eq!(under_two.items, texts[..1]);
        assert!(under_two.truncated);
        assert_eq!(under_two.next_cursor.as_deref(), Some("k1"));
        assert_eq!(serialised_chars(&under_two), one);
        assert!(one < two);
    }

    #[test]
    fn item_larger_than_the_char_limit_alone_is_left_out() {
        let page = bound(
            vec![
                ("x".repeat(500), "cbig".to_owned()),
                ("y".to_owned(), "cy".to_owned()),
            ],
            Limits {
                max_messages_per_call: 10,
                max_chars_per_call: 100,
            },
        );
        assert!(page.items.is_empty());
        assert!(page.truncated);
        assert_eq!(page.next_cursor.as_deref(), Some("cbig"));
    }

    #[test]
    fn an_oversize_item_after_a_kept_one_advances_past_it() {
        let big = "x".repeat(500);
        let limits = Limits {
            max_messages_per_call: 10,
            max_chars_per_call: 100,
        };
        let first = bound(
            vec![
                ("s".to_owned(), "c1".to_owned()),
                (big.clone(), "c2".to_owned()),
                ("t".to_owned(), "c3".to_owned()),
            ],
            Limits {
                max_messages_per_call: limits.max_messages_per_call,
                max_chars_per_call: limits.max_chars_per_call,
            },
        );
        assert_eq!(first.items, vec!["s".to_owned()]);
        assert!(first.truncated);
        assert_eq!(first.next_cursor.as_deref(), Some("c1"));

        let second = bound(
            vec![(big, "c2".to_owned()), ("t".to_owned(), "c3".to_owned())],
            Limits {
                max_messages_per_call: limits.max_messages_per_call,
                max_chars_per_call: limits.max_chars_per_call,
            },
        );
        assert!(second.items.is_empty());
        assert!(second.truncated);
        assert_eq!(second.next_cursor.as_deref(), Some("c2"));

        let third = bound(
            vec![("t".to_owned(), "c3".to_owned())],
            Limits {
                max_messages_per_call: limits.max_messages_per_call,
                max_chars_per_call: limits.max_chars_per_call,
            },
        );
        assert_eq!(third.items, vec!["t".to_owned()]);
        assert!(!third.truncated);
        assert!(third.next_cursor.is_none());
    }

    #[test]
    fn an_item_cap_of_zero_drops_items_without_a_cursor() {
        let page = bound(
            vec![
                ("x".repeat(500), "cbig".to_owned()),
                ("y".to_owned(), "cy".to_owned()),
            ],
            Limits {
                max_messages_per_call: 0,
                max_chars_per_call: 100,
            },
        );
        assert!(page.items.is_empty());
        assert!(page.truncated);
        assert!(page.next_cursor.is_none());
    }

    #[test]
    fn the_char_limit_counts_scalars_not_utf8_bytes() {
        let item = "é".repeat(20);
        let chars = page_chars(std::slice::from_ref(&item), None, false);
        let bytes = serde_json::to_string(&Page {
            items: vec![item.clone()],
            next_cursor: None,
            truncated: false,
        })
        .unwrap()
        .len();
        assert!(bytes > chars, "bytes {bytes}, chars {chars}");
        let page = bound(
            vec![(item.clone(), "c".to_owned())],
            Limits {
                max_messages_per_call: 5,
                max_chars_per_call: u32::try_from(chars).unwrap(),
            },
        );
        assert_eq!(page.items, vec![item]);
        assert!(!page.truncated);
        assert!(page.next_cursor.is_none());
    }

    #[test]
    fn an_empty_input_is_not_truncated() {
        let page = bound(
            Vec::<(String, String)>::new(),
            Limits {
                max_messages_per_call: 1,
                max_chars_per_call: 1,
            },
        );
        assert!(page.items.is_empty());
        assert!(!page.truncated);
        assert!(page.next_cursor.is_none());
    }

    #[test]
    fn the_limit_counts_the_json_the_page_returns() {
        let items = ["a\"b".to_owned(), "é".to_owned()];
        let trimmed = serde_json::to_string(&Page {
            items: vec![items[0].clone()],
            next_cursor: Some("k\"é".to_owned()),
            truncated: true,
        })
        .unwrap();
        assert_eq!(
            trimmed.chars().count(),
            super::page_char_len(std::slice::from_ref(&items[0]), true, Some("k\"é"))
        );

        let whole = serde_json::to_string(&Page {
            items: items.to_vec(),
            next_cursor: None,
            truncated: false,
        })
        .unwrap();
        assert_eq!(
            whole.chars().count(),
            super::page_char_len(&items, false, None)
        );

        let skipped = serde_json::to_string(&Page::<String> {
            items: Vec::new(),
            next_cursor: Some("cbig".to_owned()),
            truncated: true,
        })
        .unwrap();
        assert_eq!(
            skipped.chars().count(),
            super::page_char_len::<String>(&[], true, Some("cbig"))
        );
    }

    #[derive(Serialize)]
    struct ContextPage {
        anchor_id: u64,
        messages: Vec<String>,
        truncated: bool,
    }

    fn context_chars(messages: &[String], truncated: bool) -> usize {
        serde_json::to_string(&ContextPage {
            anchor_id: 42,
            messages: messages.to_vec(),
            truncated,
        })
        .unwrap()
        .chars()
        .count()
    }

    #[test]
    fn bound_truncated_count_matches_the_wrapper_json() {
        let messages = vec![
            "aa".to_owned(),
            "b\"b".to_owned(),
            "é".to_owned(),
            "tail".to_owned(),
        ];
        let overhead = context_chars(&[], true);
        let lens: Vec<usize> = messages.iter().map(super::item_char_len).collect();
        let one = super::prefix_char_len(&lens[..1], overhead);
        let two = super::prefix_char_len(&lens[..2], overhead);
        assert!(one < two, "one {one}, two {two}");
        assert_eq!(context_chars(&messages[..1], true), one);
        assert_eq!(context_chars(&messages[..2], true), two);

        let at_two = bound_truncated(
            messages.clone(),
            &Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(two).unwrap(),
            },
            overhead,
        );
        assert_eq!(at_two.0, messages[..2]);
        assert!(at_two.1);
        assert_eq!(context_chars(&at_two.0, true), two);

        let one_under = bound_truncated(
            messages.clone(),
            &Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::try_from(two - 1).unwrap(),
            },
            overhead,
        );
        assert_eq!(one_under.0, messages[..1]);
        assert!(one_under.1);
        assert_eq!(context_chars(&one_under.0, true), one);

        let all = bound_truncated(
            messages.clone(),
            &Limits {
                max_messages_per_call: 10,
                max_chars_per_call: u32::MAX,
            },
            overhead,
        );
        assert_eq!(all.0, messages);
        assert!(!all.1);
        let overhead_false = context_chars(&[], false);
        assert_eq!(
            context_chars(&all.0, false),
            super::prefix_char_len(&lens, overhead_false)
        );

        let capped = bound_truncated(
            messages.clone(),
            &Limits {
                max_messages_per_call: 2,
                max_chars_per_call: u32::MAX,
            },
            overhead,
        );
        assert_eq!(capped.0, messages[..2]);
        assert!(capped.1);

        let oversize = bound_truncated(
            vec!["x".repeat(500), "y".to_owned()],
            &Limits {
                max_messages_per_call: 10,
                max_chars_per_call: 100,
            },
            overhead,
        );
        assert!(oversize.0.is_empty());
        assert!(oversize.1);

        let no_items = bound_truncated(
            vec!["a".to_owned()],
            &Limits {
                max_messages_per_call: 0,
                max_chars_per_call: u32::MAX,
            },
            overhead,
        );
        assert!(no_items.0.is_empty());
        assert!(no_items.1);
    }

    fn expected_keep(
        input: &[String],
        cursors: &[String],
        max_messages: usize,
        max_chars: usize,
    ) -> usize {
        if input.is_empty() || max_messages == 0 {
            return 0;
        }
        let cap = input.len().min(max_messages);
        let full_truncated = cap < input.len();
        let full_cursor = full_truncated.then(|| cursors[cap - 1].as_str());
        if page_chars(&input[..cap], full_cursor, full_truncated) <= max_chars {
            return cap;
        }
        let mut keep = 0;
        for k in 1..cap {
            let size = page_chars(&input[..k], Some(&cursors[k - 1]), true);
            if size > max_chars {
                break;
            }
            keep = k;
        }
        keep
    }

    fn assert_bound(entries: Vec<(String, String)>, limits: Limits) -> Result<(), TestCaseError> {
        let max_messages = limits.max_messages_per_call as usize;
        let max_chars = limits.max_chars_per_call as usize;
        let input: Vec<String> = entries.iter().map(|(item, _)| item.clone()).collect();
        let cursors: Vec<String> = entries.iter().map(|(_, cursor)| cursor.clone()).collect();
        let expected = expected_keep(&input, &cursors, max_messages, max_chars);
        let page = bound(entries, limits);
        let n = page.items.len();
        prop_assert_eq!(n, expected);
        prop_assert!(n <= max_messages);
        prop_assert_eq!(&page.items[..], &input[..n]);
        prop_assert_eq!(
            super::page_char_len(&page.items, page.truncated, page.next_cursor.as_deref()),
            serialised_chars(&page)
        );
        if input.is_empty() {
            prop_assert!(!page.truncated);
            prop_assert!(page.next_cursor.is_none());
            return Ok(());
        }
        if n == input.len() {
            prop_assert!(!page.truncated);
            prop_assert!(page.next_cursor.is_none());
            prop_assert!(serialised_chars(&page) <= max_chars);
        } else if n == 0 {
            prop_assert!(page.truncated);
            if max_messages == 0 {
                prop_assert!(page.next_cursor.is_none());
            } else {
                prop_assert_eq!(page.next_cursor.as_deref(), Some(cursors[0].as_str()));
            }
        } else {
            prop_assert!(page.truncated);
            prop_assert_eq!(page.next_cursor.as_deref(), Some(cursors[n - 1].as_str()));
            prop_assert!(serialised_chars(&page) <= max_chars);
            if n < max_messages {
                let k = n + 1;
                let partial = k < input.len();
                let cursor = partial.then(|| cursors[k - 1].as_str());
                let size = page_chars(&input[..k], cursor, partial);
                prop_assert!(size > max_chars);
            }
        }
        Ok(())
    }

    fn item_char() -> impl Strategy<Value = char> {
        prop_oneof![
            Just('a'),
            Just('é'),
            Just('🎉'),
            Just('"'),
            Just('\\'),
            Just(' '),
            Just('Z'),
            Just('0'),
        ]
    }

    fn entry() -> impl Strategy<Value = (String, String)> {
        (
            proptest::collection::vec(item_char(), 0..50)
                .prop_map(|chars| chars.into_iter().collect::<String>()),
            proptest::collection::vec(item_char(), 0..24)
                .prop_map(|chars| chars.into_iter().collect::<String>()),
        )
    }

    fn prefix_sizes(entries: &[(String, String)]) -> Vec<usize> {
        if entries.is_empty() {
            return vec![page_chars(&[], None, false)];
        }
        let texts: Vec<String> = entries.iter().map(|(item, _)| item.clone()).collect();
        (1..=texts.len())
            .map(|k| {
                let partial = k < texts.len();
                let cursor = partial.then(|| entries[k - 1].1.as_str());
                page_chars(&texts[..k], cursor, partial)
            })
            .collect()
    }

    fn around(size: usize) -> impl Strategy<Value = u32> {
        let size = u32::try_from(size).unwrap_or(u32::MAX).max(1);
        prop_oneof![
            Just(size.saturating_sub(1).max(1)),
            Just(size),
            Just(size.saturating_add(1)),
        ]
    }

    fn cases() -> impl Strategy<Value = (Vec<(String, String)>, u32, u32)> {
        proptest::collection::vec(entry(), 0..20).prop_flat_map(|entries| {
            let sizes = prefix_sizes(&entries);
            let max_messages = 0u32..=u32::try_from(entries.len()).unwrap_or(0).saturating_add(4);
            (
                Just(entries),
                max_messages,
                prop::sample::select(sizes).prop_flat_map(around),
            )
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]
        #[test]
        fn kept_prefix_is_the_longest_that_fits_both_limits(
            (entries, max_messages, max_chars) in cases()
        ) {
            assert_bound(
                entries,
                Limits {
                    max_messages_per_call: max_messages,
                    max_chars_per_call: max_chars,
                },
            )?;
        }
    }
}
