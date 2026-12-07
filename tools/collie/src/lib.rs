//! Shared Collie client and Rex integration.
#![deny(unsafe_code)]

#[cfg(feature = "client")]
extern crate self as collie;

#[cfg(feature = "android-prototype")]
mod android_prototype;
#[cfg(feature = "android-prototype")]
#[allow(unsafe_code)]
mod android_ssh;

#[cfg(feature = "android-prototype")]
pub use android_prototype::start as run_android_prototype;

#[cfg(all(feature = "android-prototype", target_os = "android"))]
#[allow(unsafe_code)]
mod android_entry {
    #[cfg(feature = "android-client")]
    rune::android_main!(crate::run_android_client);
    #[cfg(not(feature = "android-client"))]
    rune::android_main!(crate::run_android_prototype);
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
