//! The k8s Job runner (roadmap Fáze 9, Rozhodnutí 9): one global pool from the environment
//! ([`config`]). A definition with `runner.image` runs in a Job of that image and only there.

pub mod config;

pub use config::K8sConfig;
