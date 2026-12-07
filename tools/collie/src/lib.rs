//! Throwaway native-client integration proof. Rex remains authoritative.
#[cfg(feature = "android-prototype")]
mod android_prototype;
#[cfg(feature = "android-prototype")]
mod android_ssh;

#[cfg(feature = "android-prototype")]
pub use android_prototype::start as run_android_prototype;

#[cfg(all(feature = "android-prototype", target_os = "android"))]
rune::android_main!(run_android_prototype);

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
