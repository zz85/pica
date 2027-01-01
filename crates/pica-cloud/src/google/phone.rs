//! The phone that Google takes Pica for.
//!
//! A sign-in belongs to one phone, so all requests have to come from the same one:
//! this model, and the number that's kept with the sign-in. What each is sent with
//! is here and nowhere else. It's what `gotohp` sends, and was the same since the
//! first sign-in.

/// One without free storage, so that uploads count like any others.
pub const MODEL: &str = "Pixel 8";
pub const MAKE: &str = "Google";
pub const ANDROID: u64 = 28;
pub const APP: u64 = 49_029_607;

/// Trades what Google's page gives for a sign-in that lasts.
pub const SIGNING_IN: &str = "GoogleAuth/1.4";
/// Gets access with that, for an hour or so.
pub const GETTING_ACCESS: &str = "GoogleAuth/1.4 (Pixel 8 PQ2A.190205.001)";
/// Everything that's about photos.
pub const PHOTOS: &str = "com.google.android.apps.photos/49029607 (Linux; U; Android 9; en_US; \
     Pixel 8; Build/PQ2A.190205.001; Cronet/127.0.6510.5) (gzip)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_names_agree() {
        for name in [GETTING_ACCESS, PHOTOS] {
            assert!(name.contains(MODEL) && name.contains("PQ2A.190205.001"));
        }
        assert!(GETTING_ACCESS.starts_with(SIGNING_IN));
        assert!(PHOTOS.contains(&format!("/{APP} ")));
    }
}
