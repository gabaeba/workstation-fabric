use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use super::scan::{self, Found};
use super::service::{TEXTS, pieces};
use super::*;

fn marks(text: &str) -> (usize, usize) {
    (text.matches('“').count(), text.matches('”').count())
}

/// What is wrong with a translation, if anything is.
fn problem(language: Language, key: &str, found: &Found, entry: &Entry) -> Option<String> {
    let forms: Vec<&String> = match (entry, &found.count) {
        (Entry::One(text), None) => vec![text],
        (Entry::Forms(forms), Some(_)) if forms.len() == language.forms() => forms.iter().collect(),
        (_, None) => return Some("takes one text, not a list".into()),
        (_, Some(_)) => return Some(format!("takes a list of {}", language.forms())),
    };
    let places = |text: &str| -> BTreeSet<String> {
        let names = pieces(text).filter_map(|(_, name)| name.map(String::from));
        names.collect()
    };
    let wanted = places(key);
    for form in forms {
        if form.trim().is_empty() && !key.contains("|") {
            return Some("is empty".into());
        }
        if places(form) != wanted {
            return Some(format!("has {:?}, not {wanted:?}", places(form)));
        }
        // They mark names of controls, which the Guide draws bold.
        if marks(form) != marks(key) {
            return Some("needs the same “ and ” as the English".into());
        }
    }
    None
}

/// A text without a translation shows in English in the middle of the others, and
/// a wrong place shows its name in braces.
#[test]
fn every_language_has_every_text_of_the_source() {
    let texts = scan::texts();
    let mut wrong = Vec::new();
    for (key, found) in &texts {
        for (_, name) in pieces(key) {
            let named = name.is_none_or(|n| {
                found.at.iter().any(|at| at.starts_with("service.rs"))
                    || found.values.iter().any(|v| v == n)
                    || found.count.as_deref() == Some(n)
            });
            if !named {
                wrong.push(format!(
                    "source: {key:?} names {name:?}, which gets no value"
                ));
            }
        }
    }
    for language in Language::ALL.into_iter().skip(1) {
        let have: BTreeMap<String, Entry> =
            serde_json::from_str(language.file()).expect("a file of texts");
        let mut missing = Vec::new();
        for (key, found) in &texts {
            match have.get(key) {
                None => missing.push(serde_json::json!({
                    "text": key, "number": found.count, "at": found.at,
                })),
                Some(entry) => wrong.extend(
                    problem(language, key, found, entry)
                        .map(|why| format!("{language:?}: {key:?} {why}")),
                ),
            }
        }
        let gone = have.keys().filter(|key| !texts.contains_key(*key));
        wrong.extend(gone.map(|key| format!("{language:?}: {key:?} is no longer in the source")));
        if !missing.is_empty() {
            let folder = std::env::temp_dir().join("wsf-missing-texts");
            std::fs::create_dir_all(&folder).expect("a folder");
            let file = folder.join(format!("{language:?}.json"));
            let list = serde_json::to_string_pretty(&missing).expect("a list");
            std::fs::write(&file, list).expect("a file");
            let (count, file) = (missing.len(), file.display());
            wrong.push(format!("{language:?}: {count} missing, listed in {file}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The service can change its words without the app: then this list must follow.
#[test]
fn the_texts_of_the_service_are_in_its_source() {
    let mut said = Vec::new();
    for part in ["wsf-core", "wsf-platform", "wsf-update", "wsf-cli"] {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../{part}/src"));
        said.extend(scan::files(&folder).iter().map(|f| scan::in_one_line(f)));
    }
    // The service puts some texts together: "{}'s {} plays on {}" from "sound" and
    // "the speakers". Each part must be a whole one between quotes and places.
    let whole: HashSet<&str> = (said.iter())
        .flat_map(|text| text.split(['"', '{', '}']))
        .collect();
    fn together(words: &str, whole: &HashSet<&str>) -> bool {
        words.is_empty()
            || (words.char_indices().map(|(at, c)| at + c.len_utf8()))
                .any(|at| whole.contains(&words[..at]) && together(&words[at..], whole))
    }
    let known =
        |words: &str| said.iter().any(|text| text.contains(words)) || together(words, &whole);
    let gone: Vec<_> = (TEXTS.iter())
        .filter(|key| !pieces(key).all(|(words, _)| known(words)))
        .collect();
    assert!(gone.is_empty(), "no longer in the service: {gone:#?}");
}

#[test]
fn a_number_picks_its_form() {
    let form = |language: Language, numbers: &[u64]| -> Vec<usize> {
        numbers.iter().map(|n| language.form(*n)).collect()
    };
    let numbers = [0, 1, 2, 5, 11, 21, 22, 25, 111, 101];
    assert_eq!(
        form(Language::Russian, &numbers),
        [2, 0, 1, 2, 2, 0, 1, 2, 2, 0]
    );
    assert_eq!(form(Language::German, &[0, 1, 2]), [1, 0, 1]);
    assert_eq!(form(Language::French, &[0, 1, 2]), [0, 0, 1]);
    assert_eq!(form(Language::Portuguese, &[0, 1, 2]), [0, 0, 1]);
    assert_eq!(form(Language::Japanese, &[0, 1, 2]), [0, 0, 0]);
}

#[test]
fn the_system_language_is_the_first_known_one() {
    let first = |locales: &[&str]| Language::first_of(locales.iter().map(|l| l.to_string()));
    for (locales, language) in [
        (&["pt-PT"][..], Language::Portuguese),
        (&["es-ES"], Language::Spanish),
        (&["de-AT", "en"], Language::German),
        (&["zh-Hans-CN"], Language::Chinese),
        (&["zh_CN.UTF-8"], Language::Chinese),
        (&["zh-TW", "ja-JP"], Language::Japanese),
        (&["zh-Hant-HK"], Language::English),
        (&["nl-NL", "fr-BE", "en-US"], Language::French),
        (&["en-US", "pt-BR"], Language::English),
        (&["C"], Language::English),
        (&[], Language::English),
    ] {
        assert_eq!(first(locales), language, "{locales:?}");
    }
}

/// A device can be named after a place, and its name must stay a name.
#[test]
fn values_are_not_read_as_places() {
    let (name, kind) = ("{kind}", "PC");
    assert_eq!(
        tr!("{name} controls this {kind}", name, kind),
        "{kind} controls this PC"
    );
    assert_eq!(fill("{a} and {b", &[("a", &1)]), "1 and {b");
}

/// The words around a text are found first, also where the text in them begins
/// with a path or a number, which could be anything; and a store's or an input's
/// name is a text of its own.
#[test]
fn the_outer_text_is_found_before_the_one_in_it() {
    set(Some(Language::German));
    let around = |key: &str, why: &str| {
        let key = current().unwrap().text(key).expect("a translation");
        fill(key, &[("why", &service(why))])
    };
    for inner in [
        "64 files wait to be sent already",
        r"D:\Docs is not a file; folders are not sent",
        r"C:\missing is not a folder",
        "too many files",
    ] {
        assert_ne!(service(inner), inner);
        for (before, key) in [
            ("configuration error: ", "configuration error: {why}"),
            ("I/O error: ", "I/O error: {why}"),
        ] {
            assert_eq!(service(&format!("{before}{inner}")), around(key, inner));
        }
    }
    // Words that stand behind another text are the outer ones too.
    assert_eq!(
        service("could not start X: y; every file was put back"),
        around("{why}; every file was put back", "could not start X: y")
    );

    let dpapi = "Windows data protection (DPAPI)";
    for store in [dpapi, "macOS keychain", "Secret Service"] {
        let to = service("a file in the home, moving to Secret Service");
        let to = to.replace(&service("Secret Service"), &service(store));
        let moving = format!("a file in the home, moving to {store}");
        assert_eq!(service(&moving), to);
        let why = "the default keyring is not saved to disk";
        let because = service(&format!("{moving} ({why})"));
        assert!(because.contains(&service(store)), "{because}");
        assert!(because.contains(&service(why)), "{because}");
        let missing = service(&format!(
            "cannot read the identity key from the {store}: timed out"
        ));
        assert!(missing.contains(&service(store)), "{missing}");
    }
    let warned = service("DELL U2723QE does not list input 31; added anyway");
    assert!(warned.contains(&service("input 31")), "{warned}");
    assert!(warned.starts_with("DELL U2723QE "), "{warned}");
    // An input with a name keeps it.
    let named = service("switch DELL U2723QE to HDMI 1");
    assert!(named.contains("HDMI 1"), "{named}");
    set(None);
}

/// Comments and strings of any kind hide nothing and hold no texts.
#[test]
fn the_scanner_reads_rust_as_the_compiler_does() {
    let source = r###"
        /* tr!("in a comment") /* and one in it */ msg!("still in it") */
        fn odd() {
            let raw = r#"an odd " quote and \u tr!("in a raw string")"#;
            let bytes = (b"\"", br"\", br##"a "# b"##, b'"');
            let r#type = 1 / 2 * 3;
            tr!("found, {n}", n = r"x");
        }
        fn next() { tr!(r"C:\new"); }
    "###;
    let mut found = BTreeMap::new();
    scan::read("odd.rs", source, &mut found);
    let keys: Vec<&str> = found.keys().map(String::as_str).collect();
    assert_eq!(keys, [r"C:\new", "found, {n}"]);
    assert_eq!(found["found, {n}"].at, ["odd.rs, fn odd"]);
}

#[test]
fn a_text_of_the_service_is_translated_with_the_text_in_it() {
    let catalog: &'static Catalog = Box::leak(Box::new(Catalog {
        language: Language::German,
        texts: [
            ("refused: {why}", "abgelehnt: {why}"),
            (
                "would make a loop: {name} hears this device's microphone",
                "ergäbe eine Schleife: {name} hört das Mikrofon dieses Geräts",
            ),
            ("Mac", "never a name"),
        ]
        .map(|(key, text)| (key.to_string(), Entry::One(text.into())))
        .into(),
    }));
    show(Some(catalog));
    assert_eq!(
        service("refused: would make a loop: Mac hears this device's microphone"),
        "abgelehnt: ergäbe eine Schleife: Mac hört das Mikrofon dieses Geräts"
    );
    // The reason of a driver, and a text nobody translated.
    assert_eq!(service("refused: 0x887A0005"), "abgelehnt: 0x887A0005");
    assert_eq!(service("something new"), "something new");
    set(None);
}
