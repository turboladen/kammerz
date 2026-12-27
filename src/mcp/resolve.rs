//! Turns a name the user spoke into exactly one record, or a refusal that lists
//! the candidates so the model can ask which one was meant.
//!
//! A refusal is a [`DomainError`] (`Validation` for a name that matches nothing
//! or too much, `NotFound` for an unknown roll label), so a tool passes it to
//! [`to_mcp`](super::error::to_mcp) like any other domain error.

use ::entity::{camera, film_stock, lab, lens};
use kammerz_core::display::{camera_labels, film_stock_label, film_stock_label_of, lens_labels};
use kammerz_core::error::{DomainError, DomainResult};
use kammerz_core::services::{
    camera_service::CameraService,
    film_stock_service::FilmStockService,
    lab_service::LabService,
    lens_service::LensService,
    roll_service::{RollService, RollWithDetails},
};
use sea_orm::{ActiveEnum, DatabaseConnection};

/// The most known names a refusal lists.
const KNOWN_CAP: usize = 20;

/// Finds the one candidate `query` names. Matching ignores case. A label equal to
/// the query wins outright; otherwise every whitespace-separated word of the
/// query must match the label by token. A token is a run of letters and digits,
/// and a decimal number (`2.8`) is one token. A word matches when it equals a
/// label token or is a prefix of one, except that a word ending in a digit never
/// matches a longer number: `50` matches `50mm` but not `500mm`, and `2` does
/// not match `2.8`. A word holding other punctuation (`f/2.8`) matches a run of
/// consecutive label tokens. Words match the name alone. `copy 2`, `s/n 1234`
/// (also `sn` or `serial`) and `sold` in the query must equal the label's
/// `(Copy N)`, `(S/N x)` or `(sold)` suffix.
///
/// # Errors
///
/// `DomainError::Validation` when nothing matches (the message lists the known
/// names) or when more than one candidate matches (the message lists them).
pub(crate) fn pick<'a, T>(
    kind: &str,
    query: &str,
    candidates: &'a [(T, String)],
) -> DomainResult<&'a T> {
    let wanted = query.trim().to_lowercase();
    let (plain, asked) = split_qualifiers(&wanted);
    let spelled = with_leading_zeros(&plain);
    let words: Vec<Vec<&str>> = spelled
        .split_whitespace()
        .map(tokens)
        .filter(|word| !word.is_empty())
        .collect();

    let exact: Vec<&(T, String)> = candidates
        .iter()
        .filter(|(_, label)| label.to_lowercase() == wanted)
        .collect();
    // Several labels equal to the query are an ambiguity to report, never a
    // reason to look further and settle on some other record.
    let matches = if !exact.is_empty() || (words.is_empty() && asked == Qualifiers::default()) {
        exact
    } else {
        candidates
            .iter()
            .filter(|(_, label)| {
                // The words are matched against the name alone, and a copy
                // number or serial against the suffix that carries it, so a
                // number in the name never stands in for a copy number.
                let label = label.to_lowercase();
                let (name, has) = split_suffixes(&label);
                let name = with_leading_zeros(name);
                let name_tokens = tokens(&name);
                asked
                    .copy
                    .as_ref()
                    .is_none_or(|copy| has.copy.as_ref() == Some(copy))
                    && asked
                        .serial
                        .as_ref()
                        .is_none_or(|serial| has.serial.as_ref() == Some(serial))
                    && (!asked.sold || has.sold)
                    && words.iter().all(|word| word_matches(word, &name_tokens))
            })
            .collect()
    };

    match matches.as_slice() {
        [(item, _)] => Ok(item),
        [] => Err(DomainError::Validation(format!(
            "No {kind} matches \"{query}\". Known: {}.",
            known_list(candidates)
        ))),
        several => {
            let labels: Vec<&str> = several.iter().map(|(_, label)| label.as_str()).collect();
            Err(DomainError::Validation(format!(
                "\"{query}\" matches more than one {kind}: {}. Say which.",
                labels.join(", ")
            )))
        }
    }
}

/// What tells apart items that share a name: a copy number, a serial number,
/// or having been sold.
#[derive(Debug, Default, PartialEq, Eq)]
struct Qualifiers {
    copy: Option<String>,
    serial: Option<String>,
    sold: bool,
}

/// Splits a query (in lower case) into its ordinary words and the qualifiers
/// it asks for: `copy 2`, `s/n 1234` (also `sn` or `serial`), and `sold`.
fn split_qualifiers(query: &str) -> (String, Qualifiers) {
    let bare = |word: &str| word.trim_matches(['(', ')']).to_string();
    let mut asked = Qualifiers::default();
    let mut plain: Vec<&str> = Vec::new();
    let mut words = query.split_whitespace().peekable();
    while let Some(word) = words.next() {
        match (bare(word).as_str(), words.peek()) {
            ("copy", Some(number)) => {
                asked.copy = Some(bare(number));
                words.next();
            }
            ("s/n" | "sn" | "serial", Some(serial)) => {
                asked.serial = Some(bare(serial));
                words.next();
            }
            ("sold", _) => asked.sold = true,
            _ => plain.push(word),
        }
    }
    (plain.join(" "), asked)
}

/// Splits a label (in lower case) into its name and the `(copy n)`, `(s/n x)`
/// and `(sold)` suffixes that follow it.
fn split_suffixes(label: &str) -> (&str, Qualifiers) {
    let mut has = Qualifiers::default();
    let mut name = label.trim_end();
    while name.ends_with(')')
        && let Some(open) = name.rfind(" (")
    {
        let inside = &name[open + 2..name.len() - 1];
        if let Some(number) = inside.strip_prefix("copy ") {
            has.copy = Some(number.to_string());
        } else if let Some(serial) = inside.strip_prefix("s/n ") {
            has.serial = Some(serial.to_string());
        } else if inside == "sold" {
            has.sold = true;
        } else {
            break;
        }
        name = name[..open].trim_end();
    }
    (name, has)
}

/// `text` with a `0` put before every decimal that starts with its point, so
/// that `.95` and `0.95` are the same token and neither is read as `95`.
fn with_leading_zeros(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let starts_decimal = c == '.'
            && chars.get(i + 1).is_some_and(char::is_ascii_digit)
            && !(i > 0 && chars[i - 1].is_alphanumeric());
        if starts_decimal {
            out.push('0');
        }
        out.push(c);
    }
    out
}

/// The runs of letters and digits in `text`. A `.` between two digits stays
/// inside its run, so a decimal number is one token.
fn tokens(text: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let digit_at = |i: usize| chars.get(i).is_some_and(|(_, c)| c.is_ascii_digit());
    let mut found = Vec::new();
    let mut start = None;
    for (i, &(at, c)) in chars.iter().enumerate() {
        let decimal_point = c == '.' && i > 0 && digit_at(i - 1) && digit_at(i + 1);
        if c.is_alphanumeric() || decimal_point {
            start.get_or_insert(at);
        } else if let Some(from) = start.take() {
            found.push(&text[from..at]);
        }
    }
    if let Some(from) = start {
        found.push(&text[from..]);
    }
    found
}

/// Whether `word` (already split into tokens) lines up with a run of
/// consecutive `label` tokens: every token but the last equal, the last a prefix
/// that [`extends_cleanly`].
fn word_matches(word: &[&str], label: &[&str]) -> bool {
    let Some((last, head)) = word.split_last() else {
        return false;
    };
    label.windows(word.len()).any(|run| {
        let (run_last, run_head) = run.split_last().expect("windows are non-empty");
        run_head == head
            && run_last
                .strip_prefix(last)
                .is_some_and(|rest| extends_cleanly(last, rest))
    })
}

/// Whether a label token may continue with `rest` after the query token
/// `prefix`. A prefix ending in a digit names a whole number, so it refuses a
/// continuation that makes the number longer: more digits, or a decimal part.
fn extends_cleanly(prefix: &str, rest: &str) -> bool {
    if !prefix.ends_with(|c: char| c.is_ascii_digit()) {
        return true;
    }
    let mut next = rest.chars();
    match (next.next(), next.next()) {
        (Some(c), _) if c.is_ascii_digit() => false,
        (Some('.'), Some(c)) if c.is_ascii_digit() => false,
        _ => true,
    }
}

/// Every candidate's label, comma-separated and capped at [`KNOWN_CAP`].
fn known_list<T>(candidates: &[(T, String)]) -> String {
    let mut names: Vec<&str> = candidates
        .iter()
        .take(KNOWN_CAP)
        .map(|(_, label)| label.as_str())
        .collect();
    let extra = candidates.len().saturating_sub(KNOWN_CAP);
    let tail = format!("and {extra} more");
    if extra > 0 {
        names.push(&tail);
    }
    names.join(", ")
}

/// The roll whose label (`roll_id`) equals `label`, ignoring case and
/// surrounding whitespace.
///
/// # Errors
///
/// `DomainError::NotFound` listing the labels of the rolls not yet done when no
/// roll has that label; `DomainError::Validation` when several rolls share it
/// (labels differing only in case or surrounding whitespace).
pub(crate) async fn roll_by_label(
    db: &DatabaseConnection,
    label: &str,
) -> DomainResult<RollWithDetails> {
    let wanted = label.trim().to_lowercase();
    let mut rolls = RollService::list_all_with_details(db).await?;
    let same: Vec<usize> = rolls
        .iter()
        .enumerate()
        .filter(|(_, r)| r.roll_id.trim().to_lowercase() == wanted)
        .map(|(at, _)| at)
        .collect();
    match same.as_slice() {
        [at] => return Ok(rolls.swap_remove(*at)),
        [] => {}
        _ => {
            return Err(DomainError::Validation(format!(
                "Several rolls are labeled \"{label}\". Correct that in the app."
            )));
        }
    }
    let open: Vec<&str> = rolls
        .iter()
        .filter(|r| !r.activity().done)
        .map(|r| r.roll_id.as_str())
        .collect();
    Err(DomainError::NotFound(unknown_roll_message(label, &open)))
}

/// The refusal for a roll label that no roll has, listing the open rolls.
fn unknown_roll_message(label: &str, open: &[&str]) -> String {
    if open.is_empty() {
        format!("No roll is labeled \"{label}\". There are no rolls that are not done.")
    } else {
        format!(
            "No roll is labeled \"{label}\". Rolls not yet done: {}.",
            open.join(", ")
        )
    }
}

/// The camera `name` refers to, sold cameras included. Duplicate cameras are
/// told apart by the labels `kammerz_core::display` gives them.
pub(crate) async fn camera(db: &DatabaseConnection, name: &str) -> DomainResult<camera::Model> {
    let cameras = CameraService::list_all(db).await?;
    let labels = camera_labels(&cameras);
    let candidates: Vec<(camera::Model, String)> = cameras
        .into_iter()
        .map(|c| {
            let label = labels[&c.id].clone();
            (c, label)
        })
        .collect();
    pick("camera", name, &candidates).cloned()
}

/// The lens `name` refers to, sold lenses included.
pub(crate) async fn lens(db: &DatabaseConnection, name: &str) -> DomainResult<lens::Model> {
    let lenses = LensService::list_all(db).await?;
    let labels = lens_labels(&lenses);
    let candidates: Vec<(lens::Model, String)> = lenses
        .into_iter()
        .map(|l| {
            let label = labels[&l.id].clone();
            (l, label)
        })
        .collect();
    pick("lens", name, &candidates).cloned()
}

/// The film stock `name` refers to. The name may carry the format (`135`) and
/// the speed (`ISO 400`), as the app's label does.
pub(crate) async fn film_stock(
    db: &DatabaseConnection,
    name: &str,
) -> DomainResult<film_stock::Model> {
    pick_film_stock(name, FilmStockService::list_all(db).await?)
}

fn pick_film_stock(name: &str, stocks: Vec<film_stock::Model>) -> DomainResult<film_stock::Model> {
    let wanted = name.trim().to_lowercase();
    let mut full: Vec<&film_stock::Model> = stocks
        .iter()
        .filter(|s| film_stock_label(s).to_lowercase() == wanted)
        .collect();
    if full.len() == 1 {
        return Ok(full.remove(0).clone());
    }

    // The speed is matched only as `ISO n`, and the words are matched against
    // a label without it, so a bare number such as `120` can name a format but
    // never a stock whose speed happens to be 120.
    // A format in brackets, as the app's label writes it, is a request for
    // that format and is never satisfied by the same number in a stock's name.
    let (plain, iso, format) = split_iso(&wanted);
    let candidates: Vec<(&film_stock::Model, String)> = stocks
        .iter()
        .filter(|s| iso.is_none_or(|iso| s.iso == Some(iso)))
        .filter(|s| {
            format
                .as_ref()
                .is_none_or(|format| s.format.to_value().to_lowercase() == *format)
        })
        .map(|s| (s, film_stock_label_of(&s.brand, &s.name, &s.format, None)))
        .collect();
    if candidates.is_empty() {
        let all: Vec<((), String)> = stocks.iter().map(|s| ((), film_stock_label(s))).collect();
        return Err(DomainError::Validation(format!(
            "No film stock matches \"{name}\". Known: {}.",
            known_list(&all)
        )));
    }
    pick("film stock", &plain, &candidates).map(|stock| (*stock).clone())
}

/// Splits a film stock query (in lower case) into its other words, the speed
/// it names as `iso n`, and the format it names in an opening bracket, as in
/// `(135, iso 400)` or `(120)`. Brackets and commas around the words are
/// dropped.
fn split_iso(query: &str) -> (String, Option<i32>, Option<String>) {
    let bare = |word: &str| word.trim_matches(['(', ')', ',']).to_string();
    let mut iso = None;
    let mut format = None;
    let mut plain: Vec<String> = Vec::new();
    let mut words = query.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let speed = words.peek().and_then(|next| bare(next).parse::<i32>().ok());
        match (bare(word).as_str(), speed) {
            ("iso", Some(speed)) => {
                iso = Some(speed);
                words.next();
            }
            (value, _) if word.starts_with('(') && format.is_none() => {
                format = Some(value.to_string());
            }
            _ => plain.push(bare(word)),
        }
    }
    (plain.join(" "), iso, format)
}

/// The lab `name` refers to.
pub(crate) async fn lab(db: &DatabaseConnection, name: &str) -> DomainResult<lab::Model> {
    let candidates: Vec<(lab::Model, String)> = LabService::list_all(db)
        .await?
        .into_iter()
        .map(|l| {
            let label = l.name.clone();
            (l, label)
        })
        .collect();
    pick("lab", name, &candidates).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::entity::film_stock::{FilmFormat, FilmStockType};

    fn named(labels: &[&str]) -> Vec<(usize, String)> {
        labels
            .iter()
            .enumerate()
            .map(|(i, l)| (i, (*l).to_string()))
            .collect()
    }

    fn message(err: DomainError) -> String {
        err.to_string()
    }

    #[test]
    fn pick_exact_label_wins_over_partial() {
        let c = named(&["Nikon F3", "Nikon F3 HP"]);
        assert_eq!(*pick("camera", "nikon f3", &c).unwrap(), 0);
    }

    #[test]
    fn pick_matches_all_words_in_any_order() {
        let c = named(&["Horn Photo", "Other Lab"]);
        assert_eq!(*pick("lab", "photo horn", &c).unwrap(), 0);
    }

    #[test]
    fn pick_no_match_lists_known_names() {
        let c = named(&["Horn Photo", "Other Lab"]);
        let err = message(pick("lab", "Nowhere", &c).unwrap_err());
        assert_eq!(
            err,
            "No lab matches \"Nowhere\". Known: Horn Photo, Other Lab."
        );
    }

    #[test]
    fn pick_no_match_caps_the_known_list() {
        let labels: Vec<String> = (1..=25).map(|n| format!("Lab {n}")).collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let err = message(pick("lab", "zzz", &named(&refs)).unwrap_err());
        assert!(err.contains("Lab 20, and 5 more."), "{err}");
        assert!(!err.contains("Lab 21"), "{err}");
    }

    #[test]
    fn pick_two_matches_lists_both_and_picks_neither() {
        let c = named(&["Nikon F3 (S/N 1234)", "Nikon F3 (S/N 9876)"]);
        let err = message(pick("camera", "F3", &c).unwrap_err());
        assert_eq!(
            err,
            "\"F3\" matches more than one camera: Nikon F3 (S/N 1234), Nikon F3 (S/N 9876). Say which."
        );
    }

    #[test]
    fn unknown_roll_message_lists_open_rolls() {
        assert_eq!(
            unknown_roll_message("x", &["a", "b"]),
            "No roll is labeled \"x\". Rolls not yet done: a, b."
        );
    }

    #[test]
    fn unknown_roll_message_with_no_open_rolls_says_so() {
        assert_eq!(
            unknown_roll_message("x", &[]),
            "No roll is labeled \"x\". There are no rolls that are not done."
        );
    }

    #[test]
    fn pick_word_matches_whole_token_not_infix() {
        let c = named(&["Nikkor 35mm f/2", "Nikkor 135mm f/2.8"]);
        assert_eq!(*pick("lens", "35mm", &c).unwrap(), 0);
    }

    #[test]
    fn pick_refuses_a_word_that_only_appears_inside_a_token() {
        let c = named(&["Nikkor 135mm f/2.8"]);
        let err = message(pick("lens", "35mm", &c).unwrap_err());
        assert_eq!(err, "No lens matches \"35mm\". Known: Nikkor 135mm f/2.8.");
    }

    #[test]
    fn pick_refuses_horn_for_thornton() {
        let c = named(&["Thornton Photo"]);
        assert!(pick("lab", "horn", &c).is_err());
    }

    #[test]
    fn pick_horn_photo_picks_horn_not_thornton() {
        let c = named(&["Horn Photo", "Thornton Photo"]);
        assert_eq!(*pick("lab", "horn photo", &c).unwrap(), 0);
    }

    #[test]
    fn pick_word_may_be_a_token_prefix() {
        let c = named(&["Nikon F3", "Canon AE-1"]);
        assert_eq!(*pick("camera", "nik", &c).unwrap(), 0);
    }

    #[test]
    fn pick_dotted_word_matches_the_aperture_run() {
        let c = named(&["Nikkor 28mm f/8", "Nikkor 50mm f/2.8"]);
        assert_eq!(*pick("lens", "2.8", &c).unwrap(), 1);
    }

    #[test]
    fn pick_slashed_word_matches_the_exact_aperture() {
        let c = named(&["Nikkor 50mm f/2", "Nikkor 85mm f/2.8"]);
        assert_eq!(*pick("lens", "f/2", &c).unwrap(), 0);
        assert_eq!(*pick("lens", "f/2.8", &c).unwrap(), 1);
    }

    #[test]
    fn pick_refuses_a_whole_aperture_for_a_decimal_one() {
        let c = named(&["Nikkor 85mm f/2.8"]);
        assert!(pick("lens", "f/2", &c).is_err());
        assert!(pick("lens", "2", &c).is_err());
    }

    #[test]
    fn pick_refuses_a_number_that_only_starts_a_longer_number() {
        let c = named(&["Nikkor 500mm f/8", "Nikkor 28mm f/3.5"]);
        assert!(pick("lens", "50", &c).is_err());
        assert!(pick("lens", "50mm", &c).is_err());
        assert!(pick("lens", "2", &c).is_err());
    }

    #[test]
    fn pick_bare_number_matches_the_number_with_its_unit() {
        let c = named(&["Nikkor 50mm f/1.8", "Nikkor 500mm f/8"]);
        assert_eq!(*pick("lens", "50", &c).unwrap(), 0);
        assert_eq!(*pick("lens", "500", &c).unwrap(), 1);
        assert_eq!(*pick("lens", "8", &c).unwrap(), 1);
    }

    #[test]
    fn pick_letters_after_a_digit_still_extend_by_prefix() {
        let c = named(&["Nikon F3HP", "Canon AE-1"]);
        assert_eq!(*pick("camera", "f3", &c).unwrap(), 0);
    }

    #[test]
    fn pick_reads_a_leading_decimal_point_as_a_decimal() {
        let c = named(&["Canon 50mm f/0.95", "Example 95mm f/4"]);
        assert_eq!(*pick("lens", ".95", &c).unwrap(), 0);
        assert_eq!(*pick("lens", "f/.95", &c).unwrap(), 0);
        assert_eq!(*pick("lens", "0.95", &c).unwrap(), 0);
        assert_eq!(*pick("lens", "95", &c).unwrap(), 1);
        let only_focal = named(&["Example 95mm f/4"]);
        assert!(pick("lens", ".95", &only_focal).is_err());
    }

    #[test]
    fn pick_keeps_a_copy_number_out_of_ordinary_matching() {
        let lenses = named(&["Nikkor 50mm f/2.8 (Copy 1)", "Nikkor 50mm f/2.8 (Copy 2)"]);
        assert!(pick("lens", "Nikkor 50mm f 2", &lenses).is_err());
        assert_eq!(*pick("lens", "nikkor 50mm copy 2", &lenses).unwrap(), 1);
        assert_eq!(
            *pick("lens", "Nikkor 50mm f/2.8 (Copy 1)", &lenses).unwrap(),
            0
        );

        let cameras = named(&[
            "Nikon F3",
            "Nikon F (Copy 1)",
            "Nikon F (Copy 2)",
            "Nikon F (Copy 3)",
        ]);
        assert!(pick("camera", "Nikon F 3", &cameras).is_err());

        // A number in the name does not stand in for the copy number.
        let eos = named(&["Canon EOS 3 (Copy 1)", "Canon EOS 3 (S/N ABC)"]);
        assert!(pick("camera", "Canon EOS 3 copy 3", &eos).is_err());
        assert_eq!(*pick("camera", "canon eos 3 copy 1", &eos).unwrap(), 0);
        assert_eq!(*pick("camera", "eos 3 (s/n abc)", &eos).unwrap(), 1);
    }

    #[test]
    fn pick_matches_a_serial_or_a_sold_item_only_when_asked() {
        let c = named(&[
            "Nikon F3 (S/N 1234)",
            "Nikon F3 (S/N 9876)",
            "Leica M6 (sold)",
        ]);
        assert!(pick("camera", "f3 1234", &c).is_err());
        assert_eq!(*pick("camera", "f3 s/n 1234", &c).unwrap(), 0);
        assert_eq!(*pick("camera", "f3 serial 9876", &c).unwrap(), 1);
        assert_eq!(*pick("camera", "m6", &c).unwrap(), 2);
        assert_eq!(*pick("camera", "m6 sold", &c).unwrap(), 2);
    }

    #[test]
    fn pick_reports_several_exact_matches_and_looks_no_further() {
        let c = named(&["Copy 2", "Copy 2", "Film Lab (Copy 2)"]);
        let err = message(pick("lab", "Copy 2", &c).unwrap_err());
        assert_eq!(
            err,
            "\"Copy 2\" matches more than one lab: Copy 2, Copy 2. Say which."
        );
    }

    fn stock(id: i32, name: &str, format: FilmFormat, iso: Option<i32>) -> film_stock::Model {
        film_stock::Model {
            id,
            brand: "Acme".into(),
            name: name.into(),
            format,
            exposure_count: None,
            stock_type: FilmStockType::ColorNegative,
            iso,
            notes: None,
            created_at: "2026-01-01".into(),
            updated_at: "2026-01-01".into(),
        }
    }

    #[test]
    fn a_film_speed_never_stands_in_for_a_format() {
        let only_135 = vec![stock(1, "Daylight", FilmFormat::F135, Some(120))];
        assert!(pick_film_stock("Acme Daylight 120", only_135.clone()).is_err());
        assert_eq!(
            pick_film_stock("Acme Daylight 135", only_135.clone())
                .unwrap()
                .id,
            1
        );
        assert_eq!(pick_film_stock("daylight", only_135).unwrap().id, 1);

        let both = vec![
            stock(1, "Daylight", FilmFormat::F135, Some(120)),
            stock(2, "Daylight", FilmFormat::F120, Some(100)),
        ];
        assert_eq!(pick_film_stock("daylight 120", both.clone()).unwrap().id, 2);
        assert!(pick_film_stock("daylight", both).is_err());
    }

    #[test]
    fn a_bracketed_format_is_matched_against_the_format_alone() {
        let only_135 = vec![stock(1, "Classic 120", FilmFormat::F135, Some(400))];
        assert!(pick_film_stock("Acme Classic 120 (120)", only_135.clone()).is_err());
        assert_eq!(
            pick_film_stock("Acme Classic 120 (135)", only_135.clone())
                .unwrap()
                .id,
            1
        );
        assert_eq!(pick_film_stock("classic 120", only_135).unwrap().id, 1);
    }

    #[test]
    fn a_film_stock_is_found_by_the_apps_label_whole_or_in_part() {
        let stocks = vec![
            stock(1, "Portra 400", FilmFormat::F135, Some(400)),
            stock(2, "Portra 400", FilmFormat::F120, Some(400)),
            stock(3, "Portra 400", FilmFormat::F135, Some(800)),
        ];
        let found = |name: &str| pick_film_stock(name, stocks.clone()).map(|s| s.id);
        assert_eq!(found("Acme Portra 400 (120, ISO 400)").unwrap(), 2);
        assert_eq!(found("portra 400 (135, iso 800)").unwrap(), 3);
        assert_eq!(found("portra 120").unwrap(), 2);
        assert!(found("portra 400 135").is_err());
        assert!(found("portra iso 1600").is_err());
    }

    #[test]
    fn pick_blank_query_matches_nothing() {
        let c = named(&["Horn Photo"]);
        assert!(pick("lab", "  ", &c).is_err());
    }
}
