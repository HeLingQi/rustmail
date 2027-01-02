fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2A6DF}'
            | '\u{2A700}'..='\u{2B73F}'
            | '\u{2B740}'..='\u{2B81F}'
            | '\u{2B820}'..='\u{2CEAF}'
            | '\u{30000}'..='\u{3134F}'
    )
}

fn push_cjk_tokens(run: &[char], out: &mut Vec<String>) {
    if run.is_empty() {
        return;
    }
    // Emit both unigrams (for 1-char queries) and adjacent bigrams (for 2+ char Chinese terms).
    for &ch in run {
        out.push(ch.to_string());
    }
    for pair in run.windows(2) {
        let mut s = String::with_capacity(pair[0].len_utf8() + pair[1].len_utf8());
        s.push(pair[0]);
        s.push(pair[1]);
        out.push(s);
    }
}

/// Tokenizes text into ASCII/Latin lowercase words plus CJK unigrams and bigrams
/// so SQLite FTS5 matches 1-char, 2-char, and multi-char Chinese queries without C tokenizers.
pub fn tokenize_for_fts(input: &str) -> String {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut cjk = Vec::new();

    for ch in input.chars().take(65_536) {
        if is_cjk(ch) {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            cjk.push(ch);
        } else if ch.is_alphanumeric() {
            if !cjk.is_empty() {
                push_cjk_tokens(&cjk, &mut tokens);
                cjk.clear();
            }
            for lower in ch.to_lowercase() {
                word.push(lower);
            }
        } else {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            if !cjk.is_empty() {
                push_cjk_tokens(&cjk, &mut tokens);
                cjk.clear();
            }
        }
    }

    if !word.is_empty() {
        tokens.push(word);
    }
    if !cjk.is_empty() {
        push_cjk_tokens(&cjk, &mut tokens);
    }
    tokens.join(" ")
}

/// Builds a safe FTS5 MATCH expression by tokenizing symmetrically and quoting every token
/// to prevent syntax errors on punctuation such as `:`, `*`, `-`, or `"`.
pub fn build_fts_query(user_query: &str) -> String {
    let mut terms = Vec::new();
    let mut word = String::new();
    let mut cjk = Vec::new();

    let flush_cjk = |cjk: &mut Vec<char>, terms: &mut Vec<String>| {
        if cjk.len() == 1 {
            terms.push(cjk[0].to_string());
        } else if cjk.len() >= 2 {
            // Bigrams alone precisely match 2+ char sequences without exploding unigram hits.
            for pair in cjk.windows(2) {
                let mut s = String::with_capacity(pair[0].len_utf8() + pair[1].len_utf8());
                s.push(pair[0]);
                s.push(pair[1]);
                terms.push(s);
            }
        }
        cjk.clear();
    };

    for ch in user_query.chars().take(256) {
        if is_cjk(ch) {
            if !word.is_empty() {
                terms.push(std::mem::take(&mut word));
            }
            cjk.push(ch);
        } else if ch.is_alphanumeric() {
            if !cjk.is_empty() {
                flush_cjk(&mut cjk, &mut terms);
            }
            for lower in ch.to_lowercase() {
                word.push(lower);
            }
        } else {
            if !word.is_empty() {
                terms.push(std::mem::take(&mut word));
            }
            if !cjk.is_empty() {
                flush_cjk(&mut cjk, &mut terms);
            }
        }
    }

    if !word.is_empty() {
        terms.push(word);
    }
    if !cjk.is_empty() {
        flush_cjk(&mut cjk, &mut terms);
    }

    terms.truncate(64);
    terms
        .into_iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_cjk_bigrams_and_ascii_words() {
        let indexed = tokenize_for_fts("周明 Spring 选品会报价单!");
        assert!(indexed.contains("spring"));
        assert!(indexed.contains("周明"));
        assert!(indexed.contains("选品"));
        assert!(indexed.contains("品会"));
        assert!(indexed.contains("报价"));
        assert!(indexed.contains("价单"));
        assert!(indexed.contains("周"));
    }

    #[test]
    fn builds_safe_fts_query_for_punctuation_and_chinese() {
        assert_eq!(build_fts_query("选品"), "\"选品\"");
        assert_eq!(
            build_fts_query("春季选品"),
            "\"春季\" AND \"季选\" AND \"选品\""
        );
        assert_eq!(
            build_fts_query("re: \"Spring\" * -foo"),
            "\"re\" AND \"spring\" AND \"foo\""
        );
        assert_eq!(build_fts_query("   \"\" ::  "), "");
        assert_eq!(build_fts_query("周"), "\"周\"");
    }
}
