use super::*;

#[test]
fn an_idp_refusal_maps_to_the_typed_delegation_error() {
    assert_eq!(
        delegated_error(ExchangeError::InvalidGrant, "login", "s"),
        DelegationError::DelegationExpired
    );
    assert_eq!(
        delegated_error(
            ExchangeError::ConsentRequired,
            "login",
            "api://crm/.default"
        ),
        DelegationError::ConsentRequired {
            app: "login".into(),
            scope: "api://crm/.default".into()
        }
    );
    assert!(matches!(
        delegated_error(ExchangeError::Other("x".into()), "login", "s"),
        DelegationError::Transient { .. }
    ));
}

/// The delegation is checked before any cached token: a grant gone in the meantime (logout,
/// revoke, `user disable` from another process) ends the call.
#[tokio::test]
async fn a_dead_grant_is_delegation_expired_before_any_cache_lookup() {
    struct Gone;
    #[async_trait::async_trait]
    impl crate::credential::SubjectTokens for Gone {
        async fn is_live(&self, _: &Delegation) -> Result<bool, DelegationError> {
            Ok(false)
        }
        async fn subject_token(&self, _: &Delegation) -> Result<Secret, DelegationError> {
            panic!("a dead delegation must not reach the token source")
        }
    }
    let http = reqwest::Client::new();
    let minter = Minter::new(
        Arc::new(crate::credential::TokenCache::new()),
        Some(LoginApp {
            issuer: "https://idp.example.com".into(),
            client_id: "sy".into(),
            client_secret: Secret::from_raw("s".into()),
        }),
        http.clone(),
        http,
        Arc::new(Gone),
        None,
    );
    let creds = RunCredentials::new(
        Arc::new(minter),
        None,
        Delegation::Grant {
            grant_id: Uuid::new_v4(),
            kind: crate::credential::GrantKind::Mcp,
            user_id: Uuid::new_v4(),
            subject: "alice".into(),
        },
    );
    let err = creds
        .delegated_token(DelegatedFlow::Obo, &["s".into()], None)
        .await
        .unwrap_err();
    assert_eq!(err, DelegationError::DelegationExpired);
}

#[tokio::test]
async fn no_user_assertion_never_falls_back() {
    let creds = RunCredentials::unauthenticated();
    let err = creds
        .delegated_token(DelegatedFlow::Obo, &["s".into()], None)
        .await
        .unwrap_err();
    assert_eq!(err, DelegationError::NoUserAssertion);
}
