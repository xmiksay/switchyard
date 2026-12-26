//! A git repository served over dumb HTTP on loopback (Fáze 7 checkout tests): a bare repo with
//! one commit on `main` holding `README.md`, served file by file; with `require`, every request
//! must carry exactly that `Authorization` header (else `401`), so a test proves the checkout
//! sent its credential. Dumb HTTP has no shallow fetch: checkouts here use no `depth`.

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;

pub struct GitServer {
    /// `http://127.0.0.1:<port>/repo.git`
    pub url: String,
    pub origin: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for GitServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A bare repository served file by file: `root` is the bare repo, `require` the exact
/// `Authorization` header every request must carry.
#[derive(Clone)]
pub struct Served {
    pub root: PathBuf,
    pub require: Option<String>,
}

/// One dumb-HTTP file of the bare repository (`GET <repo>.git/{*path}`).
pub async fn file(
    State(s): State<Served>,
    headers: HeaderMap,
    UrlPath(path): UrlPath<String>,
) -> Result<Vec<u8>, StatusCode> {
    if let Some(want) = &s.require {
        let got = headers.get("authorization").and_then(|v| v.to_str().ok());
        if got != Some(want.as_str()) {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    if path.split('/').any(|p| p == "..") {
        return Err(StatusCode::BAD_REQUEST);
    }
    std::fs::read(s.root.join(path)).map_err(|_| StatusCode::NOT_FOUND)
}

/// A fresh bare repository (`main` with `README.md` = "hello from git"), ready for dumb HTTP.
pub fn bare_repo() -> PathBuf {
    let base =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sy-git-{}", uuid::Uuid::new_v4()));
    let src = base.join("src");
    std::fs::create_dir_all(&src).expect("mkdir");
    git(&src, &["init", "-q"]);
    std::fs::write(src.join("README.md"), "hello from git\n").expect("write");
    git(&src, &["add", "README.md"]);
    git(&src, &["commit", "-q", "-m", "init"]);
    git(&base, &["clone", "-q", "--bare", "src", "repo.git"]);
    git(&base.join("repo.git"), &["update-server-info"]);
    base.join("repo.git")
}

pub async fn serve(require: Option<String>) -> GitServer {
    let state = Served {
        root: bare_repo(),
        require,
    };
    let app = axum::Router::new()
        .route("/repo.git/{*path}", get(file))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    GitServer {
        origin: format!("http://{addr}"),
        url: format!("http://{addr}/repo.git"),
        task,
    }
}
