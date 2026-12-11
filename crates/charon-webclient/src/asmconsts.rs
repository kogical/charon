//! Extracting the `EM_ASM` table (`ASM_CONSTS`) from `WebClient.js`.
//!
//! Release builds strip the JS source of each `EM_ASM` block from linear memory; the glue keeps it
//! in an object literal keyed by the address the engine passes (`Gr={9165958:(e,r)=>...,...}` when
//! minified). This module finds that literal and returns each entry's source text.

use std::collections::HashMap;

/// Map of `EM_ASM` code address → JS source of the arrow function, e.g. `"()=>(...)"`.
///
/// Several object literals in the glue look alike (`{327739:l=>...}`); the table is the one with
/// the most entries. Returns an empty map if none is found.
#[must_use]
pub fn parse_asm_consts(js: &str) -> HashMap<u32, String> {
    let mut best = HashMap::new();
    let mut from = 0;
    while let Some(start) = find_table(js.as_bytes(), from) {
        let table = parse_table(js, start);
        if table.len() > best.len() {
            best = table;
        }
        from = start;
    }
    best
}

fn parse_table(js: &str, start: usize) -> HashMap<u32, String> {
    let b = js.as_bytes();
    let mut out = HashMap::new();
    let mut i = start;
    while let Some((key, after)) = parse_key(b, i) {
        i = after + 1;
        let val_start = i;
        let Some(end) = skip_expr(b, i) else {
            break;
        };
        out.insert(key, js[val_start..end].trim().to_owned());
        i = end;
        // Separator: `,` (possibly with whitespace) then the next key, or `}`.
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b',' {
            break;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    out
}

/// A numeric object key at `i` followed by `:`, as `(value, index of the ':')`.
///
/// Minifiers print keys in their shortest form, so a round address like 9410000 becomes `941e4`.
fn parse_key(b: &[u8], mut i: usize) -> Option<(u32, usize)> {
    let digits = |i: &mut usize| {
        let s = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - s
    };
    let start = i;
    if digits(&mut i) == 0 {
        return None;
    }
    let mut value: u64 = std::str::from_utf8(&b[start..i]).ok()?.parse().ok()?;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        let exp_start = i;
        if digits(&mut i) == 0 {
            return None;
        }
        let exp: u32 = std::str::from_utf8(&b[exp_start..i]).ok()?.parse().ok()?;
        value = value.checked_mul(10u64.checked_pow(exp)?)?;
    }
    (b.get(i) == Some(&b':')).then_some(())?;
    Some((u32::try_from(value).ok()?, i))
}

/// Position of the first key of the next `{<address>:<arrow function>` literal after `from`, where
/// the address is at least 1000.
fn find_table(b: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < b.len() {
        if b[i] == b'{' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let k = j;
            // The first key may be minified with an exponent too (`1e7:`).
            if let Some((key, j)) = parse_key(b, k)
                && key >= 1_000
                && b[j + 1..]
                    .iter()
                    .find(|c| !c.is_ascii_whitespace())
                    .is_some_and(|&c| c == b'(' || c.is_ascii_alphabetic())
                && b[j + 1..].windows(2).take(400).any(|w| w == b"=>")
            {
                return Some(k);
            }
        }
        i += 1;
    }
    None
}

/// Index just past one JS expression starting at `i`: stops at a top-level `,` or at the `}` that
/// closes the enclosing literal. Tracks brackets, strings and template literals.
fn skip_expr(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            b',' if depth == 0 => return Some(i),
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minified_table() {
        let js = r#"var x={a:1},y={327739:l=>{f()}},Gr={9165958:(e,r)=>{console.log("a,b}",e)},9166075:()=>(d.x?1:0),9166919:e=>`${e},}`};function f(){}"#;
        let m = parse_asm_consts(js);
        assert_eq!(m.len(), 3);
        assert_eq!(m[&9_165_958], r#"(e,r)=>{console.log("a,b}",e)}"#);
        assert_eq!(m[&9_166_075], "()=>(d.x?1:0)");
        assert_eq!(m[&9_166_919], "e=>`${e},}`");
    }

    #[test]
    fn parses_exponent_keys() {
        // 0.750 minifies the round address 9410000 as `941e4`; parsing must not stop there.
        let js = "Gr={9409996:()=>1,941e4:()=>{f()},9410002:e=>e};";
        let m = parse_asm_consts(js);
        assert_eq!(m.len(), 3);
        assert_eq!(m[&9_410_000], "()=>{f()}");
        assert_eq!(m[&9_410_002], "e=>e");
    }

    #[test]
    fn missing_table_is_empty() {
        assert!(parse_asm_consts("var a={1:2};").is_empty());
    }

    /// The shortest form a minifier prints `n` in (`9410000` → `941e4`).
    fn minified_key(n: u32) -> String {
        let plain = n.to_string();
        let zeros = plain.len() - plain.trim_end_matches('0').len();
        if n != 0 && zeros > 2 {
            format!("{}e{zeros}", &plain[..plain.len() - zeros])
        } else {
            plain
        }
    }

    proptest::proptest! {
        /// Any table of arrow functions comes back out, whatever its keys and bodies hold.
        #[test]
        fn finds_any_generated_table(
            entries in proptest::collection::btree_map(
                1_000u32..20_000_000,
                proptest::sample::select(vec![
                    "()=>1", "e=>e", "(e,r)=>{f(e,r)}", r#"()=>{g("a,}b")}"#,
                    "e=>`${e},}`", "()=>(d.x?[1,2]:{a:3})", "e=>{x='}'+e}",
                ]),
                1..12,
            ),
            round in 1_000u32..2_000,
            noise in "[a-z={}:, ]{0,40}",
        ) {
            let mut entries = entries;
            // Make one address round, so the minifier prints it with an exponent.
            entries.insert(round * 10_000, "()=>{f()}");
            let body: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}:{v}", minified_key(*k)))
                .collect();
            let js = format!("var x={{a:1}};{noise};var Gr={{{}}};function f(){{}}", body.join(","));
            let m = parse_asm_consts(&js);
            let want: HashMap<u32, String> =
                entries.into_iter().map(|(k, v)| (k, v.to_owned())).collect();
            proptest::prop_assert_eq!(m, want);
        }

        #[test]
        fn never_panics(js in "[0-9a-z{}():=>,`'\"\\\\ e]{0,200}") {
            let _ = parse_asm_consts(&js);
        }
    }
}
