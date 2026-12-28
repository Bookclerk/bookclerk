//! Portal HTTP APIs for SPA Accounts / claim tickets (no legacy HTML shell).

mod brands;
mod clerk;
mod gate;
mod routes;
mod sign_in;
mod sign_in_visit;

pub use clerk::{clerk_store_router, clerk_store_routes, CardIdentity, CLERK_STORES_MOUNT};
pub use gate::{AttemptOutcome, CountedAttempt, LoginCheckRefused, PortalAttempt, SignInGate};
pub use routes::{
    mint_for_external_user, portal_identity_from_headers, portal_spa_router, portal_spa_routes,
    redeem_lose_next_responses, ConnectedAccount, ImageSrc, PortalState, SignInBrowser,
    SignInBrowserHook, SignInEndHook, CLAIM_REDEEM_TIMEOUT, INTEGRATION_SIGN_IN_TIMEOUT,
};
pub use sign_in::{RawSignInTarget, SignInRoutes, SIGN_IN_MOUNT};
pub use sign_in_visit::{
    carries_page_cookie, opens_kept_answer, sign_in_visit, SignInAdmission, SignInVisit,
};
