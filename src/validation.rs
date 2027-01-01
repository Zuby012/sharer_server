//! Input validation and cleaning for user-supplied data.
//! Each function returns the cleaned value to store, or a 400 error
//! with a clear message. Keep every rule here so register, profile
//! update and OAuth onboarding all share the same checks.

use crate::error::ApiError;

fn bad(msg: &str) -> ApiError {
    ApiError::BadRequest(msg.to_string())
}

/// Usernames that users are not allowed to register. These are checked
/// case-insensitively — the caller must pass an already-lowercased string,
/// which both `validation::username` and `unique_username` do.
///
/// Keep entries lowercase and exact (no pattern matching). If you want to
/// block variations like `kivo_official`, add them explicitly — a prefix
/// rule would also block legitimate names like `kivofan123`.
const RESERVED_USERNAMES: &[&str] = &[
    // Role-sounding names
    "admin",
    "administrator",
    "moderator",
    "mod",
    "creator",
    "owner",
    "root",
    "superuser",
    "superadmin",
    "sysadmin",
    "system",
    // Support / official-sounding
    "support",
    "staff",
    "official",
    "help",
    "helpdesk",
    "noreply",
    "no_reply",
    "info",
    "contact",
    // Brand — the app name and common brand variants
    "kivo",
    "kivo_official",
    "kivo_support",
    "kivo_team",
    "kivo_admin",
];

/// True if the username is on the reserved list. The caller must pass a
/// lowercased string — usernames are always lowercased before this point.
pub fn is_reserved_username(username: &str) -> bool {
    RESERVED_USERNAMES.contains(&username)
}

/// 3-30 characters: ASCII letters, numbers and underscore. Stored lowercase.
/// Rejects reserved names (admin, moderator, kivo, ...) with the same 400
/// as an invalid format — the message is deliberately generic so the
/// frontend does not have to special-case "reserved".
pub fn username(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_lowercase();
    let valid = (3..=30).contains(&value.len())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');

    if !valid {
        return Err(bad(
            "username must be 3-30 characters and contain only letters, numbers and underscores",
        ));
    }

    if is_reserved_username(&value) {
        return Err(bad("invalid username"));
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

/// Short bio: free text, max 500 chars, control characters rejected except
/// newline/tab/carriage-return (multi-line display allowed).
pub fn bio(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_string();
    if value.chars().count() > 500 {
        return Err(bad("bio must be 500 characters or fewer"));
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(bad("bio contains invalid characters"));
    }
    Ok(value)
}

/// Longer about text: max 2000 chars, same character rules as `bio`.
pub fn about(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_string();
    if value.chars().count() > 2000 {
        return Err(bad("about must be 2000 characters or fewer"));
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(bad("about contains invalid characters"));
    }
    Ok(value)
}

/// Profile image URL: must start with http:// or https://, no whitespace
/// or control chars inside, max 500 chars. Empty is allowed and means
/// "clear" (handled by the caller).
pub fn image(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_string();
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.len() > 500 {
        return Err(bad("image URL must be 500 characters or fewer"));
    }
    if value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad("image URL contains invalid characters"));
    }
    if !value.starts_with("http://") && !value.starts_with("https://") {
        return Err(bad("image must start with http:// or https://"));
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

    #[test]
    fn reserved_usernames_rejected() {
        for name in [
            "admin",
            "Admin",
            "ADMIN",
            "moderator",
            "creator",
            "kivo",
            "support",
        ] {
            assert!(username(name).is_err(), "{name} should be rejected");
        }
        // Sanity: a name that merely contains a reserved word is fine.
        assert!(username("kivofan").is_ok());
        assert!(username("admin007").is_ok());
    }
}
