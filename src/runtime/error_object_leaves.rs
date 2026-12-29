//! Test-only: one sample of every top-level [`DispatchError`] and every [`DelegationError`]
//! (its kind replaces `delegation`), each list from a wildcard-free successor `match`: a new
//! variant does not compile until its arm, which is its sample, exists.
use crate::credential::DelegationError;
use crate::project::ProjectionError;
use crate::runtime::dispatch::DispatchError;
use crate::schema::ValidationError;

fn s(v: &str) -> String {
    v.to_owned()
}

fn walk<T>(first: T, next: fn(&T) -> Option<T>) -> Vec<T> {
    let mut out = vec![first];
    while let Some(n) = out.last().and_then(next) {
        out.push(n);
    }
    out
}

fn next_delegation(e: &DelegationError) -> Option<DelegationError> {
    use DelegationError::*;
    let authorization = s("a");
    match e {
        NoUserAssertion => Some(DelegationExpired),
        DelegationExpired => Some(InteractionRequired { claims: None }),
        InteractionRequired { .. } => Some(ConsentRequired {
            app: s("login"),
            scope: s("s"),
        }),
        ConsentRequired { .. } => Some(AuthorizationExpired { authorization }),
        AuthorizationExpired { .. } => Some(AuthorizationRevoked { authorization }),
        AuthorizationRevoked { .. } => Some(AuthorizationMissingCredential { authorization }),
        AuthorizationMissingCredential { .. } => Some(LoginNotConfigured),
        LoginNotConfigured => Some(Transient { message: s("m") }),
        Transient { .. } => None,
    }
}

fn next_dispatch(e: &DispatchError) -> Option<DispatchError> {
    use DispatchError::*;
    let (i, m) = (s("i"), s("m"));
    match e {
        NotDeclared { .. } => Some(AboveDeclaredAccess { name: s("a") }),
        AboveDeclaredAccess { .. } => Some(NotAnApiCall { name: s("a") }),
        NotAnApiCall { .. } => Some(ServiceDeleted { instance: i }),
        ServiceDeleted { .. } => Some(UnapprovedInstance {
            instance: i,
            reason: crate::resolve::draft::DraftRefusal::UnapprovedApplication,
        }),
        UnapprovedInstance { .. } => Some(DraftCallDenied {
            instance: i,
            method: m,
        }),
        DraftCallDenied { .. } => Some(Delegation {
            error: DelegationError::NoUserAssertion,
        }),
        Delegation { .. } => Some(Args(ValidationError::NotAnObject)),
        Args(_) => Some(Bind(crate::http::BindError::NoHost)),
        Bind(_) => Some(Send(crate::http::PaginateError::PageCapExceeded { max: 3 })),
        Send(_) => Some(Client { message: m }),
        Client { .. } => Some(HttpStatus {
            status: 404,
            reason: s("Not Found"),
            detail: s(""),
            attempt: None,
        }),
        HttpStatus { .. } => Some(ResponseNotJson {
            message: m,
            attempt: None,
        }),
        ResponseNotJson { .. } => Some(Projection {
            source: ProjectionError::Missing {
                name: s("f"),
                path: s("$"),
            },
            attempt: None,
        }),
        Projection { .. } => None,
    }
}

pub fn samples() -> Vec<DispatchError> {
    let mut all = walk(DispatchError::NotDeclared { name: s("a") }, next_dispatch);
    all.extend(
        walk(DelegationError::NoUserAssertion, next_delegation)
            .into_iter()
            .map(|error| DispatchError::Delegation { error }),
    );
    all
}
