use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use tower_governor::GovernorError;

use crate::error::ApiError;

pub fn rate_limit_error(err: GovernorError) -> Response {
    match err {
        GovernorError::TooManyRequests { wait_time, .. } => {
            let mut response = ApiError::TooManyRequests(format!(
                "Too many attempts. Please try again in {wait_time} seconds."
            ))
            .into_response();

            // lets apps know exactly when to retry
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, wait_time.into());
            response
        }
        GovernorError::UnableToExtractKey => {
            ApiError::Internal("could not identify client".to_string()).into_response()
        }
        GovernorError::Other { code, msg, .. } => {
            (code, msg.unwrap_or_else(|| "request blocked".to_string())).into_response()
        }
    }
}
