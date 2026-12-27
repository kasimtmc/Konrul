//! Konrul on Android: the library's entry (`android_app!`: KompozActivity shows [`crate::KonrulOnPhone`]), the
//! bridge into Konrul's own Kotlin (the C++ app's, moved with it: the service, the notification listener, SMS,
//! the screen share…) and that Kotlin's natives. MainActivity.nativeInit starts the core with the phone's folders
//! and name; KompozApplication has loaded libkonrul.so in every process of the app before that.

#![cfg(target_os = "android")]

pub mod bridge;
mod natives;

kompoz::android_app!(kompoz::platform::App::new(crate::TITLE), crate::KonrulOnPhone);
