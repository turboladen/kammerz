//! Display names for cameras, lenses and film stocks, as the app shows them.
//!
//! The functions return the same strings as the frontend's `buildCameraLabels`,
//! `lensDisplayName` and `buildLensLabels`, so a name the model reads here is
//! one the photographer sees in the app.

use std::collections::HashMap;

use ::entity::film_stock::FilmFormat;
use ::entity::{camera, film_stock, lens};
use sea_orm::ActiveEnum;

/// The identity of an item whose label may need a suffix to tell it apart from
/// another item with the same label.
struct Labeled<'a> {
    id: i32,
    label: String,
    serial_number: Option<&'a str>,
    created_at: &'a str,
}

/// Labels every item, appending a suffix to those that share a label. An item
/// with a serial number gets `(S/N x)`; the others get `(Copy N)` numbered by
/// creation time, counting only the items without a serial number. An item with
/// a unique label is unchanged.
fn disambiguate(items: Vec<Labeled<'_>>) -> HashMap<i32, String> {
    // Labels are grouped by their exact spelling, as the app groups them, so
    // that a copy number here names the same item as in the app. Two labels
    // that differ only in case stay unsuffixed, and a name lookup refuses both.
    let mut groups: HashMap<String, Vec<Labeled<'_>>> = HashMap::new();
    for item in items {
        groups.entry(item.label.clone()).or_default().push(item);
    }

    let mut result = HashMap::new();
    for (label, mut group) in groups {
        if group.len() == 1 {
            result.insert(group[0].id, label);
            continue;
        }
        group.sort_by(|a, b| a.created_at.cmp(b.created_at));
        let mut copy = 1;
        for item in group {
            match item.serial_number.filter(|serial| !serial.is_empty()) {
                Some(serial) => {
                    result.insert(item.id, format!("{label} (S/N {serial})"));
                }
                None => {
                    result.insert(item.id, format!("{label} (Copy {copy})"));
                    copy += 1;
                }
            }
        }
    }
    result
}

/// The label of each camera by id: `brand model`, with `(S/N x)` or `(Copy N)`
/// added to cameras that share a name. Labels are unique across every camera
/// passed in, sold ones included.
pub fn camera_labels(cameras: &[camera::Model]) -> HashMap<i32, String> {
    disambiguate(
        cameras
            .iter()
            .map(|c| Labeled {
                id: c.id,
                label: format!("{} {}", c.brand, c.model),
                serial_number: c.serial_number.as_deref(),
                created_at: &c.created_at,
            })
            .collect(),
    )
}

/// A lens's name before disambiguation. The brand is not repeated when the
/// model already starts with it. A lens without a model is named from its brand,
/// focal length and maximum aperture.
pub fn lens_label(lens: &lens::Model) -> String {
    if let Some(model) = lens.model.as_deref().filter(|m| !m.is_empty()) {
        if model.to_lowercase().starts_with(&lens.brand.to_lowercase()) {
            return model.to_string();
        }
        return format!("{} {model}", lens.brand);
    }
    let mut parts = vec![lens.brand.clone()];
    if let Some(focal) = lens.focal_length.as_deref().filter(|f| !f.is_empty()) {
        parts.push(format!("{focal}mm"));
    }
    if let Some(aperture) = lens.max_aperture.as_deref().filter(|a| !a.is_empty()) {
        parts.push(format!("f/{aperture}"));
    }
    parts.join(" ")
}

/// The label of each lens by id: [`lens_label`], with `(S/N x)` or `(Copy N)`
/// added to lenses that share a name. An owned lens has the label the app's
/// lens dropdowns give it. A sold lens has `(sold)` after its name, so labels
/// are unique across every lens passed in.
pub fn lens_labels(lenses: &[lens::Model]) -> HashMap<i32, String> {
    // The app's dropdowns number only the lenses a photographer still owns. A
    // sold lens stays a candidate here because old shots used it, and it is
    // labeled apart so that it never takes a copy number from an owned lens.
    let labeled = |sold: bool| -> Vec<Labeled<'_>> {
        lenses
            .iter()
            .filter(|l| l.date_sold.as_deref().is_some_and(|d| !d.is_empty()) == sold)
            .map(|l| Labeled {
                id: l.id,
                label: if sold {
                    format!("{} (sold)", lens_label(l))
                } else {
                    lens_label(l)
                },
                serial_number: l.serial_number.as_deref(),
                created_at: &l.created_at,
            })
            .collect()
    };
    let mut labels = disambiguate(labeled(false));
    labels.extend(disambiguate(labeled(true)));
    labels
}

/// A film stock's name: `brand name`, or just the name when the brand is empty.
pub fn film_stock_name(brand: &str, name: &str) -> String {
    format!("{brand} {name}").trim().to_string()
}

/// A film stock's label as the app's roll form shows it: the name, then the
/// format and the ISO when it has one, such as `Kodak Portra 400 (135, ISO 400)`.
/// The format is part of the label because the same stock exists in several.
pub fn film_stock_label(stock: &film_stock::Model) -> String {
    film_stock_label_of(&stock.brand, &stock.name, &stock.format, stock.iso)
}

/// [`film_stock_label`] from a stock's brand, name, format and ISO.
pub fn film_stock_label_of(
    brand: &str,
    name: &str,
    format: &FilmFormat,
    iso: Option<i32>,
) -> String {
    let format = format.to_value();
    let name = film_stock_name(brand, name);
    match iso {
        Some(iso) => format!("{name} ({format}, ISO {iso})"),
        None => format!("{name} ({format})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::entity::camera::CameraFormat;
    use ::entity::film_stock::FilmStockType;

    fn camera(
        id: i32,
        brand: &str,
        model: &str,
        serial: Option<&str>,
        created: &str,
    ) -> camera::Model {
        camera::Model {
            id,
            brand: brand.into(),
            model: model.into(),
            prefix: None,
            format: CameraFormat::ThirtyFiveMm,
            lens_mount_id: 1,
            default_lens_id: None,
            camera_type: None,
            serial_number: serial.map(Into::into),
            date_purchased: None,
            purchased_from: None,
            date_sold: None,
            notes: None,
            created_at: created.into(),
            updated_at: created.into(),
        }
    }

    fn lens(
        id: i32,
        brand: &str,
        model: Option<&str>,
        focal: Option<&str>,
        aperture: Option<&str>,
    ) -> lens::Model {
        lens::Model {
            id,
            brand: brand.into(),
            lens_mount_id: 1,
            lens_system: None,
            model: model.map(Into::into),
            focal_length: focal.map(Into::into),
            max_aperture: aperture.map(Into::into),
            min_aperture: None,
            filter_thread_front_mm: None,
            filter_thread_rear_mm: None,
            serial_number: None,
            date_purchased: None,
            purchased_from: None,
            date_sold: None,
            notes: None,
            created_at: "2026-01-01".into(),
            updated_at: "2026-01-01".into(),
        }
    }

    #[test]
    fn a_unique_label_is_unchanged() {
        let m = camera_labels(&[camera(1, "Nikon", "F3", None, "2026-01-01")]);
        assert_eq!(m[&1], "Nikon F3");
    }

    #[test]
    fn duplicates_with_serial_numbers_get_the_serial() {
        let m = camera_labels(&[
            camera(1, "Nikon", "F3", Some("AAA"), "2026-01-01"),
            camera(2, "Nikon", "F3", Some("BBB"), "2026-01-02"),
        ]);
        assert_eq!(m[&1], "Nikon F3 (S/N AAA)");
        assert_eq!(m[&2], "Nikon F3 (S/N BBB)");
    }

    #[test]
    fn duplicates_without_serials_are_numbered_by_creation_order() {
        // Listed out of chronological order to prove the sort drives the numbering.
        let m = camera_labels(&[
            camera(1, "Leica", "M6", None, "2026-03-01"),
            camera(2, "Leica", "M6", None, "2026-01-01"),
        ]);
        assert_eq!(m[&2], "Leica M6 (Copy 1)");
        assert_eq!(m[&1], "Leica M6 (Copy 2)");
    }

    #[test]
    fn labels_that_differ_only_in_case_are_grouped_by_exact_spelling() {
        let m = camera_labels(&[
            camera(1, "Nikon", "F3", None, "2026-01-01"),
            camera(2, "NIKON", "F3", None, "2026-01-02"),
            camera(3, "Nikon", "F3", None, "2026-01-03"),
        ]);
        assert_eq!(m[&1], "Nikon F3 (Copy 1)");
        assert_eq!(m[&2], "NIKON F3");
        assert_eq!(m[&3], "Nikon F3 (Copy 2)");
    }

    #[test]
    fn copy_numbering_ignores_items_with_a_serial() {
        let m = camera_labels(&[
            camera(1, "Mamiya", "RB67", Some("SN1"), "2026-01-01"),
            camera(2, "Mamiya", "RB67", None, "2026-01-02"),
            camera(3, "Mamiya", "RB67", None, "2026-01-03"),
        ]);
        assert_eq!(m[&1], "Mamiya RB67 (S/N SN1)");
        assert_eq!(m[&2], "Mamiya RB67 (Copy 1)");
        assert_eq!(m[&3], "Mamiya RB67 (Copy 2)");
    }

    #[test]
    fn cameras_are_labeled_brand_model_and_duplicates_disambiguated() {
        let m = camera_labels(&[
            camera(1, "Nikon", "F3", None, "2026-01-01"),
            camera(2, "Nikon", "F3", Some("1234"), "2026-01-01"),
            camera(3, "Leica", "M6", None, "2026-01-01"),
        ]);
        assert_eq!(m[&2], "Nikon F3 (S/N 1234)");
        assert_eq!(m[&3], "Leica M6");
    }

    #[test]
    fn lens_label_joins_brand_and_model() {
        let l = lens(1, "Nikon", Some("Nikkor 50mm"), None, None);
        assert_eq!(lens_label(&l), "Nikon Nikkor 50mm");
    }

    #[test]
    fn lens_label_does_not_double_the_brand() {
        let l = lens(1, "Mamiya", Some("Mamiya 90mm K/L"), None, None);
        assert_eq!(lens_label(&l), "Mamiya 90mm K/L");
    }

    #[test]
    fn lens_label_without_a_model_uses_focal_length_and_aperture() {
        let l = lens(1, "Nikon", Some(""), Some("50"), Some("1.4"));
        assert_eq!(lens_label(&l), "Nikon 50mm f/1.4");
        assert_eq!(lens_label(&lens(2, "Nikon", None, None, None)), "Nikon");
    }

    #[test]
    fn lens_labels_disambiguate_duplicates() {
        let mut a = lens(1, "Nikon", Some("Nikkor 50mm"), None, None);
        a.serial_number = Some("777".into());
        let b = lens(2, "Nikon", Some("Nikkor 50mm"), None, None);
        let m = lens_labels(&[a, b, lens(3, "Nikon", Some("Other"), None, None)]);
        assert_eq!(m[&1], "Nikon Nikkor 50mm (S/N 777)");
        assert_eq!(m[&2], "Nikon Nikkor 50mm (Copy 1)");
        assert_eq!(m[&3], "Nikon Other");
    }

    #[test]
    fn a_sold_duplicate_is_labeled_sold_and_the_owned_lens_keeps_its_name() {
        let owned = lens(1, "Nikon", Some("Nikkor 50mm"), None, None);
        let mut sold = lens(2, "Nikon", Some("Nikkor 50mm"), None, None);
        sold.date_sold = Some("2026-02-01".into());
        let m = lens_labels(&[owned, sold]);
        assert_eq!(m[&1], "Nikon Nikkor 50mm");
        assert_eq!(m[&2], "Nikon Nikkor 50mm (sold)");
    }

    #[test]
    fn a_sold_lens_does_not_take_a_copy_number_from_the_owned_ones() {
        // The oldest of three identical lenses was sold. The two owned ones are
        // numbered as the app's dropdown numbers them.
        let mut sold = lens(1, "Nikon", Some("Nikkor 50mm"), None, None);
        sold.date_sold = Some("2026-02-01".into());
        sold.created_at = "2025-01-01".into();
        let mut older = lens(2, "Nikon", Some("Nikkor 50mm"), None, None);
        older.created_at = "2025-06-01".into();
        let newer = lens(3, "Nikon", Some("Nikkor 50mm"), None, None);
        let m = lens_labels(&[sold, older, newer]);
        assert_eq!(m[&1], "Nikon Nikkor 50mm (sold)");
        assert_eq!(m[&2], "Nikon Nikkor 50mm (Copy 1)");
        assert_eq!(m[&3], "Nikon Nikkor 50mm (Copy 2)");
    }

    #[test]
    fn film_stock_name_joins_brand_and_name() {
        assert_eq!(film_stock_name("Kodak", "Portra 400"), "Kodak Portra 400");
        assert_eq!(film_stock_name("", "Portra 400"), "Portra 400");
    }

    #[test]
    fn film_stock_label_is_the_name_then_format_and_iso() {
        let stock = film_stock::Model {
            id: 1,
            brand: "Kodak".into(),
            name: "Portra 400".into(),
            format: FilmFormat::F135,
            exposure_count: Some(36),
            stock_type: FilmStockType::ColorNegative,
            iso: Some(400),
            notes: None,
            created_at: "2026-01-01".into(),
            updated_at: "2026-01-01".into(),
        };
        assert_eq!(film_stock_label(&stock), "Kodak Portra 400 (135, ISO 400)");
        assert_eq!(
            film_stock_label_of("Kodak", "Portra 400", &FilmFormat::F120, None),
            "Kodak Portra 400 (120)"
        );
    }
}
