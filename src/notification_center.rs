use block2::{DynBlock, RcBlock};
use fumes::{
    fetch::POLL_INTERVAL,
    notifications::{Kind, Notice, weekly_shortfall},
    state::Reading,
};
use objc2::{
    ClassType, define_class,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString, ns_string};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use time::OffsetDateTime;

use crate::{presentation::countdown, run_loop};

define_class!(
    // SAFETY: The delegate has no mutable state and can be called on any queue.
    #[unsafe(super = NSObject)]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion
                .call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
        }
    }
);

pub struct NotificationCenter {
    center: Retained<UNUserNotificationCenter>,
    _delegate: Retained<NotificationDelegate>,
    awaiting_authorization: Option<Vec<Notice>>,
}

impl NotificationCenter {
    pub fn is_bundled() -> bool {
        NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some_and(|id| &*id == ns_string!("io.github.dbuwono.fumes"))
    }

    pub fn new() -> Self {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        // SAFETY: NotificationDelegate inherits the NSObject initializer.
        let delegate: Retained<NotificationDelegate> =
            unsafe { objc2::msg_send![NotificationDelegate::class(), new] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Self {
            center,
            _delegate: delegate,
            awaiting_authorization: None,
        }
    }

    pub fn request_authorization(&mut self) {
        self.awaiting_authorization = Some(Vec::new());
        let completion = RcBlock::new(|granted: Bool, error: *mut NSError| {
            if !error.is_null() {
                eprintln!("fumes: could not request notification authorization");
            }
            run_loop::on_main(move || crate::finish_notification_authorization(granted.as_bool()));
        });
        self.center
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert,
                &completion,
            );
    }

    pub fn finish_authorization(&mut self, granted: bool) {
        if let Some(notices) = self.awaiting_authorization.take().filter(|_| granted) {
            self.send(notices);
        }
    }

    pub fn send(&mut self, notices: Vec<Notice>) {
        if let Some(pending) = &mut self.awaiting_authorization {
            pending.extend(notices);
            return;
        }
        let now = OffsetDateTime::now_utc().unix_timestamp();
        for notice in notices {
            if now.saturating_sub(notice.observed_at) >= POLL_INTERVAL.as_secs() as i64 {
                continue;
            }
            let provider = notice.provider.name();
            let title = match notice.account_label {
                Some(label) if label != provider => format!("{provider} · {label}"),
                _ => provider.into(),
            };
            let window = notice.key.window.label().to_ascii_lowercase();
            let body = match notice.key.kind {
                Kind::Reset => format!("{window} reset"),
                Kind::At80 | Kind::At95 if notice.key.resets_at > now => format!(
                    "{window} at {:.0}% — resets in {}",
                    notice.percent,
                    countdown(now, notice.key.resets_at),
                ),
                Kind::Pace => {
                    let reading = Reading {
                        pct: Some(notice.percent),
                        resets_at: Some(notice.key.resets_at),
                    };
                    let Some(seconds) = weekly_shortfall(notice.key.window, reading, now) else {
                        continue;
                    };
                    format!(
                        "{window} at {:.0}% — on pace to run out in {}, resets in {}",
                        notice.percent,
                        countdown(0, seconds),
                        countdown(now, notice.key.resets_at),
                    )
                }
                _ => continue,
            };
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&title));
            content.setBody(&NSString::from_str(&body));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(&notice.key.identifier()),
                &content,
                None,
            );
            self.center
                .addNotificationRequest_withCompletionHandler(&request, None);
        }
    }
}
