//! User search text as an FTS5 expression (FR-018, research.md R11).

/// `MATCH` expression for a user query.
///
/// Bare words and `"phrases"` become quoted strings, with any internal `"` doubled.
/// `OR` stays an operator when it stands between two terms. A trailing `*` on a word
/// or a quoted phrase is a prefix query. Every other character is literal text inside
/// quotes, so the result is never an FTS5 syntax error.
pub fn expression(query: &str) -> String {
    render(&tokenize(query))
}

enum Token {
    Term(String),
    Prefix(String),
    Or,
}

fn tokenize(query: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < query.len() {
        let rest = &query[index..];
        let ch = rest.chars().next().expect("index is on a char boundary");
        if ch.is_whitespace() || ch == '\0' {
            index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            match rest[1..].find('"') {
                Some(end) => {
                    let content = without_nul(&rest[1..1 + end]);
                    index += end + 2;
                    let prefix = consume_prefix_star(query, &mut index);
                    push_text(&mut tokens, content, prefix);
                }
                None => {
                    push_text(&mut tokens, "\"".to_string(), false);
                    index += 1;
                }
            }
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '\0' || c == '"')
            .unwrap_or(rest.len());
        push_raw(&mut tokens, &rest[..end]);
        index += end;
    }
    tokens
}

fn consume_prefix_star(query: &str, index: &mut usize) -> bool {
    let mut chars = query[*index..].chars();
    if chars.next() != Some('*') {
        return false;
    }
    let boundary = match chars.next() {
        None => true,
        Some(c) => c.is_whitespace() || c == '\0' || c == '"',
    };
    if boundary {
        *index += 1;
    }
    boundary
}

fn push_text(tokens: &mut Vec<Token>, content: String, prefix: bool) {
    if prefix {
        tokens.push(Token::Prefix(content));
    } else {
        tokens.push(Token::Term(content));
    }
}

fn push_raw(tokens: &mut Vec<Token>, raw: &str) {
    if raw == "OR" {
        tokens.push(Token::Or);
        return;
    }
    if let Some(word) = raw.strip_suffix('*')
        && is_word(word)
    {
        tokens.push(Token::Prefix(word.to_string()));
        return;
    }
    tokens.push(Token::Term(raw.to_string()));
}

fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_word_char)
}

/// Letters, digits, `_`, and non-ASCII. Anything else is literal text.
fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()
}

fn without_nul(text: &str) -> String {
    if text.contains('\0') {
        text.chars().filter(|c| *c != '\0').collect()
    } else {
        text.to_string()
    }
}

fn render(tokens: &[Token]) -> String {
    let mut parts = Vec::new();
    let mut pending_or = false;
    let mut after_term = false;
    for token in tokens {
        match token {
            Token::Or => {
                if after_term {
                    pending_or = true;
                    after_term = false;
                } else if pending_or {
                    parts.push("OR".to_string());
                    parts.push(quote("OR"));
                    pending_or = false;
                    after_term = true;
                } else {
                    parts.push(quote("OR"));
                    after_term = true;
                }
            }
            Token::Term(text) => {
                emit_term(&mut parts, &mut pending_or, text, false);
                after_term = true;
            }
            Token::Prefix(text) => {
                emit_term(&mut parts, &mut pending_or, text, true);
                after_term = true;
            }
        }
    }
    if pending_or {
        parts.push(quote("OR"));
    }
    if parts.is_empty() {
        "\"\"".to_string()
    } else {
        parts.join(" ")
    }
}

fn emit_term(parts: &mut Vec<String>, pending_or: &mut bool, text: &str, prefix: bool) {
    if *pending_or {
        parts.push("OR".to_string());
        *pending_or = false;
    }
    let mut piece = quote(text);
    if prefix {
        piece.push('*');
    }
    parts.push(piece);
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if c == '"' {
            out.push('"');
        }
        if c != '\0' {
            out.push(c);
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rusqlite::Connection;

    const DOCS: &[&str] = &[
        "alpha",
        "beta",
        "hello world today",
        "hello there world",
        "reunion",
        "reunión",
        "real",
        "reun",
        "NOT red",
        "red",
        "blue",
        "red blue",
        "red AND blue",
        "one two",
        "two one",
        "OR",
        "foo",
        "foobar",
        "foo bar",
        "foo xx bar",
        "hello",
        "hellohello",
    ];

    fn open_fts(docs: &[&str]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(text, tokenize='unicode61 remove_diacritics 2')",
        )
        .unwrap();
        for doc in docs {
            conn.execute("INSERT INTO t(text) VALUES (?1)", [*doc])
                .unwrap();
        }
        conn
    }

    /// Texts that `query` matches, ordered by raw bytes.
    fn matching(query: &str) -> Vec<String> {
        let conn = open_fts(DOCS);
        let expr = expression(query);
        let mut stmt = conn.prepare("SELECT text FROM t WHERE t MATCH ?1").unwrap();
        let mut rows = stmt
            .query([expr.as_str()])
            .unwrap_or_else(|err| panic!("query {query:?} -> {expr:?}: {err}"));
        let mut found = Vec::new();
        loop {
            match rows.next() {
                Ok(Some(row)) => found.push(row.get::<_, String>(0).unwrap()),
                Ok(None) => break,
                Err(err) => panic!("query {query:?} -> {expr:?}: {err}"),
            }
        }
        found.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        found
    }

    fn assert_hits(query: &str, expected: &[&str]) {
        let mut expected: Vec<String> = expected.iter().map(|text| (*text).to_string()).collect();
        expected.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        assert_eq!(matching(query), expected, "query {query:?}");
    }

    #[test]
    fn bare_word_matches_that_token() {
        assert_hits("alpha", &["alpha"]);
    }

    #[test]
    fn quoted_phrase_matches_only_adjacent_tokens() {
        assert_hits("\"hello world\"", &["hello world today"]);
    }

    #[test]
    fn or_matches_either_term() {
        assert_hits(
            "red OR blue",
            &["NOT red", "blue", "red", "red AND blue", "red blue"],
        );
        assert_hits("foo OR OR", &["OR", "foo", "foo bar", "foo xx bar"]);
    }

    #[test]
    fn trailing_star_on_a_word_is_a_prefix() {
        assert_hits("reun*", &["reun", "reunion", "reunión"]);
        assert_hits("\"reun\"*", &["reun", "reunion", "reunión"]);
    }

    #[test]
    fn and_and_not_are_literal_words() {
        assert_hits("red AND blue", &["red AND blue"]);
        assert_hits("NOT red", &["NOT red"]);
    }

    #[test]
    fn lowercase_or_is_not_the_operator() {
        assert_hits("red or blue", &[]);
    }

    #[test]
    fn plus_between_words_is_literal() {
        assert_hits("one + two", &["one two", "two one"]);
    }

    #[test]
    fn colon_is_literal_text() {
        assert_hits("hello:world", &["hello world today"]);
        assert_hits("hello : world", &["hello there world", "hello world today"]);
    }

    #[test]
    fn caret_is_not_an_initial_token_anchor() {
        assert_hits("^one", &["one two", "two one"]);
        assert_hits("^ one", &["one two", "two one"]);
        assert_hits("^^one", &["one two", "two one"]);
    }

    #[test]
    fn separated_star_is_literal_and_mid_star_is_not_a_prefix() {
        assert_hits(
            "hello *",
            &["hello", "hello there world", "hello world today"],
        );
        assert_hits("foo*bar", &["foo bar"]);
        assert_hits("foo**", &["foo", "foo bar", "foo xx bar"]);
        assert_hits("***", &[]);
    }

    #[test]
    fn unclosed_quote_is_literal() {
        assert_hits(
            "\"hello",
            &["hello", "hello there world", "hello world today"],
        );
        assert_hits("\"", &[]);
    }

    #[test]
    fn dangling_or_is_the_word_or() {
        assert_hits("OR", &["OR"]);
        assert_hits("OR OR", &["OR"]);
        assert_hits("OR red", &[]);
        assert_hits("red OR", &[]);
    }

    #[test]
    fn empty_query_matches_nothing() {
        assert_hits("", &[]);
        assert_hits("   ", &[]);
    }

    fn fts_accepts(expr: &str) -> Result<(), rusqlite::Error> {
        let conn = open_fts(&[]);
        let mut stmt = conn.prepare("SELECT rowid FROM t WHERE t MATCH ?1")?;
        let mut rows = stmt.query([expr])?;
        while rows.next()?.is_some() {}
        Ok(())
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]
        #[test]
        fn no_generated_string_yields_an_fts5_syntax_error(query in any::<String>()) {
            let expr = expression(&query);
            if let Err(err) = fts_accepts(&expr) {
                return Err(TestCaseError::fail(format!(
                    "query {query:?} -> {expr:?}: {err}"
                )));
            }
        }

        /// Queries built from FTS5 syntax pieces, which `any::<String>()` rarely produces.
        #[test]
        fn no_syntax_heavy_query_yields_an_fts5_syntax_error(
            parts in proptest::collection::vec(
                prop_oneof![
                    Just("\"".to_string()), Just("*".to_string()), Just("OR".to_string()),
                    Just("or".to_string()), Just("AND".to_string()), Just("NOT".to_string()),
                    Just("NEAR".to_string()), Just("NEAR(".to_string()), Just("(".to_string()),
                    Just(")".to_string()), Just(":".to_string()), Just("^".to_string()),
                    Just("-".to_string()), Just("+".to_string()), Just("{".to_string()),
                    Just("}".to_string()), Just("text:".to_string()), Just(" ".to_string()),
                    Just("\0".to_string()), Just("reunión".to_string()), Just("🎉".to_string()),
                    "[a-z]{1,6}",
                ],
                0..12,
            ),
            glue in proptest::collection::vec(prop_oneof![Just(""), Just(" ")], 12),
        ) {
            let query: String = parts
                .iter()
                .zip(glue.iter())
                .map(|(part, sep)| format!("{part}{sep}"))
                .collect();
            let expr = expression(&query);
            if let Err(err) = fts_accepts(&expr) {
                return Err(TestCaseError::fail(format!(
                    "query {query:?} -> {expr:?}: {err}"
                )));
            }
        }
    }
}
