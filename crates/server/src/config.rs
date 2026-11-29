use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;

use ipnet::IpNet;

/// Runtime configuration, read from the environment. Blank values count as unset.
///
/// `Debug` is written by hand so the setup token never reaches a log.
#[derive(Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub database_url: String,
    pub port: u16,
    pub log_level: String,
    pub version: String,
    pub commit: String,
    /// `SECURE_COOKIES`: on unless set to `false` or `0`. On, the session cookie is
    /// `__Host-padel_session` with `Secure`; off (plain-HTTP development) it is `padel_session`.
    pub secure_cookies: bool,
    /// `PUBLIC_ORIGIN`, e.g. `https://padel.example.com`, without a trailing slash. The CSRF guard
    /// compares a request's `Origin` with it; unset, it compares the `Origin` host with `Host`.
    pub public_origin: Option<String>,
    /// `SETUP_TOKEN`: the code that creates the first admin. Unset, a one-time code is logged.
    pub setup_token: Option<String>,
    /// `TRUSTED_PROXIES`: comma-separated CIDRs or bare IPs of the reverse proxies whose
    /// `X-Forwarded-For` is believed (see [`crate::client_ip`]). Empty by default: the TCP peer
    /// is the client.
    pub trusted_proxies: Vec<IpNet>,
}

/// A configuration value that cannot be used. Startup stops on it rather than guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A `TRUSTED_PROXIES` entry that is neither a CIDR nor an IP address.
    TrustedProxy(String),
    /// A `PORT` that is not a number from 0 to 65535.
    Port(String),
    /// A `PUBLIC_ORIGIN` that is not `http://` or `https://` plus a host and optional port.
    PublicOrigin(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::TrustedProxy(entry) => write!(
                f,
                "TRUSTED_PROXIES entry {entry:?} is not a CIDR or an IP address"
            ),
            ConfigError::Port(value) => write!(f, "PORT {value:?} is not a valid port number"),
            ConfigError::PublicOrigin(value) => write!(
                f,
                "PUBLIC_ORIGIN {value:?} must be http:// or https:// and a host, with no path, query or fragment"
            ),
        }
    }
}

/// Whether `origin` (trailing slashes already trimmed) is `http://` or `https://` (any case)
/// followed by a host and an optional `:port`, with no userinfo, path, query or fragment. An
/// IPv6 host must be bracketed (`[::1]`); a port is ASCII digits that fit a `u16`.
fn valid_origin(origin: &str) -> bool {
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let scheme_ok = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    let forbidden = |c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@' | '\\');
    if !scheme_ok || authority.contains(forbidden) {
        return false;
    }
    split_host_port(authority).is_some_and(|(host, port)| {
        !host.is_empty() && !host.contains('[') && port.is_none_or(valid_port)
    })
}

/// `authority` as host and optional port: `[v6]`, `[v6]:port`, `host` or `host:port`. `None` for
/// an unclosed bracket, text after `]` that is not `:port`, or a bracket in a plain host.
fn split_host_port(authority: &str) -> Option<(&str, Option<&str>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        return Some((inside, port));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    (!host.contains(['[', ']'])).then_some((host, port))
}

/// Whether `port` is one or more ASCII digits that fit a `u16` (no sign, no second colon).
fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

/// `PORT`: unset or blank is 8080, anything that is not a `u16` is an error.
fn parse_port(raw: Option<String>) -> Result<u16, ConfigError> {
    match raw {
        None => Ok(8080),
        Some(raw) => raw.parse().map_err(|_| ConfigError::Port(raw)),
    }
}

/// `PUBLIC_ORIGIN` with trailing slashes trimmed: unset or blank is `None`, a malformed value
/// is an error.
fn parse_public_origin(raw: Option<String>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        Ok(None)
    } else if valid_origin(trimmed) {
        Ok(Some(trimmed.to_owned()))
    } else {
        Err(ConfigError::PublicOrigin(raw))
    }
}

impl std::error::Error for ConfigError {}

/// `net` with its host bits cleared, and an IPv4-mapped IPv6 net (`::ffff:10.42.0.0/112`) as
/// the IPv4 net it maps (`10.42.0.0/16`). Client IPs are canonicalized to IPv4 the same way
/// ([`crate::client_ip`]), so a mapped entry left as IPv6 would never match and every client
/// behind that proxy would share the proxy's key.
fn canonical_net(net: IpNet) -> IpNet {
    let net = net.trunc();
    if let IpNet::V6(v6) = net
        && v6.prefix_len() >= 96
        && let Some(v4) = v6.network().to_ipv4_mapped()
        && let Ok(mapped) = ipnet::Ipv4Net::new(v4, v6.prefix_len() - 96)
    {
        return IpNet::V4(mapped);
    }
    net
}

/// Parse `TRUSTED_PROXIES`: comma-separated CIDRs (`10.42.0.0/16`) or bare IPs (`192.0.2.1`,
/// taken as a /32 or /128). IPv4-mapped entries become IPv4 ([`canonical_net`]). Blank entries
/// are skipped; any other bad entry is an error.
pub fn parse_trusted_proxies(raw: &str) -> Result<Vec<IpNet>, ConfigError> {
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            entry
                .parse::<IpNet>()
                .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                .map(canonical_net)
                .map_err(|_| ConfigError::TrustedProxy(entry.to_owned()))
        })
        .collect()
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("data_dir", &self.data_dir)
            .field("database_url", &self.database_url)
            .field("port", &self.port)
            .field("log_level", &self.log_level)
            .field("version", &self.version)
            .field("commit", &self.commit)
            .field("secure_cookies", &self.secure_cookies)
            .field("public_origin", &self.public_origin)
            .field("trusted_proxies", &self.trusted_proxies)
            .field(
                "setup_token",
                &self.setup_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl Config {
    pub fn from_env() -> Result<Config, ConfigError> {
        let map: HashMap<String, String> = std::env::vars().collect();
        Config::from_map(&map)
    }

    /// Read the configuration from `map`. Unparseable optional values fall back to their
    /// defaults, except a bad `TRUSTED_PROXIES` entry, a malformed `PORT` and a malformed
    /// `PUBLIC_ORIGIN`, which are errors: silently trusting fewer proxies than intended would key
    /// every client behind the proxy as one address, and a guessed port or origin would hide a typo.
    pub fn from_map(map: &HashMap<String, String>) -> Result<Config, ConfigError> {
        let get = |key: &str| {
            map.get(key)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let data_dir = PathBuf::from(get("DATA_DIR").unwrap_or_else(|| "/data".into()));
        let database_url = get("DATABASE_URL").unwrap_or_else(|| {
            format!(
                "sqlite://{}?mode=rwc",
                data_dir.join("padel-score.db").display()
            )
        });
        let trusted_proxies = parse_trusted_proxies(&get("TRUSTED_PROXIES").unwrap_or_default())?;
        let port = parse_port(get("PORT"))?;
        let public_origin = parse_public_origin(get("PUBLIC_ORIGIN"))?;
        Ok(Config {
            data_dir,
            database_url,
            port,
            log_level: get("LOG_LEVEL").unwrap_or_else(|| "info,sqlx=warn".into()),
            version: get("APP_VERSION").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()),
            commit: get("GIT_COMMIT").unwrap_or_else(|| "unknown".into()),
            secure_cookies: !get("SECURE_COOKIES")
                .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false")),
            public_origin,
            setup_token: get("SETUP_TOKEN"),
            trusted_proxies,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Config {
        let map = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_map(&map).unwrap()
    }

    #[test]
    fn trusted_proxies_default_empty_and_accept_cidrs_and_bare_ips() {
        assert!(config(&[]).trusted_proxies.is_empty());
        assert!(
            config(&[("TRUSTED_PROXIES", "  ")])
                .trusted_proxies
                .is_empty()
        );
        let c = config(&[(
            "TRUSTED_PROXIES",
            "10.42.0.0/16, 192.0.2.1 ,2001:db8::/32,::1,",
        )]);
        let shown: Vec<String> = c.trusted_proxies.iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            ["10.42.0.0/16", "192.0.2.1/32", "2001:db8::/32", "::1/128"]
        );
    }

    #[test]
    fn ipv4_mapped_trusted_proxies_are_canonicalized_to_ipv4() {
        let c = config(&[("TRUSTED_PROXIES", "::ffff:10.42.0.0/112, ::ffff:192.0.2.1")]);
        let shown: Vec<String> = c.trusted_proxies.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["10.42.0.0/16", "192.0.2.1/32"]);
        // A v6 net wider than the mapped range stays v6.
        let c = config(&[("TRUSTED_PROXIES", "::/64")]);
        assert_eq!(c.trusted_proxies[0].to_string(), "::/64");
    }

    #[test]
    fn bad_trusted_proxies_entry_is_a_config_error() {
        for bad in [
            "10.42.0.0/33",
            "not-a-net",
            "10.42.0.0/16, 300.1.1.1",
            "10.0.0.1:80",
        ] {
            let map = HashMap::from([("TRUSTED_PROXIES".to_owned(), bad.to_owned())]);
            let Err(error) = Config::from_map(&map) else {
                panic!("{bad:?} was accepted");
            };
            let shown = error.to_string();
            assert!(shown.contains("TRUSTED_PROXIES"), "{shown}");
            let offending = bad.split(',').next_back().unwrap().trim();
            let offending = if bad.starts_with("10.42.0.0/16,") {
                offending
            } else {
                bad
            };
            assert!(shown.contains(offending), "{shown}");
        }
    }

    #[test]
    fn secure_cookies_default_on_and_only_false_or_0_turn_it_off() {
        assert!(config(&[]).secure_cookies);
        for on in ["true", "1", "yes", "", "  ", "nonsense"] {
            assert!(config(&[("SECURE_COOKIES", on)]).secure_cookies, "{on:?}");
        }
        for off in ["false", "0", "FALSE", " False "] {
            assert!(
                !config(&[("SECURE_COOKIES", off)]).secure_cookies,
                "{off:?}"
            );
        }
    }

    #[test]
    fn public_origin_and_setup_token_are_optional() {
        let c = config(&[]);
        assert_eq!(c.public_origin, None);
        assert_eq!(c.setup_token, None);
        let c = config(&[
            ("PUBLIC_ORIGIN", " https://padel.example.test/ "),
            ("SETUP_TOKEN", "s3cret-setup"),
        ]);
        assert_eq!(
            c.public_origin.as_deref(),
            Some("https://padel.example.test")
        );
        assert_eq!(c.setup_token.as_deref(), Some("s3cret-setup"));
        let c = config(&[("PUBLIC_ORIGIN", "  "), ("SETUP_TOKEN", "")]);
        assert_eq!(c.public_origin, None);
        assert_eq!(c.setup_token, None);
    }

    fn try_config(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let map = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_map(&map)
    }

    #[test]
    fn port_defaults_when_unset_or_blank_and_refuses_a_malformed_value() {
        assert_eq!(config(&[]).port, 8080);
        assert_eq!(config(&[("PORT", "  ")]).port, 8080);
        assert_eq!(config(&[("PORT", " 8081 ")]).port, 8081);
        for bad in ["abc", "70000", "-1", "80.5"] {
            assert_eq!(
                try_config(&[("PORT", bad)]).unwrap_err(),
                ConfigError::Port(bad.to_owned()),
                "{bad:?}"
            );
        }
        let shown = ConfigError::Port("abc".into()).to_string();
        assert_eq!(shown, "PORT \"abc\" is not a valid port number");
    }

    #[test]
    fn public_origin_is_validated_and_trimmed() {
        for (raw, want) in [
            ("https://padel.example.com/", "https://padel.example.com"),
            ("http://localhost:8080", "http://localhost:8080"),
            ("http://[::1]:8080", "http://[::1]:8080"),
            ("https://padel.example.com//", "https://padel.example.com"),
            ("HTTPS://Padel.Example.com", "HTTPS://Padel.Example.com"),
            ("Http://localhost", "Http://localhost"),
            ("http://[::1]", "http://[::1]"),
        ] {
            let c = try_config(&[("PUBLIC_ORIGIN", raw)]).unwrap();
            assert_eq!(c.public_origin.as_deref(), Some(want), "{raw:?}");
        }
        for bad in [
            "padel.example.com",
            "https://padel.example.com/app",
            "https://",
            "https://x.test?a=1",
            "https://x.test#frag",
            "https://user@x.test",
            "https://x.test:notaport",
            "https://x.test:70000",
            "https://:8080",
            "ftp://x.test",
            "https://x .test",
            "http://[::1",
            "http://::1",
            "https://[::1]x",
            "https://a]b",
            "https://[]",
            "https://x:1:2",
            "https://x:+80",
            "https://x:",
            "https://x\\y",
        ] {
            assert_eq!(
                try_config(&[("PUBLIC_ORIGIN", bad)]).unwrap_err(),
                ConfigError::PublicOrigin(bad.to_owned()),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn debug_redacts_the_setup_token() {
        let c = config(&[("SETUP_TOKEN", "s3cret-setup")]);
        let shown = format!("{c:?}");
        assert!(!shown.contains("s3cret-setup"), "{shown}");
        assert!(shown.contains("setup_token"), "{shown}");
    }
}
