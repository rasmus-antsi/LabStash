//! Values with units, per docs/CONVENTIONS.md.
//!
//! Write side (`check`): strict. A value must already be in standard form
//! (`10 kΩ`, `100 nF`); otherwise the error message suggests the right form.
//! Read side (`search_terms`): loose. `10k`, `4k7`, `0.1u` are turned into the
//! standard form so they can be compared with stored values.

/// Engineering prefixes, steps of 1000. `u` and `K` are accepted as typos for `µ` and `k`.
const PREFIXES: &[(&str, i32)] = &[
    ("p", -12),
    ("n", -9),
    ("µ", -6),
    ("m", -3),
    ("k", 3),
    ("M", 6),
    ("G", 9),
    ("T", 12),
];
const PREFIX_TYPOS: &[(&str, i32)] = &[("u", -6), ("K", 3)];

#[derive(Debug)]
struct Unit {
    symbol: &'static str,
    /// False for °C, % and mm²: the number is written as is, no prefix.
    prefixes: bool,
}

const UNITS: &[Unit] = &[
    Unit {
        symbol: "Ω",
        prefixes: true,
    },
    Unit {
        symbol: "F",
        prefixes: true,
    },
    Unit {
        symbol: "H",
        prefixes: true,
    },
    Unit {
        symbol: "V",
        prefixes: true,
    },
    Unit {
        symbol: "A",
        prefixes: true,
    },
    Unit {
        symbol: "W",
        prefixes: true,
    },
    Unit {
        symbol: "Hz",
        prefixes: true,
    },
    Unit {
        symbol: "Ah",
        prefixes: true,
    },
    Unit {
        symbol: "Wh",
        prefixes: true,
    },
    Unit {
        symbol: "s",
        prefixes: true,
    },
    Unit {
        symbol: "m",
        prefixes: true,
    },
    Unit {
        symbol: "g",
        prefixes: true,
    },
    Unit {
        symbol: "L",
        prefixes: true,
    },
    Unit {
        symbol: "°C",
        prefixes: false,
    },
    Unit {
        symbol: "%",
        prefixes: false,
    },
    Unit {
        symbol: "mm²",
        prefixes: false,
    },
];

/// Common ways of writing a unit wrong, and the unit they mean.
const UNIT_TYPOS: &[(&str, &str)] = &[
    ("ohms", "Ω"),
    ("ohm", "Ω"),
    ("Ohms", "Ω"),
    ("Ohm", "Ω"),
    ("OHM", "Ω"),
    ("R", "Ω"),
    ("l", "L"),
    ("mm2", "mm²"),
    ("degC", "°C"),
];

/// Attribute keys that always hold a value in a known unit (CONVENTIONS.md §3).
fn key_unit(key: &str) -> Option<&'static str> {
    Some(match key {
        "resistance" => "Ω",
        "capacitance" => "F",
        "inductance" => "H",
        "voltage" | "forward_voltage" => "V",
        "current" => "A",
        "power" => "W",
        "frequency" => "Hz",
        "capacity" => "Ah",
        "energy" => "Wh",
        "length" | "diameter" | "width" | "height" | "thickness" => "m",
        "weight" => "g",
        "volume" => "L",
        "temperature" => "°C",
        "tolerance" => "%",
        "cross_section" => "mm²",
        _ => return None,
    })
}

fn unit(symbol: &str) -> &'static Unit {
    UNITS
        .iter()
        .find(|u| u.symbol == symbol)
        .expect("known unit")
}

fn prefix_exp(s: &str) -> Option<i32> {
    PREFIXES
        .iter()
        .chain(PREFIX_TYPOS)
        .find(|(p, _)| *p == s)
        .map(|(_, e)| *e)
}

fn prefix_symbol(exp: i32) -> &'static str {
    PREFIXES
        .iter()
        .find(|(_, e)| *e == exp)
        .map_or("", |(p, _)| p)
}

/// One way to read the letters after a number: a power of ten and maybe a unit.
#[derive(Debug, Clone, Copy)]
struct Reading {
    exp: i32,
    unit: Option<&'static Unit>,
}

/// A number read exactly as digits and a power of ten (4.7 = 47 × 10⁻¹),
/// so 0.1 µF becomes exactly 100 nF with no floating-point rounding.
#[derive(Debug)]
struct Parsed {
    sign: &'static str,
    digits: u128,
    exp10: i32,
    readings: Vec<Reading>,
}

/// Characters that look identical to the standard ones. Replaced without complaint.
fn fix_lookalikes(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            '\u{03BC}' => '\u{00B5}',                    // Greek mu -> micro sign
            '\u{2126}' => '\u{03A9}',                    // ohm sign -> Greek capital omega
            '\u{2212}' => '-',                           // minus sign -> hyphen-minus
            '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ', // no-break and thin spaces
            c => c,
        })
        .collect()
}

/// All readings of a suffix like `kΩ`, `mAh`, `K`, `m` (metre or milli).
fn suffix_readings(s: &str) -> Vec<Reading> {
    let mut out = Vec::new();
    let symbols = UNITS.iter().map(|u| (u.symbol, u)).chain(
        UNIT_TYPOS
            .iter()
            .map(|(typo, symbol)| (*typo, unit(symbol))),
    );
    for (symbol, unit) in symbols {
        if let Some(rest) = s.strip_suffix(symbol) {
            if rest.is_empty() {
                out.push(Reading {
                    exp: 0,
                    unit: Some(unit),
                });
            } else if let Some(exp) = prefix_exp(rest).filter(|_| unit.prefixes) {
                out.push(Reading {
                    exp,
                    unit: Some(unit),
                });
            }
        }
    }
    if let Some(exp) = prefix_exp(s) {
        out.push(Reading { exp, unit: None });
    }
    out
}

/// Reads `10 kΩ`, `4k7`, `+/-1%`, `.5mm`... None when it isn't a measurement.
fn parse(s: &str) -> Option<Parsed> {
    let (sign, rest) = if let Some(r) = s.strip_prefix("+/-") {
        ("±", r)
    } else if let Some(r) = s.strip_prefix('±') {
        ("±", r)
    } else if let Some(r) = s.strip_prefix('-') {
        ("-", r)
    } else if let Some(r) = s.strip_prefix('+') {
        ("", r)
    } else {
        ("", s)
    };

    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0;
    let take_digits = |i: &mut usize| {
        let start = *i;
        while *i < chars.len() && chars[*i].is_ascii_digit() {
            *i += 1;
        }
        chars[start..*i].iter().collect::<String>()
    };

    let int = take_digits(&mut i);
    let mut frac = String::new();
    let mut had_point = false;
    if i < chars.len() && (chars[i] == '.' || chars[i] == ',') {
        had_point = true;
        i += 1;
        frac = take_digits(&mut i);
    }
    if int.is_empty() && frac.is_empty() {
        return None;
    }

    // IEC 60062 marking code: the letter is the decimal point (4k7, 2R2, 3V3).
    let rkm_letter = chars
        .get(i)
        .copied()
        .filter(|_| !had_point && !int.is_empty());
    if let Some(letter) = rkm_letter
        && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())
    {
        let reading = match letter {
            'R' => Reading {
                exp: 0,
                unit: Some(unit("Ω")),
            },
            'V' => Reading {
                exp: 0,
                unit: Some(unit("V")),
            },
            // Not a prefix letter (`2x5`): not a measurement.
            other => Reading {
                exp: prefix_exp(&other.to_string())?,
                unit: None,
            },
        };
        i += 1;
        let frac = take_digits(&mut i);
        if chars[i..].iter().any(|c| !c.is_whitespace()) {
            return None;
        }
        return Some(Parsed {
            sign,
            digits: format!("{int}{frac}").parse().ok()?,
            exp10: -(frac.len() as i32),
            readings: vec![reading],
        });
    }

    let suffix: String = chars[i..]
        .iter()
        .collect::<String>()
        .trim_start()
        .to_string();
    let readings = if suffix.is_empty() {
        vec![Reading { exp: 0, unit: None }]
    } else {
        suffix_readings(&suffix)
    };
    if readings.is_empty() {
        return None;
    }
    let all_digits = format!("{int}{frac}");
    if all_digits.len() > 30 {
        return None;
    }
    Some(Parsed {
        sign,
        digits: all_digits.parse().ok()?,
        exp10: -(frac.len() as i32),
        readings,
    })
}

/// `digits × 10^shift` as a decimal string without trailing zeros.
fn decimal(digits: u128, shift: i32) -> String {
    let s = digits.to_string();
    if shift >= 0 {
        return format!("{s}{}", "0".repeat(shift as usize));
    }
    let places = (-shift) as usize;
    let padded = if s.len() <= places {
        format!("{}{s}", "0".repeat(places - s.len() + 1))
    } else {
        s
    };
    let (int, frac) = padded.split_at(padded.len() - places);
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        int.to_string()
    } else {
        format!("{int}.{frac}")
    }
}

/// Standard form: number from 1 to under 1000 (lengths: at least mm), a space,
/// prefix and unit.
/// With no unit, the result ends in the prefix (`10 k`), for searching.
fn standard_form(p: &Parsed, r: Reading) -> Option<String> {
    let exp = p.exp10 + r.exp;
    let uses_prefix = r.unit.is_none_or(|u| u.prefixes);
    if !uses_prefix && r.exp != 0 {
        return None;
    }
    let eng = if p.digits == 0 || !uses_prefix {
        0
    } else {
        let magnitude = p.digits.to_string().len() as i32 - 1 + exp;
        let eng = magnitude.div_euclid(3) * 3;
        // Lengths never go below mm, as on mechanical drawings: 0.4 mm, not 400 µm.
        if r.unit.is_some_and(|u| u.symbol == "m") {
            eng.max(-3)
        } else {
            eng
        }
    };
    if !(-12..=12).contains(&eng) {
        return None;
    }
    let number = if p.digits == 0 {
        "0".to_string()
    } else {
        decimal(p.digits, exp - eng)
    };
    let suffix = format!("{}{}", prefix_symbol(eng), r.unit.map_or("", |u| u.symbol));
    Some(if suffix.is_empty() {
        format!("{}{number}", p.sign)
    } else {
        format!("{}{number} {suffix}", p.sign)
    })
}

/// Checks one attribute value. `key` matters for keys with a known unit
/// (`resistance` must be in Ω, so `10k` there suggests `10 kΩ`).
///
/// - `Ok(stored)`: the value to store. Text that isn't a measurement comes back
///   unchanged; lookalike characters (Greek μ, the ohm sign) are replaced.
/// - `Err(message)`: not standard; the message includes the suggested form when
///   there is one.
pub fn check(key: &str, value: &str) -> Result<String, String> {
    let fixed = fix_lookalikes(value);
    let wanted = key_unit(key);

    let Some(parsed) = parse(&fixed) else {
        return match wanted {
            Some(u) => Err(format!("{key} needs a value in {u}, like \"10 {u}\"")),
            None => Ok(fixed),
        };
    };

    let reading = match wanted {
        // The key says which unit; a number with only a prefix (`4k7`, `10K`) gets it.
        Some(u) => parsed
            .readings
            .iter()
            .find(|r| r.unit.is_some_and(|x| x.symbol == u))
            .or_else(|| parsed.readings.iter().find(|r| r.unit.is_none()))
            .map(|r| Reading {
                unit: Some(unit(u)),
                ..*r
            })
            .ok_or_else(|| format!("{key} is measured in {u}"))?,
        None => match parsed.readings.iter().find(|r| r.unit.is_some()) {
            Some(r) => *r,
            // A plain number with an unknown key (`0805`, `8`) is just text.
            None if parsed.readings.iter().all(|r| r.exp == 0) => return Ok(fixed),
            None => return Err(format!("\"{value}\" needs a unit")),
        },
    };

    let standard =
        standard_form(&parsed, reading).ok_or_else(|| format!("\"{value}\" is out of range"))?;
    if standard == fixed {
        Ok(fixed)
    } else {
        Err(format!("write \"{standard}\" instead of \"{value}\""))
    }
}

/// One word of a search, after loose parsing.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    /// Matched case-insensitively against name, description, category and
    /// attribute text. Plural "s" already dropped.
    pub text: String,
    /// Set when the word reads as a value.
    pub value: Option<ValueForm>,
}

/// A value in standard form, to compare with stored attribute values (case-sensitive).
#[derive(Debug, Clone, PartialEq)]
pub struct ValueForm {
    /// `10 kΩ`, or `10 k` when the search gave no unit.
    pub form: String,
    /// True when there was no unit: match stored values that start with `form`
    /// (`10 k` matches `10 kΩ` and `10 kHz`). False: match exactly.
    pub prefix_match: bool,
}

impl ValueForm {
    /// Compares with one stored attribute value.
    pub fn matches(&self, stored: &str) -> bool {
        if self.prefix_match {
            stored.starts_with(&self.form)
        } else {
            stored == self.form
        }
    }

    /// Finds the form inside free text such as a name, not as part of a longer
    /// number: `10 k` is in "Resistor 10 kΩ" but not in "Resistor 110 kΩ".
    pub fn found_in(&self, text: &str) -> bool {
        found_as_word(text, &self.form, self.prefix_match)
    }
}

/// `needle` in `text` with no digit right before it, and no digit (prefix match)
/// or letter (exact match) right after it.
pub fn found_as_word(text: &str, needle: &str, prefix_match: bool) -> bool {
    text.match_indices(needle).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + needle.len()..].chars().next();
        let clean_before = before.is_none_or(|c| !(c.is_ascii_digit() || c == '.'));
        let clean_after = if prefix_match {
            after.is_none_or(|c| !c.is_ascii_digit())
        } else {
            after.is_none_or(|c| !c.is_alphanumeric())
        };
        clean_before && clean_after
    })
}

/// Reads one loose search value: `10k`, `4k7`, `0.1uF`, `10 kΩ`. None for plain
/// numbers and text.
pub fn loose_value(s: &str) -> Option<ValueForm> {
    let parsed = parse(&fix_lookalikes(s))?;
    // A bare prefix wins over a unit: `1m` means "1 milli-anything", which
    // also covers 1 metre.
    if let Some(r) = parsed
        .readings
        .iter()
        .find(|r| r.unit.is_none() && r.exp != 0)
    {
        let form = standard_form(&parsed, *r)?;
        // `1000m` is just 1: too vague to search as a value.
        if form.ends_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        return Some(ValueForm {
            form,
            prefix_match: true,
        });
    }
    let r = parsed.readings.iter().find(|r| r.unit.is_some())?;
    Some(ValueForm {
        form: standard_form(&parsed, *r)?,
        prefix_match: false,
    })
}

fn is_plain_number(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit())
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
}

/// Splits a search into terms. A number followed by a unit word is one term,
/// so `10 kΩ` isn't searched as `10` and `kΩ`.
pub fn search_terms(q: &str) -> Vec<Term> {
    let fixed = fix_lookalikes(q);
    let words: Vec<&str> = fixed.split_whitespace().collect();
    let mut terms = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let mut word = words[i].to_string();
        if let Some(next) = words.get(i + 1)
            && is_plain_number(&word)
            && !suffix_readings(next).is_empty()
        {
            word = format!("{word} {next}");
            i += 1;
        }
        i += 1;

        let value = loose_value(&word);
        let text = match &value {
            None if word.chars().count() >= 4 && word.ends_with(['s', 'S']) => {
                word[..word.len() - 1].to_string()
            }
            _ => word,
        };
        terms.push(Term { text, value });
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passes(key: &str, value: &str) -> String {
        check(key, value).unwrap_or_else(|e| panic!("{key}={value:?} should pass, got: {e}"))
    }

    fn suggests(key: &str, value: &str, expected: &str) {
        let err = check(key, value)
            .err()
            .unwrap_or_else(|| panic!("{key}={value:?} should be refused"));
        assert!(
            err.contains(expected),
            "{key}={value:?}: expected {expected:?} in {err:?}"
        );
    }

    #[test]
    fn standard_values_pass_unchanged() {
        for (key, value) in [
            ("resistance", "10 kΩ"),
            ("resistance", "4.7 kΩ"),
            ("resistance", "220 Ω"),
            ("resistance", "1 MΩ"),
            ("resistance", "470 mΩ"),
            ("capacitance", "100 nF"),
            ("capacitance", "4.7 µF"),
            ("capacitance", "22 pF"),
            ("inductance", "10 µH"),
            ("voltage", "3.3 V"),
            ("voltage", "50 V"),
            ("current", "20 mA"),
            ("power", "250 mW"),
            ("frequency", "32.768 kHz"),
            ("frequency", "16 MHz"),
            ("capacity", "2.5 Ah"),
            ("energy", "10 Wh"),
            ("diameter", "1.75 mm"),
            ("diameter", "0.4 mm"),
            ("thickness", "0.05 mm"),
            ("length", "250 mm"),
            ("length", "5 m"),
            ("weight", "1 kg"),
            ("weight", "500 g"),
            ("volume", "250 mL"),
            ("temperature", "25 °C"),
            ("temperature", "-40 °C"),
            ("tolerance", "±1 %"),
            ("cross_section", "0.34 mm²"),
        ] {
            assert_eq!(
                passes(key, value),
                value,
                "{key}={value:?} must be stored as is"
            );
        }
    }

    #[test]
    fn lookalike_characters_are_replaced() {
        // Greek small mu U+03BC -> micro sign U+00B5
        assert_eq!(passes("capacitance", "4.7 \u{03BC}F"), "4.7 \u{00B5}F");
        // Ohm sign U+2126 -> Greek capital omega U+03A9
        assert_eq!(passes("resistance", "10 k\u{2126}"), "10 k\u{03A9}");
        // Minus sign U+2212 -> hyphen-minus
        assert_eq!(passes("temperature", "\u{2212}40 °C"), "-40 °C");
    }

    #[test]
    fn text_that_is_not_a_measurement_is_left_alone() {
        for (key, value) in [
            ("package", "0805"),
            ("package", "SOT-23"),
            ("thread", "M3"),
            ("material", "PLA"),
            ("material", "TPU 95A"),
            ("dielectric", "X7R"),
            ("part_number", "NE555P"),
            ("colour", "jade white"),
            ("pins", "40 pin"),
            ("size", "2x5"),
            ("gauge", "AWG 22"),
        ] {
            assert_eq!(passes(key, value), value);
        }
    }

    #[test]
    fn mistakes_get_the_standard_form_suggested() {
        for (key, value, expected) in [
            // spacing and symbols
            ("resistance", "10kΩ", "10 kΩ"),
            ("resistance", "10K", "10 kΩ"),
            ("resistance", "10 KΩ", "10 kΩ"),
            ("resistance", "10kohm", "10 kΩ"),
            ("resistance", "220 ohm", "220 Ω"),
            ("resistance", "10", "10 Ω"),
            ("capacitance", "4.7 uF", "4.7 µF"),
            ("capacitance", "100n", "100 nF"),
            ("frequency", "16MHz", "16 MHz"),
            ("diameter", "1.75mm", "1.75 mm"),
            ("temperature", "25°C", "25 °C"),
            ("tolerance", "1%", "1 %"),
            ("tolerance", "+/-1%", "±1 %"),
            ("cross_section", "0.34mm2", "0.34 mm²"),
            // IEC 60062 marking codes
            ("resistance", "4k7", "4.7 kΩ"),
            ("resistance", "220R", "220 Ω"),
            ("resistance", "2R2", "2.2 Ω"),
            ("resistance", "1M5", "1.5 MΩ"),
            ("capacitance", "4n7", "4.7 nF"),
            ("voltage", "3V3", "3.3 V"),
            // engineering notation
            ("resistance", "10000 Ω", "10 kΩ"),
            ("resistance", "4.7k", "4.7 kΩ"),
            ("capacitance", "0.1 µF", "100 nF"),
            ("power", "0.25 W", "250 mW"),
            ("weight", "0.5 kg", "500 g"),
            ("capacity", "2500 mAh", "2.5 Ah"),
            // number formatting
            ("resistance", "4.70 kΩ", "4.7 kΩ"),
            ("tolerance", ".5 %", "0.5 %"),
            // lengths never go below mm
            ("diameter", ".4 mm", "0.4 mm"),
            ("diameter", "400 µm", "0.4 mm"),
            ("length", "1500 mm", "1.5 m"),
            ("resistance", "4,7 kΩ", "4.7 kΩ"),
        ] {
            suggests(key, value, expected);
        }
    }

    #[test]
    fn wrong_unit_for_the_key_is_refused() {
        suggests("resistance", "10 kF", "Ω");
        suggests("capacitance", "10 V", "F");
    }

    fn term(text: &str, form: Option<(&str, bool)>) -> Term {
        Term {
            text: text.to_string(),
            value: form.map(|(form, prefix_match)| ValueForm {
                form: form.to_string(),
                prefix_match,
            }),
        }
    }

    #[test]
    fn loose_search_words_become_standard_forms() {
        for (q, form, prefix_match) in [
            ("10k", "10 k", true),
            ("10K", "10 k", true),
            ("10kohm", "10 kΩ", false),
            ("10kΩ", "10 kΩ", false),
            ("4k7", "4.7 k", true),
            ("4.7k", "4.7 k", true),
            ("0.1u", "100 n", true),
            ("0.1uF", "100 nF", false),
            ("100n", "100 n", true),
            ("1M", "1 M", true),
            ("1m", "1 m", true),
            ("2R2", "2.2 Ω", false),
            ("3V3", "3.3 V", false),
            ("50V", "50 V", false),
            ("1%", "1 %", false),
        ] {
            let terms = search_terms(q);
            assert_eq!(terms.len(), 1, "{q:?}: {terms:?}");
            assert_eq!(
                terms[0].value,
                Some(ValueForm {
                    form: form.to_string(),
                    prefix_match
                }),
                "{q:?}"
            );
        }
    }

    #[test]
    fn number_and_unit_words_join_into_one_term() {
        assert_eq!(
            search_terms("10 kΩ"),
            vec![term("10 kΩ", Some(("10 kΩ", false)))]
        );
        assert_eq!(
            search_terms("100 nF"),
            vec![term("100 nF", Some(("100 nF", false)))]
        );
    }

    #[test]
    fn plain_words_and_numbers_are_text() {
        assert_eq!(search_terms("0805"), vec![term("0805", None)]);
        assert_eq!(search_terms("10"), vec![term("10", None)]);
        assert_eq!(search_terms("PLA"), vec![term("PLA", None)]);
    }

    #[test]
    fn trailing_s_is_dropped_from_text_words() {
        assert_eq!(
            search_terms("10k resistors"),
            vec![term("10k", Some(("10 k", true))), term("resistor", None)]
        );
        assert_eq!(search_terms("glass"), vec![term("glas", None)]);
        assert_eq!(
            search_terms("pcs"),
            vec![term("pcs", None)],
            "short words keep their s"
        );
    }

    #[test]
    fn empty_search_has_no_terms() {
        assert_eq!(search_terms("   "), vec![]);
    }
}
