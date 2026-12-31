//! A command's state keys (Rozhodnutí 7, variables): the `read` keys' values go into the lease as
//! `SY_STATE_<NS>_<KEY>` variables (JSON text; an absent key leaves its variable unset; a `hash`
//! entry is never readable), their versions remembered; after a successful run the `$SY_STATE`
//! file — `ns/key=<JSON>` lines, `ns/key=` deletes, the last line for a key wins — is applied in
//! one transaction, with CAS against the version read for every key both read and written.
//! An undeclared key or invalid JSON fails the run and writes nothing.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::setup::{split_state_key, state_var};
use crate::model::{
    DRAFT_LAYER_GONE, DRAFT_LAYER_GONE_MESSAGE, StateDecl, StateMode, StatePartition,
};
use crate::store::{BatchWrite, StateStore, StoreError};

/// What the run read: the variables for the lease and the versions (0: absent).
#[derive(Debug, Default)]
pub(crate) struct StateRead {
    pub env: BTreeMap<String, String>,
    pub versions: BTreeMap<String, i64>,
}

/// The `read` keys' values, read together as one snapshot (`StateStore::get_many`); a refusal is
/// `(error kind, message)` — `draft_layer_gone` when a draft run's layer was decided or taken
/// over before the job left (issue #84), else `state`.
pub(crate) async fn read(
    store: &StateStore,
    part: StatePartition,
    decl: &StateDecl,
) -> Result<StateRead, (&'static str, String)> {
    let mut keys = Vec::with_capacity(decl.read.len());
    for full in &decl.read {
        let (ns, key) =
            split_state_key(full).ok_or_else(|| ("state", format!("bad state key {full:?}")))?;
        keys.push((full, ns, key));
    }
    let addresses: Vec<(&str, &str)> = keys.iter().map(|(_, ns, key)| (*ns, *key)).collect();
    let mut entries = store
        .get_many(part, &addresses)
        .await
        .map_err(|e| match e {
            StoreError::DraftLayerGone => (DRAFT_LAYER_GONE, DRAFT_LAYER_GONE_MESSAGE.to_owned()),
            e => ("state", format!("reading state keys {:?}: {e}", decl.read)),
        })?;
    let mut out = StateRead::default();
    for (full, ns, key) in keys {
        match entries.remove(&(ns.to_owned(), key.to_owned())) {
            None => {
                out.versions.insert(full.clone(), 0);
            }
            Some(e) if e.mode == StateMode::Hash => {
                return Err((
                    "state",
                    format!("state {full:?} is a hash entry, which cannot be read"),
                ));
            }
            Some(e) => {
                out.versions.insert(full.clone(), e.version);
                let text = e.value.unwrap_or(Value::Null).to_string();
                out.env.insert(state_var(full), text);
            }
        }
    }
    Ok(out)
}

/// The writes of a `$SY_STATE` file, in key order (each key once, its last line).
pub(crate) fn parse(
    text: &str,
    decl: &StateDecl,
    max_value_bytes: usize,
) -> Result<BTreeMap<String, Option<Value>>, String> {
    let mut out = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let Some((full, json)) = line.split_once('=') else {
            return Err(format!("$SY_STATE line {}: expected ns/key=<JSON>", n + 1));
        };
        if !decl.write.contains(full) {
            return Err(format!(
                "$SY_STATE line {}: {full:?} is not a declared state.write key",
                n + 1
            ));
        }
        let value = if json.trim().is_empty() {
            None
        } else {
            if json.len() > max_value_bytes {
                return Err(format!(
                    "$SY_STATE line {}: the value is larger than {max_value_bytes} bytes",
                    n + 1
                ));
            }
            Some(
                serde_json::from_str::<Value>(json)
                    .map_err(|e| format!("$SY_STATE line {}: invalid JSON: {e}", n + 1))?,
            )
        };
        out.insert(full.to_owned(), value);
    }
    Ok(out)
}

/// The batch: CAS for every key the run also read.
pub(crate) fn batch(
    writes: BTreeMap<String, Option<Value>>,
    versions: &BTreeMap<String, i64>,
) -> Vec<BatchWrite> {
    writes
        .into_iter()
        .filter_map(|(full, value)| {
            let (ns, key) = split_state_key(&full)?;
            Some(BatchWrite {
                namespace: ns.to_owned(),
                key: key.to_owned(),
                value,
                expect: versions.get(&full).copied(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    fn decl() -> StateDecl {
        StateDecl {
            read: BTreeSet::from(["ci/last".to_owned()]),
            write: BTreeSet::from(["ci/last".to_owned(), "ci/n".to_owned()]),
        }
    }

    #[test]
    fn lines_parse_and_the_last_one_wins() {
        let w = parse(
            "ci/n=1\n\nci/last=\"abc\"\nci/n=2\r\nci/last=\n",
            &decl(),
            100,
        )
        .unwrap();
        assert_eq!(w["ci/n"], Some(json!(2)));
        assert_eq!(w["ci/last"], None);
        let b = batch(w, &BTreeMap::from([("ci/last".to_owned(), 7)]));
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].expect, Some(7));
        assert_eq!(b[1].expect, None);
    }

    #[test]
    fn undeclared_keys_and_bad_json_are_refused() {
        assert!(
            parse("ci/other=1", &decl(), 100)
                .unwrap_err()
                .contains("not a declared")
        );
        assert!(
            parse("ci/n={", &decl(), 100)
                .unwrap_err()
                .contains("invalid JSON")
        );
        assert!(
            parse("garbage", &decl(), 100)
                .unwrap_err()
                .contains("expected")
        );
        assert!(
            parse("ci/n=\"long\"", &decl(), 3)
                .unwrap_err()
                .contains("larger")
        );
    }

    /// The `state.read` of a draft command whose layer was taken over or withdrawn before the job
    /// left is refused `draft_layer_gone`, not a generic `state` error. Tested here rather than
    /// end to end: the window between the draft plan and this read has no hook a test could
    /// hold the run in deterministically.
    #[tokio::test]
    async fn a_read_from_a_dead_layer_is_draft_layer_gone() -> anyhow::Result<()> {
        use crate::model::{DraftLayer, Scope};
        use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
        use uuid::Uuid;

        let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
            return Ok(());
        };
        let author = db.create_user().await?;
        let version = Uuid::new_v4();
        db.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO versions (id, object_id, kind, slug, status, content, hash, \
                 author_id) VALUES ($1, $2, 'script', 'gate', 'pending', '{}', 'h', $3)",
                [version.into(), Uuid::new_v4().into(), author.into()],
            ))
            .await?;
        let store = StateStore::new(db.db.clone());
        let part = |author| StatePartition {
            scope: Scope::Space,
            layer: Some(DraftLayer { version, author }),
        };

        let own = read(&store, part(Some(author)), &decl()).await;
        assert_eq!(
            own.map(|r| r.versions["ci/last"]),
            Ok(0),
            "the author's own"
        );
        let taken = read(&store, part(Some(Uuid::new_v4())), &decl()).await;
        assert_eq!(taken.unwrap_err().0, DRAFT_LAYER_GONE, "another author's");
        db.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM versions WHERE id = $1",
                [version.into()],
            ))
            .await?;
        let withdrawn = read(&store, part(Some(author)), &decl()).await;
        assert_eq!(
            withdrawn.unwrap_err().0,
            DRAFT_LAYER_GONE,
            "a withdrawn draft"
        );
        db.teardown().await
    }
}
