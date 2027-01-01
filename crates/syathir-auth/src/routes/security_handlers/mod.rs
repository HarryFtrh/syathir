mod oauth;
#[cfg(feature = "passkey")]
mod passkey;
mod totp;
mod verify;

#[cfg_attr(not(any(feature = "oauth", test)), allow(dead_code))]
#[cfg(test)]
pub(super) use oauth::{finish_oauth_user_login, resolve_oauth_user_login};
pub use oauth::{oauth_authorize, oauth_callback, OAuthCallbackRequest};
#[cfg(feature = "passkey")]
pub use passkey::*;
pub use totp::{totp_disable, totp_setup, totp_verify, TotpDisableRequest, TotpVerifyRequest};
pub use verify::{verify_email, VerifyEmailRequest};
