//! Cleans exposure values the way a person says them into the bare form the
//! catalog stores: aperture `2.8`, shutter speed `1/125`.

/// The aperture without a leading `f/` or `f`, in either case. Text that is not
/// an f-number is returned trimmed.
pub(crate) fn bare_aperture(value: &str) -> String {
    let trimmed = value.trim();
    let Some(rest) = trimmed.strip_prefix(['f', 'F']) else {
        return trimmed.to_string();
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('/').unwrap_or(rest).trim_start();
    // An f-number may start with its decimal point, as in `f/.95`.
    let digits = rest.strip_prefix('.').unwrap_or(rest);
    if digits.starts_with(|c: char| c.is_ascii_digit()) {
        rest.to_string()
    } else {
        trimmed.to_string()
    }
}

/// The shutter speed without a trailing `s`, `sec`, `secs`, `second` or
/// `seconds`, in any case, and
/// the space before it. Text that does not end in a digit before the suffix,
/// such as `B` or `bulb`, is returned trimmed.
pub(crate) fn bare_shutter(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    for suffix in ["seconds", "second", "secs", "sec", "s"] {
        if lower.ends_with(suffix) {
            let body = trimmed[..trimmed.len() - suffix.len()].trim_end();
            if body.ends_with(|c: char| c.is_ascii_digit()) {
                return body.to_string();
            }
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutter_loses_a_spelled_out_unit() {
        assert_eq!(bare_shutter("4 seconds"), "4");
        assert_eq!(bare_shutter("1 Second"), "1");
        assert_eq!(bare_shutter("1/125 sec"), "1/125");
    }

    #[test]
    fn aperture_loses_its_f_prefix_in_any_spelling() {
        for spoken in [
            "f/2.8", "F2.8", "f 2.8", " f/2.8 ", "F/2.8", "2.8", "f / 2.8",
        ] {
            assert_eq!(bare_aperture(spoken), "2.8", "{spoken}");
        }
    }

    #[test]
    fn aperture_may_start_with_its_decimal_point() {
        assert_eq!(bare_aperture("f/.95"), ".95");
        assert_eq!(bare_aperture("F .95"), ".95");
        assert_eq!(bare_aperture("f/."), "f/.");
    }

    #[test]
    fn aperture_that_is_not_an_f_number_is_only_trimmed() {
        assert_eq!(bare_aperture(" fast "), "fast");
        assert_eq!(bare_aperture("f"), "f");
    }

    #[test]
    fn shutter_loses_its_unit_in_any_spelling() {
        for (spoken, bare) in [
            ("1/125s", "1/125"),
            ("1/125 S", "1/125"),
            ("4 sec", "4"),
            ("2secs", "2"),
            (" 1/60 ", "1/60"),
            ("30", "30"),
        ] {
            assert_eq!(bare_shutter(spoken), bare, "{spoken}");
        }
    }

    #[test]
    fn bulb_is_left_alone() {
        assert_eq!(bare_shutter("B"), "B");
        assert_eq!(bare_shutter("bulb"), "bulb");
        assert_eq!(bare_shutter("Bulbs"), "Bulbs");
    }
}
