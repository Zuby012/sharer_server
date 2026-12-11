//! Environment variables:
//!   BREVO_API_KEY    your Brevo API key (starts with xkeysib-)
//!   EMAIL_FROM       the sender address, which must be a verified sender in
//!                    Brevo, e.g.  no-reply@yourdomain.com
//!                    ("Sharer <no-reply@yourdomain.com>" also works)
//!   EMAIL_FROM_NAME  optional display name, defaults to "Sharer"
//!
//! The public interface is the same as the Resend version
//! (`Mailer::from_env()` and `send_verification_code`), so state.rs and the
//! OTP handlers do not change.

use crate::error::ApiError;
use serde::Serialize;
use std::time::Duration;

const BREVO_URL: &str = "https://api.brevo.com/v3/smtp/email";

#[derive(Clone)]
pub struct Mailer {
    client: reqwest::Client,
    api_key: String,
    from_name: String,
    from_email: String,
}

// ---- the JSON Brevo expects ----

#[derive(Serialize)]
struct Contact<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    email: &'a str,
}

#[derive(Serialize)]
struct SendEmailRequest<'a> {
    sender: Contact<'a>,
    to: Vec<Contact<'a>>,
    subject: &'a str,
    #[serde(rename = "htmlContent")]
    html_content: &'a str,
}

/// Accepts "no-reply@x.com" or "Sharer <no-reply@x.com>" and returns (name, email).
fn parse_sender(raw: &str, default_name: &str) -> (String, String) {
    match raw.split_once('<') {
        Some((name, rest)) => {
            let name = name.trim().trim_matches('"').trim();
            let email = rest.trim().trim_end_matches('>').trim();
            let name = if name.is_empty() { default_name } else { name };
            (name.to_string(), email.to_string())
        }
        None => (default_name.to_string(), raw.trim().to_string()),
    }
}

impl Mailer {
    pub fn from_env() -> Self {
        let api_key = std::env::var("BREVO_API_KEY").expect("BREVO_API_KEY must be set");
        let from = std::env::var("EMAIL_FROM").expect("EMAIL_FROM must be set");
        let default_name = std::env::var("EMAIL_FROM_NAME").unwrap_or_else(|_| "Kivo".to_string());
        let (from_name, from_email) = parse_sender(&from, &default_name);

        // a slow email service must not hold a request open for long
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("could not build the HTTP client (Mailer)");

        Self {
            client,
            api_key: api_key.trim().to_string(),
            from_name,
            from_email,
        }
    }

    /// Emails a 6-digit verification code. `code` is digits only, so it
    /// needs no HTML escaping.
    pub async fn send_verification_code(
        &self,
        to: &str,
        code: &str,
        valid_minutes: i64,
    ) -> Result<(), ApiError> {
        let html = format!(
            "<p>Your Kivo verification code is:</p>\
             <p style=\"font-size:28px;font-weight:bold;letter-spacing:6px\">{code}</p>\
             <p>It expires in {valid_minutes} minutes. \
             If you didn't request it, you can ignore this email.</p>"
        );

        let body = SendEmailRequest {
            sender: Contact {
                name: Some(self.from_name.as_str()),
                email: &self.from_email,
            },
            to: vec![Contact {
                name: None,
                email: to,
            }],
            subject: "Your Kivo verification code",
            html_content: &html,
        };

        let response = self
            .client
            .post(BREVO_URL)
            .header("api-key", &self.api_key)
            .header("accept", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                // the real reason goes to the log, never to the client
                tracing::error!("brevo request failed: {e}");
                ApiError::Internal("could not send email".to_string())
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let detail = response.text().await.unwrap_or_default();
            tracing::error!("brevo rejected the email ({status}): {detail}");
            return Err(ApiError::Internal("could not send email".to_string()));
        }

        Ok(())
    }
}
