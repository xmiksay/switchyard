//! Runners (roadmap Fáze 6, `docs/runners.md`): daemons that dial out to the server over a
//! WebSocket and run commands' processes. The pure protocol ([`protocol`]), who may take a job
//! ([`placement`]), the server's in-memory side ([`hub`]), its settings ([`config`]), and the
//! daemon itself ([`daemon`], the `switchyard-runner` binary) and its k8s init-container step
//! ([`install`], Fáze 9). The server's WebSocket endpoint
//! is `server::runners`; a job reaches a runner through `exec::RunnerExecutor`.

pub mod config;
pub mod daemon;
pub mod hub;
pub mod install;
pub mod placement;
pub mod protocol;

pub use config::RunnerConfig;
pub use hub::Hub;
