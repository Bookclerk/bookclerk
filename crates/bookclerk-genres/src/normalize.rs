//! Label normalization: the one spelling every lookup key and every incoming
//! label is reduced to before comparison.

/// Reduces a genre label to its lookup key.
///
/// The key is lower case, with typographic apostrophes and plain apostrophes
/// removed (so "Children’s" and "childrens" meet), `&` spelled "and", every
/// other run of non-alphanumeric characters turned into one
/// space, and no leading or trailing space. "Sci-Fi & Fantasy" becomes
/// "sci fi and fantasy".
///
/// # Arguments
///
/// * `label` - A label as a store, a metadata source or the vocabulary
///   file wrote it.
///
/// # Returns
///
/// The lookup key; empty when the label holds no letters or digits.
pub fn label_key(label: &str) -> String {
    let mut key = String::with_capacity(label.len());
    // True when the last character pushed was a separator (or nothing has
    // been pushed yet), so runs of punctuation collapse into one space.
    let mut after_space = true;
    for c in label.chars() {
        match c {
            '\'' | '\u{2019}' | '\u{2018}' | '\u{02BC}' => {}
            '&' => {
                if !after_space {
                    key.push(' ');
                }
                key.push_str("and ");
                after_space = true;
            }
            c if c.is_alphanumeric() => {
                key.extend(c.to_lowercase());
                after_space = false;
            }
            _ => {
                if !after_space {
                    key.push(' ');
                    after_space = true;
                }
            }
        }
    }
    if key.ends_with(' ') {
        key.pop();
    }
    key
}

/// Measures how alike two lookup keys are, from 0 (nothing shared) to 100
/// (identical).
///
/// The score is one minus the Levenshtein distance over the longer key's
/// length, counted in characters, rounded down to a whole percent.
///
/// # Arguments
///
/// * `a` - One lookup key.
/// * `b` - The other lookup key.
///
/// # Returns
///
/// The similarity percentage; 100 for two empty keys.
pub fn similarity(a: &str, b: &str) -> u8 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 100;
    }
    // One row of the edit-distance table, reused for each character of `a`.
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(diagonal + 1);
        }
    }
    let distance = row[b.len()];
    let kept = longest.saturating_sub(distance);
    // `kept <= longest`, so the quotient is at most 100 and fits a u8.
    u8::try_from(kept * 100 / longest).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_ignore_case_punctuation_and_apostrophes() {
        assert_eq!(label_key("Sci-Fi & Fantasy"), "sci fi and fantasy");
        assert_eq!(label_key("Children’s"), "childrens");
        assert_eq!(
            label_key("  Mystery,  Thriller &Suspense "),
            "mystery thriller and suspense"
        );
        assert_eq!(label_key("LGBTQIA+"), "lgbtqia");
        assert_eq!(label_key("--"), "");
    }

    #[test]
    fn similarity_counts_edits_over_the_longer_key() {
        assert_eq!(similarity("thriller", "thriller"), 100);
        assert_eq!(similarity("thrillers", "thriller"), 88);
        assert_eq!(similarity("", ""), 100);
        assert_eq!(similarity("abc", ""), 0);
    }
}
