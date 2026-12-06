//! Cloudflare Access in front, checked again here: Cloudflare sends every request that passed the
//! Access policy with a signed JWT in `Cf-Access-Jwt-Assertion`. The token is verified against
//! the team's public keys, issuer and the application's AUD tag, so a request that reaches the pod
//! any other way (another Ingress, a port-forward) gets nothing.

use std::time::{Duration, Instant};

use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use tokio::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessResult {
    Allowed {
        email: Option<String>,
    },
    /// The reason is logged; the token itself never is
    Denied {
        reason: String,
    },
}

/// Keys are fetched again after this long
const KEYS_MAX_AGE: Duration = Duration::from_secs(10 * 60);
/// A token signed with an unknown key fetches the keys again, at most this often
const KEYS_COOLDOWN: Duration = Duration::from_secs(30);

enum Keys {
    /// Tests
    Fixed(JwkSet),
    Remote {
        url: String,
        client: reqwest::Client,
        cache: Mutex<KeyCache>,
    },
}

#[derive(Default)]
struct KeyCache {
    set: Option<JwkSet>,
    fetched_at: Option<Instant>,
    tried_at: Option<Instant>,
}

pub struct Verifier {
    validation: Validation,
    keys: Keys,
}

pub enum Access {
    /// Development only (ACCESS_DISABLED=true with APP_ENV=development)
    Disabled,
    Cloudflare(Box<Verifier>),
}

#[derive(Deserialize)]
struct Claims {
    email: Option<String>,
}

impl Verifier {
    fn validation(team_domain: &str, audience: &str) -> Validation {
        let mut v = Validation::new(Algorithm::RS256);
        v.set_issuer(&[format!("https://{team_domain}")]);
        v.set_audience(&[audience]);
        v.set_required_spec_claims(&["exp", "iss", "aud"]);
        v.leeway = 30;
        v.validate_nbf = true;
        v
    }

    /// Keys from `https://<team>/cdn-cgi/access/certs`, cached
    pub fn remote(team_domain: &str, audience: &str, client: reqwest::Client) -> Self {
        Verifier {
            validation: Self::validation(team_domain, audience),
            keys: Keys::Remote { url: format!("https://{team_domain}/cdn-cgi/access/certs"), client, cache: Mutex::new(KeyCache::default()) },
        }
    }

    /// Keys given up front (tests)
    pub fn with_keys(team_domain: &str, audience: &str, keys: JwkSet) -> Self {
        Verifier { validation: Self::validation(team_domain, audience), keys: Keys::Fixed(keys) }
    }

    pub async fn verify(&self, token: Option<&str>) -> AccessResult {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return denied("no Access token");
        };
        let header = match decode_header(token) {
            Ok(h) => h,
            Err(_) => return denied("invalid token"),
        };
        let Some(kid) = header.kid else { return denied("token without key id") };
        let key = match self.key(&kid).await {
            Ok(k) => k,
            Err(reason) => return denied(&reason),
        };
        match decode::<Claims>(token, &key, &self.validation) {
            Ok(data) => AccessResult::Allowed { email: data.claims.email },
            Err(e) => denied(&format!("{:?}", e.kind())),
        }
    }

    async fn key(&self, kid: &str) -> Result<DecodingKey, String> {
        let jwk = match &self.keys {
            Keys::Fixed(set) => set.find(kid).cloned(),
            Keys::Remote { url, client, cache } => {
                let mut cache = cache.lock().await;
                let stale = cache.fetched_at.is_none_or(|t| t.elapsed() > KEYS_MAX_AGE);
                let unknown = cache.set.as_ref().is_none_or(|s| s.find(kid).is_none());
                let may_try = cache.tried_at.is_none_or(|t| t.elapsed() > KEYS_COOLDOWN);
                if (stale || unknown) && may_try {
                    cache.tried_at = Some(Instant::now());
                    // On failure the keys already held stay in use
                    if let Ok(set) = fetch_keys(client, url).await {
                        cache.set = Some(set);
                        cache.fetched_at = Some(Instant::now());
                    }
                }
                match &cache.set {
                    Some(set) => set.find(kid).cloned(),
                    None => return Err("could not fetch the Access keys".into()),
                }
            }
        };
        let jwk = jwk.ok_or_else(|| "no matching key".to_owned())?;
        DecodingKey::from_jwk(&jwk).map_err(|_| "unusable key".to_owned())
    }
}

async fn fetch_keys(client: &reqwest::Client, url: &str) -> Result<JwkSet, reqwest::Error> {
    client.get(url).send().await?.error_for_status()?.json::<JwkSet>().await
}

fn denied(reason: &str) -> AccessResult {
    AccessResult::Denied { reason: reason.to_owned() }
}

impl Access {
    pub async fn verify(&self, token: Option<&str>) -> AccessResult {
        match self {
            Access::Disabled => AccessResult::Allowed { email: None },
            Access::Cloudflare(v) => v.verify(token).await,
        }
    }
}
