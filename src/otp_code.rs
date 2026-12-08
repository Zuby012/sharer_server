use crate::tokens;
use rand_core::{OsRng, RngCore};

/// A random 6-digit code from the operating system's secure generator.
/// Values at the very top of the u32 range are skipped, so every code
/// from 000000 to 999999 is exactly equally likely.
pub fn generate_code() -> String {
    loop {
        let n = OsRng.next_u32();
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

/// What gets stored in the database instead of the code.
///
/// A 6-digit code has only a million possibilities, so a plain hash could be
/// reversed in a blink if the database leaked. Mixing in the server secret
/// (and the email and purpose) means the stored value is useless without it.
pub fn hash_code(secret: &str, identifier: &str, purpose: &str, code: &str) -> String {
    tokens::hash_token(&format!("otp:{secret}:{identifier}:{purpose}:{code}"))
}

/// Compares two strings without stopping at the first difference.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_six_digits() {
        for _ in 0..1000 {
            let code = generate_code();
            assert_eq!(code.len(), 6);
            assert!(code.chars().all(|c| c.is_ascii_digit()));
        }
    }

    #[test]
    fn hash_depends_on_every_input() {
        let base = hash_code("secret", "a@b.com", "verify_email", "123456");
        assert_eq!(
            base,
            hash_code("secret", "a@b.com", "verify_email", "123456")
        );
        assert_ne!(
            base,
            hash_code("other", "a@b.com", "verify_email", "123456")
        );
        assert_ne!(
            base,
            hash_code("secret", "c@d.com", "verify_email", "123456")
        );
        assert_ne!(
            base,
            hash_code("secret", "a@b.com", "password_reset", "123456")
        );
        assert_ne!(
            base,
            hash_code("secret", "a@b.com", "verify_email", "654321")
        );
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }
}
