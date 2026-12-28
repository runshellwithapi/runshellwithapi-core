use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

const MIN_TOKEN_LEN: usize = 32;
const MAX_JOB_NAME_LEN: usize = 64;

/// Deliberately not `Debug`, so the token cannot end up in a log by accident.
pub struct Config {
    pub bind: IpAddr,
    pub port: u16,
    pub token: String,
    pub jobs: BTreeSet<String>,
}

#[derive(Debug)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let require =
            |name: &str| get(name).ok_or_else(|| ConfigError(format!("{name} is not set")));

        let port = require("PORT")?
            .trim()
            .parse()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| ConfigError("PORT must be a number from 1 to 65535".into()))?;

        let token = require("TOKEN")?;
        if token.len() < MIN_TOKEN_LEN {
            return Err(ConfigError(format!(
                "TOKEN must be at least {MIN_TOKEN_LEN} characters"
            )));
        }

        let jobs = parse_jobs(&require("JOBS")?)?;

        let bind = match get("BIND") {
            Some(value) => value
                .trim()
                .parse()
                .map_err(|_| ConfigError("BIND must be an IP address".into()))?,
            None => IpAddr::V4(Ipv4Addr::LOCALHOST),
        };

        Ok(Self {
            bind,
            port,
            token,
            jobs,
        })
    }
}

fn parse_jobs(value: &str) -> Result<BTreeSet<String>, ConfigError> {
    let mut jobs = BTreeSet::new();
    for name in value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !is_valid_job_name(name) {
            return Err(ConfigError(format!(
                "JOBS contains an invalid name {name:?}: use a-z, 0-9 and '-', \
                 not starting with '-', at most {MAX_JOB_NAME_LEN} characters"
            )));
        }
        jobs.insert(name.to_owned());
    }
    if jobs.is_empty() {
        return Err(ConfigError("JOBS must name at least one job".into()));
    }
    Ok(jobs)
}

/// Must accept exactly what the polkit rule accepts as an instance name.
fn is_valid_job_name(name: &str) -> bool {
    name.len() <= MAX_JOB_NAME_LEN
        && !name.starts_with('-')
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "0123456789abcdef0123456789abcdef";

    fn load(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::from_lookup(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn loads_valid_config_with_loopback_default() {
        let c = load(&[("PORT", "8080"), ("TOKEN", T), ("JOBS", "haproxy, web-1,")])
            .ok()
            .unwrap();
        assert_eq!(c.port, 8080);
        assert_eq!(c.bind.to_string(), "127.0.0.1");
        assert_eq!(
            c.jobs.iter().map(String::as_str).collect::<Vec<_>>(),
            ["haproxy", "web-1"]
        );
    }

    #[test]
    fn rejects_bad_values_and_names_the_variable() {
        let too_long = "a".repeat(65);
        for (port, token, jobs, bind, var) in [
            ("0", T, "a", "127.0.0.1", "PORT"),
            ("70000", T, "a", "127.0.0.1", "PORT"),
            ("8080", "tooshort", "a", "127.0.0.1", "TOKEN"),
            ("8080", T, " , ", "127.0.0.1", "JOBS"),
            ("8080", T, "../etc", "127.0.0.1", "JOBS"),
            ("8080", T, "Web", "127.0.0.1", "JOBS"),
            ("8080", T, "-x", "127.0.0.1", "JOBS"),
            ("8080", T, &too_long, "127.0.0.1", "JOBS"),
            ("8080", T, "a", "localhost", "BIND"),
        ] {
            let e = load(&[
                ("PORT", port),
                ("TOKEN", token),
                ("JOBS", jobs),
                ("BIND", bind),
            ])
            .err()
            .unwrap();
            assert!(e.0.contains(var), "{var}: {}", e.0);
            assert!(!e.0.contains("tooshort"));
        }
    }

    #[test]
    fn required_variables_must_exist() {
        let all = [("PORT", "8080"), ("TOKEN", T), ("JOBS", "a")];
        for missing in ["PORT", "TOKEN", "JOBS"] {
            let some: Vec<_> = all.iter().copied().filter(|(k, _)| *k != missing).collect();
            assert!(load(&some).err().unwrap().0.contains(missing));
        }
    }
}
