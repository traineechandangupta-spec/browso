//! Clean-room Google OAuth2 PKCE flow and Cloudflare Worker token exchange client.

use std::time::{SystemTime, UNIX_EPOCH};

use browso_core::model::OAuthSession;
use sha2::{Digest, Sha256};

use crate::integrations::vault::{b64_encode, seal_secret};

pub const DEFAULT_OAUTH_WORKER_URL: &str = match option_env!("BROWSO_OAUTH_WORKER_URL") {
    Some(v) => v,
    None => "",
};

pub const DEFAULT_GOOGLE_CLIENT_ID: &str = match option_env!("BROWSO_GOOGLE_CLIENT_ID") {
    Some(v) => v,
    None => "",
};

#[derive(Debug, Clone)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

pub fn generate_pkce_pair() -> PkcePair {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!("browso-pkce-{}-{nanos}", std::process::id());
    let mut h = Sha256::new();
    h.update(seed.as_bytes());
    let verifier = hex::encode(h.finalize());

    let mut ch = Sha256::new();
    ch.update(verifier.as_bytes());
    let challenge = b64_encode(&ch.finalize())
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string();

    let state = format!("{:x}", nanos ^ (std::process::id() as u128));
    PkcePair { verifier, challenge, state }
}

pub fn build_google_auth_url(
    client_id: &str,
    redirect_uri: &str,
    pkce: &PkcePair,
) -> Result<String, String> {
    if client_id.trim().is_empty() {
        return Err("BROWSO_GOOGLE_CLIENT_ID is not configured at build time".into());
    }
    Ok(format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fdrive.appdata&code_challenge={}&code_challenge_method=S256&state={}&access_type=offline&prompt=consent",
        client_id.trim(),
        redirect_uri,
        pkce.challenge,
        pkce.state
    ))
}

pub fn seal_oauth_session(
    email: &str,
    access_token: &str,
    refresh_token: &str,
    expires_at: u64,
) -> Result<OAuthSession, String> {
    Ok(OAuthSession {
        email: email.to_string(),
        access_token_b64: seal_secret(access_token.as_bytes())?,
        refresh_token_b64: seal_secret(refresh_token.as_bytes())?,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_pkce_auth_url() {
        let pkce = generate_pkce_pair();
        assert_eq!(pkce.verifier.len(), 64);
        let url = build_google_auth_url("cid-123", "http://127.0.0.1:43110/cb", &pkce).unwrap();
        assert!(url.contains("client_id=cid-123"));
        assert!(url.contains("code_challenge_method=S256"));
    }
}
