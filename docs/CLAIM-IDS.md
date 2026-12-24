# Claim ids

A claim's id is `v1:` followed by the SHA-256, in lower-case hex, of the
claim's **canonical form** in UTF-8. Two sources agree when their claims have
the same id, so the form says when two ways of writing a fact are the same
fact. It is used for ids and comparisons only: Teialo stores and shows what the
source wrote.

`v1` is the version of the form. Any change to the rules below gets a new
version, so an id always says how it was made.

## The form

A JSON object without spaces, with these members in this order. `qualifiers`
is left out when empty, and `valid` when it has no bound.

| Member | Content |
|---|---|
| `object` | `{"literal":<value>}` or `{"entity":"<id>"}` |
| `predicate` | the predicate |
| `qualifiers` | an object |
| `subject` | the subject |
| `valid` | `from`, then `until`, each left out when absent |

**Names stay as they are.** The subject, the predicate and an entity id are
looked up exactly as written, so another spelling is another name.

**Values**, in literals and qualifiers:

- **Numbers.** `1`, `1.0` and `1e0` are the same number. A whole number from
  -2^63 to 2^64-1 is written in full. Any other number is a double, written as
  its shortest digits that read back as the same double, with one digit before
  the point: `<digits>e<exponent>`, as in `2.5e-1` or `1e300`.
- **Text.** Unicode normalisation form C, so an accented letter is the same
  whether it is one character or two. Case, spacing and everything else count.
  Text is never read as a number or a date: `"1"` is not `1`.
- **Escapes.** `\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`, and `\u00xx` (lower
  case) for other characters below U+0020. Nothing else is escaped.
- **Lists** keep their order.
- **Objects** have their names in form C, sorted by code point.

**Validity** is written in UTC as `2026-01-01T00:00:00Z`, with a fraction of a
second, without trailing zeros, only when there is one.

## Dates that can be read

ISO 8601: `2026-01-31`, `2026-01-31T09:00`, `2026-01-31T09:00:00.5Z`,
`2026-01-31T09:00:00+01:00`. A space may stand for the `T`.

- A date alone is the start of that day; `2026-01` and `2026` are the start of
  the month and the year. `until` is exclusive, so `until: 2026-06-30` ends as
  29 June does.
- Without an offset, the time is UTC.

A source with a validity that is not such a date is not synced: it keeps its
last good facts and the error names the claim. A proposal or a question
(`as_of`) with one is refused.

## Test vectors

[`crates/teialo-core/tests/claim-ids.json`](../crates/teialo-core/tests/claim-ids.json)
lists claims, their canonical form and their id. Teialo's tests check them, and
another implementation can too.

## Compared with RFC 8785

[RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) (JCS) was considered. It
limits every number to a double, which would make large whole numbers equal
that are not, and does not normalise Unicode.
