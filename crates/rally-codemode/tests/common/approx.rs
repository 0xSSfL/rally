//! Tolerant comparison for results that cross the platform's libm.
//!
//! The transcendental `Math` functions come from the platform's libm, in JavaScriptCore as in rally, so their last
//! digits depend on the platform. The recordings were made with Bun on an older glibc; a newer glibc can round the
//! same function to a different, equally valid double. On glibc 2.43, for example, `Math.acosh(2)` is
//! `1.3169578969248168` (the correctly rounded value) while the recording holds `1.3169578969248166`, one ULP below.
//! Neither is a bug, so a program that calls these functions is allowed to differ from its recording by one ULP.

use serde_json::Value as Json;

/// The `Math` members backed by the platform's libm.
pub const LIBM: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh", "log",
    "log2", "log10", "log1p", "exp", "expm1", "cbrt", "pow", "hypot",
];

/// Whether a program calls one of the libm-backed `Math` functions, directly or by name.
pub fn libm_dependent(code: &str) -> bool {
    LIBM.iter().any(|f| {
        code.contains(&format!("Math.{f}("))
            || code.contains(&format!("\"{f}\""))
            || code.contains(&format!("'{f}'"))
    })
}

/// Orders finite doubles by bit pattern so that adjacent values are one apart, negative values included.
fn ulp_key(x: f64) -> i128 {
    let bits = x.to_bits() as i64;
    // For a negative double the sign bit makes `bits` negative; mirroring it around `i64::MIN` puts `-0.0` at 0 and
    // walks away from it in the same direction as the positive side, so the two halves join without a gap.
    let key = if bits < 0 { i64::MIN.wrapping_sub(bits) } else { bits };
    key as i128
}

/// Whether `a` and `b` are the same value or at most `ulp` representable doubles apart.
pub fn within_ulp(a: f64, b: f64, ulp: u128) -> bool {
    if a == b || (a.is_nan() && b.is_nan()) {
        return true;
    }
    if !a.is_finite() || !b.is_finite() {
        return false;
    }
    (ulp_key(a) - ulp_key(b)).unsigned_abs() <= ulp
}

/// JSON equality with numbers allowed to differ by `ulp` doubles (structure and every other value still exact).
///
/// A program that formats its results as text (`${Math.acosh(x)}`) carries the same one-ULP drift inside a string, so
/// when `ulp` is non-zero a pair of strings that both parse as finite numbers is compared by value too.
pub fn json_eq_within(a: &Json, b: &Json, ulp: u128) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => within_ulp(x, y, ulp),
            _ => x == y,
        },
        (Json::String(x), Json::String(y)) => {
            x == y
                || (ulp > 0
                    && match (x.parse::<f64>(), y.parse::<f64>()) {
                        (Ok(x), Ok(y)) => x.is_finite() && y.is_finite() && within_ulp(x, y, ulp),
                        _ => false,
                    })
        }
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq_within(p, q, ulp))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((k1, v1), (k2, v2))| k1 == k2 && json_eq_within(v1, v2, ulp))
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_doubles_are_one_ulp_apart() {
        let recorded = 1.3169578969248166_f64;
        let ours = 1.3169578969248168_f64;
        assert!(!within_ulp(recorded, ours, 0));
        assert!(within_ulp(recorded, ours, 1));
        assert!(within_ulp(0.5493061443340548_f64, 0.5493061443340549_f64, 1));
    }

    #[test]
    fn ulp_distance_is_symmetric_across_zero() {
        assert!(within_ulp(0.0, -0.0, 0));
        assert!(!within_ulp(-1.0, 1.0, 0));
        let tiny = f64::from_bits(1);
        assert!(within_ulp(0.0, tiny, 1));
        assert!(within_ulp(-tiny, 0.0, 1));
        assert!(within_ulp(-tiny, tiny, 2));
    }

    #[test]
    fn non_finite_and_nan_compare_exactly() {
        assert!(within_ulp(f64::NAN, f64::NAN, 0));
        assert!(within_ulp(f64::INFINITY, f64::INFINITY, 0));
        assert!(!within_ulp(f64::INFINITY, f64::MAX, 1));
        assert!(!within_ulp(f64::NAN, 1.0, 1));
    }

    #[test]
    fn formatted_numbers_carry_the_same_drift() {
        let recorded = Json::String("-5.754709707665019".into());
        let ours = Json::String("-5.754709707665018".into());
        assert!(!json_eq_within(&recorded, &ours, 0));
        assert!(json_eq_within(&recorded, &ours, 1));
        // Text that is not a number stays exact even with a tolerance.
        let a = Json::String("Infinity".into());
        let b = Json::String("NaN".into());
        assert!(!json_eq_within(&a, &b, 1));
    }

    #[test]
    fn recognises_libm_calls() {
        assert!(libm_dependent("return Math.acosh(2)"));
        assert!(libm_dependent(r#"const fns = ["sin", "cos"]"#));
        assert!(!libm_dependent("return Math.max(1, 2)"));
    }
}
