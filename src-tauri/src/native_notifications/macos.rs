use super::Submission;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{ClassType, define_class};
use objc2_foundation::{
    NSBundle, NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion, NSProcessInfo,
    NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationSetting,
    UNNotificationSettings, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::oneshot;

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5);

fn macos_at_least(major: isize, minor: isize) -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: minor,
        patchVersion: 0,
    })
}

define_class!(
    #[unsafe(super(NSObject))]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn userNotificationCenter_willPresentNotification_withCompletionHandler(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            #[allow(deprecated)]
            let options = if macos_at_least(11, 0) {
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List
            } else {
                UNNotificationPresentationOptions::Alert
            };
            completion.call((options,));
        }
    }
);

thread_local! {
    // UserNotifications retains its delegate weakly. Only accessed on the main thread.
    static DELEGATE: Retained<NotificationDelegate> = unsafe { objc2::msg_send![NotificationDelegate::alloc(), init] };
    static AUTHORIZATION_REQUESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn notification_center(identifier: &str) -> Option<Retained<UNUserNotificationCenter>> {
    if !macos_at_least(10, 14) {
        return None;
    }
    let bundle = NSBundle::mainBundle();
    if bundle.bundleIdentifier()?.to_string() != identifier
        || bundle.bundleURL().pathExtension()?.to_string() != "app"
    {
        return None;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    DELEGATE.with(|delegate| center.setDelegate(Some(ProtocolObject::from_ref(&**delegate))));
    Some(center)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Availability {
    Allowed,
    NeedsPermission,
    Unavailable,
}

fn availability(
    status: UNAuthorizationStatus,
    alerts: UNNotificationSetting,
    center: UNNotificationSetting,
) -> Availability {
    match status {
        UNAuthorizationStatus::NotDetermined => Availability::NeedsPermission,
        UNAuthorizationStatus::Authorized
        | UNAuthorizationStatus::Provisional
        | UNAuthorizationStatus::Ephemeral
            if alerts == UNNotificationSetting::Enabled
                || center == UNNotificationSetting::Enabled =>
        {
            Availability::Allowed
        }
        _ => Availability::Unavailable,
    }
}

fn report_once<T>(sender: &Mutex<Option<oneshot::Sender<T>>>, result: T) {
    if let Ok(mut sender) = sender.lock()
        && let Some(sender) = sender.take()
    {
        let _ = sender.send(result);
    }
}

pub(super) async fn submit(app: AppHandle, body: String, foreground: bool) -> Submission {
    let (sender, receiver) = oneshot::channel();
    let id = app.config().identifier.clone();
    let settings_id = id.clone();
    if app
        .run_on_main_thread(move || {
            let Some(center) = notification_center(&settings_id) else {
                let _ = sender.send(Availability::Unavailable);
                return;
            };
            let sender = Mutex::new(Some(sender));
            let callback = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                // The system owns the settings for the duration of the callback.
                let settings = unsafe { settings.as_ref() };
                report_once(
                    &sender,
                    availability(
                        settings.authorizationStatus(),
                        settings.alertSetting(),
                        settings.notificationCenterSetting(),
                    ),
                );
            });
            center.getNotificationSettingsWithCompletionHandler(&callback);
        })
        .is_err()
    {
        return Submission::Unavailable;
    }
    match tokio::time::timeout(CALLBACK_TIMEOUT, receiver).await {
        Ok(Ok(Availability::Allowed)) => {}
        Ok(Ok(Availability::NeedsPermission)) => {
            if foreground {
                let _ = app.run_on_main_thread(move || {
                    if let Some(center) = notification_center(&id)
                        && !AUTHORIZATION_REQUESTED.with(|requested| requested.replace(true))
                    {
                        let callback = RcBlock::new(|_granted: Bool, error: *mut NSError| {
                            if !error.is_null() {
                                log::warn!("macOS 系统通知授权请求失败");
                            }
                        });
                        center.requestAuthorizationWithOptions_completionHandler(
                            UNAuthorizationOptions::Alert,
                            &callback,
                        );
                    }
                });
            }
            return Submission::Unavailable;
        }
        _ => return Submission::Unavailable,
    }

    let (sender, receiver) = oneshot::channel();
    if app
        .run_on_main_thread(move || {
            if sender.is_closed() {
                return;
            }
            let Some(center) = notification_center(&id) else {
                let _ = sender.send(Submission::Unavailable);
                return;
            };
            let content = UNMutableNotificationContent::new();
            content.setBody(&NSString::from_str(&body));
            let identifier = NSString::from_str(&uuid::Uuid::new_v4().to_string());
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &identifier,
                &content,
                None,
            );
            let sender = Mutex::new(Some(sender));
            let callback = RcBlock::new(move |error: *mut NSError| {
                let result = if error.is_null() {
                    Submission::Accepted
                } else {
                    log::warn!("macOS 系统通知被拒绝");
                    Submission::Failed
                };
                report_once(&sender, result);
            });
            center.addNotificationRequest_withCompletionHandler(&request, Some(&callback));
        })
        .is_err()
    {
        return Submission::Unavailable;
    }
    match tokio::time::timeout(CALLBACK_TIMEOUT, receiver).await {
        Ok(Ok(result)) => result,
        _ => {
            log::warn!("macOS 系统通知回执未返回");
            Submission::Indeterminate
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_and_delivery_settings_are_both_required() {
        let disabled = UNNotificationSetting::Disabled;
        let enabled = UNNotificationSetting::Enabled;
        assert!(
            availability(UNAuthorizationStatus::NotDetermined, disabled, disabled)
                == Availability::NeedsPermission
        );
        assert!(
            availability(UNAuthorizationStatus::Denied, enabled, enabled)
                == Availability::Unavailable
        );
        assert!(
            availability(UNAuthorizationStatus::Authorized, disabled, disabled)
                == Availability::Unavailable
        );
        assert!(
            availability(UNAuthorizationStatus::Provisional, disabled, enabled)
                == Availability::Allowed
        );
    }
}
