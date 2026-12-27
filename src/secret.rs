//! Deciding whether a piece of copied text is a password.
//!
//! Password managers' browser extensions generally can't tag what they copy
//! as secret, so tags alone miss them. This module covers the gap with the
//! copy's source URL where the browser provides one, and a guess otherwise.

/// Proton Pass's Chrome Web Store IDs (stable, beta). Chromium browsers record
/// the URL a copy came from, and for the extension's popup that is its own page.
const PASSWORD_MANAGER_EXTENSIONS: [&str; 2] = [
    "ghmbeldphafepmbegfdlkpapadhbakde",
    "hlaiofkbmjenhgeinjlmkafaipackfjh",
];

pub fn is_password_manager_url(url: &str) -> bool {
    url.strip_prefix("chrome-extension://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|id| PASSWORD_MANAGER_EXTENSIONS.contains(&id))
}

/// Prefixes of well-known API keys and tokens.
const TOKEN_PREFIXES: [&str; 14] = [
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
    "npm_",
];

const STRONG_SYMBOLS: &str = "!@#$%^&*?+~";
const SEPARATORS: &str = "-_";

pub fn looks_like_secret(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with("-----BEGIN ") && text.contains("PRIVATE KEY-----") {
        return true;
    }
    if !(8..=512).contains(&text.len()) || !text.chars().all(|c| c.is_ascii_graphic()) {
        return false;
    }
    if text.len() >= 16 && TOKEN_PREFIXES.iter().any(|p| text.starts_with(p)) {
        return true;
    }
    if is_jwt(text) || is_numbered_passphrase(text) {
        return true;
    }
    text.len() <= 128 && !is_email(text) && looks_random(text)
}

fn is_jwt(text: &str) -> bool {
    text.starts_with("eyJ") && text.len() > 40 && text.matches('.').count() == 2
}

fn is_email(text: &str) -> bool {
    text.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty()
            && host.contains('.')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    })
}

/// Memorable passwords such as `Unlit5-Sponge3-Cobalt0`.
fn is_numbered_passphrase(text: &str) -> bool {
    let words: Vec<&str> = text.split(['-', '_', '.', ',']).collect();
    let numbered = words
        .iter()
        .filter(|w| w.ends_with(|c: char| c.is_ascii_digit()))
        .count();
    words.len() >= 3
        && numbered >= 2
        && words.iter().all(|w| {
            let letters = w.trim_end_matches(|c: char| c.is_ascii_digit());
            letters.len() >= 3
                && letters.starts_with(|c: char| c.is_ascii_uppercase())
                && letters[1..].chars().all(|c| c.is_ascii_lowercase())
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Lower,
    Upper,
    Digit,
    Symbol,
    Separator,
}

fn looks_random(text: &str) -> bool {
    let mut classes = Vec::with_capacity(text.len());
    for c in text.chars() {
        classes.push(match c {
            'a'..='z' => Class::Lower,
            'A'..='Z' => Class::Upper,
            '0'..='9' => Class::Digit,
            c if STRONG_SYMBOLS.contains(c) => Class::Symbol,
            c if SEPARATORS.contains(c) => Class::Separator,
            // Brackets, slashes, dots, quotes...: code, paths, URLs, versions.
            _ => return false,
        });
    }
    let has = |class| classes.contains(&class);
    if has(Class::Lower) && has(Class::Upper) && has(Class::Digit) && has(Class::Symbol) {
        return true;
    }
    // Two different symbols amid mixed letters. Two of the same kind is more
    // likely Markdown, as in `**ImportantNote**`.
    let mut symbols: Vec<char> = text
        .chars()
        .filter(|&c| STRONG_SYMBOLS.contains(c))
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    if text.len() >= 12 && symbols.len() >= 2 && has(Class::Lower) && has(Class::Upper) {
        return true;
    }
    // Hashes, UUIDs and commit IDs are copied all the time and are not secret.
    if text.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return false;
    }
    if classes.len() < 12 {
        return false;
    }
    if has(Class::Lower) && has(Class::Upper) && has(Class::Digit) && has_unusual_letter_pairs(text)
    {
        return true;
    }
    // Random text keeps switching between kinds of characters. A capital
    // followed by a lowercase letter is just the start of a word, and
    // separators are how identifiers are built, so neither counts.
    let switches = classes
        .windows(2)
        .filter(|w| {
            w[0] != w[1]
                && !(w[0] == Class::Upper && w[1] == Class::Lower)
                && !w.contains(&Class::Separator)
        })
        .count();
    // Symbols among letters are rare outside passwords, so less proof is needed.
    let needed = if has(Class::Symbol) { 25 } else { 36 };
    switches * 100 >= (classes.len() - 1) * needed
}

/// The most frequent letter pairs in English, which most identifiers use too.
const COMMON_PAIRS: &str = "th he in er an re on at en nd ti es or te of ed is it al ar st to nt ng \
    se ha as ou io le ve co me de hi ri ro ic ne ea ra ce li ch ll be ma si om ur ca el ta la ns di \
    fo ho pe ec pr no ct us ac ot il tr ly nc et ut ss so rs un lo wa ge ie wh ee wi em ad ol rt po \
    we na ul ni ts mo ow pa im mi ai sh ir su id os iv ia am fi ci vi pl ig tu ev ld ry mp fe bl ab \
    gh ty op wo sa ay ex ke ui ag ok oo up ap ep od oc bo da";

fn has_unusual_letter_pairs(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let pairs: Vec<&str> = (1..lower.len())
        .map(|i| &lower[i - 1..=i])
        .filter(|p| p.bytes().all(|b| b.is_ascii_lowercase()))
        .collect();
    let common = pairs
        .iter()
        .filter(|p| COMMON_PAIRS.split_whitespace().any(|c| c == **p))
        .count();
    pairs.len() >= 5 && common * 100 < pairs.len() * 40
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_passwords_and_tokens() {
        for s in [
            "Summer2024!",
            "xK9#mQ2$vL7@",
            "aB3dE5fG7hJ9kL2m",
            "Unlit5-Sponge3-Cobalt0",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "AKIAIOSFODNN7EXAMPLE",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N",
        ] {
            assert!(looks_like_secret(s), "missed {s}");
        }
    }

    #[test]
    fn leaves_everyday_text_alone() {
        for s in [
            "",
            "hello",
            "Hello there, this is a sentence with 1 number!",
            "https://example.com/Path?id=Abc123&x=Y9",
            "John.Doe1+tag@Gmail.com",
            "/Users/me/Documents/Report2024.pdf",
            "getUserById",
            "MacBookPro16",
            "HTMLInputElement",
            "utf8mb4_0900_ai_ci",
            "claude/tender-brown-v9e5ek",
            "v1.2.3-Beta",
            "3acc79c0c4b1f0d2e5a6b7c8d9e0f1a2b3c4d5e6",
            "550e8400-e29b-41d4-a716-446655440000",
            "+421 900 123 456",
            "+421900123456",
            "SK3112000000198742637541",
            "Content-Security-Policy",
            "INV-2024-00123",
            "iPhone15ProMax",
            "**ImportantNote**",
            "getUser2ByIdOrName",
            "Zmluva2024Podpisana",
            "Faktura_Oktober_2026",
            "UTF8StringEncoding",
            "Base64DecodeError",
            "IMG_20261014_Sunset",
            "Screenshot2026Final",
            "Int32ToFloat64Map",
            "org.nspasteboard.ConcealedType",
            "let x = Foo1(&bar);",
        ] {
            assert!(!looks_like_secret(s), "false alarm on {s}");
        }
    }

    #[test]
    fn catches_nearly_all_generated_passwords() {
        // Small deterministic generator, so the measured rate never wobbles.
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % n
        };
        let alnum = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let full = format!("{alnum}!@#$%^&*");
        for (name, set, min) in [
            ("with symbols", full.as_str(), 97),
            ("letters+digits", alnum, 90),
        ] {
            let set = set.as_bytes();
            let caught = (0..5000)
                .filter(|_| {
                    let pw: String = (0..16).map(|_| set[next(set.len())] as char).collect();
                    looks_like_secret(&pw)
                })
                .count();
            println!("{name}: {:.1}% caught", caught as f64 / 50.0);
            assert!(caught * 100 >= 5000 * min, "{name}: only {caught}/5000");
        }
    }

    #[test]
    fn recognises_proton_pass_by_source_url() {
        assert!(is_password_manager_url(
            "chrome-extension://ghmbeldphafepmbegfdlkpapadhbakde/popup.html#/share/1"
        ));
        assert!(!is_password_manager_url(
            "https://ghmbeldphafepmbegfdlkpapadhbakde/popup.html"
        ));
        assert!(!is_password_manager_url(
            "chrome-extension://someotherextension/"
        ));
    }
}
