//! The server's agent ceilings (roadmap Fáze 7): `SY_AGENT_MAX_DURATION` (seconds, default 3600;
//! no agent runs longer, whatever its own `max_duration_ms`), `SY_AGENT_MAX_BUDGET_USD` (default
//! 10; an agent whose `max_budget_usd` is higher does not start) and `SY_AGENT_USER_DAILY_USD`
//! (optional; what one user's started agent runs may spend per UTC day, Rozhodnutí 7/Q8).

use std::time::Duration;

use anyhow::{Result, bail};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentConfig {
    pub max_duration: Duration,
    pub max_budget_usd: f64,
    pub user_daily_usd: Option<f64>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_duration: Duration::from_secs(3600),
            max_budget_usd: 10.0,
            user_daily_usd: None,
        }
    }
}

impl AgentConfig {
    pub fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<Self> {
        let d = Self::default();
        let num = |key: &str| -> Result<Option<f64>> {
            match get(key) {
                None => Ok(None),
                Some(v) => match v.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() && n > 0.0 => Ok(Some(n)),
                    _ => bail!("{key} must be a positive number"),
                },
            }
        };
        let secs = num("SY_AGENT_MAX_DURATION")?.map(|s| s as u64);
        Ok(Self {
            max_duration: secs.map(Duration::from_secs).unwrap_or(d.max_duration),
            max_budget_usd: num("SY_AGENT_MAX_BUDGET_USD")?.unwrap_or(d.max_budget_usd),
            user_daily_usd: num("SY_AGENT_USER_DAILY_USD")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_overrides_and_nonsense() {
        let parse = |pairs: &[(&str, &str)]| {
            let map: std::collections::BTreeMap<String, String> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            AgentConfig::from_lookup(&|k| map.get(k).cloned())
        };
        assert_eq!(parse(&[]).unwrap(), AgentConfig::default());
        let c = parse(&[
            ("SY_AGENT_USER_DAILY_USD", "25"),
            ("SY_AGENT_MAX_DURATION", "60"),
        ])
        .unwrap();
        assert_eq!(c.user_daily_usd, Some(25.0));
        assert_eq!(c.max_duration, Duration::from_secs(60));
        assert!(parse(&[("SY_AGENT_MAX_BUDGET_USD", "-1")]).is_err());
    }
}
