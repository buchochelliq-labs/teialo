//! The canonical form of a claim, which its id is the hash of.
//!
//! The same statement can be written in several ways: `1` or `1.0`, an accented
//! letter as one character or two, a date with or without a time. The canonical
//! form is one text for all of them, so sources that agree get the same
//! [`ClaimId`]. It is used for ids and comparisons only: a claim
//! keeps the spelling its source gave.
//!
//! `docs/CLAIM-IDS.md` specifies the form, with test vectors. A change to what
//! this module writes needs a new [`FORM`].

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Number, Value};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};
use unicode_normalization::UnicodeNormalization;

use crate::digest::hex_sha256;
use crate::model::{Claim, ClaimId, Object, Validity};

/// The version of the canonical form, and the prefix of every id made with it.
pub const FORM: &str = "v1";

pub(crate) fn claim_id(claim: &Claim) -> ClaimId {
    format!("{FORM}:{}", hex_sha256(claim_text(claim).as_bytes()))
}

/// Members in the order of their names, those without content left out.
fn claim_text(claim: &Claim) -> String {
    let mut out = String::from("{\"object\":{");
    match &claim.object {
        // Ids and predicates are names, looked up exactly as they are written,
        // so another spelling is another name.
        Object::Entity(id) => {
            out.push_str("\"entity\":");
            write_string(id, &mut out);
        }
        Object::Literal(value) => {
            out.push_str("\"literal\":");
            write_value(value, &mut out);
        }
    }
    out.push_str("},\"predicate\":");
    write_string(&claim.predicate, &mut out);
    if !claim.qualifiers.is_empty() {
        out.push_str(",\"qualifiers\":");
        write_object(claim.qualifiers.iter(), &mut out);
    }
    out.push_str(",\"subject\":");
    write_string(&claim.subject, &mut out);
    if !claim.valid.is_open() {
        out.push_str(",\"valid\":");
        write_validity(&claim.valid, &mut out);
    }
    out.push('}');
    out
}

fn write_validity(valid: &Validity, out: &mut String) {
    let bounds = [("from", &valid.from), ("until", &valid.until)];
    out.push('{');
    let mut first = true;
    for (name, bound) in bounds {
        let Some(bound) = bound else { continue };
        if !first {
            out.push(',');
        }
        first = false;
        write_string(name, out);
        out.push(':');
        // Sync refuses a date it cannot read; an id is still defined for one.
        write_string(&Instant::parse(bound).map_or_else(|| bound.clone(), |i| i.to_string()), out);
    }
    out.push('}');
}

/// The canonical text of any value: equal texts mean the same value, however
/// it was written. Fails only for a type that has no JSON form.
pub fn canonical_text<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    let mut out = String::new();
    write_value(&serde_json::to_value(value)?, &mut out);
    Ok(out)
}

/// Whether two claims' qualifiers say the same, however each is written.
pub fn same_qualifiers(a: &BTreeMap<String, Value>, b: &BTreeMap<String, Value>) -> bool {
    let text = |qualifiers: &BTreeMap<String, Value>| {
        let mut out = String::new();
        write_object(qualifiers.iter(), &mut out);
        out
    };
    a == b || text(a) == text(b)
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number_text(n)),
        Value::String(s) => write_string(&s.nfc().collect::<String>(), out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => write_object(map.iter(), out),
    }
}

/// Members sorted by name (by code point), then by value: two names can become
/// the same one.
fn write_object<'a>(members: impl Iterator<Item = (&'a String, &'a Value)>, out: &mut String) {
    let mut members: Vec<(String, String)> = members
        .map(|(name, value)| {
            let mut text = String::new();
            write_value(value, &mut text);
            (name.nfc().collect(), text)
        })
        .collect();
    members.sort();
    out.push('{');
    for (i, (name, value)) in members.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_string(name, out);
        out.push(':');
        out.push_str(value);
    }
    out.push('}');
}

fn write_string(text: &str, out: &mut String) {
    out.push_str(&Value::from(text).to_string());
}

/// Whole numbers in the 64-bit range in full, exactly; every other number as
/// the shortest digits that give the same double, as `<digits>e<exponent>`.
fn number_text(number: &Number) -> String {
    if let Some(n) = number.as_i64() {
        return n.to_string();
    }
    if let Some(n) = number.as_u64() {
        return n.to_string();
    }
    let Some(f) = number.as_f64() else { return number.to_string() };
    // Both limits are exact doubles, and the upper one is one past `u64::MAX`.
    if f.fract() == 0.0 && f >= i64::MIN as f64 && f < u64::MAX as f64 { (f as i128).to_string() } else { format!("{f:e}") }
}

/// A moment, read from ISO 8601 text.
///
/// A date alone (`2026-01-01`, `2026-01` or `2026`) is the start of that day,
/// month or year. Without an offset, the time is UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(OffsetDateTime);

impl Instant {
    /// `None` when `text` is not such a date.
    pub fn parse(text: &str) -> Option<Self> {
        let (date, time) = match text.find(['T', 't', ' ']) {
            Some(at) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        let date = parse_date(date, time.is_some())?;
        let (time, offset) = time.map_or(Some((Time::MIDNIGHT, UtcOffset::UTC)), parse_time)?;
        Some(Self(PrimitiveDateTime::new(date, time).assume_offset(offset).checked_to_offset(UtcOffset::UTC)?))
    }

    /// The same time of day, so many days earlier.
    pub fn minus_days(&self, days: i64) -> Self {
        Self(self.0.saturating_sub(time::Duration::days(days)))
    }
}

/// UTC, with a fraction of a second only when there is one: `2026-01-01T00:00:00Z`.
impl std::fmt::Display for Instant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = self.0;
        write!(f, "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second())?;
        if t.nanosecond() > 0 {
            write!(f, ".{}", format!("{:09}", t.nanosecond()).trim_end_matches('0'))?;
        }
        f.write_str("Z")
    }
}

/// Exactly `len` ASCII digits.
fn digits(text: &str, len: usize) -> Option<u32> {
    (text.len() == len && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}

fn parse_date(text: &str, whole: bool) -> Option<Date> {
    let mut parts = text.split('-');
    let year = digits(parts.next()?, 4)?;
    let month = parts.next().map(|m| digits(m, 2));
    let day = parts.next().map(|d| digits(d, 2));
    if parts.next().is_some() || (whole && day.is_none()) {
        return None;
    }
    let month = Month::try_from(u8::try_from(month.unwrap_or(Some(1))?).ok()?).ok()?;
    Date::from_calendar_date(year as i32, month, u8::try_from(day.unwrap_or(Some(1))?).ok()?).ok()
}

fn parse_time(text: &str) -> Option<(Time, UtcOffset)> {
    let (clock, offset) = match text.find(['Z', 'z', '+', '-']) {
        Some(at) => (&text[..at], parse_offset(&text[at..])?),
        None => (text, UtcOffset::UTC),
    };
    let mut parts = clock.split(':');
    let hour = digits(parts.next()?, 2)?;
    let minute = digits(parts.next()?, 2)?;
    let (second, nano) = match parts.next() {
        None => (0, 0),
        Some(seconds) => match seconds.split_once('.') {
            None => (digits(seconds, 2)?, 0),
            // Nanoseconds are the finest a moment is told apart by.
            Some((second, fraction)) if (1..=9).contains(&fraction.len()) => {
                (digits(second, 2)?, digits(fraction, fraction.len())? * 10u32.pow(9 - fraction.len() as u32))
            }
            Some(_) => return None,
        },
    };
    if parts.next().is_some() {
        return None;
    }
    Some((Time::from_hms_nano(hour as u8, minute as u8, second as u8, nano).ok()?, offset))
}

/// `Z`, `+01:00`, `+0100` or `+01`.
fn parse_offset(text: &str) -> Option<UtcOffset> {
    if text.eq_ignore_ascii_case("z") {
        return Some(UtcOffset::UTC);
    }
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let rest = text.get(1..)?;
    let (hours, minutes) = match rest.split_once(':') {
        Some((h, m)) => (digits(h, 2)?, digits(m, 2)?),
        None if rest.len() == 4 && rest.is_ascii() => (digits(&rest[..2], 2)?, digits(&rest[2..], 2)?),
        None => (digits(rest, 2)?, 0),
    };
    (hours <= 23 && minutes <= 59).then(|| UtcOffset::from_hms(sign * hours as i8, sign * minutes as i8, 0).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(value: Value) -> String {
        canonical_text(&value).unwrap()
    }

    fn at(text: &str) -> Option<String> {
        Instant::parse(text).map(|i| i.to_string())
    }

    /// The examples in the specification, so that it cannot drift from the code.
    #[test]
    fn the_documented_vectors_hold() {
        let spec = include_str!("../tests/claim-ids.json");
        let vectors: Vec<Value> = serde_json::from_str(spec).unwrap();
        assert!(vectors.len() >= 8);
        for vector in vectors {
            for claim in vector["claims"].as_array().unwrap() {
                let claim: Claim = serde_json::from_value(claim.clone()).unwrap();
                assert_eq!(claim_text(&claim), vector["canonical"], "{}", vector["name"]);
                assert_eq!(claim.id(), vector["id"], "{}", vector["name"]);
            }
        }
    }

    #[test]
    fn a_number_has_one_text_however_it_is_written() {
        for (written, expected) in [
            ("1", "1"),
            ("1.0", "1"),
            ("1e0", "1"),
            ("10e-1", "1"),
            ("0", "0"),
            ("-0.0", "0"),
            ("-2.0", "-2"),
            ("0.5", "5e-1"),
            ("5e-1", "5e-1"),
            ("1.10", "1.1e0"),
            ("-1.5e-7", "-1.5e-7"),
            ("1e18", "1000000000000000000"),
            ("1e300", "1e300"),
            ("1E+300", "1e300"),
            ("9223372036854775807", "9223372036854775807"),
            ("18446744073709551615", "18446744073709551615"),
            ("18446744073709551616", "1.8446744073709552e19"),
            ("-9223372036854775808", "-9223372036854775808"),
            ("-9.223372036854775808e18", "-9223372036854775808"),
        ] {
            assert_eq!(text(serde_json::from_str(written).unwrap()), expected, "{written}");
        }
        assert_ne!(text(json!(9007199254740993u64)), text(json!(9007199254740992u64)), "whole numbers are not rounded to a double");
        assert_ne!(text(json!(1)), text(json!("1")));
        assert_ne!(text(json!(1)), text(json!(true)));
        assert_ne!(text(json!(0.1)), text(json!(0.10000000000000002)));
    }

    #[test]
    fn text_is_composed_but_otherwise_as_written() {
        assert_eq!(text(json!("cafe\u{301}")), "\"caf\u{e9}\"");
        assert_eq!(text(json!({ "e\u{301}": 1, "b": [1.0, null] })), "{\"b\":[1,null],\"\u{e9}\":1}");
        for (a, b) in [("A buyer", "a buyer"), ("A buyer", "A  buyer"), ("\u{fb01}", "fi"), ("2026-01-01", "2026-01-01T00:00:00Z")] {
            assert_ne!(text(json!(a)), text(json!(b)));
        }
    }

    #[test]
    fn names_that_become_the_same_keep_both_members_in_one_order() {
        let a = text(json!({ "\u{e9}": 1, "e\u{301}": 2 }));
        assert_eq!(a, text(json!({ "\u{e9}": 2, "e\u{301}": 1 })));
        assert_eq!(a, "{\"\u{e9}\":1,\"\u{e9}\":2}");
    }

    #[test]
    fn a_moment_has_one_text_however_it_is_written() {
        let midnight = Some("2026-01-01T00:00:00Z".to_string());
        for written in [
            "2026",
            "2026-01",
            "2026-01-01",
            "2026-01-01T00:00",
            "2026-01-01 00:00:00",
            "2026-01-01T00:00:00.000Z",
            "2026-01-01t00:00:00z",
            "2026-01-01T02:00:00+02:00",
            "2025-12-31T18:30:00-0530",
            "2025-12-31T19:00-05",
        ] {
            assert_eq!(at(written), midnight, "{written}");
        }
        assert_eq!(at("2026-01-01T00:00:00.120Z").unwrap(), "2026-01-01T00:00:00.12Z");
        assert_eq!(at("2024-02-29").unwrap(), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn what_is_not_a_date_is_not_read() {
        for written in [
            "",
            "now",
            "last year",
            "01/02/2026",
            "2026-1-1",
            "2026-13-01",
            "2026-02-29",
            "2026-01-01-01",
            "2026-01T00:00",
            "2026-01-01T",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:00:60Z",
            "2026-01-01T00:00:00.Z",
            "2026-01-01T00:00:00.0000000001Z",
            "2026-01-01T00:00:00+25:00",
            "2026-01-01T00:00:00+",
            "2026-01-01T00:00:00Zjunk",
            "2026-01-01T00:00:00+0é0",
            "+2026-01-01",
            "２０２６-01-01",
            " 2026-01-01",
            "0000-01-01T00:00:00+01:00é",
        ] {
            assert_eq!(at(written), None, "{written:?}");
        }
    }

    #[test]
    fn the_ends_of_the_calendar_do_not_panic() {
        for written in ["0000-01-01T00:00:00+23:59", "9999-12-31T23:59:59-23:59"] {
            if let Some(instant) = Instant::parse(written) {
                assert!(!instant.to_string().is_empty());
            }
        }
    }
}
