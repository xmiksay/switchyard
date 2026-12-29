//! Unit tests for `cli/mod.rs` — split out purely to keep that file under the workspace's
//! 400-line cap, mirroring `call.rs`'s identical `#[path = "call_tests.rs"]` split.

use super::*;
use serde_json::json;

#[test]
fn args_parse_as_json_with_a_string_fallback() {
    let got = parse_args(&["n=3".into(), "s=hello".into(), "b=true".into()]).unwrap();
    assert_eq!(got["n"], json!(3));
    assert_eq!(got["s"], json!("hello"));
    assert_eq!(got["b"], json!(true));
}

#[test]
fn a_value_containing_equals_keeps_its_tail() {
    let got = parse_args(&["q=a=b".into()]).unwrap();
    assert_eq!(got["q"], json!("a=b"));
}

#[test]
fn retyping_narrows_a_number_onto_a_string_param() {
    use crate::model::{Param, ParamLocation, ParamType};
    let p = Param {
        name: "id".into(),
        location: ParamLocation::Path,
        ty: ParamType::String,
        required: true,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position: 0,
    };
    let mut args = parse_args(&["id=3".into()]).expect("parses");
    assert_eq!(args["id"], json!(3), "parse_args guesses a number");
    retype_args_for_params(&[p], &mut args);
    assert_eq!(args["id"], json!("3"), "retyped to the declared string");
}

#[test]
fn retyping_leaves_a_non_string_param_alone() {
    use crate::model::{Param, ParamLocation, ParamType};
    let p = Param {
        name: "limit".into(),
        location: ParamLocation::Query,
        ty: ParamType::Integer,
        required: false,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position: 0,
    };
    let mut args = parse_args(&["limit=10".into()]).expect("parses");
    retype_args_for_params(&[p], &mut args);
    assert_eq!(
        args["limit"],
        json!(10),
        "an integer param keeps its number"
    );
}

#[test]
fn a_missing_equals_is_an_error() {
    assert!(parse_args(&["oops".into()]).is_err());
}

mod resolve_user_tests {
    use super::*;
    use crate::store::NewUser;
    use crate::store::test_support::ScratchDb;

    #[tokio::test]
    async fn resolves_by_email_or_id_and_names_an_unknown_user() {
        let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
            return;
        };
        let stores = scratch.stores();
        let created = stores
            .user()
            .create(NewUser {
                email: "alice@example.com".into(),
                password: crate::secret::Secret::for_tests("correct horse battery staple"),
                perms: vec!["member".to_owned()],
            })
            .await
            .expect("create user");
        let by_email = resolve_user(&stores, "alice@example.com").await.unwrap();
        assert_eq!(by_email.id, created.id);
        let by_id = resolve_user(&stores, &created.id.to_string())
            .await
            .unwrap();
        assert_eq!(by_id.id, created.id);
        let err = resolve_user(&stores, "nobody@example.com")
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("no such user"));
        scratch.teardown().await.expect("teardown");
    }
}
