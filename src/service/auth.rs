//! Peer authentication and source restrictions.

use std::net::IpAddr;

use axum::http::HeaderMap;

use crate::api::{ApiError, ErrorCode};
use crate::config::Config;

/// Who sent the request. `name` is safe to log; token values are not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
}

impl Identity {
    pub fn loopback() -> Self {
        Self {
            name: "loopback".to_string(),
        }
    }
}

/// Enforce the source/token rules of the contract.
///
/// * non-loopback without `allow_lan` -> 403
/// * non-loopback with `allow_lan` -> valid Bearer token required
/// * loopback -> free unless `require_token` is set
pub fn authenticate(
    config: &Config,
    peer: IpAddr,
    headers: &HeaderMap,
) -> Result<Identity, ApiError> {
    let loopback = peer.is_loopback();

    if !loopback && !config.allow_lan {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "remote access is disabled (allow_lan=false)",
        ));
    }

    if loopback && !config.require_token {
        return Ok(Identity::loopback());
    }

    let presented = bearer_token(headers).ok_or_else(unauthorized)?;
    for token in &config.tokens {
        if constant_time_eq(presented.as_bytes(), token.value.as_bytes()) {
            return Ok(Identity {
                name: token.name.clone(),
            });
        }
    }
    Err(unauthorized())
}

fn unauthorized() -> ApiError {
    // Deliberately identical for unknown and wrong tokens.
    ApiError::new(ErrorCode::Unauthorized, "missing or invalid bearer token")
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    Some(token)
}

/// Compare without early exit so response timing does not reveal the token.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    let length = left.len().max(right.len());
    for index in 0..length {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        difference |= usize::from(a ^ b);
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Token;
    use axum::http::HeaderValue;
    use std::net::{Ipv4Addr, SocketAddr};

    fn config_with(token: &str) -> Config {
        Config {
            tokens: vec![Token {
                name: "leaf".into(),
                value: token.into(),
            }],
            ..Config::default()
        }
    }

    fn remote() -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 168, 0, 50))
    }

    fn with_auth(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(value).unwrap(),
        );
        headers
    }

    #[test]
    fn loopback_is_free_by_default() {
        let identity = authenticate(
            &Config::default(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &HeaderMap::new(),
        )
        .unwrap();
        assert_eq!(identity.name, "loopback");
    }

    #[test]
    fn remote_is_forbidden_unless_lan_is_enabled() {
        let error = authenticate(&Config::default(), remote(), &HeaderMap::new()).unwrap_err();
        assert_eq!(error.code, ErrorCode::Forbidden);

        let config = Config {
            allow_lan: true,
            ..config_with("secret")
        };
        let error = authenticate(&config, remote(), &HeaderMap::new()).unwrap_err();
        assert_eq!(error.code, ErrorCode::Unauthorized);
    }

    #[test]
    fn bearer_tokens_are_checked_constant_time_style() {
        let config = Config {
            allow_lan: true,
            ..config_with("secret")
        };

        let identity = authenticate(&config, remote(), &with_auth("Bearer secret")).unwrap();
        assert_eq!(identity.name, "leaf");
        assert!(authenticate(&config, remote(), &with_auth("Bearer wrong")).is_err());
        assert!(authenticate(&config, remote(), &with_auth("Basic secret")).is_err());
        assert!(authenticate(&config, remote(), &with_auth("Bearer ")).is_err());
    }

    #[test]
    fn require_token_applies_to_loopback() {
        let config = Config {
            require_token: true,
            ..config_with("secret")
        };
        let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert!(authenticate(&config, peer, &HeaderMap::new()).is_err());
        assert!(authenticate(&config, peer, &with_auth("Bearer secret")).is_ok());
    }

    #[test]
    fn constant_time_eq_handles_lengths() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
    }

    #[test]
    fn identity_is_constructed_from_socket_addresses() {
        let peer = SocketAddr::from(([192, 168, 0, 50], 1234));
        let config = Config {
            allow_lan: true,
            ..config_with("secret")
        };
        assert_eq!(
            authenticate(&config, peer.ip(), &with_auth("bearer secret"))
                .unwrap()
                .name,
            "leaf"
        );
    }
}
