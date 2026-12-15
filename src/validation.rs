//! Input validation and cleaning for user-supplied data.
//! Each function returns the cleaned value to store, or a 400 error
//! with a clear message. Keep every rule here so register, profile
//! update and OAuth onboarding all share the same checks.

use crate::error::ApiError;

fn bad(msg: &str) -> ApiError {
    ApiError::BadRequest(msg.to_string())
}

/// 3-30 characters: ASCII letters, numbers and underscore. Stored lowercase.
pub fn username(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_lowercase();
    let valid = (3..=30).contains(&value.len())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');

    if !valid {
        return Err(bad(
            "username must be 3-30 characters and contain only letters, numbers and underscores",
        ));
    }
    Ok(value)
}

/// 8-128 characters. The upper limit stops huge inputs from
/// forcing expensive Argon2 work.
pub fn password(raw: &str) -> Result<(), ApiError> {
    if raw.len() < 8 {
        return Err(bad("password must be at least 8 characters"));
    }
    if raw.len() > 128 {
        return Err(bad("password must be 128 characters or fewer"));
    }
    Ok(())
}

/// Valid email address, at most 254 characters. Stored lowercase.
pub fn email(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_lowercase();
    if value.len() > 254 || !email_address::EmailAddress::is_valid(&value) {
        return Err(bad("invalid email address"));
    }
    Ok(value)
}

/// International (E.164) format: + then country code and number,
/// 8-15 digits in total. Spaces, dashes, dots and brackets typed by
/// the user are removed, so "+234 801 234 5678" is stored as "+2348012345678".
pub fn phone(raw: &str) -> Result<String, ApiError> {
    let value: String = raw
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')'))
        .collect();

    let format_error = || bad("phone must be in international format, e.g. +2348012345678");

    let digits = value.strip_prefix('+').ok_or_else(format_error)?;
    let valid = (8..=15).contains(&digits.len())
        && digits.chars().all(|c| c.is_ascii_digit())
        && !digits.starts_with('0');

    if !valid {
        return Err(format_error());
    }
    Ok(value)
}

pub fn normalize_phone_lookup(raw: &str) -> Option<String> {
    let value: String = raw
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')'))
        .collect();
    let digits = value.strip_prefix('+')?;
    let valid = (8..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
    valid.then_some(value)
}

/// First or last name: letters, hyphen and apostrophe only, must start
/// with a letter, at most 50 characters.
/// `is_alphabetic` accepts accented and non-Latin letters, so names
/// like "Ọlámidé" or "Chukwuemeka" work. Both ' and the curly ’
/// (typed by many phone keyboards) are accepted.
pub fn name(raw: &str, field: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_string();

    let valid = (1..=50).contains(&value.chars().count())
        && value.chars().next().is_some_and(char::is_alphabetic)
        && value
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '’'));

    if !valid {
        return Err(bad(&format!(
            "{field} may contain only letters, hyphens and apostrophes (max 50 characters)"
        )));
    }
    Ok(value)
}

/// Display name: free text, at most 50 characters, no control characters.
pub fn nickname(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_string();
    if value.chars().count() > 50 || value.chars().any(|c| c.is_control()) {
        return Err(bad("nickname must be 50 characters or fewer"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        assert_eq!(username("  Zuby_01 ").unwrap(), "zuby_01");
        assert!(username("ab").is_err()); // too short
        assert!(username("zu by").is_err()); // space
        assert!(username("zuby!").is_err()); // symbol
    }

    #[test]
    fn emails() {
        assert_eq!(email(" Zuby@Example.com ").unwrap(), "zuby@example.com");
        assert!(email("not-an-email").is_err());
        assert!(email("a@").is_err());
    }

    #[test]
    fn phones() {
        assert_eq!(phone("+234 801 234 5678").unwrap(), "+2348012345678");
        assert!(phone("08012345678").is_err()); // no + and country code
        assert!(phone("+234abc").is_err());
        assert!(phone("+0123456789").is_err()); // country code can't start with 0
    }

    #[test]
    fn names() {
        assert!(name("Anne-Marie", "first name").is_ok());
        assert!(name("O'Brien", "last name").is_ok());
        assert!(name("Ọlámidé", "first name").is_ok());
        assert!(name("J0hn", "first name").is_err()); // digit
        assert!(name("-John", "first name").is_err()); // must start with a letter
        assert!(name("Mary Jane", "first name").is_err()); // space not allowed
    }
}
