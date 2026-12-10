//! Shared Collie client and Rex integration.
#![deny(unsafe_code)]

#[cfg(target_os = "android")]
const CLIENT_VERSION: &str = env!("COLLIE_ANDROID_VERSION");
#[cfg(not(target_os = "android"))]
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(feature = "client")]
extern crate self as collie;

#[cfg(any(
    all(target_os = "android", collie_webview),
    all(test, feature = "client")
))]
mod android_credentials;
#[cfg(all(target_os = "android", collie_webview))]
mod android_draft;
#[cfg(all(target_os = "android", collie_webview))]
mod android_host;
#[cfg(feature = "android-client")]
#[allow(unsafe_code)]
mod android_ssh;

#[cfg(all(feature = "android-client", target_os = "android"))]
#[allow(unsafe_code)]
mod android_entry {
    rune::android_main!(crate::run_android_client);
}

pub mod backend;
pub mod epic;
pub mod hq;
pub mod legacy;
pub mod protocol;
pub mod report_link;
pub mod repos;
pub mod review;
pub mod review_diff;
pub mod terminal_screen;
pub mod terminal_stream;
pub mod today;
pub mod worker;
pub mod worktree;

// The window modules share State and are scoped to the same crate root.
// The macOS executable and Android loader supply entry points to this client.
#[cfg(feature = "client")]
include!("client.rs");
