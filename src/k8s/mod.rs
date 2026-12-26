//! The k8s Job runner (roadmap Fáze 9, Rozhodnutí 9): one global pool from the environment
//! ([`config`]). A definition with `runner.image` runs in a Job of that image and only there.
//! The API sits behind [`api::K8sApi`] ([`rest::RestK8s`]: five calls over `reqwest`, no `kube`);
//! [`spec`] builds the Job and its token Secret.

pub mod api;
pub mod config;
pub mod rest;
pub mod spec;

pub use config::K8sConfig;
