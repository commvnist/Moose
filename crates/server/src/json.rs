//! JSON bodies as the HTTP API takes and sends them: a body that can't be
//! read is refused as every other request is, with a code, a message and
//! a reference (`account::Failure`), not the parser's text.

use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, OptionalFromRequest, Request};
use axum::response::{IntoResponse, Response};
use moose_proto::v1::ErrorCode;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::account::Failure;
use crate::error::ApiError;

/// A JSON body: read as `axum::Json` reads it, refused as a `Failure`.
pub struct Json<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Json<T> {
    type Rejection = Failure;

    async fn from_request(request: Request, state: &S) -> Result<Self, Failure> {
        match <axum::Json<T> as FromRequest<S>>::from_request(request, state).await {
            Ok(axum::Json(body)) => Ok(Self(body)),
            Err(rejection) => Err(refused(rejection)),
        }
    }
}

/// None where the request has no body, and names no kind of one.
impl<T: DeserializeOwned, S: Send + Sync> OptionalFromRequest<S> for Json<T> {
    type Rejection = Failure;

    async fn from_request(request: Request, state: &S) -> Result<Option<Self>, Failure> {
        match <axum::Json<T> as OptionalFromRequest<S>>::from_request(request, state).await {
            Ok(body) => Ok(body.map(|axum::Json(body)| Self(body))),
            Err(rejection) => Err(refused(rejection)),
        }
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

/// Keeps the rejection's status (400, 413, 415 or 422); the parser's
/// text goes to the log only, under the answer's reference.
fn refused(rejection: JsonRejection) -> Failure {
    let message = ApiError::malformed().message;
    Failure::new(rejection.status(), ErrorCode::Malformed, &message).because(&rejection.body_text())
}
