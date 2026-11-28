use boat_build::dockerfile::words::{escape_literal, split_raw, word, words};
use std::collections::HashMap;

fn with_vars(input: &str, vars: &[(&str, &str)]) -> String {
    let map: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    word(input, Some(&|n: &str| map.get(n).cloned())).unwrap()
}

#[test]
fn quotes_and_escapes() {
    assert_eq!(words(r#"a "b c" 'd e' f\ g"#, None).unwrap(), vec!["a", "b c", "d e", "f g"]);
    assert_eq!(words(r#""say \"hi\"""#, None).unwrap(), vec![r#"say "hi""#]);
    assert_eq!(words(r#""""#, None).unwrap(), vec![""]);
    assert!(words("'open", None).is_err());
}

#[test]
fn expansion_rules() {
    let v = [("A", "1"), ("EMPTY", "")];
    assert_eq!(with_vars("$A-${A}x", &v), "1-1x");
    assert_eq!(with_vars("'$A' \"$A\"", &v), "$A 1");
    assert_eq!(with_vars(r"\$A", &v), "$A");
    assert_eq!(with_vars("${MISSING:-dflt} ${EMPTY:-e} ${MISSING-unset}", &v), "dflt e unset");
    assert_eq!(with_vars("[${EMPTY-not-used}]", &v), "[]", "without `:`, set-but-empty keeps the empty value");
    assert_eq!(with_vars("${A:+yes}${MISSING:+no}", &v), "yes");
    assert_eq!(with_vars("${MISSING:-${A}}", &v), "1");
    assert_eq!(with_vars("cost $5", &v), "cost $5");
    assert!(word("${A:?boom}", Some(&|_: &str| None)).is_err());
}

#[test]
fn split_raw_keeps_quotes_for_later_expansion() {
    assert_eq!(split_raw(r#"a "b c" 'd' e\ f"#).unwrap(), vec!["a", "\"b c\"", "'d'", r"e\ f"]);
}

#[test]
fn escaped_json_elements_round_trip() {
    for s in ["plain", "has space", r#"q"uo'te"#, r"back\slash"] {
        assert_eq!(word(&escape_literal(s), None).unwrap(), s);
    }
}
