//! Windows Hello: a face, a finger, or the PIN of the computer.

use gpui::{App, Window};
use std::time::Duration;
use windows::{
    Security::Credentials::UI::{
        UserConsentVerificationResult as Answer, UserConsentVerifier,
        UserConsentVerifierAvailability as Availability,
    },
    Win32::{
        System::WinRT::IUserConsentVerifierInterop,
        UI::Input::KeyboardAndMouse::{GetActiveWindow, GetLastInputInfo, LASTINPUTINFO},
    },
    core::{HSTRING, factory},
};
use windows_future::IAsyncOperation;
use windows_sys::Win32::System::SystemInformation::GetTickCount;

pub const BEHIND: &str = "In the sidebar, behind Windows Hello.";

/// Whether the person in front of the computer is its user. An error says why that
/// can't be found out.
pub fn ask(reason: &str) -> impl Future<Output = Result<bool, String>> + use<> {
    let reason = HSTRING::from(format!("Pica wants to {reason}"));
    // SAFETY: it only says which window of this thread is being used.
    let window = unsafe { GetActiveWindow() };
    async move {
        let asked = async {
            let can = UserConsentVerifier::CheckAvailabilityAsync()?.await?;
            if let Some(why) = obstacle(can) {
                return Ok(Err(why.to_owned()));
            }
            let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            // SAFETY: the window is checked by Windows, and the answer is of this type.
            let answer: IAsyncOperation<Answer> =
                unsafe { verifier.RequestVerificationForWindowAsync(window, &reason)? };
            // Anything else is a no, such as too many tries.
            Ok(Ok(answer.await? == Answer::Verified))
        };
        let said: windows::core::Result<_> = asked.await;
        said.unwrap_or_else(|error| Err(format!("Windows Hello doesn't work: {error}")))
    }
}

/// Why nobody can be asked.
fn obstacle(can: Availability) -> Option<&'static str> {
    Some(match can {
        Availability::Available => return None,
        Availability::DeviceBusy => "Windows Hello is busy. Try again in a moment",
        Availability::DisabledByPolicy => {
            "Whoever manages this computer has turned off Windows Hello"
        }
        _ => {
            "Set up Windows Hello for that, in Settings > Accounts > Sign-in options. A PIN is enough"
        }
    })
}

/// Windows knows by itself whether somebody is there.
pub fn heed(_: &mut Window, _: &mut App) {}

/// How long nobody has used the mouse or a key.
pub fn idle() -> Duration {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: it has the size that it says. Both count from when Windows started, and
    // begin again after 49 days.
    let since = unsafe {
        match GetLastInputInfo(&mut last).as_bool() {
            true => GetTickCount().wrapping_sub(last.dwTime),
            false => 0,
        }
    };
    Duration::from_millis(since.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_says_whether_it_can_ask() {
        // It doesn't ask anything here.
        let can = UserConsentVerifier::CheckAvailabilityAsync().unwrap();
        let can = futures::executor::block_on(can.into_future()).unwrap();
        println!("Windows Hello: {can:?}, {:?}", obstacle(can));
        assert!(obstacle(Availability::Available).is_none());
        assert!(obstacle(Availability::NotConfiguredForUser).is_some());
        assert!(idle() < Duration::from_secs(49 * 24 * 60 * 60));
    }
}
