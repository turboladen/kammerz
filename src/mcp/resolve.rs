//! Turns a name the user spoke into exactly one record, or a refusal that lists
//! the candidates so the model can ask which one was meant.
//!
//! A refusal is a [`DomainError`] (`Validation` for a name that matches nothing
//! or too much, `NotFound` for an unknown roll label), so a tool passes it to
//! [`to_mcp`](super::error::to_mcp) like any other domain error.

use ::entity::{camera, film_stock, lab, lens};
use kammerz_core::display::{camera_labels, film_stock_label, lens_labels};
use kammerz_core::error::{DomainError, DomainResult};
use kammerz_core::services::{
    camera_service::CameraService,
    film_stock_service::FilmStockService,
    lab_service::LabService,
    lens_service::LensService,
    roll_service::{RollService, RollWithDetails},
};
use sea_orm::DatabaseConnection;

/// The most known names a refusal lists.
const KNOWN_CAP: usize = 20;

/// Finds the one candidate `query` names. Matching ignores case. A label equal to
/// the query wins outright; otherwise every whitespace-separated word of the
/// query must match the label by token: the label is split on characters that
/// are not letters or digits, and a word matches when it equals one of those
/// tokens or is a prefix of one. A word that itself contains punctuation (`2.8`)
/// matches a run of consecutive label tokens (`f/2.8`).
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
    let words: Vec<Vec<&str>> = wanted
        .split_whitespace()
        .map(tokens)
        .filter(|word| !word.is_empty())
        .collect();

    let exact: Vec<&(T, String)> = candidates
        .iter()
        .filter(|(_, label)| label.to_lowercase() == wanted)
        .collect();
    let matches = if exact.len() == 1 || words.is_empty() {
        exact
    } else {
        candidates
            .iter()
            .filter(|(_, label)| {
                let label = label.to_lowercase();
                let label_tokens = tokens(&label);
                words.iter().all(|word| word_matches(word, &label_tokens))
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

/// The runs of letters and digits in `text`.
fn tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Whether `word` (already split into tokens) lines up with a run of
/// consecutive `label` tokens: every token but the last equal, the last a prefix.
fn word_matches(word: &[&str], label: &[&str]) -> bool {
    let Some((last, head)) = word.split_last() else {
        return false;
    };
    label.windows(word.len()).any(|run| {
        let (run_last, run_head) = run.split_last().expect("windows are non-empty");
        run_head == head && run_last.starts_with(last)
    })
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

/// The film stock `name` refers to.
pub(crate) async fn film_stock(
    db: &DatabaseConnection,
    name: &str,
) -> DomainResult<film_stock::Model> {
    let candidates: Vec<(film_stock::Model, String)> = FilmStockService::list_all(db)
        .await?
        .into_iter()
        .map(|s| {
            let label = film_stock_label(&s);
            (s, label)
        })
        .collect();
    pick("film stock", name, &candidates).cloned()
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
    fn pick_slashed_word_matches_by_prefix_of_the_last_token() {
        let c = named(&["Nikkor 50mm f/1.8", "Nikkor 85mm f/2.8"]);
        assert_eq!(*pick("lens", "f/2", &c).unwrap(), 1);
        let both = named(&["Nikkor 50mm f/2", "Nikkor 85mm f/2.8"]);
        assert!(pick("lens", "f/2", &both).is_err());
    }

    #[test]
    fn pick_blank_query_matches_nothing() {
        let c = named(&["Horn Photo"]);
        assert!(pick("lab", "  ", &c).is_err());
    }
}
